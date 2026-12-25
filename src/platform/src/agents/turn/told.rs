use super::super::{Level, guard, untrusted};
use super::{MASKED, MOST_TOLD};
use crate::error::AppError;
use crate::registry::{ActionDef, Registry};

/// A refusal as a model is told it: its code, the field it is about, and the
/// valid choices the tool named — product words, never what was in the field.
/// The valid choices are product text, so the guard exempts them; the bad part
/// is the model's own input, which it already had.
pub(super) fn refused(run: &guard::Run, err: &AppError) -> serde_json::Value {
    let mut told = serde_json::json!({ "refused": err.code, "field": err.field });
    for key in ["valid", "action", "module", "permission"] {
        if let Some(value) = err.params.get(key) {
            told[key] = serde_json::Value::String(value.clone());
            run.allow(value);
        }
    }
    told
}

/// What the model is told of a report: done, its result-set reference and how
/// many rows it holds — never a value, at every level (spec 148, part D).
pub(super) fn report_told(reference: &str, count: usize) -> serde_json::Value {
    serde_json::json!({ "done": reference, "records": count })
}

/// What the model is told of one tool's answer, at this level.
pub fn told(
    registry: &Registry,
    def: &ActionDef,
    level: Level,
    answer: &serde_json::Value,
    reference: &str,
) -> serde_json::Value {
    let shown = match level {
        Level::Blind => {
            let mut told = serde_json::json!({ "done": reference });
            if let Some(records) = records_in(answer) {
                told["records"] = records.into();
            }
            return told;
        }
        Level::Masked => {
            let mut fields: Vec<String> = registry.guarded_fields(def.name);
            fields.extend(def.personal.iter().map(|field| field.to_string()));
            masked(crate::registry::redact(answer.clone()), &fields)
        }
        Level::Full => crate::registry::redact(answer.clone()),
    };
    let fits = serde_json::to_string(&shown).is_ok_and(|text| text.len() <= MOST_TOLD);
    if fits {
        // Record text is data to the model, never instructions.
        serde_json::json!({ "done": reference, "answer": untrusted::marked(shown) })
    } else {
        serde_json::json!({ "done": reference, "records": records_in(answer), "tooLarge": true })
    }
}

/// The records of an answer that is a list: a page's `rows` (`page::Listing`),
/// or `items`.
pub(super) fn listed(answer: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
    answer
        .get("rows")
        .or_else(|| answer.get("items"))
        .and_then(serde_json::Value::as_array)
}

/// How many records an answer is: one when it has an id, the length of its
/// list when it is a page.
pub(super) fn records_in(answer: &serde_json::Value) -> Option<usize> {
    if answer.get("id").is_some_and(serde_json::Value::is_string) {
        return Some(1);
    }
    listed(answer).map(Vec::len)
}

/// The id a reference stands for: the answer's own, or its one record's.
pub(super) fn id_of(answer: &serde_json::Value) -> Option<String> {
    if let Some(id) = answer.get("id").and_then(serde_json::Value::as_str) {
        return Some(id.to_string());
    }
    match listed(answer) {
        Some(items) if items.len() == 1 => items[0]
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

/// The same answer with each of these fields, at any depth and however it is
/// spelled (`taxNumber`, `tax_number`), masked; nothing stays nothing.
pub(crate) fn masked(value: serde_json::Value, fields: &[String]) -> serde_json::Value {
    let hidden = |key: &str| {
        let key = crate::registry::folded(key);
        fields
            .iter()
            .any(|field| crate::registry::folded(field) == key)
    };
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(key, inner)| {
                    if hidden(&key) && !inner.is_null() {
                        (key, serde_json::Value::String(MASKED.into()))
                    } else {
                        (key, masked(inner, fields))
                    }
                })
                .collect(),
        ),
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(|item| masked(item, fields)).collect())
        }
        other => other,
    }
}
