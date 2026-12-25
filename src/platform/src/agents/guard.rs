//! The leak guard (spec 148, part H): the line of defence that trusts nothing
//! above it.
//!
//! Every byte a model provider is sent passes through [`inspect`], called from
//! `Wire`'s send, the one place a provider's request leaves this server. A
//! provider added later cannot skip it by forgetting to call the guard: it
//! either sends through the wire or it does not send at all.
//!
//! What is looked for:
//!
//! - every value a tool answered in this run (`turn` records each leaf string
//!   and number of three characters or more);
//! - every display name in the workspace's name index, built from the
//!   database once for the run and cached there: the shared records' and those
//!   of the companies the person is in (spec 189);
//! - the patterns of part C: an e-mail address, a phone, an IBAN, a Turkish ID
//!   number (TCKN, checksum checked), a tax number, a Turkish plate, a card
//!   number (Luhn checked), a URL, and any number longer than four digits.
//!
// turkish-on-purpose: the guard matches Turkish text, so its letters are named here.
//! Matching is normalized: text is case-folded the Turkish way (`I` and `ı`
//! are `i`, `İ` is `i`), Turkish letters are folded to ASCII (`ç` to `c`, `ğ`
//! to `g`, `ı` to `i`, `ö` to `o`, `ş` to `s`, `ü` to `u`), and whitespace and
//! punctuation are removed. A value written with different spacing, case or
//! letters is still found. A value that is only digits is not that value when,
//! in the original text, a digit sits against it with no space or separator
//! between them: the digits of a price are not the price inside a stamp or an
//! identifier. A space or a separator keeps them the price.
//!
//! **The exceptions, and why this cannot be bypassed.** The product's own
//! system prompt, the names, descriptions and input shapes of the tools it
//! offers, and the strings its manifests, screens, enum choices and
//! dictionaries wrote, are text this repository wrote, not a workspace's.
//! [`Run::allow`] records each of them as an exact segment; a match is ignored
//! only when the whole match lies inside one of those exact segments. Nothing
//! from a request, a person, a model or a tool is ever put on that list at
//! *blind*, and the exemption is a span of the known text, not a string removed
//! from the payload, so a value cannot be hidden by gluing it to known text.
//!
//! A provider's tool-call id is the one other thing echoed back: it is exempt
//! only when it has a provider id's shape and is not a recorded tool value or a
//! display name ([`Run::allow_call_id`]), never because a model wrote it.
//!
//! At *masked* and *full* on a workspace's own model, the tool results that
//! level shows by design are allowed the same way, one exact `told` value each.
//! What the level shows is the product's decision, not a model's: the model
//! never writes the list. The person's own words, the conversation history and
//! the model's own calls are never exempt at any level, and the guard still
//! refuses a name or a pattern found in them. A value the model wrote in a call
//! and a tool then answered is still a tool value.
//!
//! On the company's model the guard always has every check and no setting can
//! turn it off. At *blind* on a workspace's own model every check runs too.
//! At *masked* and *full* the tool-value check is skipped — the level shows
//! tool answers by design — and names and patterns still guard the person's
//! words and the conversation history.
//!
//! | Model and level | tool values | display names | patterns |
//! |---|---|---|---|
//! | the company's (always blind) | whole payload | whole payload | whole payload |
//! | the workspace's own, blind | whole payload | whole payload | whole payload |
//! | the workspace's own, masked | not checked | whole payload, except the exact tool answers the level shows | whole payload, except the exact tool answers the level shows |
//! | the workspace's own, full | not checked | whole payload, except the exact tool answers the level shows | whole payload, except the exact tool answers the level shows |
//!
//! A hit is refused before the request is sent. A row is written to
//! `agent_incident` with its shape alone — `tool_value`, `name` or
//! `pattern:<kind>`, the tool when it was a tool's value, and the day — and
//! never the value. The company console counts the rows through its door.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};

use super::Level;
use crate::db::Handle;
use crate::error::{AppError, Result};

/// The code a person sees when a call was held back: a plain message, with
/// Help and Write to the team beside it, as for a provider that is down.
pub const REFUSED: &str = "agents.leak_refused";

/// The table a refusal is counted in, in the workspace's own database.
pub const INCIDENTS: &str = "agent_incident";

/// The shortest leaf value worth looking for. A three-letter value or a
/// three-digit number is a value; a one- or two-letter fragment is noise that
/// would refuse almost everything.
pub const LEAST: usize = 3;

/// The shortest display name part C knows. A two-letter Turkish name (`Ay`)
/// is a real name and is kept; the common-word rule decides whether an
/// occurrence of it is the name or the ordinary word.
pub const SHORTEST_NAME: usize = 2;

/// One value a tool answered, normalized for matching, and the tool it came
/// from. The value itself is never kept: only its normalized form, which is
/// enough to find it again and nothing anybody can read a record out of.
#[derive(Debug, Clone)]
struct Seen {
    value: String,
    tool: String,
    /// It was one word of letters where the tool answered it.
    one_word: bool,
}

/// What one run of the assistant carries for the guard: its level and whether
/// the answer comes from the company's model, the values tools answered, the
/// workspace's display names, and the exact product text exempted.
pub struct Run {
    level: Level,
    company: bool,
    handle: Option<Handle>,
    day: String,
    values: Mutex<Vec<Seen>>,
    names: Vec<DisplayName>,
    allowed: Mutex<Vec<String>>,
    /// The provider's own tool-call ids, folded and shape-checked. They are
    /// echoed on the next request, so they are exempt unless they also name a
    /// recorded tool value or a display name.
    call_ids: Mutex<Vec<String>>,
    /// The same text by part — the person's words, the model's own calls, a
    /// tool line it was told, the history — normalized. Used only to say where
    /// a refused value overlapped, never as an exemption and never written
    /// down. The value itself is never kept: the part is.
    parts: Mutex<BTreeMap<&'static str, Vec<String>>>,
    /// Set when a call was refused, so the provider adapter can say so after
    /// rig has wrapped the wire's error in one of its own.
    refused: AtomicBool,
    /// The shape of the last hit, so the refusal can name its kind and class
    /// without ever carrying the value.
    last_hit: Mutex<Option<Hit>>,
}

impl std::fmt::Debug for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Run")
            .field("level", &self.level)
            .field("company", &self.company)
            .field("values", &self.values.lock().map(|v| v.len()).unwrap_or(0))
            .field("names", &self.names.len())
            .finish_non_exhaustive()
    }
}

impl Run {
    /// Start a run: its level, whether the company's model answers it, and the
    /// workspace's display names, read once from the database and kept here.
    pub async fn start(
        handle: &Handle,
        level: Level,
        company: bool,
        now: DateTime<Utc>,
    ) -> Result<Arc<Self>> {
        Self::start_within(handle, level, company, now, crate::db::READ_DEADLINE).await
    }

    /// Start a run with the name index's read deadline chosen by the caller:
    /// the product passes the platform's READ_DEADLINE, and a test gives the
    /// read a deadline far shorter than a large index takes, so the run's
    /// answer to a cut read is tested rather than the machine's speed.
    pub async fn start_within(
        handle: &Handle,
        level: Level,
        company: bool,
        now: DateTime<Utc>,
        deadline: std::time::Duration,
    ) -> Result<Arc<Self>> {
        let names = match display_names(handle, deadline).await {
            Ok(names) => names,
            Err(err) => {
                tracing::warn!(
                    code = %err.code,
                    "the display names could not be read; the assistant continues without them"
                );
                Vec::new()
            }
        };
        Ok(Arc::new(Self {
            level,
            company,
            handle: Some(handle.clone()),
            day: now.format("%Y-%m-%d").to_string(),
            values: Mutex::new(Vec::new()),
            names,
            allowed: Mutex::new(Vec::new()),
            call_ids: Mutex::new(Vec::new()),
            parts: Mutex::new(BTreeMap::new()),
            refused: AtomicBool::new(false),
            last_hit: Mutex::new(None),
        }))
    }

    /// A run with no database behind it, for a call that reads no workspace
    /// record (a picture, a help question with no workspace): the patterns
    /// still run, and the product's own text is still exempt. A help question
    /// for a person uses [`Run::start`], so the workspace's names are refused.
    pub fn blank() -> Arc<Self> {
        Arc::new(Self {
            level: Level::Blind,
            company: false,
            handle: None,
            day: Utc::now().format("%Y-%m-%d").to_string(),
            values: Mutex::new(Vec::new()),
            names: Vec::new(),
            allowed: Mutex::new(Vec::new()),
            call_ids: Mutex::new(Vec::new()),
            parts: Mutex::new(BTreeMap::new()),
            refused: AtomicBool::new(false),
            last_hit: Mutex::new(None),
        })
    }

    /// Whether the last call through this run was refused. The provider
    /// adapter reads it after rig has wrapped the wire's error in one of its
    /// own, so the person still sees the refusal's own code.
    pub fn refused(&self) -> bool {
        self.refused.load(Ordering::SeqCst)
    }

    /// Every display name this run reads, folded and with its record: part C
    /// of spec 148 turns the ones a person named into references before the
    /// model is called, from this same index.
    pub fn known_names(&self) -> &[DisplayName] {
        &self.names
    }

    /// Clear the mark before a new call.
    pub fn clear_refused(&self) {
        self.refused.store(false, Ordering::SeqCst);
        if let Ok(mut hit) = self.last_hit.lock() {
            *hit = None;
        }
    }

    /// The shape of the last refusal, when there was one: its kind and class,
    /// never the value.
    pub fn last_hit(&self) -> Option<Hit> {
        self.last_hit.lock().ok().and_then(|hit| hit.clone())
    }

    /// Whether every tool's answer is checked: always on the company's model,
    /// and on a workspace's own model at blind. At masked and full the answer
    /// is what the owner chose to show.
    fn checks_tool_values(&self) -> bool {
        self.company || self.level == Level::Blind
    }

    /// Remember one tool's answer, leaf by leaf. The value is kept normalized.
    pub fn record(&self, tool: &str, answer: &serde_json::Value) {
        let mut found = Vec::new();
        leaves(answer, &mut found);
        let Ok(mut values) = self.values.lock() else {
            return;
        };
        for value in found {
            let one_word = one_word(&value);
            let value = normalized(&value);
            if value.len() < LEAST {
                continue;
            }
            // The same letters answered in two shapes keep the stricter one.
            if let Some(seen) = values
                .iter_mut()
                .find(|seen| seen.value == value && seen.tool == tool)
            {
                seen.one_word &= one_word;
                continue;
            }
            values.push(Seen {
                value,
                tool: tool.to_string(),
                one_word,
            });
        }
    }

    /// Exempt a piece of text this repository wrote: the product's system
    /// prompt, a tool's name, description or input shape, or an article's
    /// prose. Exact spans only. A prompt with line breaks is also exempt in
    /// the shape a JSON body carries it (`\n` is an `n` once the punctuation
    /// is folded), or the wire's own escaping would hide the exemption.
    pub fn allow(&self, text: &str) {
        add_variants(&self.allowed, text);
    }

    /// Remember text the model already had before a tool answered: the person's
    /// words (after part C) and the model's own calls. It is not an exemption
    /// for a tool value: a value the model wrote in a call and a tool then
    /// answered is still a tool value. The parts are kept only so a refusal can
    /// say where the same text appeared.
    pub fn seen(&self, text: &str) {
        self.note("words", text);
    }

    /// The model's own call arguments: the same record as [`Run::seen`],
    /// kept apart so a refusal can say the value was in a call, not in the
    /// person's words.
    pub fn seen_call(&self, text: &str) {
        self.note("calls", text);
    }

    /// Exempt the provider's own tool-call id, echoed on the next request. Only
    /// an id with a provider's shape is a candidate, and it is not exempt when
    /// it is also a recorded tool value or a display name: an id is the
    /// provider's word, not a place to hide a workspace value.
    pub fn allow_call_id(&self, id: &str) {
        if !provider_id(id) {
            return;
        }
        add_variants(&self.call_ids, id);
    }

    /// A line a tool answered, as the model was told it. It is not exempt at
    /// blind — the model never sees an answer's values there — but a refusal
    /// can say that a value overlapped a told line.
    pub fn told(&self, answer: &serde_json::Value) {
        let mut found = Vec::new();
        leaves(answer, &mut found);
        for value in found {
            self.note("told", &value);
        }
    }

    /// The model's own words, and earlier turns of the conversation: never an
    /// exemption (a name or a pattern there is still refused), only a part a
    /// refusal can be attributed to.
    pub fn history(&self, text: &str) {
        self.note("history", text);
    }

    /// Exempt every leaf of an answer that is the build's own text (spec 148,
    /// test 3). A workspace's record is never passed here.
    pub fn allow_answer(&self, answer: &serde_json::Value) {
        let mut found = Vec::new();
        leaves(answer, &mut found);
        for value in found {
            self.allow(&value);
        }
    }

    fn note(&self, part: &'static str, text: &str) {
        let Ok(mut parts) = self.parts.lock() else {
            return;
        };
        let held = parts.entry(part).or_default();
        for one in variants(text) {
            if !held.iter().any(|known| known == &one) {
                held.push(one);
            }
        }
    }

    /// Which part of the request a recorded value overlapped. The first place
    /// it appears is the answer a reader wants: the person's own words, then
    /// the model's calls, a told line, and the history.
    fn source_of(&self, value: &str) -> &'static str {
        let Ok(parts) = self.parts.lock() else {
            return "unknown";
        };
        for part in ["words", "calls", "told", "history"] {
            if parts
                .get(part)
                .is_some_and(|known| known.iter().any(|text| text.contains(value)))
            {
                return part;
            }
        }
        "unknown"
    }

    /// Exempt one tool answer the level shows by design (`masked` and `full`
    /// on a workspace's own model). At blind and on the company's model this
    /// does nothing: there is no such answer.
    pub fn allow_shown(&self, told: &serde_json::Value) {
        if self.checks_tool_values() {
            return;
        }
        if let Ok(text) = serde_json::to_string(told) {
            self.allow(&text);
        }
    }

    /// The first thing in `text` that must not leave, if any.
    pub fn hit(&self, text: &str) -> Option<Hit> {
        self.find(text, true)
    }

    /// The same, without the long-number pattern: used on headers, where a
    /// byte count or a session digest is not a person's number.
    pub fn hit_without_numbers(&self, text: &str) -> Option<Hit> {
        self.find(text, false)
    }

    fn find(&self, text: &str, numbers: bool) -> Option<Hit> {
        let (plain, at) = folded(text);
        if plain.is_empty() {
            return None;
        }
        let allowed = self.allowed_spans(&plain);
        if let Some(hit) = self.in_plain(&plain, &allowed, text, &at) {
            return Some(hit);
        }
        for found in patterns(text, numbers) {
            // A date or an amount is a condition the person wrote, not an
            // identity: part C keeps it, and the guard keeps it too.
            if found.kind == "number" && super::redact::kept_as_condition(text, &found) {
                continue;
            }
            if !allowed_by_raw(&at, found.start, found.end, &allowed) {
                return Some(Hit::Pattern(found.kind));
            }
        }
        None
    }

    /// The tool values and display names in folded text, outside known text.
    fn in_plain(
        &self,
        plain: &str,
        allowed: &[(usize, usize)],
        text: &str,
        at: &[usize],
    ) -> Option<Hit> {
        if self.checks_tool_values()
            && let Ok(values) = self.values.lock()
        {
            // A value the model had in its own words or calls is not exempt:
            // the model could have guessed it, and the tool then confirmed it.
            // At blind the tool's rows never go back to the model anyway, and
            // at masked and full the tool-value check is off. The exact text
            // the model wrote is kept only as a part a refusal can name.
            for seen in values.iter() {
                if first_plain(plain, &seen.value, seen.one_word, allowed, text, at).is_some() {
                    return Some(Hit::ToolValue {
                        tool: seen.tool.clone(),
                        source: self.source_of(&seen.value),
                    });
                }
            }
        }
        for name in &self.names {
            // A one- to three-letter name is a word of its own: `Su` is not in
            // turkish-on-purpose: the letters and words the short-name rule is about.
            // `supplier`, and `Ay` is not in `ayrıca`. A longer name or one
            // with a space is found as the folded text the guard always used.
            if !name.display.chars().any(char::is_whitespace) && name.folded.len() <= 3 {
                for (start, word) in words(text) {
                    if normalized(word) == name.folded {
                        let first = at.get(start).copied().unwrap_or(usize::MAX);
                        let last = at
                            .get(start + word.len().saturating_sub(1))
                            .copied()
                            .unwrap_or(usize::MAX);
                        if first != usize::MAX
                            && last != usize::MAX
                            && !inside(allowed, first, last + 1)
                        {
                            return Some(Hit::Name);
                        }
                    }
                }
            } else if first_plain(
                plain,
                &name.folded,
                one_word(&name.display),
                allowed,
                text,
                at,
            )
            .is_some()
            {
                return Some(Hit::Name);
            }
        }
        None
    }

    /// The normalized spans of every exact segment this run exempts.
    fn allowed_spans(&self, plain: &str) -> Vec<(usize, usize)> {
        let mut spans = self.spans(&self.allowed, plain);
        spans.extend(self.call_id_spans(plain));
        spans
    }

    /// The spans of provider call ids, less any id that is also a recorded tool
    /// value or a display name. The check is here, at the request, and not
    /// when the id was seen: the first answer that records the same text comes
    /// after the id did.
    fn call_id_spans(&self, plain: &str) -> Vec<(usize, usize)> {
        let Ok(ids) = self.call_ids.lock() else {
            return Vec::new();
        };
        let values = self.values.lock().ok();
        let mut spans = Vec::new();
        for id in ids.iter() {
            if id.is_empty() || id.len() > plain.len() {
                continue;
            }
            if values
                .as_ref()
                .is_some_and(|values| values.iter().any(|seen| id.contains(&seen.value)))
            {
                continue;
            }
            if self.names.iter().any(|name| {
                id == &name.folded || (name.folded.len() >= 4 && id.contains(&name.folded))
            }) {
                continue;
            }
            for (start, _) in plain.match_indices(id.as_str()) {
                spans.push((start, start + id.len()));
            }
        }
        spans
    }

    fn spans(&self, list: &Mutex<Vec<String>>, plain: &str) -> Vec<(usize, usize)> {
        let Ok(known) = list.lock() else {
            return Vec::new();
        };
        let mut spans = Vec::new();
        for known in known.iter() {
            if known.is_empty() || known.len() > plain.len() {
                continue;
            }
            for (start, _) in plain.match_indices(known.as_str()) {
                spans.push((start, start + known.len()));
            }
        }
        spans
    }

    /// Write one incident, shape only, and never let the write hide the
    /// refusal. A workspace with no database behind its run (a help question)
    /// writes none.
    pub async fn refuse(&self, hit: &Hit) {
        let Some(handle) = &self.handle else {
            return;
        };
        let kind = hit.kind();
        let tool = hit.tool().map(str::to_string);
        let written = handle
            .conn()
            .query(format!(
                "CREATE {INCIDENTS} SET kind = $kind, tool = $tool, day = $day;"
            ))
            .bind(("kind", kind))
            .bind(("tool", tool))
            .bind(("day", self.day.clone()))
            .await
            .and_then(|response| response.check());
        if let Err(err) = written {
            tracing::warn!(
                code = %AppError::from(err).code,
                "a leak guard refusal went uncounted"
            );
        }
    }
}

/// What was found, and the shape of it that is written down.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    /// A value a tool answered in this run, from this tool, and the part of
    /// the request the same text came from: `words`, `calls`, `told`,
    /// `history`, or `unknown`. The part is a name, never the value.
    ToolValue { tool: String, source: &'static str },
    /// A display name of a record in the workspace.
    Name,
    /// One of the patterns of part C.
    Pattern(&'static str),
}

impl Hit {
    /// The class of the span that matched: a tool's value, a display name, or
    /// a pattern. Never what it said.
    pub fn class(&self) -> &'static str {
        match self {
            Self::ToolValue { .. } => "tool_value",
            Self::Name => "name",
            Self::Pattern(_) => "pattern",
        }
    }

    /// The incident's kind: what it was, never what it said.
    pub fn kind(&self) -> String {
        match self {
            Self::ToolValue { .. } => "tool_value".into(),
            Self::Name => "name".into(),
            Self::Pattern(kind) => format!("pattern:{kind}"),
        }
    }

    /// The tool a value came from, when the hit was a tool value.
    pub fn tool(&self) -> Option<&str> {
        match self {
            Self::ToolValue { tool, .. } => Some(tool),
            _ => None,
        }
    }

    /// The part of the request a refused tool value overlapped, when it is one.
    pub fn source(&self) -> Option<&'static str> {
        match self {
            Self::ToolValue { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Every leaf string and number of a JSON answer, at any depth.
fn leaves(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) => out.push(text.clone()),
        serde_json::Value::Number(number) => out.push(number.to_string()),
        serde_json::Value::Array(items) => {
            for item in items {
                leaves(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                leaves(item, out);
            }
        }
        _ => {}
    }
}

mod fold;
mod inspect;
mod names;
mod patterns;

pub use fold::{normalized, value_of};
pub use inspect::{Incidents, incidents, inspect};
pub use names::DisplayName;

pub(crate) use fold::{RawMap, folded, matches};
pub(crate) use patterns::{Pattern, iban, patterns};

use fold::{
    add_variants, allowed_by_raw, first_plain, inside, one_word, provider_id, variants, words,
};
use names::display_names;
#[cfg(test)]
use names::{NAME_READS, again};

#[cfg(test)]
mod tests;
