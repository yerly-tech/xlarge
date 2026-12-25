//! One request in words, carried out by a model choosing tools (spec 033).
//!
//! The model never reaches for data (ADR 0007): it asks for a tool, the tool
//! is an action of the registry called as the person the agent acts for, and
//! what the tool answered goes to the person's screen. What goes back to the
//! model is decided here, once, by the workspace's level:
//!
//! - **blind**, the default: that it was done, with a reference (`@k3v9qa.1`)
//!   that stands for the record it answered, and how many records it answered
//!   — never a value. The model may hand the reference back where a tool asks
//!   for that record's id; the server puts the id in, and the model never sees
//!   it.
//! - **masked**: what the tool answered, with every field a read policy guards
//!   and every field the action calls personal (spec 030) masked.
//! - **full**: what the tool answered. Secrets are taken out at every level.
//!
//! A reference (the company's four conditions, 2026-10-06) holds
//! only in the run that made it: its tag is drawn for the run, so another
//! run's, an old one's and a made-up one are refused. It is a counter, never
//! the id or anything worked out from it, and it is in no log line and no
//! chain entry: the chain holds what the action was given, the id. It is
//! resolved again at every use with the person's authority, as the registry
//! holds it then, so it leads to nothing the person may not read. And a
//! write always waits for the person, who sees the fields with the
//! referenced record in place.

use std::collections::BTreeMap;

use serde::Serialize;

use super::provider::{Asked, Call, Said};
use super::{Level, Model};
use crate::context::Ctx;
use crate::error::{AppError, Result};

/// How many times one request may go back to the model. A model that keeps
/// asking for tools is stopped, and the person is shown what it did.
pub const MOST_TURNS: usize = 12;

/// The most tool calls one ask may make unless the server says otherwise
/// (`XLARGE_AGENT_MAX_STEPS`, default 8): a model that loops is stopped with
/// the surface it drew still on the person's screen.
pub const DEFAULT_MAX_STEPS: usize = 8;

static MAX_STEPS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// The most tool calls one ask may make. The server sets it once at boot from
/// `XLARGE_AGENT_MAX_STEPS`; a test or a binary that never does gets eight.
pub fn set_max_steps(steps: usize) {
    let _ = MAX_STEPS.set(steps.max(1));
}

pub fn max_steps() -> usize {
    *MAX_STEPS.get().unwrap_or(&DEFAULT_MAX_STEPS)
}

/// The most of one tool's answer a model is told, as JSON text. More is not
/// cut in half, which would hand a model something that is not what the tool
/// said: it is told the answer was too large.
pub const MOST_TOLD: usize = 16 * 1024;

/// The action name of the card that asks the person which record they meant
/// (spec 148, part C). Not a tool: no model is called while it waits.
pub const CHOOSE: &str = "agents.choose";

/// What stands where a field the model may not see was.
pub const MASKED: &str = "[masked]";

pub const SHOWN: &str = "You act for one person in a business's records. Do what they ask by \
calling the tools, one step at a time, and stop when it is done. You are shown what each \
tool answers, with a reference such as @k3v9qa.1 for it; a field shown as [masked] is \
withheld from you. Every write waits for the person. Say prepared until it succeeds. \
Never request a dependent write until the first returns a reference. When something \
needs the person, say so in one sentence and stop.";

/// How the workspace's model may be shown its records, now: what its owner
/// set, and blind whatever was set if a cloud model is at *full* with no
/// consent on record. The database refuses that row; this refuses it again,
/// where it would matter.
pub fn level_of(model: &Model) -> Level {
    match Level::parse(&model.level) {
        Ok(Level::Full) if model.place == "cloud" && model.consent.is_none() => Level::Blind,
        Ok(level) => level,
        Err(_) => Level::Blind,
    }
}

/// What came of one tool the model asked for, as the person is shown it.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum Outcome {
    /// Done, with what it answered.
    Done { answer: serde_json::Value },
    /// Refused, with the code a screen puts in words.
    Refused { code: String },
    /// A prepared write awaiting the person.
    Waiting,
    /// Several records have the name the person used. The model has not been
    /// called; the person chooses one, and the next ask names it (spec 148,
    /// part C). The card shows a display name and a kind, nothing else.
    Choosing {
        candidates: Vec<super::redact::Candidate>,
    },
}

/// Only the person sees the company and the retry key of a prepared write.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub company: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_name: Option<String>,
    /// Empty, and left out, on a card that cannot be pressed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub review_key: String,
}

/// One tool the model asked for: which action, what it was given once the
/// references were put in, and what came of it.
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    #[serde(flatten)]
    pub review: Option<Review>,
    pub action: String,
    pub input: serde_json::Value,
    /// Display values for the person alone. The call still uses input.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub preview: BTreeMap<String, serde_json::Value>,
    /// Why this card cannot be pressed, as a dictionary code: a part of it
    /// could not be shown to the person in words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// The digest of what the module worked out for the card (`crate::review`).
    /// It reaches the person as a part of the card's key.
    #[serde(skip)]
    pub shown: Option<String>,
    #[serde(flatten)]
    pub outcome: Outcome,
    /// The record a write made or changed, when its module says what it is
    /// about (spec 008): what the person's screen links to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<Made>,
    /// The screen the product opened for the person (spec 150). Absent on
    /// every other step, and absent when several panels opened: those are
    /// `panels`. The model is not told this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<super::open::ForThePerson>,
    /// Two or three screens one `screen.open` drew (spec 150, part C).
    /// Empty on a single screen and on every other step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<super::open::ForThePerson>,
    /// A written guide the product started (spec 150, part D). The model is
    /// told the id and the step count, not these steps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guide: Option<super::guide::Shown>,
}

impl Step {
    /// The key this card is pressed with: the step's own, with what the card
    /// shows on it. None, and so empty, for a card that cannot be pressed.
    pub(crate) fn key_of(&self, key: &str) -> String {
        match self.blocked {
            Some(_) => String::new(),
            None => crate::once::showing(key, self.shown.as_deref()),
        }
    }
}

/// A record a step made or changed: its kind and its id.
#[derive(Debug, Clone, Serialize)]
pub struct Made {
    pub kind: String,
    pub id: String,
}

/// Exactly what one ask sent a model (spec 148, part F): the person's words
/// after part C, every tool the model called with what it was given, what it
/// was told each answered, and the tool list by name alone. Kept with the
/// conversation for thirty days and shown only to the person who asked.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SentRecord {
    /// The product prompt's version and the language it was written for
    /// (spec 148, part G), so an answer can say what the model was told.
    pub prompt: PromptUsed,
    /// Every person message the model read, the current ask last.
    pub words: Vec<String>,
    /// The tools offered, by name; never their descriptions.
    pub tools: Vec<String>,
    /// Each call the model made, in the order it made them.
    pub calls: Vec<SentCall>,
}

/// One tool call and the line the model was told for it.
#[derive(Debug, Clone, PartialEq, Serialize, serde::Deserialize)]
pub struct SentCall {
    pub tool: String,
    pub input: serde_json::Value,
    pub told: serde_json::Value,
}

/// Which product prompt a turn sent: its version and language (spec 148, part
/// G). Never the text itself: that is in the repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct PromptUsed {
    pub version: String,
    pub language: String,
}

impl SentRecord {
    /// Read what an [`Asked`] carries, as a model sees it: the person's
    /// messages, the tool names, and each call paired with its answer.
    fn of(asked: &Asked, prompt: PromptUsed) -> Self {
        let words = asked
            .said
            .iter()
            .filter_map(|said| match said {
                Said::Person { words } => Some(words.clone()),
                _ => None,
            })
            .collect();
        let tools = asked.tools.iter().map(|tool| tool.name.clone()).collect();
        let mut waiting: Vec<Call> = Vec::new();
        let mut calls = Vec::new();
        for said in &asked.said {
            match said {
                Said::Model { calls: asked, .. } => waiting.extend(asked.iter().cloned()),
                Said::Tool { call, told } => {
                    if let Some(at) = waiting.iter().position(|one| &one.id == call) {
                        let one = waiting.remove(at);
                        calls.push(SentCall {
                            tool: one.tool,
                            input: one.input,
                            told: told.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        Self {
            prompt,
            words,
            tools,
            calls,
        }
    }
}

/// What a request in words came to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answered {
    /// The model's last words, for the person.
    pub words: Option<String>,
    pub steps: Vec<Step>,
    /// Why the run stopped before the model was done, when it did: the model
    /// was still asking for tools after `MOST_TURNS` (`agent.too_many_turns`),
    /// or the lending ended under it (`agent.lending_ended`).
    pub stopped: Option<String>,
    /// The conversation this run was kept in (spec 095), when it was kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume: Option<super::memory::Resume>,
    /// The person's words after part C, exactly as the model was sent them
    /// (spec 148): the conversation keeps this, not the spelling with names
    /// and numbers in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// The whole of what the model was sent for this ask (spec 148, part F).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_record: Option<SentRecord>,
    /// What each reference in the model's words stands for, resolved for the
    /// person: a result set's title and count, a record's display name, or the
    /// value a pattern stood for. The screen draws it in place of `@r1`,
    /// `@n1`, `@p1` and an answer's `@tag.1`; it is never sent back to a model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, ReferenceLabel>>,
}

/// One reference in the model's words, as the person may read it. Never a
/// value a model may see: the server resolves it for the person's screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ReferenceLabel {
    /// A report's result set: its title's dictionary code and row count.
    ResultSet { title: String, count: usize },
    /// A record the person named: its display name.
    Record { name: String },
    /// A pattern the person wrote: the value itself.
    Value { value: String },
    /// A tool's answer that was not a result set: the action and its count.
    Answer { action: String, count: usize },
}

/// What a run carries from before it (spec 095): the earlier words of the
/// conversation it continues, and what the workspace adds to the product's
/// instructions.
#[derive(Debug, Clone, Default)]
pub struct Before {
    pub said: Vec<Said>,
    /// Earlier steps in this request, verified by the conversation owner.
    pub completed: Vec<super::memory::StepKept>,
    pub workspace: Option<String>,
    /// The records the person chose when a name had several matches (spec 148,
    /// part C). Their ids, from the card the last ask returned.
    pub choices: Vec<String>,
    /// The language the person reads the product in (`tr`, `en`, `de`), for
    /// the product prompt (spec 148, part G). None is English, the product's
    /// own code language.
    pub language: Option<String>,
}

/// The level a run is shown at, now: what `ask` will run under, for the
/// conversation to record beside the model's words.
pub async fn level_now(ctx: &Ctx) -> Result<Level> {
    let model = super::effective_model(ctx.handle())
        .await?
        .ok_or_else(|| AppError::new("agents.no_model"))?;
    Ok(level_of(&model))
}

mod card;
mod references;
mod run;
mod told;
mod tools;

pub use card::review_again;
pub use references::*;
pub use run::*;
pub use told::*;
pub use tools::*;

pub(crate) use references::is_record_reference;
pub(crate) use told::{id_of, masked};
#[cfg(test)]
use {
    super::guard,
    references::{TAG, reference},
};

#[cfg(test)]
mod tests;
