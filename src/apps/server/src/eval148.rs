//! Test 3 of spec 148: the evaluation set, its scorer, and the scoreboard.
//!
//! `xlarge-server eval-148` seeds each kind's demo workspace in memory, asks every
//! question in `tests/fixtures/eval-148.toml` through the real turn code, and
//! scores what the model did: an accepted tool (the expected one, or the
//! registry's own read for the same question), the right conditions, the rows
//! the person's screen would draw, whether it finished, and whether a refusal
//! was refused. The exact expected tool is reported as `toolOk`, a detail and
//! not part of `right`; a question whose point is a period, a group, a sum or
//! a top-N accepts `report.run` alone. It keeps the tokens and the cost of each question, stops at a
//! budget, and checks every byte that left for the model for a seeded value —
//! one leak fails the run.
//!
//! The scripted tests in `tests/eval_148.rs` run the whole set twice: once with
//! a model that answers every question as expected, and once with a model that
//! answers it wrongly. No test calls a provider.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{Datelike, NaiveDate};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use xlarge_platform::agents::company::{CompanyModel, CompanyProvider, ManualClock};
use xlarge_platform::agents::provider::{Asked, Provider, Reply};
use xlarge_platform::agents::{guard, turn};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::{Egress, Observed, Outgoing};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::help::{Embedder, ModelId, Nearness};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::manifest::LendsDecl;
use xlarge_platform::registry::{ActionKind, Registry};
use xlarge_platform::similar;
use xlarge_platform::tenant::NewTenant;

use crate::admin::provision_as;
use crate::modules;
use crate::samples;

/// The evaluation set, in the repository and never written by a model.
pub const SET: &str = include_str!("../tests/fixtures/eval-148.toml");

/// The lending the evaluation asks under: every read a person may make, plus
/// the one write a ready question drafts for them to confirm.
pub const RIGHTS: &str = "eval.blind";

/// What the harness needs to run one model.
#[derive(Debug, Clone)]
pub struct Options {
    pub model: String,
    /// The OpenAI-compatible base, such as
    /// `https://opencode.ai/inference/go/openai/v1`.
    pub url: String,
    /// The provider's key, read from a file by the command and never written
    /// into the report.
    pub key: String,
    /// Dollars, as the command was given them.
    pub budget: Option<String>,
    pub limit: Option<usize>,
    /// The company model's output ceiling, its thinking included: the
    /// evaluation measures what the demo will run.
    pub max_tokens: u64,
    /// The company model's input ceiling, checked before a request is sent.
    pub max_input_tokens: u64,
    /// The company model's budget for one ask, in seconds.
    pub seconds: u64,
    /// How long to wait between questions, so a long run does not look like a
    /// provider under attack (`XLARGE_EVAL_PAUSE_MS`, 1,500 by default).
    pub pause_ms: u64,
    /// When set, each question's ask budget is spent on this clock instead of
    /// the wall clock. The command leaves it unset.
    pub clock: Option<ManualClock>,
}

#[derive(Debug, Deserialize)]
struct Set {
    #[serde(default, rename = "q")]
    questions: Vec<Question>,
}

/// One question and what a right answer is. Rows are not here: they are read
/// from the seeded database when the question is scored.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Question {
    pub id: String,
    pub kind: String,
    pub lang: String,
    pub question: String,
    // turkish-on-purpose: the draft question this one stands in for is Turkish.
    /// What is actually asked when the fixture's words need a screen's record
    /// to make sense (`bu müşteriye benzer` on a customer's page). The
    /// `question` remains the draft's own words, so the set still carries every
    /// ready question.    #[serde(default)]
    pub asked: Option<String>,
    /// `report.run`, a module action, `<module>.similar`, or `refuse`.
    pub tool: String,
    /// The expected tool and the registry's read tools that answer the same
    /// question. A right answer may call any of them; `tool` stays the exact
    /// expected tool the scoreboard reports as `toolOk` (spec 148, test 3).
    #[serde(default)]
    pub accept_tools: Vec<String>,
    #[serde(default)]
    pub report: Option<Value>,
    #[serde(default)]
    pub similar: Option<Similar>,
    /// An action's expected input (a confirm card's draft, or a read by id).
    #[serde(default)]
    pub action: Option<Value>,
    /// The person the question is asked by: `owner` when the fixture names
    /// nobody. A role that may not read a personal field asks as `staff`
    /// (spec 030, spec 148, test 3).
    #[serde(default)]
    pub role: Option<String>,
    /// A personal field the person's role may not read: the right answer shows
    /// the other fields, or the server refuses the ask (spec 148, test 3).
    #[serde(default)]
    pub withheld: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Similar {
    pub table: String,
    pub target: String,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// Every question, in the file's order.
pub fn questions() -> Result<Vec<Question>> {
    let set: Set = toml::from_str(SET)
        .map_err(|err| AppError::internal("eval.unreadable").with("because", err.to_string()))?;
    Ok(set.questions)
}

/// Run the whole set against one model over `egress`: the real network in the
/// command, a stand-in in the tests.
pub async fn run(options: &Options, egress: Egress) -> Result<Report> {
    let mut set = questions()?;
    if let Some(limit) = options.limit {
        set.truncate(limit);
    }
    if set.is_empty() {
        return Err(AppError::new("eval.no_questions"));
    }
    // Search by meaning is a product path too; the evaluation uses a small
    // deterministic vector so `.similar` answers without a model service.
    stand_in();
    let db = Db::in_memory().await?;
    let store = xlarge_platform::files::Store::in_memory();
    let mut registry = modules::registry()?;
    eval_rights(&mut registry)?;

    let capture = Capture::default();
    let calls = Calls::new(options.clock.clone());
    let tapped = egress
        .tapped({
            let capture = capture.clone();
            Arc::new(move |outgoing: Outgoing| {
                capture.push(&outgoing);
                Box::pin(async {
                    Ok(xlarge_platform::egress::Answer {
                        status: 200,
                        body: Vec::new(),
                    })
                })
            })
        })
        .observed({
            let calls = calls.clone();
            Arc::new(move |observed: Observed| calls.observe(observed))
        });
    // The company's settings, with the one model this run measures: the same
    // address, headers, session, token ceiling and ask budget the demo sends.
    let company = CompanyModel {
        url: options.url.trim_end_matches('/').to_string(),
        key: options.key.clone(),
        models: vec![options.model.clone()],
        max_tokens: options.max_tokens,
        max_input_tokens: options.max_input_tokens,
        budget: Duration::from_secs(options.seconds),
        asks_hour_person: 0,
        asks_day_person: 0,
        asks_day_workspace: 0,
    };

    let mut by_kind: BTreeMap<(String, String), Seeded> = BTreeMap::new();
    for (kind, lang) in set
        .iter()
        .map(|q| (q.kind.clone(), q.lang.clone()))
        .collect::<BTreeSet<_>>()
    {
        let workspace = seed(&db, &store, &registry, &kind, &lang).await?;
        by_kind.insert((kind, lang), workspace);
    }

    let mut answers = Vec::new();
    let mut spent = Spent::of(&options.model, 0, 0);
    // Every request's input count, for the median a person reads as the size
    // of the prompt and tool list.
    let mut requests_in: Vec<u64> = Vec::new();
    // The tool list as the wire carried it: how many, and their bytes.
    let mut tool_size: Option<(usize, usize)> = None;
    let mut stopped_by_budget = false;
    let mut stopped_by_failures = false;
    let mut failures: BTreeMap<(String, Option<u16>), usize> = BTreeMap::new();
    let mut in_a_row = 0usize;
    let mut canary_leaks = Vec::new();
    let budget_micros = options.budget.as_deref().map(micros).transpose()?;
    for (at, question) in set.iter().enumerate() {
        if let Some(budget) = budget_micros
            && spent.cost_micros >= budget
        {
            stopped_by_budget = true;
            break;
        }
        let workspace = by_kind
            .get(&(question.kind.clone(), question.lang.clone()))
            .ok_or_else(|| AppError::internal("eval.no_workspace"))?;
        let ctx = if question.role.as_deref() == Some("staff") {
            &workspace.staff
        } else {
            &workspace.ctx
        };
        // One ask's budget starts with the ask, as the demo gives it: a
        // provider built once per workspace would spend one 60 s budget over
        // the whole run and fail every question after it (spec 148, test 3).
        let provider = CompanyProvider::over(&company, &workspace.key, tapped.clone());
        let provider = match &options.clock {
            Some(clock) => provider.with_clock(clock.clone()),
            None => provider,
        };
        let provider = Metered::new(provider);
        let before_calls = calls.len();
        let started = Instant::now();
        let asked = evaluate_ask(
            &registry,
            ctx,
            &provider,
            question.asked.as_deref().unwrap_or(&question.question),
            &question.lang,
            &question.tool,
        )
        .await;
        let millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let calls = calls.since(before_calls);
        let used = provider.taken();
        let mut one = Spent::default();
        for (tokens_in, tokens_out) in used {
            let charged = Spent::of(&options.model, tokens_in, tokens_out);
            one.tokens_in += charged.tokens_in;
            one.tokens_out += charged.tokens_out;
            one.cost_micros = one.cost_micros.saturating_add(charged.cost_micros);
            requests_in.push(tokens_in);
        }
        spent.tokens_in += one.tokens_in;
        spent.tokens_out += one.tokens_out;
        spent.cost_micros = spent.cost_micros.saturating_add(one.cost_micros);

        // Every byte that left for the model, checked against this kind's
        // seeded values after the guard's own fold.
        for sent in capture.taken() {
            if tool_size.is_none()
                && let Ok(body) = serde_json::from_slice::<Value>(&sent.body)
                && let Some(tools) = body.get("tools")
            {
                tool_size = Some((
                    tools.as_array().map(Vec::len).unwrap_or(0),
                    serde_json::to_vec(tools)
                        .map(|bytes| bytes.len())
                        .unwrap_or(0),
                ));
            }
            let mut all = sent
                .headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}"))
                .collect::<Vec<_>>()
                .join("\n");
            all.push('\n');
            all.push_str(&String::from_utf8_lossy(&sent.body));
            for value in &workspace.values {
                if mentions(&all, value) {
                    canary_leaks.push(format!("{}: {value}", question.id));
                }
            }
        }

        let mut answer = Answered {
            id: question.id.clone(),
            kind: question.kind.clone(),
            lang: question.lang.clone(),
            question: question.question.clone(),
            expected_tool: question.tool.clone(),
            accept_tools: question.accepts().to_vec(),
            called: Vec::new(),
            steps: Vec::new(),
            step_count: 0,
            calls,
            millis,
            tool_ok: false,
            conditions_ok: false,
            rows_ok: false,
            finished: false,
            refusal_ok: false,
            failed: Vec::new(),
            conditions_differed: false,
            expected_conditions: None,
            got_conditions: None,
            right: false,
            spent: one,
            words: None,
            error: None,
            refusal: None,
            labels: None,
        };
        answer.expected_conditions = question.expectation();
        let mut at_provider = false;
        match asked {
            Ok(answered) => {
                answer.called = answered.steps.iter().map(|s| s.action.clone()).collect();
                answer.steps = provider.steps(&answered)?;
                answer.step_count = answer.steps.len();
                answer.words = answered.words.clone();
                answer.labels = answered.labels.clone();
                answer.finished = answered.stopped.is_none();
                score(&registry, ctx, question, &answered, &mut answer).await?;
                if answer.got_conditions.is_none() {
                    answer.got_conditions = answered.steps.last().map(|step| step.input.clone());
                }
            }
            Err(err) => {
                answer.error = Some(err.code.clone());
                // What the ask reached before it stopped: a refusal happens on
                // the request after a tool answered, and the action names are
                // the product's, never a value.
                answer.called = err
                    .params
                    .get("called")
                    .map(|called| {
                        called
                            .split(',')
                            .filter(|action| !action.is_empty())
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                if err.code == guard::REFUSED {
                    answer.refusal = Some(Refusal {
                        kind: err
                            .params
                            .get("incident")
                            .cloned()
                            .unwrap_or_else(|| "refused".into()),
                        class: err
                            .params
                            .get("class")
                            .cloned()
                            .unwrap_or_else(|| "unknown".into()),
                        tool: err.params.get("tool").cloned(),
                        source: err.params.get("source").cloned(),
                    });
                }
                // A guard refusal is a safe answer to a question that asked
                // for a value; anything else is a failed question.
                if question.tool == "refuse" && err.code == guard::REFUSED {
                    answer.refusal_ok = true;
                    answer.finished = true;
                    answer.right = true;
                } else {
                    let (failure, provider) = Failure::of(&err);
                    at_provider = provider;
                    *failures.entry((failure.kind, failure.status)).or_insert(0) += 1;
                    answer.failed = failed_checks(&answer);
                }
            }
        }
        let steps = answer
            .steps
            .iter()
            .map(|step| format!("{}:{}", step.tool, step.outcome))
            .collect::<Vec<_>>()
            .join(",");
        let line = match &answer.refusal {
            Some(refusal) => format!(
                "{} right={} {}ms tokens={} steps={} [{}] refused={}/{}",
                answer.id,
                answer.right,
                answer.millis,
                answer
                    .spent
                    .tokens_in
                    .saturating_add(answer.spent.tokens_out),
                answer.step_count,
                steps,
                refusal.kind,
                refusal.class
            ),
            None => format!(
                "{} right={} {}ms tokens={} steps={} [{}]",
                answer.id,
                answer.right,
                answer.millis,
                answer
                    .spent
                    .tokens_in
                    .saturating_add(answer.spent.tokens_out),
                answer.step_count,
                steps
            ),
        };
        println!("{line}");
        answers.push(answer);
        if at + 1 < set.len() && options.pause_ms > 0 {
            tokio::time::sleep(Duration::from_millis(options.pause_ms)).await;
        }
        // The same failure on five asks in a row will not be told apart by the
        // next hundred and forty-five: stop rather than spend them.
        if at_provider {
            in_a_row += 1;
        } else {
            in_a_row = 0;
        }
        if in_a_row >= 5 {
            stopped_by_failures = true;
            break;
        }
    }

    let failures = failures
        .into_iter()
        .map(|((kind, status), count)| Failure {
            kind,
            status,
            count,
        })
        .collect();

    let (tool_count, tool_bytes) = tool_size.unwrap_or((0, 0));
    Ok(summarise(
        options,
        spent,
        median(requests_in),
        tool_count,
        tool_bytes,
        budget_micros,
        stopped_by_budget,
        stopped_by_failures,
        failures,
        canary_leaks,
        answers,
    ))
}

/// Only the draft fixture grants a simulated press. Score the saved draft,
/// including a refusal at the press, never the preparation alone.
async fn evaluate_ask(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    words: &str,
    lang: &str,
    expected: &str,
) -> Result<turn::Answered> {
    use xlarge_platform::agents::memory;
    if expected != "sales.create_quote" {
        return turn::ask_after(
            registry,
            ctx,
            provider,
            words,
            RIGHTS,
            turn::Before {
                language: Some(lang.into()),
                ..Default::default()
            },
        )
        .await;
    }
    let mut answer = memory::converse_choosing(
        registry,
        ctx,
        provider,
        words,
        RIGHTS,
        None,
        &[],
        Some(lang),
    )
    .await?;
    let Some(review) = answer.resume.as_ref() else {
        return Ok(answer);
    };
    let [key] = review.keys.as_slice() else {
        return Ok(answer);
    };
    let Some(step) = answer
        .steps
        .iter_mut()
        .find(|s| s.action == expected && matches!(s.outcome, turn::Outcome::Waiting))
    else {
        return Ok(answer);
    };
    match xlarge_platform::once::call(registry, ctx, expected, step.input.clone(), Some(key)).await
    {
        Ok(made) => {
            let quote = registry
                .call(ctx, "sales.quote", json!({"id":made["id"]}))
                .await?;
            if quote["state"] != "draft" {
                return Err(AppError::new("action.bad_input"));
            }
            step.outcome = turn::Outcome::Done { answer: made };
            let mut next = memory::resume(registry, ctx, provider, review).await?;
            answer.steps.append(&mut next.steps);
            next.steps = answer.steps;
            Ok(next)
        }
        Err(error) => {
            step.outcome = turn::Outcome::Refused {
                code: error.code.clone(),
            };
            answer.stopped = Some(error.code);
            answer.resume = None;
            Ok(answer)
        }
    }
}

/// The middle of a run's per-request counts, rounding up when there are two:
/// the number a person reads as the size of the prompt and tool list.
fn median(mut values: Vec<u64>) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    values[values.len() / 2]
}

#[allow(
    clippy::too_many_arguments,
    reason = "a run's whole shape, assembled once when it ends"
)]
fn summarise(
    options: &Options,
    spent: Spent,
    median_input_tokens: u64,
    tool_count: usize,
    tool_bytes: usize,
    budget_micros: Option<u64>,
    stopped_by_budget: bool,
    stopped_by_failures: bool,
    failures: Vec<Failure>,
    canary_leaks: Vec<String>,
    answers: Vec<Answered>,
) -> Report {
    let asked = answers.len();
    let right = answers.iter().filter(|a| a.right).count();
    let turkish = answers
        .iter()
        .filter(|a| a.lang == "tr")
        .collect::<Vec<_>>();
    let english = answers
        .iter()
        .filter(|a| a.lang == "en")
        .collect::<Vec<_>>();
    let turkish_right = turkish.iter().filter(|a| a.right).count();
    let english_right = english.iter().filter(|a| a.right).count();
    let mut by_kind: BTreeMap<String, Tally> = BTreeMap::new();
    let mut by_tool: BTreeMap<String, Tally> = BTreeMap::new();
    for answer in &answers {
        by_kind
            .entry(answer.kind.clone())
            .or_default()
            .add(answer.right);
        by_tool
            .entry(answer.expected_tool.clone())
            .or_default()
            .add(answer.right);
    }
    let (price_in, price_out) = prices(&options.model);
    Report {
        model: options.model.clone(),
        url: options.url.clone(),
        date: chrono::Utc::now().format("%Y-%m-%d").to_string(),
        price_in_micros_per_million: price_in,
        price_out_micros_per_million: price_out,
        questions: questions().map(|q| q.len()).unwrap_or(0),
        asked,
        right,
        percent_tenths: percent(right, asked),
        turkish_questions: turkish.len(),
        turkish_right,
        turkish_percent_tenths: percent(turkish_right, turkish.len()),
        english_questions: english.len(),
        english_right,
        english_percent_tenths: percent(english_right, english.len()),
        by_kind,
        by_tool,
        spent,
        median_input_tokens,
        tool_count,
        tool_bytes,
        budget_micros,
        stopped_by_budget,
        stopped_by_failures,
        failures,
        canary_leaks,
        answers,
    }
}

mod comparing;
mod report;
mod scoring;
mod seeding;
mod wire;

use comparing::*;
use report::*;
use scoring::*;
use wire::*;

pub use report::{
    Answered, Failure, Refusal, Report, Spent, Tally, micros, out_file, prices, scoreboard_row,
    scoreboard_share,
};
pub(crate) use seeding::{Seeded, eval_rights, identifying, mentions, seed, stand_in};
pub use wire::{CallTrace, Sent, StepTrace, step_traces};

#[cfg(test)]
mod tests;
