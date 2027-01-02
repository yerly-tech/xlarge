use std::collections::{BTreeMap, BTreeSet};

use super::ReferenceLabel;
use super::card::NO_NAME;
use super::told::{id_of, records_in};
use crate::error::{AppError, Result};
use crate::registry::{ActionDef, Holds, Registry};

/// What one answer of a run left for its reference: the action that answered,
/// and the one record it answered, if it was one.
struct Kept {
    action: &'static str,
    id: Option<String>,
    /// The record's display name when the answer is one record with a name.
    name: Option<String>,
    /// How many records the answer held.
    count: usize,
}

/// One record a name reference stands for, with the name the person reads.
struct NameRef {
    id: String,
    display: String,
}

/// One report's result set: its rows and its title's dictionary code.
struct SetRef {
    rows: Vec<serde_json::Value>,
    title: String,
}

/// One run's references: a tag drawn for the run, and what each number after
/// it stands for. Kept in the run and nowhere else.
pub struct References {
    pub(super) run: String,
    kept: Vec<Kept>,
    /// `@n1`, `@n2`: the records part C matched by name, in the order the
    /// person's words read them.
    names: Vec<NameRef>,
    /// `@p1`, `@p2`: the exact values part C matched as a pattern. Never
    /// shown to a model and kept only in the run.
    values: Vec<String>,
    /// `@r1`, `@r2`: the rows of a report's result set, kept for a next tool
    /// that takes a set (spec 148, part D). The model never sees them.
    sets: Vec<SetRef>,
    /// Names looked up for the person's card, by record id. Never shown to a
    /// model.
    looked_up: BTreeMap<String, String>,
    /// The records this person could read no name of, when a card asked.
    nameless: BTreeSet<String>,
}

/// How long a run's tag is: six letters and digits, drawn.
pub(super) const TAG: usize = 6;

impl References {
    pub fn for_a_run() -> Self {
        const LETTERS: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
        // The first is a letter: a tag drawn as `66hry5` is a Turkish plate
        // to the guard, which then refuses the product's own reference
        // (`@66hry5.1`) before anything is sent (spec 148, 7a).
        const FIRST: &[u8] = b"abcdefghijkmnpqrstuvwxyz";
        let mut bytes = [0u8; TAG];
        getrandom::fill(&mut bytes).expect("the operating system has a random source");
        let run = bytes
            .iter()
            .enumerate()
            .map(|(at, byte)| {
                let from = if at == 0 { FIRST } else { LETTERS };
                from[usize::from(*byte) % from.len()] as char
            })
            .collect();
        Self {
            run,
            kept: Vec::new(),
            names: Vec::new(),
            values: Vec::new(),
            sets: Vec::new(),
            looked_up: BTreeMap::new(),
            nameless: BTreeSet::new(),
        }
    }

    /// Keep an answer, and say the reference the model is told for it.
    pub(super) fn keep(&mut self, action: &'static str, answer: &serde_json::Value) -> String {
        self.kept.push(Kept {
            action,
            id: id_of(answer),
            name: super::told::listed(answer)
                .filter(|rows| rows.len() == 1)
                .map_or(answer, |rows| &rows[0])
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            count: records_in(answer).unwrap_or(0),
        });
        format!("@{}.{}", self.run, self.kept.len())
    }

    /// Keep a report's result set, and say the reference the model is told
    /// for it: `@r1`, `@r2`, … A next tool that takes a set may be given one;
    /// the rows stay in the run and are resolved here.
    pub(super) fn keep_set(&mut self, rows: &[serde_json::Value], title: &str) -> String {
        self.sets.push(SetRef {
            rows: rows.to_vec(),
            title: title.to_string(),
        });
        format!("@r{}", self.sets.len())
    }

    /// Keep a record part C matched by its display name, and say its `@n`
    /// reference. One record keeps one number however often it is named.
    pub fn keep_name(&mut self, id: &str, display: &str) -> String {
        if let Some(at) = self.names.iter().position(|known| known.id == id) {
            return format!("@n{}", at + 1);
        }
        self.names.push(NameRef {
            id: id.to_string(),
            display: display.to_string(),
        });
        format!("@n{}", self.names.len())
    }

    /// Keep a pattern value part C took out of the person's words, and say its
    /// `@p` reference. One value keeps one number.
    pub fn keep_value(&mut self, value: &str) -> String {
        if let Some(at) = self.values.iter().position(|known| known == value) {
            return format!("@p{}", at + 1);
        }
        self.values.push(value.to_string());
        format!("@p{}", self.values.len())
    }

    /// The name the person reads for a record of this run.
    fn name(&self, id: &str) -> Option<&String> {
        self.names
            .iter()
            .find(|name| name.id == id)
            .map(|name| &name.display)
            .or_else(|| {
                self.kept
                    .iter()
                    .find(|kept| kept.id.as_deref() == Some(id) && kept.name.is_some())
                    .and_then(|kept| kept.name.as_ref())
            })
            .or_else(|| self.looked_up.get(id))
    }

    /// Give a record the name the person reads for it, on its reference too.
    pub(super) fn learn(&mut self, id: &str, name: &str) {
        for kept in &mut self.kept {
            if kept.id.as_deref() == Some(id) && kept.name.is_none() {
                kept.name = Some(name.to_string());
            }
        }
        self.looked_up.insert(id.to_string(), name.to_string());
    }

    /// The action whose answer in this run was this record.
    pub(super) fn answered_by(&self, id: &str) -> Option<&'static str> {
        self.kept
            .iter()
            .find(|kept| kept.id.as_deref() == Some(id))
            .map(|kept| kept.action)
    }

    /// Every record in a write's input, with what the build says of the fields
    /// it stands in: whatever a field that holds a record has, and anywhere else
    /// what a reference of this run stands for or is written as the server
    /// writes an id, its other spellings too.
    pub(super) fn ids_in(
        &self,
        registry: &Registry,
        def: &ActionDef,
        mut input: serde_json::Value,
    ) -> BTreeMap<String, BTreeSet<Holds>> {
        let mut ids: BTreeMap<String, BTreeSet<Holds>> = BTreeMap::new();
        each_string(registry, def, Some(""), &mut input, &mut |holds, text| {
            let held = holds == Holds::Record && !text.is_empty();
            let hidden = holds != Holds::Words && crate::ids::hides_an_id(text);
            if held || hidden || self.is_a_record(text) {
                ids.entry(text.clone()).or_default().insert(holds);
            }
        });
        ids
    }

    fn is_a_record(&self, text: &str) -> bool {
        self.answered_by(text).is_some() || self.name(text).is_some() || crate::ids::is_id(text)
    }

    /// A record nobody could name: marked so where a record goes, and never
    /// explained anywhere else.
    pub(super) fn cannot_name(&mut self, id: &str) {
        self.nameless.insert(id.to_string());
    }

    /// The name looked up for a record in this run, if there is one.
    pub(super) fn named(&self, id: &str) -> Option<&str> {
        (!self.nameless.contains(id))
            .then(|| self.name(id).map(String::as_str))
            .flatten()
    }

    /// The name on an answer's reference: its own, or the one this run knows for
    /// the same record by the person's words or by another answer. Words are
    /// matched with the records of the person's companies alone, as the guard
    /// reads them (`guard::Run::known_names`), and an answer was read as the
    /// person: neither holds a name that is not theirs to see.
    fn name_on(&self, kept: &Kept) -> Option<String> {
        kept.name
            .as_deref()
            .or_else(|| self.named(kept.id.as_deref()?))
            .map(str::to_string)
    }

    /// The fields of a prepared write as the person reads them: a field that
    /// holds a record by its name, any other exactly as it will be stored
    /// (`Registry::field_holds`), and each with its form's label. The name of a
    /// record whose id is stored as it is stands apart from the value, in
    /// `records`. `safe` is the input with what this person may not read
    /// already hidden (`card::prepare`).
    pub(super) fn preview(
        &self,
        registry: &Registry,
        def: &ActionDef,
        safe: serde_json::Value,
    ) -> BTreeMap<String, serde_json::Value> {
        let mut fields = BTreeMap::new();
        let serde_json::Value::Object(values) = safe else {
            return fields;
        };
        for (key, mut value) in values {
            let mut records = BTreeMap::new();
            // No field is spelled with a dot: one that is would pass for a
            // row's.
            let path = (!key.contains('.')).then_some(key.as_str());
            each_string(registry, def, path, &mut value, &mut |holds, text| {
                if self.nameless.contains(text) {
                    if holds.is_a_record() {
                        *text = NO_NAME.to_string();
                    }
                } else if let Some(name) = self.name(text) {
                    if holds.is_a_record() {
                        text.clone_from(name);
                    } else {
                        records.insert(text.clone(), name.clone());
                    }
                }
            });
            let mut field = serde_json::json!({ "value": value });
            if !records.is_empty() {
                field["records"] = serde_json::json!(records);
            }
            fields.insert(key, field);
        }
        for ((action, path), review) in registry.screens().flat_map(|screen| &screen.review_fields)
        {
            if action != def.name {
                continue;
            }
            if let Some(field) = fields.get_mut(path) {
                field["label"] = review.label.clone().into();
                field["format"] = review.format.clone().into();
            } else if let Some((key, column)) = path.split_once('.')
                && let Some(field) = fields.get_mut(key)
            {
                field["columns"][column] = serde_json::json!(review);
            }
        }
        fields
    }

    /// Every reference this run has, resolved for the person's screen: a result
    /// set's title and count, a record's display name, a pattern's value, or a
    /// tool answer's action and count. Never sent to a model.
    pub fn labels(&self) -> BTreeMap<String, ReferenceLabel> {
        let mut labels = BTreeMap::new();
        for (at, set) in self.sets.iter().enumerate() {
            labels.insert(
                format!("@r{}", at + 1),
                ReferenceLabel::ResultSet {
                    title: set.title.clone(),
                    count: set.rows.len(),
                },
            );
        }
        for (at, name) in self.names.iter().enumerate() {
            labels.insert(
                format!("@n{}", at + 1),
                ReferenceLabel::Record {
                    name: name.display.clone(),
                },
            );
        }
        for (at, value) in self.values.iter().enumerate() {
            labels.insert(
                format!("@p{}", at + 1),
                ReferenceLabel::Value {
                    value: value.clone(),
                },
            );
        }
        for (at, kept) in self.kept.iter().enumerate() {
            let label = match self.name_on(kept) {
                Some(name) => ReferenceLabel::Record { name },
                None => ReferenceLabel::Answer {
                    action: kept.action.to_string(),
                    count: kept.count,
                },
            };
            labels.insert(format!("@{}.{}", self.run, at + 1), label);
        }
        labels
    }

    /// The model's input with each reference in it (a whole value) put back
    /// as the id or value it stands for. A tool answer's reference also asks
    /// `may_call` whether the person may still call the action that answered
    /// it; a name or a pattern was read as the person in this run, and the
    /// tool that receives it reads the record as the person again.
    pub(super) fn put_in(
        &self,
        input: serde_json::Value,
        may_call: &dyn Fn(&str) -> Result<()>,
    ) -> Result<serde_json::Value> {
        Ok(match input {
            serde_json::Value::String(text) => {
                if let Some((run, number)) = reference(&text) {
                    serde_json::Value::String(self.resolved(run, number, &text, may_call)?)
                } else if let Some(number) = tagged(&text, 'n') {
                    serde_json::Value::String(self.resolved_name(number, &text)?)
                } else if let Some(number) = tagged(&text, 'p') {
                    serde_json::Value::String(self.resolved_value(number, &text)?)
                } else if let Some(number) = tagged(&text, 'r') {
                    serde_json::Value::Array(self.resolved_set(number, &text)?)
                } else {
                    serde_json::Value::String(text)
                }
            }
            serde_json::Value::Array(items) => serde_json::Value::Array(
                items
                    .into_iter()
                    .map(|item| self.put_in(item, may_call))
                    .collect::<Result<_>>()?,
            ),
            serde_json::Value::Object(map) => serde_json::Value::Object(
                map.into_iter()
                    .map(|(key, value)| Ok((key, self.put_in(value, may_call)?)))
                    .collect::<Result<_>>()?,
            ),
            other => other,
        })
    }

    fn resolved(
        &self,
        run: &str,
        number: usize,
        text: &str,
        may_call: &dyn Fn(&str) -> Result<()>,
    ) -> Result<String> {
        if run != self.run {
            return Err(AppError::new("agent.not_this_run").with("reference", text));
        }
        let kept = number
            .checked_sub(1)
            .and_then(|at| self.kept.get(at))
            .ok_or_else(|| AppError::new("agent.unclear_reference").with("reference", text))?;
        may_call(kept.action)?;
        kept.id
            .clone()
            .ok_or_else(|| AppError::new("agent.unclear_reference").with("reference", text))
    }

    /// The record a name reference stands for, or a refusal that says the
    /// reference was not this run's.
    fn resolved_name(&self, number: usize, text: &str) -> Result<String> {
        number
            .checked_sub(1)
            .and_then(|at| self.names.get(at))
            .map(|name| name.id.clone())
            .ok_or_else(|| AppError::new("agent.unclear_reference").with("reference", text))
    }

    /// A record reference (`@n` or a tool answer's `@tag.n`): the id, and the
    /// display name when this run knows one. A set or a pattern is not a
    /// record. The error does not carry the text, so a refusal cannot echo it.
    pub(crate) fn record_of(&self, text: &str) -> Result<(String, Option<String>)> {
        if let Some(number) = tagged(text, 'n') {
            let name = number
                .checked_sub(1)
                .and_then(|at| self.names.get(at))
                .ok_or_else(|| AppError::new("agent.unclear_reference"))?;
            return Ok((name.id.clone(), Some(name.display.clone())));
        }
        let Some((run, number)) = reference(text) else {
            return Err(AppError::new("agent.unclear_reference"));
        };
        if run != self.run {
            return Err(AppError::new("agent.not_this_run"));
        }
        let kept = number
            .checked_sub(1)
            .and_then(|at| self.kept.get(at))
            .ok_or_else(|| AppError::new("agent.unclear_reference"))?;
        let id = kept
            .id
            .clone()
            .ok_or_else(|| AppError::new("agent.unclear_reference"))?;
        Ok((id, self.name_on(kept)))
    }

    /// The value a pattern reference stands for, or a refusal.
    fn resolved_value(&self, number: usize, text: &str) -> Result<String> {
        number
            .checked_sub(1)
            .and_then(|at| self.values.get(at))
            .cloned()
            .ok_or_else(|| AppError::new("agent.unclear_reference").with("reference", text))
    }

    /// The rows a result-set reference stands for, or a refusal. Only this
    /// run's own reference resolves; a made-up one is refused.
    fn resolved_set(&self, number: usize, text: &str) -> Result<Vec<serde_json::Value>> {
        number
            .checked_sub(1)
            .and_then(|at| self.sets.get(at))
            .map(|set| set.rows.clone())
            .ok_or_else(|| AppError::new("agent.unclear_reference").with("reference", text))
    }
}

/// Each string of a write's input, with what the build says of the field it is
/// in. `path` is where `value` stands: a list stands where its field does, so a
/// field of each row is `rows.field`, and what stands under a key spelled with
/// a dot is nowhere the build knows (`None`). A key that no field is called by
/// may be a record's id itself, so it is visited too and kept as it is.
fn each_string(
    registry: &Registry,
    def: &ActionDef,
    path: Option<&str>,
    value: &mut serde_json::Value,
    visit: &mut dyn FnMut(Holds, &mut String),
) {
    use serde_json::Value;
    match value {
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| each_string(registry, def, path, item, visit)),
        Value::Object(fields) => fields.iter_mut().for_each(|(key, field)| {
            let path = match path {
                _ if key.contains('.') => None,
                Some("") => Some(key.clone()),
                Some(rows) => Some(format!("{rows}.{key}")),
                None => None,
            };
            visit(Holds::Unsaid, &mut key.clone());
            each_string(registry, def, path.as_deref(), field, visit);
        }),
        Value::String(text) => {
            let holds = match path {
                Some(path) => registry.field_holds(def.name, path),
                None => Holds::Unsaid,
            };
            visit(holds, text);
        }
        _ => {}
    }
}

/// `@n<number>` or `@<tag>.<n>`, and nothing else: a record, not a pattern
/// and not a result set.
pub(crate) fn is_record_reference(text: &str) -> bool {
    tagged(text, 'n').is_some() || reference(text).is_some()
}

/// `@<tag>.<n>`, and nothing else in the text: the run's tag and the number.
pub(super) fn reference(text: &str) -> Option<(&str, usize)> {
    let (run, digits) = text.strip_prefix('@')?.split_once('.')?;
    let plain = |part: &str, most: usize| {
        !part.is_empty()
            && part.len() <= most
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    if !plain(run, TAG) || run.len() != TAG || !plain(digits, 4) {
        return None;
    }
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((run, digits.parse().ok()?))
}

/// `@n<number>` or `@p<number>`, and nothing else in the text.
fn tagged(text: &str, prefix: char) -> Option<usize> {
    let digits = text.strip_prefix('@')?.strip_prefix(prefix)?;
    if digits.is_empty() || digits.len() > 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}
