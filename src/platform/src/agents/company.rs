//! The company's model (spec 148): a model the server's operator provides to
//! every workspace that has none of its own, at *blind* only.
//!
//! It is not a workspace's model and is never written to the database: the
//! address and the ordered list of models come from the server's settings, and
//! the key is read from a secret file at boot and kept in memory. A workspace
//! that registered its own model keeps it, with its own level; this one is
//! reached only where there is none.
//!
//! The ladder tries the first model, then the next on a timeout, a 429 or a
//! 5xx, or a provider's refusal — each at most once, never in a loop. Every
//! ask has a deadline, a ceiling on what the model may write and a ceiling on
//! the request it is sent; all three count, and the counts are kept by the
//! shape of the ask alone (how many, how many tokens each way, how many refused
//! by a limit), never a word of what was sent or answered.
//!
//! Requests carry our own `User-Agent` (`xlarge/<version>`, no person in it)
//! and a stable `x-opencode-session` per workspace: a digest, not the
//! workspace's key in clear. Reasoning a reasoning model writes beside its
//! answer is never shown, stored or logged: the adapter keeps only text and
//! tool calls.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use super::Shape;
use super::provider::{Asked, Provider, Reply, Said};
use super::rig::{RigProvider, Wire};
use super::walk::StandIn;
use crate::db::Handle;
use crate::error::{AppError, Result};

/// The address that selects the in-process stand-in. It is never fetched:
/// [`CompanyProvider::build`] answers it in this process. A server writes it
/// only for `XLARGE_COMPANY_MODEL=scripted`, which a release build refuses.
pub const SCRIPTED_ADDRESS: &str = "http://127.0.0.1/xlarge-scripted";

/// The company's model, as the server's settings hold it.
pub struct CompanyModel {
    /// An OpenAI-compatible base, such as
    /// `https://opencode.ai/inference/go/openai/v1`.
    pub url: String,
    /// The provider's key, read from a secret file at boot. Never written to
    /// the database, never logged, and never in a `Debug` line.
    pub key: String,
    /// The models, in the order they are tried.
    pub models: Vec<String>,
    /// The most tokens the model may write in one answer, thinking included:
    /// sent as the request's `max_tokens` and checked against `tokens_out`.
    pub max_tokens: u64,
    /// The most input tokens one request may carry. The request is estimated
    /// at its serialized bytes divided by three, the system prompt and the
    /// tool list included; it is checked before anything goes on the wire.
    pub max_input_tokens: u64,
    /// The budget of one ask, from its first call to its last.
    pub budget: Duration,
    pub asks_hour_person: i64,
    pub asks_day_person: i64,
    pub asks_day_workspace: i64,
}

impl std::fmt::Debug for CompanyModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompanyModel")
            .field("url", &self.url)
            .field("key", &"<redacted>")
            .field("models", &self.models)
            .field("max_tokens", &self.max_tokens)
            .field("max_input_tokens", &self.max_input_tokens)
            .field("budget", &self.budget)
            .field("asks_hour_person", &self.asks_hour_person)
            .field("asks_day_person", &self.asks_day_person)
            .field("asks_day_workspace", &self.asks_day_workspace)
            .finish()
    }
}

impl CompanyModel {
    /// Our own user agent: the product and its version, and nothing of the
    /// person or the workspace.
    pub fn user_agent(&self) -> String {
        format!("xlarge/{}", env!("CARGO_PKG_VERSION"))
    }

    /// The stable session a workspace sends: a digest of its key, never the
    /// key in clear.
    pub fn session(&self, workspace: &str) -> String {
        crate::identity::digest_of(&format!("xlarge-company-model:{workspace}"))
    }
}

/// The company's model, when this server has one.
pub fn enabled() -> Option<&'static CompanyModel> {
    super::settings().company.as_ref()
}

/// Whether a workspace may be answered by the company's model: no model of
/// its own, and this server has one.
pub async fn available(handle: &Handle) -> Result<bool> {
    Ok(enabled().is_some() && super::model(handle).await?.is_none())
}

/// Where one ask's counts go: the workspace's database, the person as a
/// digest, and the UTC day and hour it happened in. Shape only.
#[derive(Clone)]
pub struct Usage {
    handle: Handle,
    person: String,
    day: String,
    hour: String,
}

impl Usage {
    pub fn new(handle: &Handle, person: &str, now: DateTime<Utc>) -> Self {
        Self {
            handle: handle.clone(),
            person: crate::identity::digest_of(person),
            day: now.format("%Y-%m-%d").to_string(),
            hour: now.format("%Y-%m-%dT%H").to_string(),
        }
    }

    fn id(&self) -> String {
        format!("{}_{}_{}", self.day, self.hour, self.person)
    }

    /// The tokens one call spent, each way.
    async fn tokens(&self, tokens_in: u64, tokens_out: u64) -> Result<()> {
        self.add(0, counted(tokens_in)?, counted(tokens_out)?, 0)
            .await
    }

    /// One more refusal by a limit.
    async fn refused(&self) -> Result<()> {
        self.add(0, 0, 0, 1).await
    }

    async fn add(&self, asks: i64, tokens_in: i64, tokens_out: i64, refusals: i64) -> Result<()> {
        self.handle
            .guarded(
                "UPSERT type::record('company_model_usage', $id) SET
                     day = $day, hour = $hour, person = $person,
                     asks = (asks ?? 0) + $asks,
                     tokens_in = (tokens_in ?? 0) + $tokens_in,
                     tokens_out = (tokens_out ?? 0) + $tokens_out,
                     refusals = (refusals ?? 0) + $refusals;",
            )
            .bind("id", self.id())
            .bind("day", self.day.clone())
            .bind("hour", self.hour.clone())
            .bind("person", self.person.clone())
            .bind("asks", asks)
            .bind("tokens_in", tokens_in)
            .bind("tokens_out", tokens_out)
            .bind("refusals", refusals)
            .run()
            .await?;
        Ok(())
    }
}

/// One workspace's counts for one day, and nothing else.
#[derive(Debug, Clone, Default, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub day: String,
    pub asks: i64,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub refusals: i64,
    /// How many people asked: the count of digests, never the people.
    pub people: i64,
}

/// One row of a day, as the database keeps it.
#[derive(Debug, Clone, SurrealValue)]
struct Row {
    person: String,
    asks: i64,
    tokens_in: i64,
    tokens_out: i64,
    refusals: i64,
}

/// A workspace's counts for a day, `YYYY-MM-DD`, read from its own database.
pub async fn counts(handle: &Handle, day: &str) -> Result<Counts> {
    let mut found = handle
        .conn()
        .query(
            "SELECT person, asks, tokens_in, tokens_out, refusals
                 FROM company_model_usage WHERE day = $day;",
        )
        .bind(("day", day.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = found.take(0).map_err(AppError::from)?;
    let mut counts = Counts {
        day: day.to_string(),
        ..Counts::default()
    };
    let mut people = std::collections::BTreeSet::new();
    for row in rows {
        counts.asks += row.asks;
        counts.tokens_in += row.tokens_in;
        counts.tokens_out += row.tokens_out;
        counts.refusals += row.refusals;
        if row.asks > 0 {
            people.insert(row.person);
        }
    }
    counts.people = i64::try_from(people.len()).unwrap_or(i64::MAX);
    Ok(counts)
}

/// Count an ask before it is sent, or refuse it as over a limit. The check
/// and the count are one transaction, so two asks at once cannot both pass
/// the last place.
pub async fn admit(handle: &Handle, person: &str) -> Result<()> {
    admit_at(handle, person, Utc::now()).await
}

/// `admit`, at a stated moment: the tests move the clock to prove each limit
/// without waiting for an hour.
pub async fn admit_at(handle: &Handle, person: &str, now: DateTime<Utc>) -> Result<()> {
    let settings = enabled().ok_or_else(|| AppError::new("agents.no_model"))?;
    let usage = Usage::new(handle, person, now);
    let mut committed = handle
        .guarded(
            "LET $person_hour = math::sum((SELECT VALUE asks FROM company_model_usage
                 WHERE day = $day AND hour = $hour AND person = $person)) ?? 0;
             LET $person_day = math::sum((SELECT VALUE asks FROM company_model_usage
                 WHERE day = $day AND person = $person)) ?? 0;
             LET $workspace_day = math::sum((SELECT VALUE asks FROM company_model_usage
                 WHERE day = $day)) ?? 0;
             IF $person_hour >= $hour_limit
                 OR $person_day >= $day_limit
                 OR $workspace_day >= $workspace_limit {
                 UPSERT type::record('company_model_usage', $id) SET
                     day = $day, hour = $hour, person = $person,
                     refusals = (refusals ?? 0) + 1;
                 RETURN 'over';
             };
             UPSERT type::record('company_model_usage', $id) SET
                 day = $day, hour = $hour, person = $person,
                 asks = (asks ?? 0) + 1;
             RETURN 'ok';",
        )
        .bind("id", usage.id())
        .bind("day", usage.day.clone())
        .bind("hour", usage.hour.clone())
        .bind("person", usage.person.clone())
        .bind("hour_limit", settings.asks_hour_person)
        .bind("day_limit", settings.asks_day_person)
        .bind("workspace_limit", settings.asks_day_workspace)
        .run_block()
        .await?;
    let verdict: Option<String> = committed.answer()?;
    if verdict.as_deref() == Some("over") {
        tracing::info!(
            day = %usage.day,
            hour = %usage.hour,
            "the company's model refused an ask over a limit"
        );
        return Err(AppError::too_many("agents.company_over_limit"));
    }
    Ok(())
}

/// One rung of the ladder: a model by its name, and what answers it.
pub struct Attempt {
    pub name: String,
    pub provider: Box<dyn Provider>,
}

/// The ladder: the models in their order, one budget for the ask, a ceiling on
/// what the model writes, a ceiling on the request it is sent, and where its
/// counts go.
pub struct CompanyProvider {
    attempts: Vec<Attempt>,
    max_tokens: u64,
    max_input_tokens: u64,
    /// The ask's budget. With no [`ManualClock`], it is spent on the wall clock
    /// from the moment this provider is built.
    budget: Duration,
    deadline: Instant,
    /// Set by a test that has to prove the budget without waiting on the wall
    /// clock. Absent in production.
    clock: Option<ManualClock>,
    /// Where the manual clock stood when this provider was built, so each ask
    /// spends its own budget from then.
    clock_origin: Duration,
    usage: Option<Usage>,
    /// What each call that was paid for spent, in and out. A refusal after the
    /// provider answered still cost money, so the harness can count it.
    paid: Mutex<Vec<(u64, u64)>>,
}

/// A clock a test moves. Production asks keep [`std::time::Instant`].
///
/// The evaluation's per-question budget used to race the wall clock: a one
/// second budget against a reply that costs four hundred milliseconds of the
/// budget timed out whenever the machine was busy, because the time spent
/// preparing the ask counted too. A test advances this inside the reply, after
/// the budget has been checked, so only the reply's own cost is spent.
#[derive(Clone, Debug)]
pub struct ManualClock {
    elapsed_us: Arc<AtomicU64>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl ManualClock {
    pub fn new() -> Self {
        Self {
            elapsed_us: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Move the clock forward. A test does this inside the fake reply.
    pub fn advance(&self, by: Duration) {
        let us = u64::try_from(by.as_micros()).unwrap_or(u64::MAX);
        self.elapsed_us.fetch_add(us, Ordering::Relaxed);
    }

    /// How far the clock has been moved since [`ManualClock::new`].
    pub fn elapsed(&self) -> Duration {
        Duration::from_micros(self.elapsed_us.load(Ordering::Relaxed))
    }
}

/// The input ceiling unless a server says otherwise: room for the system prompt
/// and the whole tool list, which are larger than the output ceiling.
pub const DEFAULT_MAX_INPUT_TOKENS: u64 = 32_000;

impl CompanyProvider {
    pub fn new(
        attempts: Vec<Attempt>,
        max_tokens: u64,
        budget: Duration,
        usage: Option<Usage>,
    ) -> Self {
        Self {
            attempts,
            max_tokens,
            max_input_tokens: DEFAULT_MAX_INPUT_TOKENS,
            budget,
            deadline: Instant::now() + budget,
            clock: None,
            clock_origin: Duration::ZERO,
            usage,
            paid: Mutex::default(),
        }
    }

    /// The input ceiling this ladder checks before it sends anything.
    pub fn with_max_input_tokens(mut self, max_input_tokens: u64) -> Self {
        self.max_input_tokens = max_input_tokens;
        self
    }

    /// Spend this ask's budget on `clock` instead of the wall clock. The origin
    /// is where the clock stands now, so a provider built per question starts
    /// its own budget there.
    pub fn with_clock(mut self, clock: ManualClock) -> Self {
        self.clock_origin = clock.elapsed();
        self.clock = Some(clock);
        self
    }

    /// What is left of this ask's budget.
    fn remaining(&self) -> Duration {
        if let Some(clock) = &self.clock {
            let spent = clock.elapsed().saturating_sub(self.clock_origin);
            return self.budget.saturating_sub(spent);
        }
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// The tokens every paid call spent, each way, and forgets them: one
    /// question's worth for a harness, including a call it refused after the
    /// provider had already answered and charged for it.
    pub fn paid(&self) -> Vec<(u64, u64)> {
        self.paid
            .lock()
            .map(|mut paid| std::mem::take(&mut *paid))
            .unwrap_or_default()
    }

    /// The ladder this server's settings name, at the address they name, with
    /// our own user agent and the workspace's stable session.
    pub fn from_settings(
        handle: &Handle,
        workspace: &str,
        person: Option<&str>,
        settings: &CompanyModel,
    ) -> Self {
        let usage = person.map(|person| Usage::new(handle, person, Utc::now()));
        Self::build(settings, workspace, crate::egress::current(), usage)
    }

    /// The same ladder over an egress the caller states, rather than this
    /// process's: the evaluation (spec 148, test 3) asks through a stand-in at
    /// the wire and must still send exactly what the server sends.
    pub fn over(settings: &CompanyModel, workspace: &str, egress: crate::egress::Egress) -> Self {
        Self::build(settings, workspace, egress, None)
    }

    fn build(
        settings: &CompanyModel,
        workspace: &str,
        egress: crate::egress::Egress,
        usage: Option<Usage>,
    ) -> Self {
        // The stand-in is one rung and never a socket, whatever model names
        // the settings list. Every other address stays on the ladder below.
        if settings.url == SCRIPTED_ADDRESS {
            let attempts = vec![Attempt {
                name: "scripted".to_string(),
                provider: Box::new(StandIn),
            }];
            return Self::new(attempts, settings.max_tokens, settings.budget, usage)
                .with_max_input_tokens(settings.max_input_tokens);
        }
        let headers = vec![
            ("user-agent".to_string(), settings.user_agent()),
            (
                "x-opencode-session".to_string(),
                settings.session(workspace),
            ),
        ];
        let attempts = settings
            .models
            .iter()
            .map(|name| Attempt {
                name: name.clone(),
                provider: Box::new(
                    RigProvider::new(
                        Shape::Openai,
                        Wire::cloud(egress.clone()).with_headers(headers.clone()),
                        &settings.url,
                        Some(settings.key.clone()),
                        name,
                    )
                    .with_max_tokens(settings.max_tokens),
                ) as Box<dyn Provider>,
            })
            .collect();
        Self::new(attempts, settings.max_tokens, settings.budget, usage)
            .with_max_input_tokens(settings.max_input_tokens)
    }
}

impl Provider for CompanyProvider {
    fn reply<'a>(&'a self, asked: &'a Asked) -> BoxFuture<'a, Result<Reply>> {
        Box::pin(async move {
            // Before any rung: a request larger than the input ceiling is not
            // worth paying for. The estimate is the request's bytes over three,
            // the system prompt and tool list included (a deliberate, cheap
            // approximation; a provider's own count arrives with the answer).
            let estimated = estimated_input_tokens(asked);
            if estimated > self.max_input_tokens {
                if let Some(usage) = &self.usage
                    && let Err(err) = usage.refused().await
                {
                    tracing::warn!(code = %err.code, "an input refusal went uncounted");
                }
                tracing::warn!(
                    estimated,
                    most = self.max_input_tokens,
                    outcome = "refused",
                    "the company's model was not sent a request over its input ceiling"
                );
                return Err(AppError::too_many("agents.company_input_over_limit")
                    .with("most", self.max_input_tokens)
                    .with("estimated", estimated));
            }
            let mut last: Option<AppError> = None;
            for (at, attempt) in self.attempts.iter().enumerate() {
                let left = self.remaining();
                if left.is_zero() {
                    last = Some(AppError::took_too_long("agents.company_timeout"));
                    break;
                }
                // The budget is the ask's, not one model's: what is left is
                // shared with the rungs still to try, so a first model that
                // hangs does not spend the next one's time too.
                let still_to_try = self.attempts.len() - at;
                let slice = left / u32::try_from(still_to_try).unwrap_or(u32::MAX);
                let allowed = if slice.is_zero() { left } else { slice };
                let started = Instant::now();
                let result =
                    match tokio::time::timeout(allowed, attempt.provider.reply(asked)).await {
                        Ok(reply) => reply,
                        Err(_) => Err(AppError::took_too_long("agents.company_timeout")),
                    };
                let millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                match result {
                    Ok(reply) => {
                        // The provider answered, and was paid, before any
                        // ceiling is checked: keep the count even when the
                        // answer is refused just below.
                        if let Ok(mut paid) = self.paid.lock() {
                            paid.push((reply.tokens_in, reply.tokens_out));
                        }
                        if let Some(usage) = &self.usage
                            && let Err(err) = usage.tokens(reply.tokens_in, reply.tokens_out).await
                        {
                            tracing::warn!(code = %err.code, "the company model's tokens went uncounted");
                        }
                        // The ceiling is on what the model writes, its
                        // thinking included, not on the prompt and tools it
                        // was sent.
                        if reply.tokens_out > self.max_tokens {
                            if let Some(usage) = &self.usage
                                && let Err(err) = usage.refused().await
                            {
                                tracing::warn!(code = %err.code, "a token refusal went uncounted");
                            }
                            return Err(AppError::too_many("agents.company_over_limit")
                                .with("most", self.max_tokens));
                        }
                        tracing::info!(
                            millis,
                            model = %attempt.name,
                            tokens_in = reply.tokens_in,
                            tokens_out = reply.tokens_out,
                            tools = reply.calls.len(),
                            outcome = "answered",
                            "the company's model was called"
                        );
                        return Ok(reply);
                    }
                    Err(err) => {
                        // The leak guard's refusal is final: the bytes must
                        // not be tried on the next rung either (spec 148).
                        if err.code == super::guard::REFUSED {
                            tracing::warn!(
                                millis,
                                model = %attempt.name,
                                outcome = "refused",
                                code = %err.code,
                                "the company's model was not sent a request"
                            );
                            return Err(err);
                        }
                        let next = may_try_next(&err);
                        tracing::warn!(
                            millis,
                            model = %attempt.name,
                            outcome = "failed",
                            code = %err.code,
                            next,
                            "the company's model was called"
                        );
                        if !next {
                            return Err(plain(&err));
                        }
                        last = Some(err);
                    }
                }
            }
            Err(last
                .as_ref()
                .map(plain)
                .unwrap_or_else(|| AppError::new("agents.company_unavailable")))
        })
    }
}

/// A provider's token count as the signed number the usage row holds. A count
/// too wide for it is refused rather than wrapped into a negative one.
fn counted(tokens: u64) -> Result<i64> {
    i64::try_from(tokens).map_err(|_| AppError::internal("agents.company_bad_tokens"))
}

/// One request's input in tokens, as a cheap upper approximation: its
/// serialized bytes divided by three, the system prompt and the tool list
/// included. A picture's base64 is skipped by the request's own `Serialize`
/// (it is never logged), so its length is added back here.
fn estimated_input_tokens(asked: &Asked) -> u64 {
    let bytes = serde_json::to_vec(asked)
        .map(|body| body.len())
        .unwrap_or(0)
        + asked
            .said
            .iter()
            .filter_map(|said| match said {
                Said::Looking { picture, .. } => Some(picture.base64.len()),
                _ => None,
            })
            .sum::<usize>();
    u64::try_from(bytes / 3).unwrap_or(u64::MAX)
}

/// Whether the next rung is worth trying: a timeout, a 429 or a 5xx, or a
/// provider's refusal. A rejected key is not: every rung has the same key.
fn may_try_next(err: &AppError) -> bool {
    if err.code == "agents.company_timeout" {
        return true;
    }
    !matches!(
        err.params.get("status").map(String::as_str),
        Some("401" | "403")
    )
}

/// What a person is told when no rung answered: a plain code the client
/// translates, never a provider's words, which can quote what was sent. The
/// error's type and HTTP status travel with it, shape only, so a caller can
/// say why a run failed without repeating the provider.
fn plain(err: &AppError) -> AppError {
    if err.code.starts_with("agents.company_") {
        return err.clone();
    }
    let mut plain = AppError::new("agents.company_unavailable").with(
        "kind",
        err.params
            .get("kind")
            .cloned()
            .unwrap_or_else(|| "failed".into()),
    );
    if let Some(status) = err.params.get("status") {
        plain = plain.with("status", status);
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::counted;

    #[test]
    fn a_token_count_wider_than_i64_is_refused_not_wrapped() {
        assert_eq!(counted(0).expect("zero"), 0);
        assert_eq!(counted(7).expect("seven"), 7);
        assert_eq!(
            counted(u64::try_from(i64::MAX).expect("the edge")).expect("the edge"),
            i64::MAX
        );
        let refused = counted(u64::MAX).expect_err("wider than i64");
        assert_eq!(refused.code, "agents.company_bad_tokens");
    }
}
