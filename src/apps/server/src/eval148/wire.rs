//! What left for the model and came back, as the evaluation saw it.

use super::*;

/// One byte that left for a model, as the evaluation saw it at the wire.
#[derive(Debug, Clone)]
pub struct Sent {
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Capture(Arc<Mutex<Vec<Sent>>>);

impl Capture {
    pub(super) fn push(&self, outgoing: &Outgoing) {
        if let Ok(mut sent) = self.0.lock() {
            sent.push(Sent {
                headers: outgoing.headers.clone(),
                body: outgoing.body.clone(),
            });
        }
    }

    pub(super) fn taken(&self) -> Vec<Sent> {
        self.0
            .lock()
            .map(|mut sent| std::mem::take(&mut *sent))
            .unwrap_or_default()
    }
}

/// One call the run made to the provider, as the wire saw it: the model the
/// request named (the rung), how long it took, its HTTP status, whether any
/// byte came back, and whether it answered at all. Never a word of what was
/// sent or answered.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CallTrace {
    pub model: String,
    pub millis: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    pub bytes: usize,
    pub answered: bool,
}

/// One tool call the turn made, as the harness keeps it (spec 148, test 3):
/// the step's number, the tool, the model's own call, and either `ok` or the
/// refusal's own code. The call is what the model wrote — its words and its
/// references — before the server put a record's id in; never a value the
/// server resolved.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StepTrace {
    pub step: usize,
    pub tool: String,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
}

/// Read a turn's steps as the harness records them. A refused step names its
/// code; a confirm card says `waiting`; a name card says `choosing`. The input
/// is the model's own call from what was sent, paired by tool name in order,
/// so a reference stays a reference (`@n1`) and a resolved id never reaches
/// the report.
pub fn step_traces(answered: &turn::Answered) -> Vec<StepTrace> {
    let calls = answered
        .sent_record
        .as_ref()
        .map(|sent| sent.calls.as_slice())
        .unwrap_or(&[]);
    traces(
        answered,
        calls.iter().map(|call| (call.tool.as_str(), &call.input)),
    )
}

fn traces<'a>(
    answered: &turn::Answered,
    mut calls: impl Iterator<Item = (&'a str, &'a Value)>,
) -> Vec<StepTrace> {
    answered
        .steps
        .iter()
        .enumerate()
        .map(|(at, step)| {
            let input = calls
                .find(|(name, _)| *name == step.action)
                .map(|(_, input)| input.clone());
            StepTrace {
                step: at + 1,
                tool: step.action.clone(),
                outcome: match &step.outcome {
                    turn::Outcome::Done { .. } => "ok".into(),
                    turn::Outcome::Refused { code } => code.clone(),
                    turn::Outcome::Waiting => "waiting".into(),
                    turn::Outcome::Choosing { .. } => "choosing".into(),
                },
                input,
            }
        })
        .collect()
}

/// A call that has started and may not have ended.
#[derive(Debug, Clone)]
struct Pending {
    model: String,
    started: Instant,
    /// Where the ask's scripted clock stood when the call started, when the
    /// run has one: the call is measured on the same clock as its budget.
    started_at: Option<Duration>,
    millis: Option<u64>,
    status: Option<u16>,
    bytes: usize,
    answered: bool,
    ended: bool,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Calls(Arc<Mutex<Vec<Pending>>>, Option<ManualClock>);

impl Calls {
    /// Calls measured on the run's scripted clock, or on the wall clock when
    /// the run has none.
    pub(super) fn new(clock: Option<ManualClock>) -> Self {
        Self(Arc::default(), clock)
    }

    pub(super) fn observe(&self, observed: Observed) {
        let model = serde_json::from_slice::<Value>(&observed.outgoing.body)
            .ok()
            .and_then(|body| {
                body.get("model")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default();
        let Ok(mut calls) = self.0.lock() else {
            return;
        };
        match observed.result {
            None => calls.push(Pending {
                model,
                started: Instant::now(),
                started_at: self.1.as_ref().map(ManualClock::elapsed),
                millis: None,
                status: None,
                bytes: 0,
                answered: false,
                ended: false,
            }),
            Some(result) => {
                let Some(call) = calls.iter_mut().rev().find(|call| !call.ended) else {
                    return;
                };
                call.millis = Some(observed.millis);
                match result {
                    Ok(answer) => {
                        call.status = Some(answer.status);
                        call.bytes = answer.body.len();
                        call.answered =
                            (200..300).contains(&answer.status) && !answer.body.is_empty();
                    }
                    Err(_) => {
                        call.status = None;
                        call.bytes = 0;
                        call.answered = false;
                    }
                }
                call.ended = true;
            }
        }
    }

    pub(super) fn len(&self) -> usize {
        self.0.lock().map(|calls| calls.len()).unwrap_or(0)
    }

    /// The calls made since `at`, with one still in flight finished as "no
    /// answer" and its elapsed time recorded.
    pub(super) fn since(&self, at: usize) -> Vec<CallTrace> {
        let Ok(calls) = self.0.lock() else {
            return Vec::new();
        };
        calls
            .iter()
            .skip(at)
            .map(|call| {
                let millis =
                    call.millis
                        .unwrap_or_else(|| match (self.1.as_ref(), call.started_at) {
                            (Some(clock), Some(at)) => {
                                u64::try_from(clock.elapsed().saturating_sub(at).as_millis())
                                    .unwrap_or(u64::MAX)
                            }
                            _ => u64::try_from(call.started.elapsed().as_millis())
                                .unwrap_or(u64::MAX),
                        });
                CallTrace {
                    model: call.model.clone(),
                    millis,
                    status: call.status,
                    bytes: call.bytes,
                    answered: call.answered,
                }
            })
            .collect()
    }
}

/// A provider that hands back the tokens every paid call spent, so the
/// scoreboard can say what a question cost — and still count a call the
/// company's ladder refused after the provider had answered and charged it.
pub(super) struct Metered {
    inner: CompanyProvider,
    inputs: Mutex<Vec<(String, Value)>>,
}

impl Metered {
    pub(super) fn new(inner: CompanyProvider) -> Self {
        Self {
            inner,
            inputs: Mutex::default(),
        }
    }

    // The request after a press only carries reconstructed references.
    // Pair steps with the actual replies across the whole question.
    pub(super) fn steps(&self, answered: &turn::Answered) -> Result<Vec<StepTrace>> {
        let inputs = self
            .inputs
            .lock()
            .map_err(|_| AppError::internal("eval.inputs"))?;
        Ok(traces(
            answered,
            inputs.iter().map(|(tool, input)| (tool.as_str(), input)),
        ))
    }

    pub(super) fn taken(&self) -> Vec<(u64, u64)> {
        self.inner.paid()
    }
}

impl Provider for Metered {
    fn reply<'a>(&'a self, asked: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
        Box::pin(async move {
            let reply = self.inner.reply(asked).await?;
            self.inputs
                .lock()
                .map_err(|_| AppError::internal("eval.inputs"))?
                .extend(
                    reply
                        .calls
                        .iter()
                        .map(|call| (call.tool.clone(), call.input.clone())),
                );
            Ok(reply)
        })
    }
}
