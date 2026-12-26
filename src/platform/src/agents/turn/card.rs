//! What the person reads on the card of a prepared write (ADR 0033).
//!
//! The card is for the person who presses, not for the model: what they may
//! read is on it in full, a phone number and the words of a message included.
//! What the model is told, what is kept of its run and what is logged are made
//! elsewhere and stay masked. Where a part of the write cannot be put in front
//! of this person in words, the card says so and has no press.
//!
//! What the person confirms is what is stored. A field the build says holds a
//! record (`Registry::field_holds`) is shown by the record's name; every other
//! field is shown as it will be stored. An id in one is explained by the
//! record's name, apart from the value. The build does not say of every field
//! what it holds, so where nothing does, an id nobody can name has no press.
//! Nor has a record under any spelling but its id or `table:id`
//! (`ids::spelled`), in either.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::{MASKED, References, masked, waits};
use crate::context::Ctx;
use crate::entitlement::module_of;
use crate::error::{AppError, Result};
use crate::registry::{ActionDef, ActionKind, Holds, PERSONAL, Registry, redact};

/// A field of the write is not this person's to read.
const HIDDEN: &str = "agents.card_hidden";
/// The module's own read of the details was refused.
const UNREAD: &str = "agents.card_unread";
/// A field that holds a record names one this person can read no name of.
const UNNAMED: &str = "agents.card_unnamed";
/// A field that holds a record has something that is not one's id.
const UNRECOGNISED: &str = "agents.card_unrecognised";

/// The action has no field by this name: what is in it would be dropped.
const UNKNOWN_FIELD: &str = "agents.card_unknown_field";
/// Two names of the input are one field of the form: one value would be lost.
const TWICE: &str = "agents.card_field_twice";

/// What stands on the card in place of an id nobody could name.
pub(super) const NO_NAME: &str = "[unnamed]";

#[derive(Default)]
pub(super) struct Card {
    pub preview: BTreeMap<String, Value>,
    /// The call the press sends. It is the whole input, or a card with no
    /// press: what this person may not read is not sent to their browser.
    pub input: Value,
    pub blocked: Option<String>,
    /// The digest of what the module worked out (`crate::review`).
    pub shown: Option<String>,
}

/// The card of `def` called with `input`, read as the person: the lending
/// names what the model may ask for, and the model is told nothing of this.
pub(super) async fn prepare(
    registry: &Registry,
    person: &Ctx,
    def: &ActionDef,
    input: &Value,
    references: &mut References,
) -> Card {
    let module = module_of(def.name);
    let closed = registry
        .hidden_from(person, |read| module_of(read) == module)
        .await;
    let safe = masked(redact(input.clone()), &closed);
    let mut hidden = safe != *input || holds_a_mark(input);

    let worked = worked_out(registry, person, def, input).await;
    let unread = matches!(worked, Some(None));
    let (fields, shown) = worked.flatten().unwrap_or_default();
    hidden |= fields.values().any(|field| holds_a_mark(&field["value"]));

    // A field the module put in words needs no name looked up.
    let mut given = safe.clone();
    if let Value::Object(given) = &mut given {
        given.retain(|key, _| !fields.contains_key(key));
    }
    let (mut unnamed, mut unrecognised) = (false, false);
    for (id, holds) in references.ids_in(registry, def, given) {
        // Not tidied up here: the action may do that, and what it would then
        // write about is a record this card never named.
        if crate::ids::spelled(&id).is_none() {
            unrecognised |= holds.iter().any(|holds| *holds != Holds::Words);
            continue;
        }
        if references.named(&id).is_none() {
            let from = references.answered_by(&id);
            let of_this_run = from.is_some();
            match name_of(registry, person, &id, from).await {
                Some(name) => references.learn(&id, &name),
                // Shown as it was given: it is no record's id.
                None if holds.contains(&Holds::Record)
                    && !of_this_run
                    && !is_one(person, &id).await =>
                {
                    unrecognised = true;
                    continue;
                }
                None => references.cannot_name(&id),
            }
        }
        match references.named(&id) {
            // Somebody may be called by one of the marks below.
            Some(name) => hidden |= is_a_mark(name),
            None => unnamed |= holds.iter().any(|holds| *holds != Holds::Words),
        }
    }

    let input = safe.clone();
    let mut preview = references.preview(registry, def, safe);
    let mut unknown = false;
    for key in unknown_fields(registry, def, &input) {
        if let Some(field) = preview.get_mut(&key) {
            field["unknown"] = true.into();
            unknown = true;
        }
    }
    let mut twice = false;
    for key in given_twice(registry, def, &input) {
        if let Some(field) = preview.get_mut(&key) {
            field["unknown"] = false.into();
            field["twice"] = true.into();
            twice = true;
        }
    }
    preview.extend(fields);
    let blocked = [
        (hidden, HIDDEN),
        (unread, UNREAD),
        (twice, TWICE),
        (unknown, UNKNOWN_FIELD),
        (unrecognised, UNRECOGNISED),
        (unnamed, UNNAMED),
    ]
    .into_iter()
    .find_map(|(is, code)| is.then(|| code.to_string()));
    Card {
        preview,
        input,
        blocked,
        shown,
    }
}

/// Whether a value holds one of the marks that stand for something withheld.
/// A model shown `[masked]` may hand it back, and the write would save it. The
/// client puts each in words, so as somebody's text it would not be shown as it
/// is stored.
fn holds_a_mark(value: &Value) -> bool {
    match value {
        Value::String(text) => is_a_mark(text),
        Value::Array(items) => items.iter().any(holds_a_mark),
        Value::Object(fields) => fields.values().any(holds_a_mark),
        _ => false,
    }
}

fn is_a_mark(text: &str) -> bool {
    [MASKED, PERSONAL, "[redacted]", NO_NAME].contains(&text)
}

/// The input a model wrote, with each field under the name its form sends it.
/// A screen's file spells a field `street_number` and the browser sends
/// `streetNumber`, as every action reads it. Only a name a form of this write
/// has is put right, and only where no other name of the input is the same
/// field: what is left over is refused on the card (`given_twice`,
/// `unknown_fields`).
pub(super) fn as_its_form_sends(registry: &Registry, def: &ActionDef, input: Value) -> Value {
    renamed(registry, def, "", input)
}

fn renamed(registry: &Registry, def: &ActionDef, path: &str, value: Value) -> Value {
    match value {
        Value::Array(items) => items
            .into_iter()
            .map(|item| renamed(registry, def, path, item))
            .collect(),
        Value::Object(fields) => {
            let twice = same_field(&fields);
            fields
                .into_iter()
                .map(|(key, field)| {
                    let sent = crate::error::camel_case(&key);
                    let right = sent != key
                        && !twice.contains(&key)
                        && registry.knows_field(def.name, &under(path, &sent));
                    let key = if right { sent } else { key };
                    let field = renamed(registry, def, &under(path, &key), field);
                    (key, field)
                })
                .collect::<serde_json::Map<_, _>>()
                .into()
        }
        other => other,
    }
}

/// The names in one object that the browser would send as the same field.
fn same_field(fields: &serde_json::Map<String, Value>) -> BTreeSet<String> {
    let mut by_field: BTreeMap<String, Vec<&String>> = BTreeMap::new();
    for key in fields.keys() {
        by_field
            .entry(crate::error::camel_case(key))
            .or_default()
            .push(key);
    }
    by_field
        .into_values()
        .filter(|names| names.len() > 1)
        .flatten()
        .cloned()
        .collect()
}

/// The fields of the input that were given twice, under two names, by their
/// first name. Rows are looked into only where a form says what a row has, as
/// [`unknown_fields`] does.
fn given_twice(registry: &Registry, def: &ActionDef, input: &Value) -> BTreeSet<String> {
    let Value::Object(fields) = input else {
        return BTreeSet::new();
    };
    let mut twice = same_field(fields);
    for (key, value) in fields {
        let in_a_row = rows_of(value).iter().filter_map(Value::as_object);
        if registry.has_rows(def.name, key)
            && in_a_row.clone().any(|row| !same_field(row).is_empty())
        {
            twice.insert(key.clone());
        }
    }
    twice
}

fn rows_of(value: &Value) -> &[Value] {
    match value {
        Value::Array(items) => items,
        row => std::slice::from_ref(row),
    }
}

fn under(path: &str, key: &str) -> String {
    match path {
        "" => key.to_string(),
        rows => format!("{rows}.{key}"),
    }
}

/// The fields of the input this write cannot know, by their first name: spelled
/// with an underscore, as nothing an action reads is, and in no form. An action
/// drops such a field without a word. The registry has no list of what each
/// action reads, so a misspelled name without one is shown on the card and not
/// refused. A row is held to this only where a form says what a row has: any
/// other object may be data, keyed by whatever its owner called things.
fn unknown_fields(registry: &Registry, def: &ActionDef, input: &Value) -> Vec<String> {
    let unknown = |path: &str, key: &str| {
        key.contains('_') && !registry.knows_field(def.name, &under(path, key))
    };
    let Value::Object(fields) = input else {
        return Vec::new();
    };
    fields
        .iter()
        .filter(|(key, value)| {
            unknown("", key)
                || rows_of(value)
                    .iter()
                    .filter_map(Value::as_object)
                    .any(|row| {
                        registry.has_rows(def.name, key)
                            && row.keys().any(|column| unknown(key, column))
                    })
        })
        .map(|(key, _)| key.clone())
        .collect()
}

type Worked = (BTreeMap<String, Value>, Option<String>);

/// What the write's module works out for its card (`[[reviews]]`), and the
/// digest the press is held to. `None` when the module names no read,
/// `Some(None)` when the read was refused.
async fn worked_out(
    registry: &Registry,
    person: &Ctx,
    def: &ActionDef,
    input: &Value,
) -> Option<Option<Worked>> {
    let review = registry.review_of(def.name)?;
    let answer = match registry.call(person, &review.reads, input.clone()).await {
        Ok(answer) => answer,
        Err(err) => {
            tracing::debug!(
                action = def.name,
                code = err.code,
                "the details of a card could not be read"
            );
            return Some(None);
        }
    };
    let digest = crate::review::digest(&answer);
    let closed = registry
        .hidden_from(person, |read| read == review.reads)
        .await;
    let answer = redact(answer);
    let mut fields = BTreeMap::new();
    for shown in &review.fields {
        let value = if closed.contains(&shown.from) {
            MASKED.into()
        } else {
            answer[&shown.from].clone()
        };
        if value.is_null() {
            continue;
        }
        let mut field = serde_json::json!({ "value": value, "label": shown.label });
        if let Some(format) = &shown.format {
            field["format"] = format.clone().into();
        }
        if let Some(currency) = &shown.currency {
            field["currency"] = answer[currency].clone();
        }
        fields.insert(shown.field.clone(), field);
    }
    Some(Some((fields, Some(digest))))
}

/// The name of a record, read as this person through the product's own reads:
/// the one behind the record's screen, or the one that answered it in this
/// run (`from`). Nothing when no read this person may make names it.
pub(super) async fn name_of(
    registry: &Registry,
    person: &Ctx,
    id: &str,
    from: Option<&str>,
) -> Option<String> {
    let (table, bare) = match id.split_once(':') {
        Some((table, bare)) => (Some(table), bare),
        None => (None, id),
    };
    let mut tables = tables_of(person, bare).await.unwrap_or_default();
    if let Some(table) = table {
        tables.retain(|found| found == table);
    }
    let mut reads: Vec<(&str, &str)> = Vec::new();
    for table in &tables {
        let modules: BTreeSet<&str> = registry
            .subjects()
            .filter(|subject| subject.kind == table)
            .map(|subject| module_of(subject.action))
            .chain(from.map(module_of))
            .collect();
        let mut screens: Vec<_> = registry
            .screens()
            .filter(|screen| modules.contains(screen.module.as_str()))
            .filter_map(|screen| {
                let (read, about) = screen.record.as_ref()?;
                let (_, kind) = screen.id.split_once('.')?;
                let own = kind == table || format!("{}_{kind}", screen.module) == *table;
                Some((!own, read.as_str(), about.as_str()))
            })
            .collect();
        // The record's own screen first, then the module's others: a table
        // and its screen are not always named alike.
        screens.sort_unstable();
        reads.extend(screens.into_iter().map(|(_, read, about)| (read, about)));
    }
    reads.extend(from.map(|from| (from, "id")));
    for (read, about) in reads {
        if registry.get(read).ok()?.kind != ActionKind::Read {
            continue;
        }
        let mut input = serde_json::Map::new();
        input.insert(about.to_string(), bare.into());
        if let Ok(answer) = registry.call(person, read, Value::Object(input)).await
            && let Some(name) = named_in(&redact(answer), id, bare)
        {
            return Some(name);
        }
    }
    None
}

/// Whether an id nobody could name is one all the same: written as the server
/// writes it, and not under a table that is not the record's.
async fn is_one(person: &Ctx, id: &str) -> bool {
    let Some((Some(table), bare)) = crate::ids::spelled(id) else {
        return crate::ids::is_id(id);
    };
    let tables = tables_of(person, bare).await.unwrap_or_default();
    crate::ids::is_id(id) && (tables.is_empty() || tables.iter().any(|found| found == table))
}

/// The tables that hold a record with this id. One, but for a chance no id
/// the server draws has.
async fn tables_of(person: &Ctx, id: &str) -> Result<Vec<String>> {
    let mut found = person
        .handle()
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?;
    let info: Option<Value> = found.take(0).map_err(AppError::from)?;
    let tables: Vec<String> = info
        .as_ref()
        .and_then(|info| info["tables"].as_object())
        .map(|tables| tables.keys().cloned().collect())
        .unwrap_or_default();
    let mut found = person
        .handle()
        .conn()
        .query(
            "LET $rows = array::map($tables, |$table| type::record($table, $id));
             SELECT VALUE record::tb(id) FROM $rows WHERE record::exists(id);",
        )
        .bind(("tables", tables))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(1).map_err(AppError::from)
}

/// What the record with this id is called in an answer that holds it.
fn named_in(answer: &Value, id: &str, bare: &str) -> Option<String> {
    const NAMES: [&str; 8] = [
        "name",
        "title",
        "label",
        "code",
        "number",
        "reference",
        "subject",
        "description",
    ];
    match answer {
        Value::Object(fields) => {
            let is_it = fields
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|found| found == id || found == bare);
            if is_it
                && let Some(name) = NAMES
                    .iter()
                    .filter_map(|key| fields.get(*key)?.as_str())
                    .find(|name| !name.trim().is_empty())
            {
                return Some(name.to_string());
            }
            fields.values().find_map(|inner| named_in(inner, id, bare))
        }
        Value::Array(items) => items.iter().find_map(|item| named_in(item, id, bare)),
        _ => None,
    }
}

/// A fresh card for a step whose press was refused because what its module
/// works out had changed (`crate::review::MOVED`): the same write under the
/// same key, showing what it would write now. No model is asked and nothing
/// is written.
pub async fn review_again(registry: &Registry, ctx: &Ctx, input: Value) -> Result<Value> {
    #[derive(serde::Deserialize)]
    struct Again {
        key: String,
        action: String,
        input: Value,
    }
    let again: Again = crate::wire::read(input)?;
    if ctx.principal().kind != "person" {
        return Err(AppError::forbidden("agent.person_only"));
    }
    crate::once::check_review(ctx, &again.key)?;
    let def = registry.authorize(ctx, &again.action)?;
    if !waits(def) {
        return Err(AppError::conflict("agents.review_ended"));
    }
    let mut references = References::for_a_run();
    let card = prepare(registry, ctx, def, &again.input, &mut references).await;
    let mut fresh = serde_json::json!({ "preview": card.preview });
    match card.blocked {
        Some(code) => fresh["blocked"] = code.into(),
        None => {
            fresh["reviewKey"] = crate::once::showing(&again.key, card.shown.as_deref()).into();
        }
    }
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_named_where_its_own_id_is() {
        let answer = serde_json::json!({
            "id": "line", "description": "Soda", "quoteRef": [{ "id": "quote", "label": "Q-1" }],
        });
        let named = |id| named_in(&answer, id, id);
        assert_eq!(named("quote").as_deref(), Some("Q-1"));
        assert_eq!(named("line").as_deref(), Some("Soda"));
        assert_eq!(named("other"), None);
    }
}
