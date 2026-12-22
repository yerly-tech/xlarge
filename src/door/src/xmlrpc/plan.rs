use xlarge_platform::error::Result;
use xlarge_platform::registry::Registry;

use super::codec::{Value, to_json};
use super::errors::{call_error, unknown};

pub(super) struct Plan {
    pub(super) calls: Vec<(String, serde_json::Value)>,
    /// More than one write or unlink answers `true` once they have all landed.
    pub(super) many_are_true: bool,
}
fn model_name(model: &str) -> Result<()> {
    let ok = !model.is_empty()
        && model.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        });
    if ok {
        Ok(())
    } else {
        Err(call_error().with("model", model))
    }
}

fn action(model: &str, verb: &str) -> String {
    format!("{model}.{verb}")
}

fn text_of(value: &Value) -> Option<&str> {
    match value {
        Value::Str(text) => Some(text),
        _ => None,
    }
}

fn object_of(value: &Value) -> Result<serde_json::Map<String, serde_json::Value>> {
    let Value::Struct(members) = value else {
        return Err(call_error());
    };
    let mut map = serde_json::Map::new();
    for (key, item) in members {
        map.insert(key.clone(), to_json(item));
    }
    Ok(map)
}

/// A domain `[['name', 'ilike', 'ada']]` becomes the list's `query`. Anything
/// else is left for the action, which ignores a field it does not know.
fn query_of(domain: &Value) -> Option<String> {
    let Value::Array(clauses) = domain else {
        return None;
    };
    for clause in clauses {
        let Value::Array(parts) = clause else {
            continue;
        };
        if parts.len() != 3 {
            continue;
        }
        let (Some(field), Some(op), Some(word)) =
            (text_of(&parts[0]), text_of(&parts[1]), text_of(&parts[2]))
        else {
            continue;
        };
        let op = op.to_ascii_lowercase();
        if (field == "name" || field == "query") && (op == "ilike" || op == "=" || op == "==") {
            return Some(word.to_string());
        }
    }
    None
}

fn one_id(value: &Value) -> Result<String> {
    match value {
        Value::Str(text) if !text.is_empty() => Ok(text.clone()),
        Value::Int(number) => Ok(number.to_string()),
        _ => Err(call_error()),
    }
}

fn id_list(value: &Value) -> Result<Vec<String>> {
    match value {
        Value::Array(items) => items.iter().map(one_id).collect(),
        other => Ok(vec![one_id(other)?]),
    }
}

fn search_input(args: &[Value], kwargs: &Value) -> Result<serde_json::Value> {
    let mut map = object_of(kwargs)?;
    if let Some(first) = args.first() {
        match first {
            Value::Array(_) => {
                if let Some(query) = query_of(first) {
                    map.insert("query".into(), serde_json::Value::String(query));
                }
                map.insert("domain".into(), to_json(first));
            }
            Value::Struct(_) => {
                for (key, item) in object_of(first)? {
                    map.insert(key, item);
                }
            }
            _ => return Err(call_error()),
        }
    }
    Ok(serde_json::Value::Object(map))
}

fn records_of(args: &[Value], kwargs: &Value) -> Result<Vec<serde_json::Value>> {
    match args.first() {
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Err(call_error());
            }
            items
                .iter()
                .map(|item| Ok(serde_json::Value::Object(object_of(item)?)))
                .collect()
        }
        Some(Value::Struct(_)) => args
            .iter()
            .map(|item| Ok(serde_json::Value::Object(object_of(item)?)))
            .collect(),
        None => {
            let map = object_of(kwargs)?;
            if map.is_empty() {
                return Err(call_error());
            }
            Ok(vec![serde_json::Value::Object(map)])
        }
        Some(_) => Err(call_error()),
    }
}

fn per_id(
    model: &str,
    verb: &str,
    args: &[Value],
    kwargs: &Value,
) -> Result<Vec<(String, serde_json::Value)>> {
    let ids = match args.first() {
        Some(value) => id_list(value)?,
        None => return Err(call_error()),
    };
    if ids.is_empty() {
        return Err(call_error());
    }
    let mut vals = object_of(kwargs)?;
    if let Some(second) = args.get(1) {
        for (key, item) in object_of(second)? {
            vals.insert(key, item);
        }
    }
    let name = action(model, verb);
    Ok(ids
        .into_iter()
        .map(|id| {
            let mut one = vals.clone();
            one.insert("id".into(), serde_json::Value::String(id));
            (name.clone(), serde_json::Value::Object(one))
        })
        .collect())
}

fn unlink_verb(registry: &Registry, model: &str) -> Result<&'static str> {
    if registry.get(&action(model, "archive")).is_ok() {
        Ok("archive")
    } else {
        registry.get(&action(model, "delete"))?;
        Ok("delete")
    }
}

pub(super) fn plan(
    registry: &Registry,
    model: &str,
    method: &str,
    args: &[Value],
    kwargs: &Value,
) -> Result<Plan> {
    model_name(model)?;
    match method {
        "search_read" => Ok(Plan {
            calls: vec![(action(model, "list"), search_input(args, kwargs)?)],
            many_are_true: false,
        }),
        "read" => {
            let ids = match args.first() {
                Some(value) => id_list(value)?,
                None => return Err(call_error()),
            };
            if ids.is_empty() {
                return Err(call_error());
            }
            Ok(Plan {
                calls: ids
                    .into_iter()
                    .map(|id| (action(model, "get"), serde_json::json!({ "id": id })))
                    .collect(),
                many_are_true: false,
            })
        }
        "create" => {
            let records = records_of(args, kwargs)?;
            Ok(Plan {
                calls: records
                    .into_iter()
                    .map(|input| (action(model, "create"), input))
                    .collect(),
                many_are_true: false,
            })
        }
        "write" => Ok(Plan {
            calls: per_id(model, "update", args, kwargs)?,
            many_are_true: true,
        }),
        "unlink" => Ok(Plan {
            calls: per_id(model, unlink_verb(registry, model)?, args, kwargs)?,
            many_are_true: true,
        }),
        other => Err(unknown(other)),
    }
}
