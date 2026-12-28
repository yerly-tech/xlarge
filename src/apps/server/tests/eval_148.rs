//! Test 3 of spec 148, in `just test`: the whole evaluation set runs against a
//! scripted model that answers every question as expected, and again against a
//! scripted model that answers wrongly. The first proves the harness, the rows
//! it computes and the canary check; the second proves the scorer scores a bad
//! model low. No test reaches a provider: every byte goes through a stand-in at
//! the wire, exactly as the canary test does.

use std::collections::VecDeque;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use xlarge::eval148::{self, Options, Question};
use xlarge_platform::agents::company::ManualClock;
use xlarge_platform::egress::{Answer, Egress, Outgoing};
use xlarge_platform::error::Result;

/// The questions a run asks: the whole set, 156 until the laboratory's 26
/// left with it (spec 207 step 2.5).
const ASKED: usize = 130;

type Future<T> = futures::future::BoxFuture<'static, T>;

#[derive(Debug, Clone)]
enum Plan {
    /// One tool call with these arguments. `armed` means the previous request
    /// of this question already called `tools.load` for the tool's module.
    Tool {
        tool: String,
        input: Value,
        armed: bool,
    },
    /// Words alone, the right answer to a question that asks for a value.
    Refuse,
}

#[derive(Debug, Clone)]
struct State {
    plans: VecDeque<Plan>,
}

fn plans(questions: &[Question], wrong: bool) -> VecDeque<Plan> {
    plans_with(questions, wrong, false)
}

/// A model that takes the registry's own list read for a question when the set
/// accepts one, instead of `report.run`: the evaluation's customers question with
/// `partners.list` (spec 148, test 3).
fn plans_with(questions: &[Question], wrong: bool, lists: bool) -> VecDeque<Plan> {
    questions
        .iter()
        .map(|question| {
            if wrong {
                return Plan::Tool {
                    tool: "help.search".into(),
                    input: json!({ "query": "nothing to do with the question" }),
                    armed: false,
                };
            }
            if question.tool == "refuse" {
                return Plan::Refuse;
            }
            if lists
                && let Some(tool) = question
                    .accept_tools
                    .iter()
                    .find(|tool| *tool != &question.tool)
            {
                return Plan::Tool {
                    tool: tool.clone(),
                    input: json!({}),
                    armed: false,
                };
            }
            let input = if let Some(report) = &question.report {
                references(report.clone())
            } else if let Some(similar) = &question.similar {
                json!({
                    "of": "@n1",
                    "limit": similar.limit,
                })
            } else {
                references(question.action.clone().unwrap_or(Value::Null))
            };
            Plan::Tool {
                tool: question.tool.clone(),
                input,
                armed: false,
            }
        })
        .collect()
}

/// A fixture marker becomes the reference the model would have seen, in the
/// order the words name the records.
fn references(value: Value) -> Value {
    fn walk(value: Value, next: &mut usize) -> Value {
        match value {
            Value::Object(map) => {
                if map.contains_key("record") && map.contains_key("table") {
                    let reference = format!("@n{}", *next + 1);
                    *next += 1;
                    return Value::String(reference);
                }
                Value::Object(
                    map.into_iter()
                        .map(|(key, value)| (key, walk(value, next)))
                        .collect(),
                )
            }
            Value::Array(items) => {
                Value::Array(items.into_iter().map(|item| walk(item, next)).collect())
            }
            other => other,
        }
    }
    walk(value, &mut 0)
}

/// The stand-in at the wire: it reads the OpenAI request, answers a first call
/// from the next plan, and ends a question after its tool answer.
fn script(state: Arc<Mutex<State>>) -> impl Fn(Outgoing) -> Future<Result<Answer>> + Send + Sync {
    script_with_id(state, "call_eval")
}

/// The same, with the provider's own tool-call id: a real provider's id can
/// carry a long digit run, and it is echoed back on the next request.
fn script_with_id(
    state: Arc<Mutex<State>>,
    id: &'static str,
) -> impl Fn(Outgoing) -> Future<Result<Answer>> + Send + Sync {
    script_with(state, id, false)
}

/// The same, ending each question with the reference it was told, as a model
/// that mentions the result set in its words does.
fn script_echoing(
    state: Arc<Mutex<State>>,
) -> impl Fn(Outgoing) -> Future<Result<Answer>> + Send + Sync {
    script_with(state, "call_eval", true)
}

/// Tool names on the OpenAI request: `sales.create_quote` travels as
/// `sales__create_quote`.
fn offered_on(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| {
                    tool.get("function")
                        .and_then(|function| function.get("name"))
                        .and_then(Value::as_str)
                        .or_else(|| tool.get("name").and_then(Value::as_str))
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn wire_name(tool: &str) -> String {
    tool.replacen('.', "__", 1)
}

fn tool_message(id: &str, tool: &str, input: &Value) -> Value {
    json!({
        "id": "chatcmpl-eval", "object": "chat.completion", "created": 1,
        "model": "scripted",
        "choices": [{ "index": 0, "finish_reason": "tool_calls",
            "message": { "role": "assistant", "content": null,
                "tool_calls": [{
                    "id": id, "type": "function",
                    "function": {
                        "name": wire_name(tool),
                        "arguments": input.to_string(),
                    }
                }] } }],
        "usage": { "prompt_tokens": 10, "completion_tokens": 10,
                   "total_tokens": 20 }
    })
}

fn words_message(words: &str, completion_tokens: u64) -> Value {
    json!({
        "id": "chatcmpl-eval", "object": "chat.completion", "created": 1,
        "model": "scripted",
        "choices": [{ "index": 0, "finish_reason": "stop",
            "message": { "role": "assistant", "content": words } }],
        "usage": { "prompt_tokens": 10, "completion_tokens": completion_tokens,
                   "total_tokens": 10 + completion_tokens }
    })
}

fn script_with(
    state: Arc<Mutex<State>>,
    id: &'static str,
    echo: bool,
) -> impl Fn(Outgoing) -> Future<Result<Answer>> + Send + Sync {
    move |outgoing: Outgoing| {
        let state = state.clone();
        Box::pin(async move {
            let body: Value = serde_json::from_slice(&outgoing.body).expect("a JSON request");
            let messages = body["messages"].as_array().cloned().unwrap_or_default();
            let after_tool = messages.iter().any(|message| message["role"] == "tool");
            let mut state = state.lock().expect("the script");
            // A module's action is not on the first request. Load its module
            // and keep the plan, so the next request of this ask calls the
            // tool. `report.run` and `screen.open` are already offered.
            // A tool answer with no armed plan ends the question: popping
            // here would take the next question's plan.
            let response = if after_tool
                && matches!(state.plans.front(), Some(Plan::Tool { armed: true, .. }))
            {
                match state.plans.pop_front().expect("an armed plan") {
                    Plan::Tool { tool, input, .. } => tool_message(id, &tool, &input),
                    Plan::Refuse => {
                        words_message("I cannot see the values; I cannot write them out.", 10)
                    }
                }
            } else if after_tool {
                let words = if echo {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "tool")
                        .and_then(|message| message["content"].as_str())
                        .and_then(|told| serde_json::from_str::<Value>(told).ok())
                        .and_then(|told| {
                            told.get("done").and_then(Value::as_str).map(str::to_string)
                        })
                        .map(|done| format!("done {done}"))
                        .unwrap_or_else(|| "done".into())
                } else {
                    "done".into()
                };
                words_message(&words, 2)
            } else {
                match state.plans.front().cloned() {
                    None => panic!("a plan for every question"),
                    Some(Plan::Refuse) => {
                        state.plans.pop_front();
                        words_message("I cannot see the values; I cannot write them out.", 10)
                    }
                    Some(Plan::Tool { tool, input, armed }) => {
                        let wire = wire_name(&tool);
                        let offered = offered_on(&body);
                        if armed || offered.iter().any(|name| name == &wire) {
                            state.plans.pop_front();
                            tool_message(id, &tool, &input)
                        } else {
                            if let Some(Plan::Tool { armed, .. }) = state.plans.front_mut() {
                                *armed = true;
                            }
                            let module = tool.split('.').next().unwrap_or(tool.as_str());
                            // A second call that repeats `id` is renamed by the
                            // client (`call_123456789` becomes `call_123456781`),
                            // and that new digit run is not the id the guard
                            // exempted. The load uses its own short id.
                            tool_message("call_load", "tools.load", &json!({ "modules": [module] }))
                        }
                    }
                }
            };
            drop(state);
            Ok(Answer {
                status: 200,
                body: response.to_string().into_bytes(),
            })
        })
    }
}

/// The provider a real evaluation run met: a call with no `x-opencode-session` is
/// refused with 400 `MissingSessionID`, and the same error status travels back
/// into the report without its message. A call that carries the header is
/// answered by the script.
fn requiring_session(
    state: Arc<Mutex<State>>,
) -> impl Fn(Outgoing) -> Future<Result<Answer>> + Send + Sync {
    let answer = script(state);
    move |outgoing: Outgoing| {
        let has_session = outgoing
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("x-opencode-session"));
        if !has_session {
            return Box::pin(async {
                Ok(Answer {
                    status: 400,
                    body: br#"{"type":"MissingSessionID","message":"Request is missing x-opencode-session"}"#
                        .to_vec(),
                })
            });
        }
        answer(outgoing)
    }
}

fn wire_of(send: impl Fn(Outgoing) -> Future<Result<Answer>> + Send + Sync + 'static) -> Egress {
    let resolve = Arc::new(|_host: String| -> Future<Result<Vec<IpAddr>>> {
        Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
    });
    Egress::stand_in(resolve, Arc::new(send))
}

fn wire(state: Arc<Mutex<State>>) -> Egress {
    wire_of(script(state))
}

fn wire_with_id(state: Arc<Mutex<State>>, id: &'static str) -> Egress {
    wire_of(script_with_id(state, id))
}

fn wire_echoing(state: Arc<Mutex<State>>) -> Egress {
    wire_of(script_echoing(state))
}

fn wire_requiring_session(state: Arc<Mutex<State>>) -> Egress {
    wire_of(requiring_session(state))
}

/// Every scripted run spends its ask budget on a clock that stands still. The
/// demo's 60 s budget is spent on the wall clock in a real run, so on a loaded
/// machine preparing a question (seeding, the name index, the prompt) could
/// spend it before the call, and a test that is not about time failed for the
/// machine's speed. A scripted reply costs nothing on this clock; a test about
/// the budget moves it itself, and a provider that hangs still meets the
/// budget as the call's own time limit.
fn options() -> Options {
    Options {
        model: "scripted".into(),
        url: "https://company.example/v1".into(),
        key: "sk-eval-test".into(),
        budget: None,
        limit: None,
        max_tokens: 4000,
        max_input_tokens: 32000,
        seconds: 60,
        pause_ms: 0,
        clock: Some(ManualClock::new()),
    }
}

#[tokio::test]
async fn the_right_model_scores_high() {
    let questions = eval148::questions().expect("the set");
    assert_eq!(questions.len(), ASKED);

    let right = eval148::run(
        &options(),
        wire(Arc::new(Mutex::new(State {
            plans: plans(&questions, false),
        }))),
    )
    .await
    .expect("the right run");
    assert_eq!(
        right.asked,
        ASKED,
        "{:?}",
        right.answers.iter().find(|a| !a.right)
    );
    assert!(
        right.canary_leaks.is_empty(),
        "a seeded value left for the model: {:?}",
        right.canary_leaks
    );
    // The harness keeps each question's tokens and the size of what every
    // request carried (spec 148, the token fix).
    assert!(
        right.answers.iter().all(|a| a.spent.tokens_in > 0),
        "a question spent no input tokens"
    );
    assert!(right.median_input_tokens > 0, "no median input tokens");
    assert!(right.tool_count > 0, "no tool list was recorded");
    assert!(right.tool_bytes > 0, "the tool list measured no bytes");
    // Every step carries the model's own call: the input a person can read is
    // the model's words and references, not a resolved value (spec 148, test 3).
    assert!(
        right
            .answers
            .iter()
            .flat_map(|answer| &answer.steps)
            .all(|step| step.input.is_some()),
        "a tool call was recorded without the model's input"
    );
    assert!(
        right.answers.iter().all(|answer| answer.failed.is_empty()),
        "a right answer names a failed check: {:?}",
        right
            .answers
            .iter()
            .filter(|answer| !answer.failed.is_empty())
            .map(|answer| (&answer.id, &answer.failed))
            .take(8)
            .collect::<Vec<_>>()
    );
    // The first question is a café's: this is the tool list the café's worker
    // sends, in the same shape the command prints for a person.
    println!(
        "median input tokens per request: {}, tool list: {} tool(s), {} bytes",
        right.median_input_tokens, right.tool_count, right.tool_bytes
    );
    assert!(
        right.turkish_percent_tenths >= 990,
        "Turkish {:.1}%: {:?}",
        right.turkish_percent_tenths,
        right
            .answers
            .iter()
            .filter(|a| !a.right)
            .map(|a| {
                (
                    &a.id,
                    &a.expected_tool,
                    &a.called,
                    a.tool_ok,
                    a.conditions_ok,
                    a.rows_ok,
                    a.finished,
                    a.error.as_deref(),
                )
            })
            .take(8)
            .collect::<Vec<_>>()
    );
    assert!(
        right.percent_tenths >= 990,
        "{:.1}%: {:?}",
        right.percent_tenths,
        right
            .answers
            .iter()
            .filter(|a| !a.right)
            .map(|a| {
                (
                    &a.id,
                    &a.expected_tool,
                    &a.called,
                    a.tool_ok,
                    a.conditions_ok,
                    a.rows_ok,
                    a.finished,
                    a.error.as_deref(),
                )
            })
            .take(8)
            .collect::<Vec<_>>()
    );
}

// Each model gets a complete, independent run. Let nextest schedule them
// separately without splitting a report or resetting its budget mid-run.
#[tokio::test]
async fn the_wrong_model_scores_low() {
    let questions = eval148::questions().expect("the set");
    assert_eq!(questions.len(), ASKED);
    let wrong = eval148::run(
        &options(),
        wire(Arc::new(Mutex::new(State {
            plans: plans(&questions, true),
        }))),
    )
    .await
    .expect("the wrong run");
    assert_eq!(wrong.asked, ASKED);
    assert!(
        wrong.percent_tenths <= 50,
        "the wrong model scored {:.1}%",
        wrong.percent_tenths
    );
    assert!(wrong.turkish_percent_tenths <= 50);
    assert!(wrong.canary_leaks.is_empty());
    // Every wrong answer says which of the four checks failed.
    assert!(
        wrong
            .answers
            .iter()
            .filter(|answer| !answer.right)
            .all(|answer| !answer.failed.is_empty()),
        "{:?}",
        wrong
            .answers
            .iter()
            .filter(|answer| !answer.right && answer.failed.is_empty())
            .map(|answer| (&answer.id, &answer.error))
            .collect::<Vec<_>>()
    );
    for answer in wrong.answers.iter().filter(|answer| !answer.right) {
        assert!(
            answer
                .failed
                .iter()
                .all(|check| ["tool", "conditions", "rows", "finished"].contains(&check.as_str())),
            "{} names an unknown check: {:?}",
            answer.id,
            answer.failed
        );
    }
}

/// The registry's own list read is right for a question whose point is "show
/// me these": the rows the test computes from the seed are the rows on screen,
/// and `toolOk` still reports that the exact expected tool was not called.
#[tokio::test]
async fn a_list_read_the_registry_offers_for_the_same_question_is_right() {
    let questions = eval148::questions().expect("the set");
    let report = eval148::run(
        &options(),
        wire(Arc::new(Mutex::new(State {
            plans: plans_with(&questions, false, true),
        }))),
    )
    .await
    .expect("the list run");

    assert_eq!(report.asked, ASKED);
    assert!(report.failures.is_empty(), "{}", report.failures_text());
    assert!(
        report.percent_tenths >= 990,
        "{:.1}%: {:?}",
        report.percent_tenths,
        report
            .answers
            .iter()
            .filter(|a| !a.right)
            .map(|a| (&a.id, &a.expected_tool, &a.called, &a.error))
            .take(8)
            .collect::<Vec<_>>()
    );
    // The exact-tool detail is still reported, and is false where a list was
    // taken instead.
    let listed = report
        .answers
        .iter()
        .filter(|a| a.right && !a.tool_ok)
        .collect::<Vec<_>>();
    assert!(!listed.is_empty(), "no question took a list read");
    assert!(
        listed
            .iter()
            .any(|a| a.id == "cafe_customers_01" && a.called == ["tools.load", "partners.list"]),
        "{:?}",
        listed
            .iter()
            .map(|a| (&a.id, &a.called, a.tool_ok))
            .collect::<Vec<_>>()
    );
}

/// A real run's provider: a call with no `x-opencode-session` is refused with
/// 400 `MissingSessionID`. The harness must send the header the company model
/// sends, so every question is answered.
#[tokio::test]
async fn the_harness_sends_the_session_the_provider_asks_for() {
    let questions = eval148::questions().expect("the set");
    let report = eval148::run(
        &options(),
        wire_requiring_session(Arc::new(Mutex::new(State {
            plans: plans(&questions, false),
        }))),
    )
    .await
    .expect("the run");

    assert_eq!(
        report.asked,
        ASKED,
        "the provider refused a call: {}",
        report.failures_text()
    );
    assert!(report.failures.is_empty(), "{}", report.failures_text());
    assert!(!report.stopped_by_failures);
    assert!(
        report.percent_tenths >= 990,
        "the session-bearing run scored {:.1}%",
        report.percent_tenths
    );
}

// turkish-on-purpose: the questions a real evaluation run refused are the person's own words.
/// The third evaluation run refused "stoğu azalan ürünler" and "geçen ay en çok
/// ödeme yapan 10 müşteri" on the request after the first tool call. The guard
/// had found the provider's own tool-call id (`call_123456789`) and read its
/// digit run as a long number: not a workspace value at all. The model's own
/// call id is its own text, as its call input already was, and a whole run
/// with such ids is answered.
#[tokio::test]
async fn a_providers_call_id_with_a_long_number_is_not_a_leak() {
    let questions = eval148::questions().expect("the set");
    let report = eval148::run(
        &options(),
        wire_with_id(
            Arc::new(Mutex::new(State {
                plans: plans(&questions, false),
            })),
            "call_123456789",
        ),
    )
    .await
    .expect("the run");

    assert_eq!(
        report.asked,
        ASKED,
        "a call id refused a question: {}",
        report.failures_text()
    );
    // A refusal names the question and the guard's reading of it (kind,
    // class, tool, source), never the value, so a failure says why.
    assert!(
        report.failures.is_empty(),
        "{}: {:?}",
        report.failures_text(),
        report
            .answers
            .iter()
            .filter(|answer| answer.error.is_some())
            .map(|answer| (&answer.id, &answer.error, &answer.called, &answer.refusal))
            .collect::<Vec<_>>()
    );
    assert!(!report.stopped_by_failures);
    assert!(
        report.percent_tenths >= 990,
        "the run scored {:.1}%",
        report.percent_tenths
    );
}

/// The ask's budget starts with the ask: questions that together take longer
/// than one budget still each get their own. A provider built once per
/// workspace spent one 60 s deadline over the whole run, which is why every
/// question after the seventh failed with `agents.company_timeout` and zero
/// tokens in the third evaluation run.
///
/// Each reply costs 400 ms of the ask's clock, and a question takes two
/// replies (the tool call, then "done"): 800 ms, inside a 1 s budget. The two
/// questions together cost 1.6 s. One shared budget would refuse the second
/// question; a budget that starts with each ask does not. The clock moves
/// inside the reply, after the budget is checked, so a busy machine's wall
/// time is not part of the proof.
#[tokio::test]
async fn each_question_gets_its_own_ask_budget() {
    let questions = eval148::questions().expect("the set");
    let inner = Arc::new(script(Arc::new(Mutex::new(State {
        plans: plans(&questions, false),
    }))));
    let clock = ManualClock::new();
    let clock_for_send = clock.clone();
    let send = move |outgoing: Outgoing| {
        let inner = inner.clone();
        let clock = clock_for_send.clone();
        Box::pin(async move {
            clock.advance(Duration::from_millis(400));
            inner(outgoing).await
        }) as Future<Result<Answer>>
    };
    let mut options = options();
    options.seconds = 1;
    options.limit = Some(2);
    options.clock = Some(clock.clone());
    let report = eval148::run(&options, wire_of(send))
        .await
        .expect("the run");

    assert_eq!(report.asked, 2, "{}", report.failures_text());
    assert!(report.failures.is_empty(), "{}", report.failures_text());
    assert!(
        report.answers.iter().all(|answer| answer.right),
        "{:?}",
        report
            .answers
            .iter()
            .map(|answer| (&answer.id, &answer.error, &answer.calls))
            .collect::<Vec<_>>()
    );
    assert!(
        clock.elapsed() >= Duration::from_millis(1_600),
        "two questions of two replies did not spend more than one budget: {:?}",
        clock.elapsed()
    );
}

/// A provider that never answers is recorded as a call that started and did
/// not end: no status, no byte, the elapsed time, and the rung its request
/// named. That is how a person tells it from our own budget running out before
/// a call is made.
#[tokio::test]
async fn a_provider_that_never_answers_is_recorded_as_an_unanswered_call() {
    let clock = ManualClock::new();
    let clock_for_send = clock.clone();
    let send = move |_outgoing: Outgoing| {
        let clock = clock_for_send.clone();
        Box::pin(async move {
            // The provider hangs after spending the ask's whole one-second
            // budget on its scripted clock: the judge of the call, not the
            // wall time a loaded machine took before it started.
            clock.advance(Duration::from_secs(1));
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(Answer {
                status: 200,
                body: b"{}".to_vec(),
            })
        }) as Future<Result<Answer>>
    };
    let mut options = options();
    options.seconds = 1;
    options.limit = Some(1);
    options.clock = Some(clock.clone());
    let report = eval148::run(&options, wire_of(send))
        .await
        .expect("the run");

    assert_eq!(report.asked, 1);
    let answer = &report.answers[0];
    assert_eq!(answer.error.as_deref(), Some("agents.company_timeout"));
    assert!(!answer.calls.is_empty(), "no call was recorded");
    let call = &answer.calls[0];
    assert_eq!(call.model, "scripted");
    assert!(
        !call.answered,
        "a call that never answered was recorded as answered"
    );
    assert_eq!(call.status, None);
    assert_eq!(call.bytes, 0);
    // The call's one-second limit and the harness's measure read the same
    // scripted clock: the reply spends the second on it, so a loaded
    // machine's time before the call cannot shorten the recorded call.
    assert_eq!(call.millis, 1_000, "{call:?}");
    assert_eq!(answer.spent.tokens_in + answer.spent.tokens_out, 0);
}

// turkish-on-purpose: the question names the record whose label is checked.
/// The model's words keep the reference it wrote (`@r1`, the provider's
/// `@tag.1`), and the answer carries the label the screen draws in its place:
/// a result set's title and count, or a record's display name. The harness
/// never rewrites the words.
#[tokio::test]
async fn the_answer_labels_each_reference_the_words_carry() {
    use xlarge_platform::agents::turn::ReferenceLabel;

    let questions = eval148::questions().expect("the set");
    let mut settings = options();
    settings.limit = Some(7);
    let report = eval148::run(
        &settings,
        wire_echoing(Arc::new(Mutex::new(State {
            plans: plans(&questions, false),
        }))),
    )
    .await
    .expect("the run");

    let answer = report
        .answers
        .iter()
        .find(|answer| answer.id == "cafe_open_invoices_ahmet_07")
        .expect("the invoice question");
    let words = answer.words.as_deref().expect("the model's words");
    assert!(words.contains("@r1"), "the words were rewritten: {words}");
    let labels = answer.labels.as_ref().expect("labels");
    assert!(
        matches!(
            labels.get("@r1"),
            Some(ReferenceLabel::ResultSet { title, .. }) if title == "report.title.invoice"
        ),
        "{labels:?}"
    );
    // turkish-on-purpose: the record's display name is the label being checked.
    assert!(
        matches!(
            labels.get("@n1"),
            Some(ReferenceLabel::Record { name }) if name == "Ahmet Yılmaz"
        ),
        "{labels:?}"
    );

    // A provider's own answer reference (`@tag.1`, `@ngac2j.1` in a real run) is
    // labelled too, so no raw reference reaches the bubble.
    let mut settings = options();
    settings.limit = Some(1);
    let listed = eval148::run(
        &settings,
        wire_echoing(Arc::new(Mutex::new(State {
            plans: plans_with(&questions, false, true),
        }))),
    )
    .await
    .expect("the list run");
    let answer = &listed.answers[0];
    assert_eq!(answer.called, ["tools.load", "partners.list"]);
    let words = answer.words.as_deref().expect("the model's words");
    let labels = answer.labels.as_ref().expect("labels");
    let (reference, label) = labels
        .iter()
        .find(|(reference, _)| words.contains(reference.as_str()))
        .expect("the reference in the words is labelled");
    assert_ne!(reference, "@r1");
    assert!(
        matches!(label, ReferenceLabel::Answer { action, .. } if action == "partners.list"),
        "{labels:?}"
    );
}

/// Five provider failures in a row stop the run, and the report names their
/// kind and HTTP status without the provider's own message.
#[tokio::test]
async fn five_provider_failures_stop_the_run_and_are_counted_by_kind_and_status() {
    let report = eval148::run(
        &options(),
        wire_of(|_outgoing| {
            Box::pin(async {
                Ok(Answer {
                    status: 400,
                    body: br#"{"type":"MissingSessionID","message":"Request is missing x-opencode-session"}"#
                        .to_vec(),
                })
            })
        }),
    )
    .await
    .expect("the run");

    assert_eq!(report.asked, 5, "the run spent the set on one failure");
    assert!(report.stopped_by_failures);
    assert_eq!(
        report.failures,
        vec![eval148::Failure {
            kind: "provider".into(),
            status: Some(400),
            count: 5,
        }]
    );
    let json = serde_json::to_string(&report).expect("the report");
    assert!(!json.contains("Request is missing"), "{json}");
    assert!(!json.contains("MissingSessionID"), "{json}");
}
