//! What the assistant keeps (spec 095): a person's conversations with it, what
//! it remembers of them between conversations, the workspace's own
//! instructions with every version, and how long a conversation is kept.
//!
//! A conversation is its person's alone: nobody else lists, reads, continues
//! or deletes it, an owner included. Its turns keep the person's words and the
//! model's last words, and the steps a run took by action and outcome — never
//! what a tool answered, so a record erased elsewhere (spec 030) leaves no
//! copy of its values here. What the model is sent again of its own earlier
//! words follows what it was shown when it said them: a model now shown less
//! than it was then, or another model, is not sent them.
//!
//! What the assistant remembers is written by the person, item by item, and
//! deleted by them the same way; the model never writes into it, since that
//! would be a write nobody confirmed. The instructions are the owner's, one
//! text a workspace, every version kept and each turn naming the one it ran
//! under. Conversations are kept for the workspace's days, ninety unless the
//! owner says (decided 2026-10-13: the least that serves), and the nightly
//! job deletes older ones.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use super::Level;
use super::guard;
use super::provider::{Provider, Said};
use super::redact;
use super::turn::{self, Answered, Before, Outcome};
use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::registry::{ActionDef, ActionKind, Registry};

/// How long a conversation is kept when the workspace has not said.
pub const KEPT_DAYS: i64 = 90;
/// How long the exact text a model was sent is kept (spec 148, part F): thirty
/// days, whatever the conversation's own keeping is.
pub const SENT_DAYS: i64 = 30;
/// The longest a workspace may keep one: ten years.
pub const MOST_DAYS: i64 = 3650;
/// The longest the workspace's instructions are, in characters.
pub const MOST_INSTRUCTIONS: usize = 4000;
/// The longest one remembered item is, in characters.
pub const MOST_REMEMBERED: usize = 500;
/// How many of a conversation's latest turns a model is sent again.
pub const TURNS_SENT: usize = 20;
/// How many remembered items a model is sent, the newest first.
pub const ITEMS_SENT: usize = 20;
/// The longest a conversation's title is: its first ask, cut.
pub const MOST_TITLE: usize = 120;
/// How many conversations a person's list shows.
pub const MOST_LISTED: usize = 100;

/// One of a person's conversations, as their list shows it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    pub turns: i64,
}

/// A step a run took, as a turn keeps it: the action, how it came out, the
/// refusal's code, and the record it made or changed.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StepKept {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company: Option<String>,
    pub action: String,
    pub outcome: String,
    pub code: Option<String>,
    pub kind: Option<String>,
    pub record: Option<String>,
}

/// One turn of a conversation: who spoke, what was said, the steps it took,
/// the version of the instructions it ran under.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub speaker: String,
    pub words: String,
    pub steps: Vec<StepKept>,
    pub instructions: Option<i64>,
    #[serde(skip)]
    pub shown: Option<String>,
    /// The person's words after part C, exactly as the model was sent them
    /// (spec 148). Only the person who asked reads it, and only for
    /// [`SENT_DAYS`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// The whole of what the model was sent for this ask (spec 148, part F):
    /// the redacted words, the tool calls and the lines it was told, and the
    /// tool names. Kept only as long as [`SENT_DAYS`], for the asker alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_record: Option<String>,
    pub at: DateTime<Utc>,
}

/// One conversation, open: its turns, oldest first.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    #[serde(flatten)]
    pub conversation: Conversation,
    #[serde(rename = "items")]
    pub turns: Vec<Turn>,
}

/// One thing the assistant remembers of a person.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Remembered {
    pub id: String,
    pub text: String,
    pub at: DateTime<Utc>,
}

/// The workspace's instructions, as they stand: the latest version, who wrote
/// it and when; none before an owner writes any.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Instructions {
    pub number: i64,
    pub text: String,
    pub by: Option<String>,
    pub at: DateTime<Utc>,
}

/// What `agents.instructions` answers: the latest, the version a change is
/// written at, how many versions there are, and how long conversations are
/// kept.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shown {
    pub current: Option<Instructions>,
    pub text: String,
    pub version: i64,
    pub versions: Vec<Instructions>,
    pub days: i64,
}

fn me(ctx: &Ctx) -> Result<&str> {
    if ctx.principal().kind != "person" {
        return Err(AppError::forbidden("agent.person_only"));
    }
    Ok(ctx.actor())
}

/// A person's conversations, the one spoken in last first.
pub async fn conversations(handle: &Handle, person: &str) -> Result<Vec<Conversation>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, title, created_at, last_at,
                    { LET $conversation = $this.id;
                        count(SELECT VALUE id FROM agent_turn WHERE conversation = $conversation) }
                        AS turns
                 FROM agent_conversation WHERE person = type::record('app_user', $me)
                 ORDER BY last_at DESC LIMIT $most",
        )
        .bind(("me", person.to_string()))
        .bind(("most", MOST_LISTED as i64))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// One of a person's conversations with its turns; another person's is not
/// found, as if it were not there.
pub async fn opened(handle: &Handle, person: &str, id: &str) -> Result<Opened> {
    let mut found = handle
        .conn()
        .query(
            "LET $c = type::record('agent_conversation', $id);
             SELECT record::id(id) AS id, title, created_at, last_at,
                    { LET $conversation = $this.id;
                        count(SELECT VALUE id FROM agent_turn WHERE conversation = $conversation) }
                        AS turns
                 FROM agent_conversation
                 WHERE id = $c AND person = type::record('app_user', $me);
             SELECT speaker, words, tool_steps AS steps, instructions, shown, sent, sent_record, at FROM agent_turn
                 WHERE conversation = $c AND conversation.person = type::record('app_user', $me)
                 ORDER BY at;",
        )
        .bind(("id", id.to_string()))
        .bind(("me", person.to_string()))
        .await
        .map_err(AppError::from)?;
    let conversation: Option<Conversation> = found.take(1).map_err(AppError::from)?;
    let conversation = conversation
        .ok_or_else(|| AppError::not_found("agents.no_such_conversation").with("id", id))?;
    let turns: Vec<Turn> = found.take(2).map_err(AppError::from)?;
    Ok(Opened {
        conversation,
        turns,
    })
}

/// Delete one of a person's conversations and its turns.
pub async fn forget_conversation(handle: &Handle, person: &str, id: &str) -> Result<()> {
    handle
        .guarded(
            "LET $c = type::record('agent_conversation', $id);
             LET $mine = (SELECT VALUE id FROM agent_conversation
                 WHERE id = $c AND person = type::record('app_user', $me));
             IF array::len($mine) = 0 {
                 THROW '{\"code\":\"agents.no_such_conversation\",\"status\":404}'
             };
             DELETE agent_turn WHERE conversation = $c;
             DELETE $c;",
        )
        .bind("id", id)
        .bind("me", person)
        .run()
        .await?;
    Ok(())
}

/// What the assistant remembers of a person, the newest first.
pub async fn remembered(handle: &Handle, person: &str) -> Result<Vec<Remembered>> {
    remembered_with(handle, person, None).await
}

/// The same, holding these words in any case: what a picker's box asks.
async fn remembered_with(
    handle: &Handle,
    person: &str,
    words: Option<&str>,
) -> Result<Vec<Remembered>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, text, at FROM agent_memory
                 WHERE person = type::record('app_user', $me)
                   AND ($words = NONE OR string::contains(string::lowercase(text), $words))
                 ORDER BY at DESC",
        )
        .bind(("me", person.to_string()))
        .bind((
            "words",
            words
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .map(str::to_lowercase),
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Something the person asks the assistant to remember.
pub async fn remember(handle: &Handle, person: &str, text: &str) -> Result<Remembered> {
    let text = text.trim();
    if text.is_empty() {
        return Err(AppError::new("agents.nothing_to_remember").on_field("text"));
    }
    if text.chars().count() > MOST_REMEMBERED {
        return Err(AppError::new("agents.too_long_to_remember")
            .with("most", MOST_REMEMBERED)
            .on_field("text"));
    }
    let mut made = handle
        .guarded(
            "CREATE agent_memory SET person = type::record('app_user', $me), text = $text
                 RETURN record::id(id) AS id, text, at;",
        )
        .bind("me", person)
        .bind("text", text)
        .run()
        .await?;
    let made: Option<Remembered> = made.answer()?;
    made.ok_or_else(|| AppError::internal("agents.not_remembered"))
}

/// One remembered item deleted by its person.
pub async fn forget_item(handle: &Handle, person: &str, id: &str) -> Result<()> {
    handle
        .guarded(
            "LET $gone = (DELETE agent_memory WHERE id = type::record('agent_memory', $id)
                 AND person = type::record('app_user', $me) RETURN BEFORE);
             IF array::len($gone) = 0 {
                 THROW '{\"code\":\"agents.no_such_item\",\"status\":404}'
             };",
        )
        .bind("id", id)
        .bind("me", person)
        .run()
        .await?;
    Ok(())
}

/// Every version of the workspace's instructions, the latest first.
pub async fn versions(handle: &Handle) -> Result<Vec<Instructions>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT number, text, by.name AS by, at FROM agent_instructions
                 ORDER BY number DESC",
        )
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The latest version of the workspace's instructions, if an owner wrote any.
pub async fn current(handle: &Handle) -> Result<Option<Instructions>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT number, text, by.name AS by, at FROM agent_instructions
                 ORDER BY number DESC LIMIT 1",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Instructions> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// How many days this workspace keeps a conversation.
pub async fn days(handle: &Handle) -> Result<i64> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE days FROM ONLY type::record('agent_keeping', 'the')")
        .await
        .map_err(AppError::from)?;
    let days: Option<i64> = found.take(0).map_err(AppError::from)?;
    Ok(days.unwrap_or(KEPT_DAYS))
}

pub async fn shown(handle: &Handle) -> Result<Shown> {
    let versions = versions(handle).await?;
    let current = versions.first().cloned();
    Ok(Shown {
        text: current.as_ref().map(|c| c.text.clone()).unwrap_or_default(),
        version: current.as_ref().map_or(0, |c| c.number),
        current,
        versions,
        days: days(handle).await?,
    })
}

/// A new version of the workspace's instructions, written at the version the
/// owner read: two owners writing at once leave one, the other told it moved.
/// The guard is the number: the version read is checked in the transaction
/// that writes the next one, and the number is unique.
pub async fn set_instructions(
    handle: &Handle,
    person: &str,
    text: &str,
    version: i64,
) -> Result<Shown> {
    let text = text.trim();
    if text.chars().count() > MOST_INSTRUCTIONS {
        return Err(AppError::new("agents.instructions_too_long")
            .with("most", MOST_INSTRUCTIONS)
            .on_field("text"));
    }
    handle
        .guarded(
            "LET $last = (SELECT VALUE number FROM agent_instructions
                 ORDER BY number DESC LIMIT 1)[0] ?? 0;
             IF $last != $version {
                 THROW '{\"code\":\"agents.instructions_moved\",\"field\":\"version\"}'
             };
             LET $made = (CREATE agent_instructions SET number = $last + 1, text = $text,
                 by = type::record('app_user', $me) RETURN VALUE id);
             IF array::len($made) = 0 { THROW '{\"code\":\"agents.instructions_moved\"}' };",
        )
        .bind("version", version)
        .bind("text", text)
        .bind("me", person)
        .run()
        .await?;
    shown(handle).await
}

/// How many days conversations are kept, the owner's.
pub async fn set_days(handle: &Handle, days: i64) -> Result<Shown> {
    if !(1..=MOST_DAYS).contains(&days) {
        return Err(AppError::new("agents.days_out_of_range")
            .with("most", MOST_DAYS)
            .on_field("days"));
    }
    handle
        .guarded("UPSERT type::record('agent_keeping', 'the') SET days = $days;")
        .bind("days", days)
        .run()
        .await?;
    shown(handle).await
}

/// What the nightly job deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Forgotten {
    pub conversations: usize,
}

/// Delete every conversation nobody spoke in for longer than the workspace
/// keeps them, and its turns.
pub async fn forget(handle: &Handle, now: DateTime<Utc>) -> Result<Forgotten> {
    let before = now - Duration::days(days(handle).await?);
    let mut gone = handle
        .guarded(
            "LET $old = (SELECT VALUE id FROM agent_conversation WHERE last_at < <datetime>$before);
             DELETE agent_turn WHERE conversation IN $old;
             DELETE agent_conversation WHERE id IN $old;
             UPDATE agent_turn SET sent = NONE, sent_record = NONE
                 WHERE (sent != NONE OR sent_record != NONE) AND at < <datetime>$before_sent;
             RETURN array::len($old);",
        )
        .bind("before", before)
        .bind("before_sent", now - Duration::days(SENT_DAYS))
        .run()
        .await?;
    let conversations: Option<usize> = gone.answer()?;
    Ok(Forgotten {
        conversations: conversations.unwrap_or(0),
    })
}

/// What a model is told after the product's own instructions: the owner's,
/// and what this person asked it to remember. With the version it ran under.
async fn workspace(handle: &Handle, person: &str) -> Result<(Option<String>, Option<i64>)> {
    let instructions = current(handle).await?.filter(|c| !c.text.trim().is_empty());
    let items = remembered(handle, person).await?;
    let mut text = String::new();
    if let Some(instructions) = &instructions {
        text.push_str("The workspace's own instructions, from its owner:\n");
        text.push_str(instructions.text.trim());
    }
    if !items.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("What this person asked you to remember:");
        for item in items.iter().take(ITEMS_SENT) {
            text.push_str("\n- ");
            text.push_str(item.text.trim());
        }
    }
    let version = instructions.map(|c| c.number);
    Ok(((!text.is_empty()).then_some(text), version))
}

/// What a model is shown now, as a turn records it: its level and which model.
fn shown_as(level: Level, model: &super::Model) -> String {
    format!(
        "{} {} {} {}",
        level.as_str(),
        model.place,
        model.endpoint,
        model.model
    )
}

/// A conversation's earlier words as a model is sent them again: the
/// person's always, the model's own only when it said them shown nothing a
/// tool answered, or shown what it is shown now by the same model.
fn told_again(turns: &[Turn], now: &str) -> Vec<Said> {
    let from = turns.len().saturating_sub(TURNS_SENT);
    turns[from..]
        .iter()
        .map(|turn| match turn.speaker.as_str() {
            "person" => Said::Person {
                words: turn.words.clone(),
            },
            _ => {
                let then = turn.shown.as_deref().unwrap_or_default();
                let blind = then.split(' ').next() == Some(Level::Blind.as_str());
                let words = if blind || then == now {
                    turn.words.clone()
                } else {
                    turn::MASKED.to_string()
                };
                Said::Model {
                    words: Some(words),
                    calls: Vec::new(),
                }
            }
        })
        .collect()
}

/// A run's steps as a turn keeps them.
fn kept(answered: &Answered) -> Vec<serde_json::Value> {
    let paused = answered
        .steps
        .iter()
        .any(|step| matches!(step.outcome, Outcome::Waiting));
    answered
        .steps
        .iter()
        .map(|step| {
            let (outcome, code) = match &step.outcome {
                Outcome::Done { .. } => ("done", None),
                Outcome::Refused { code } => ("refused", Some(code.clone())),
                Outcome::Waiting => ("waiting", None),
                Outcome::Choosing { .. } => ("choosing", None),
            };
            // Nothing stays nothing: a field left out, never a null the
            // table would refuse.
            let mut kept = serde_json::json!({ "action": step.action, "outcome": outcome });
            if let Some(review) = &step.review {
                kept["company"] = review.company.clone().into();
            }
            if let Some(code) = code {
                kept["code"] = code.into();
            }
            if paused
                && step.action != crate::report_run::NAME
                && !crate::similar::is_set(&step.action)
                && let Outcome::Done { answer } = &step.outcome
                && let Some(id) = turn::id_of(answer)
            {
                kept["record"] = id.into();
            }
            if let Some(record) = &step.record {
                kept["kind"] = record.kind.clone().into();
                kept["record"] = record.id.clone().into();
            }
            kept
        })
        .collect()
}

/// The first line of the first ask, cut to a title.
fn title_of(words: &str) -> String {
    let line = words
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or(words)
        .trim();
    if line.chars().count() <= MOST_TITLE {
        return line.to_string();
    }
    let cut: String = line.chars().take(MOST_TITLE - 1).collect();
    [cut.trim_end(), "\u{2026}"].concat()
}

/// A request in words, kept in a conversation (spec 095): a new one, or one of
/// the person's continued with its earlier words sent first. The workspace's
/// instructions and what the person asked it to remember go after the
/// product's own; both turns are written after the model answered, naming the
/// instructions' version and what the model was shown.
pub async fn converse(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    words: &str,
    rights: &str,
    conversation: Option<&str>,
) -> Result<Answered> {
    converse_choosing(
        registry,
        ctx,
        provider,
        words,
        rights,
        conversation,
        &[],
        None,
    )
    .await
}

/// `converse`, with the records the person chose on a card (spec 148, part C),
/// and the language of the product prompt the model is sent.
#[allow(clippy::too_many_arguments)]
pub async fn converse_choosing(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    words: &str,
    rights: &str,
    conversation: Option<&str>,
    choices: &[String],
    language: Option<&str>,
) -> Result<Answered> {
    converse_part(
        registry,
        ctx,
        provider,
        words,
        rights,
        conversation,
        choices,
        language,
        None,
    )
    .await
}

/// The browser holds only the identity of the review and retry keys. A
/// continuation never accepts a record id or a step count from the browser.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Resume {
    pub conversation: String,
    pub rights: String,
    pub keys: Vec<String>,
    language: Option<String>,
    choices: Vec<String>,
}

fn review_keys(
    company: &str,
    conversation: &str,
    at: DateTime<Utc>,
    lending: &str,
    indexes: impl Iterator<Item = usize>,
) -> Vec<String> {
    indexes
        .map(|index| {
            let digest =
                crate::identity::digest_of(&format!("{conversation}\0{at}\0{lending}\0{index}"));
            crate::once::review_key(at, company, &digest)
        })
        .collect()
}

pub async fn resume(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    review: &Resume,
) -> Result<Answered> {
    converse_part(
        registry,
        ctx,
        provider,
        "",
        &review.rights,
        Some(&review.conversation),
        &review.choices,
        review.language.as_deref(),
        Some(review),
    )
    .await
}

/// Where an answer was kept: its conversation, and the moment of its turn.
#[derive(Debug, Deserialize, SurrealValue)]
struct Written {
    id: String,
    at: DateTime<Utc>,
}

#[allow(clippy::too_many_arguments)]
async fn converse_part(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    words: &str,
    rights: &str,
    conversation: Option<&str>,
    choices: &[String],
    language: Option<&str>,
    review: Option<&Resume>,
) -> Result<Answered> {
    let person = me(ctx)?.to_string();
    let handle = ctx.handle();
    let earlier = match conversation {
        Some(id) => Some(opened(handle, &person, id).await?),
        None => None,
    };
    fn waiting(steps: &[StepKept]) -> impl Iterator<Item = usize> {
        steps
            .iter()
            .enumerate()
            .filter(|(_, step)| step.outcome == "waiting")
            .map(|(i, _)| i)
    }
    let mut history = earlier
        .as_ref()
        .map_or(&[][..], |opened| opened.turns.as_slice());
    let mut completed = Vec::new();
    let mut words = words;
    let lending = crate::lending::live(ctx, rights)
        .await?
        .ok_or_else(|| AppError::forbidden("agent.not_lent").with("rights", rights))?;
    if let Some(review) = review {
        let stale = || AppError::conflict("agents.review_ended");
        let company = ctx.current_company().ok_or_else(stale)?;
        let start = history
            .iter()
            .rposition(|t| t.speaker == "person")
            .ok_or_else(stale)?;
        words = &history[start].words;
        let parts = &history[start + 1..];
        let last = parts.last().ok_or_else(stale)?;
        for step in parts
            .iter()
            .flat_map(|part| &part.steps)
            .filter(|s| s.outcome == "waiting")
        {
            if step.company.as_deref().ok_or_else(stale)? != company {
                return Err(AppError::forbidden("agents.review_company"));
            }
        }
        // Compared without what each card showed: a fresh card of a step is
        // the same step.
        let cards = review_keys(
            &company,
            &review.conversation,
            last.at,
            &lending.id,
            waiting(&last.steps),
        );
        if review.keys.is_empty()
            || !review
                .keys
                .iter()
                .map(|key| crate::once::card_of(key))
                .eq(cards.iter())
        {
            return Err(stale());
        }
        for part in parts {
            let keys = review_keys(
                &company,
                &review.conversation,
                part.at,
                &lending.id,
                waiting(&part.steps),
            );
            let mut keys = keys.iter();
            for step in &part.steps {
                let mut step = step.clone();
                if step.outcome == "waiting" {
                    use crate::once::Receipt;
                    let receipt =
                        crate::once::receipt(ctx, keys.next().ok_or_else(stale)?, &step.action)
                            .await?;
                    step.outcome = match receipt {
                        Receipt::Done(id) => {
                            step.record = id;
                            "done"
                        }
                        Receipt::Waiting => "approval_waiting",
                        Receipt::Refused => "approval_refused",
                        Receipt::Unknown => "approval_unknown",
                    }
                    .into();
                }
                completed.push(step);
            }
        }
        history = &history[..start];
    }
    let model = super::effective_model(handle)
        .await?
        .ok_or_else(|| AppError::new("agents.no_model"))?;
    let now_shown = shown_as(turn::level_of(&model), &model);
    let (workspace, version) = workspace(handle, &person).await?;
    let before = Before {
        said: told_again(history, &now_shown),
        completed,
        workspace,
        choices: choices.to_vec(),
        language: language.map(str::to_string),
    };
    let previous = earlier.as_ref().map(|opened| opened.conversation.last_at);
    let asked_at = ctx.now();
    let mut answered = turn::ask_after(registry, ctx, provider, words, rights, before).await?;
    // Keep the last batch resumable while a decision is outstanding.
    if answered.stopped.as_deref() == Some("agents.approval_waiting") {
        answered.conversation = conversation.map(str::to_owned);
        answered.resume = review.cloned();
        return Ok(answered);
    }
    // A card is not an answer from the model: nothing was sent, so nothing is
    // written into a conversation until the person chooses and the ask runs.
    if answered.sent.is_none() {
        return Ok(answered);
    }
    let said = answered
        .words
        .clone()
        .or_else(|| answered.stopped.clone())
        .unwrap_or_default();
    let sent_record = answered
        .sent_record
        .as_ref()
        .and_then(|record| serde_json::to_string(record).ok());
    let mut written = handle
        .guarded(
            // Another question may have been answered here while the model
            // was thinking. Both are kept, in the order they finished, each
            // answer beside its own question: the times are settled here,
            // after whatever was written last. Only a continued review has to
            // find the conversation as it left it.
            "LET $was = IF !$id { NONE } ELSE {
                 (SELECT VALUE last_at FROM type::record('agent_conversation', $id)
                     WHERE person = type::record('app_user', $me))[0]
             };
             IF $id AND $was = NONE {
                 THROW '{\"code\":\"agents.no_such_conversation\",\"status\":404}'
             };
             IF $resuming AND $was != <datetime>$previous {
                 THROW '{\"code\":\"agents.review_ended\",\"status\":409}'
             };
             LET $asked = IF $was != NONE AND <datetime>$asked_at <= $was { $was + 1ms }
                 ELSE { <datetime>$asked_at };
             LET $answered = IF <datetime>$answered_at <= $asked { $asked + 1ms }
                 ELSE { <datetime>$answered_at };
             LET $c = IF !$id {
                 (CREATE agent_conversation SET person = type::record('app_user', $me),
                     title = $title, created_at = $asked,
                     last_at = $answered RETURN VALUE id)[0]
             } ELSE {
                 (UPDATE type::record('agent_conversation', $id) SET last_at = $answered
                     RETURN VALUE id)[0]
             };
             IF !$resuming { CREATE agent_turn SET conversation = $c, speaker = 'person', words = $words,
                 sent = $sent, sent_record = $sent_record, instructions = $version ?? NONE,
                 at = $asked; };
             CREATE agent_turn SET conversation = $c, speaker = 'model', words = $said,
                 tool_steps = $steps, instructions = $version ?? NONE, shown = $shown,
                 at = $answered;
             RETURN { id: record::id($c), at: $answered };",
        )
        .bind("id", conversation)
        .bind("me", &person)
        .bind("title", title_of(words))
        .bind("words", words)
        .bind("sent", answered.sent.clone())
        .bind("sent_record", sent_record)
        .bind("said", said)
        .bind("steps", kept(&answered))
        .bind("version", version)
        .bind("shown", &now_shown)
        .bind("resuming", review.is_some())
        .bind("previous", previous)
        .bind("asked_at", asked_at)
        .bind("answered_at", ctx.now())
        .run()
        .await?;
    let written: Written = written
        .answer::<Option<Written>>()?
        .ok_or_else(|| AppError::internal("agents.not_kept"))?;
    if answered.stopped.is_none()
        && answered
            .steps
            .iter()
            .any(|s| matches!(s.outcome, Outcome::Waiting))
    {
        let steps = answered
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| matches!(step.outcome, Outcome::Waiting))
            .map(|(i, _)| i);
        let company = ctx
            .current_company()
            .ok_or_else(|| AppError::conflict("agents.review_ended"))?;
        let mut keys = review_keys(&company, &written.id, written.at, &lending.id, steps);
        for (step, key) in answered
            .steps
            .iter_mut()
            .filter(|step| step.review.is_some())
            .zip(&mut keys)
        {
            *key = step.key_of(key);
            if let Some(card) = &mut step.review {
                card.review_key.clone_from(key);
            }
        }
        // A batch with a card nobody can press can never be finished, so the
        // assistant does not go on after it. Its other cards can be pressed.
        if answered.steps.iter().all(|step| step.blocked.is_none()) {
            answered.resume = Some(Resume {
                conversation: written.id.clone(),
                rights: rights.into(),
                keys,
                language: language.map(str::to_owned),
                choices: choices.to_vec(),
            });
        }
    }
    answered.conversation = Some(written.id);
    Ok(answered)
}

/// The instructions a draft is written under: the product's, before the
/// workspace's own.
const DRAFTING: &str = "You write a first version of one field of a business's record, \
from what the person asks. Answer with the text of the field alone, in the language the \
person writes in: no greeting, no explanation, no quotation marks around it. The person \
reads and edits it before anything is saved. Where they ask for something you cannot know, \
leave a short placeholder in square brackets.";

/// The longest ask a draft is written from, in characters.
pub const MOST_ASK: usize = 2000;
/// The longest draft answered, in characters.
pub const MOST_DRAFT: usize = 8000;

/// What a draft is asked from: the person's words, and what the field is for.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Drafting {
    pub ask: String,
    /// The field's label, in the person's language, and the record's kind.
    #[serde(default)]
    pub purpose: Option<String>,
    /// The action the form the field is in submits: the person must be
    /// allowed to call it.
    #[serde(rename = "for")]
    pub submits: String,
}

/// What a draft came to: text for the field, written nowhere.
#[derive(Debug, Clone, Serialize)]
pub struct Drafted {
    pub text: String,
}

/// The door's name for a draft (spec 095). Not an action of the registry,
/// like `agents.ask`: it is answered where the registry is, because the
/// person must be allowed the action the form submits.
pub const DRAFT: &str = "agents.draft";

/// Write a first version of one field with the workspace's model: no tools,
/// nothing read, nothing written.
pub async fn draft(
    registry: &Registry,
    ctx: &Ctx,
    provider: &dyn Provider,
    asked: Drafting,
) -> Result<Drafted> {
    let person = me(ctx)?.to_string();
    let ask = asked.ask.trim();
    if ask.is_empty() {
        return Err(AppError::new("agents.no_words").on_field("ask"));
    }
    if ask.chars().count() > MOST_ASK {
        return Err(AppError::new("agents.too_many_words")
            .with("most", MOST_ASK)
            .on_field("ask"));
    }
    // Drafting a field is for whoever may save it.
    registry.authorize(ctx, &asked.submits)?;
    let model = super::effective_model(ctx.handle())
        .await?
        .ok_or_else(|| AppError::new("agents.no_model"))?;
    let run = guard::Run::start(
        ctx.handle(),
        turn::level_of(&model),
        super::company::available(ctx.handle()).await?,
        ctx.now(),
    )
    .await?;
    // Part C before any model is called: a name or a pattern in the person's
    // words becomes a reference, exactly as it does on the ask path.
    let mut references = turn::References::for_a_run();
    let ask = match redact::rewrite(run.known_names(), ask, &[], &mut references) {
        redact::Rewrite::Words(words) => words,
        redact::Rewrite::Choose(_) => return Err(AppError::new("agents.needs_a_choice")),
    };
    let (workspace, _) = workspace(ctx.handle(), &person).await?;
    let mut words = String::new();
    if let Some(purpose) = asked
        .purpose
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        words.push_str("The field: ");
        words.push_str(purpose);
        words.push_str("\n\n");
    }
    words.push_str(&ask);
    let sent = super::provider::Asked {
        instructions: DRAFTING,
        workspace,
        tools: Vec::new(),
        said: vec![Said::Person { words }],
        guard: Some(run),
    };
    let started = std::time::Instant::now();
    let reply = provider.reply(&sent).await;
    let took_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let reply = match reply {
        Ok(reply) => reply,
        Err(err) => {
            tracing::warn!(took_ms, code = %err.code, "a draft went unwritten");
            return Err(err);
        }
    };
    // By its shape, never its words (spec 033).
    tracing::info!(
        took_ms,
        tokens_in = reply.tokens_in,
        tokens_out = reply.tokens_out,
        "a draft was written"
    );
    let text = crate::help::without_thinking(&reply.words.unwrap_or_default())
        .trim()
        .to_string();
    if text.is_empty() {
        return Err(AppError::new("agents.no_draft"));
    }
    Ok(Drafted {
        text: text.chars().take(MOST_DRAFT).collect(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ById {
    id: String,
}

/// What a list is asked with: the words a picker's box was typed.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Finding {
    #[serde(default)]
    query: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Remembering {
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Instructing {
    #[serde(default)]
    text: String,
    #[serde(default, deserialize_with = "crate::wire::optional_whole")]
    version: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Keeping {
    #[serde(deserialize_with = "crate::wire::whole")]
    days: i64,
}

fn read<T: serde::de::DeserializeOwned>(input: serde_json::Value) -> Result<T> {
    serde_json::from_value(input).map_err(|err| {
        tracing::debug!(error = %err, "an agents call was not shaped as expected");
        AppError::new("action.bad_input")
    })
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// A page of rows, as a list on a screen reads it.
fn page<T: Serialize>(rows: &[T]) -> Result<serde_json::Value> {
    Ok(serde_json::json!({ "rows": out(&rows)?, "next": null }))
}

/// Everybody's own conversations and remembered items; the owner's
/// instructions and the days conversations are kept.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "agents.conversations",
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "This person's conversations with the assistant, the one spoken in last first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { page(&conversations(ctx.handle(), me(&ctx)?).await?) })
            },
        },
        ActionDef {
            name: "agents.conversation",
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One of this person's conversations with the assistant, its turns oldest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&opened(ctx.handle(), me(&ctx)?, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "agents.forget_conversation",
            permission: "agents.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Delete one of this person's conversations with the assistant",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    forget_conversation(ctx.handle(), me(&ctx)?, &asked.id).await?;
                    Ok(serde_json::json!({ "said": { "code": "agents.conversation_deleted" } }))
                })
            },
        },
        ActionDef {
            name: "agents.memory",
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "What the assistant remembers of this person, the newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Finding = crate::wire::read(input)?;
                    page(&remembered_with(ctx.handle(), me(&ctx)?, asked.query.as_deref()).await?)
                })
            },
        },
        ActionDef {
            name: "agents.remember",
            permission: "agents.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Something this person asks the assistant to remember in every conversation",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Remembering = read(input)?;
                    out(&remember(ctx.handle(), me(&ctx)?, &asked.text).await?)
                })
            },
        },
        ActionDef {
            name: "agents.forget_item",
            permission: "agents.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Delete one thing the assistant remembers of this person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    forget_item(ctx.handle(), me(&ctx)?, &asked.id).await?;
                    Ok(serde_json::json!({ "said": { "code": "agents.item_deleted" } }))
                })
            },
        },
        ActionDef {
            name: "agents.instructions",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's own instructions to the assistant, every version, and how long conversations are kept",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&shown(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "agents.set_instructions",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write a new version of the workspace's instructions to the assistant, added after the product's own",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Instructing = read(input)?;
                    if let Some(before) = current(ctx.handle()).await? {
                        ctx.remember(&before);
                    }
                    out(&set_instructions(
                        ctx.handle(),
                        me(&ctx)?,
                        &asked.text,
                        asked.version.unwrap_or(0),
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "agents.set_keeping",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "How many days the assistant's conversations are kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Keeping = read(input)?;
                    ctx.remember(&serde_json::json!({ "days": days(ctx.handle()).await? }));
                    out(&set_days(ctx.handle(), asked.days).await?)
                })
            },
        },
        ActionDef {
            name: "agents.forget",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Delete every conversation with the assistant older than the workspace keeps them",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&forget(ctx.handle(), ctx.now()).await?) })
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(speaker: &str, words: &str, shown: Option<&str>) -> Turn {
        Turn {
            speaker: speaker.into(),
            words: words.into(),
            steps: Vec::new(),
            instructions: None,
            shown: shown.map(str::to_string),
            sent: None,
            sent_record: None,
            at: Utc::now(),
        }
    }

    #[test]
    fn a_model_is_sent_its_own_words_only_if_it_was_shown_no_more_then() {
        let now = "blind local in-the-building qwen";
        let turns = [
            turn("person", "find Mira", None),
            turn(
                "model",
                "found one",
                Some("blind cloud https://a.example m"),
            ),
            turn("person", "and her phone?", None),
            turn("model", "+90 555", Some("full cloud https://a.example m")),
        ];
        let said = serde_json::to_value(told_again(&turns, now)).expect("json");
        assert_eq!(said[1]["words"], "found one");
        assert_eq!(said[3]["words"], turn::MASKED);
        let same = "full cloud https://a.example m";
        let said = serde_json::to_value(told_again(&turns, same)).expect("json");
        assert_eq!(said[3]["words"], "+90 555");
    }

    #[test]
    fn a_title_is_the_first_line_cut() {
        assert_eq!(
            title_of("\n  Write to Mira \nabout the order"),
            "Write to Mira"
        );
        let long = "a".repeat(300);
        let title = title_of(&long);
        assert_eq!(title.chars().count(), MOST_TITLE);
        assert!(title.ends_with('\u{2026}'));
    }

    #[test]
    fn only_the_latest_turns_go_again() {
        let turns: Vec<Turn> = (0..30)
            .map(|n| turn("person", &n.to_string(), None))
            .collect();
        let said = serde_json::to_value(told_again(&turns, "blind")).expect("json");
        assert_eq!(said.as_array().map(Vec::len), Some(TURNS_SENT));
        assert_eq!(said[0]["words"], "10");
    }
}
