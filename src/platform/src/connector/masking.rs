//! What the agent is shown.

use crate::registry::{ActionDef, Registry};

/// One tool's answer as the agent is shown it, at the owner's level: masked,
/// every field a read policy guards, every field the action calls personal
/// and every field its module masks to an outside agent (spec 211 §6) reach
/// it as a mark, whoever's they are; whole, the answer. A field of a special
/// category (health, biometric, criminal) is a mark at both levels while its
/// category is closed, which today it always is. A secret reaches no agent at
/// either.
pub fn shown_to_the_agent(
    registry: &Registry,
    def: &ActionDef,
    level: crate::agents::Level,
    answer: serde_json::Value,
) -> serde_json::Value {
    let answer = crate::registry::redact(answer);
    let answer = match level {
        crate::agents::Level::Full => answer,
        _ => {
            let mut fields: Vec<String> = registry.guarded_fields(def.name);
            fields.extend(def.personal.iter().map(|field| field.to_string()));
            fields.extend(registry.masked_outside(def.name).iter().cloned());
            crate::agents::turn::masked(answer, &fields)
        }
    };
    let special: Vec<String> = registry
        .special_fields()
        .iter()
        .filter(|(_, category)| !crate::special::is_open(*category))
        .map(|(field, _)| field.clone())
        .collect();
    if special.is_empty() {
        answer
    } else {
        special_marked(answer, &special)
    }
}

/// The same answer with each of these fields, at any depth and however it is
/// spelled, a mark whatever it holds, nothing included: an outside agent is
/// not told whether an incident has an injury at all (spec 211 §6).
fn special_marked(value: serde_json::Value, fields: &[String]) -> serde_json::Value {
    let special = |key: &str| {
        let key = crate::registry::folded(key);
        fields
            .iter()
            .any(|field| crate::registry::folded(field) == key)
    };
    match value {
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .map(|(key, inner)| {
                    if special(&key) {
                        (
                            key,
                            serde_json::Value::String(crate::agents::turn::MASKED.into()),
                        )
                    } else {
                        (key, special_marked(inner, fields))
                    }
                })
                .collect(),
        ),
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .into_iter()
                .map(|item| special_marked(item, fields))
                .collect(),
        ),
        other => other,
    }
}
