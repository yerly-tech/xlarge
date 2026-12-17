use chrono::NaiveDate;
use serde_json::Value;

use crate::error::{AppError, Result};

pub(super) fn a_day(raw: &str) -> Result<String> {
    let raw = raw.trim();
    NaiveDate::parse_from_str(raw, "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("activities.not_a_day").on_field("dueOn"))
}

pub(super) fn plus_days(day: NaiveDate, days: i64) -> Result<String> {
    day.checked_add_signed(chrono::TimeDelta::days(days))
        .map(|next| next.format("%Y-%m-%d").to_string())
        .ok_or_else(|| AppError::new("activities.not_a_day").on_field("dueOn"))
}

pub(super) fn required_text(raw: &str, limit: usize, field: &str, empty: &str) -> Result<String> {
    let text = crate::wire::tidy(Some(raw.to_string())).unwrap_or_default();
    if text.is_empty() {
        return Err(AppError::new(empty).on_field(field));
    }
    if text.chars().count() > limit {
        let code = if field == "summary" {
            "activities.summary_too_long"
        } else {
            empty
        };
        return Err(AppError::new(code).on_field(field));
    }
    Ok(text)
}

pub(super) fn optional_text(
    raw: Option<String>,
    limit: usize,
    field: &str,
    too_long: &str,
) -> Result<Option<String>> {
    let Some(text) = crate::wire::tidy(raw) else {
        return Ok(None);
    };
    if text.chars().count() > limit {
        return Err(AppError::new(too_long).on_field(field));
    }
    Ok(Some(text))
}

pub(super) fn text_at(row: &Value, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.as_str().unwrap_or("").to_string(),
        None => String::new(),
    }
}

pub(super) fn optional_at(row: &Value, key: &str) -> Option<String> {
    match row.get(key) {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Null) | None => None,
        Some(other) => other
            .as_str()
            .map(str::to_string)
            .filter(|text| !text.is_empty()),
    }
}

pub(super) fn number_at(row: &Value, key: &str) -> i64 {
    row.get(key).and_then(Value::as_i64).unwrap_or(0)
}

pub(super) fn flag_at(row: &Value, key: &str) -> bool {
    row.get(key).and_then(Value::as_bool).unwrap_or(false)
}

pub(super) fn when_at(row: &Value, key: &str) -> Option<String> {
    match row.get(key)? {
        Value::Null => None,
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        other => other
            .get("datetime")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| other.as_str().map(str::to_string)),
    }
}

pub(super) fn record_id_at(row: &Value, key: &str) -> Option<String> {
    let value = row.get(key)?;
    let text = match value {
        Value::Null => return None,
        Value::String(text) => text.clone(),
        other => other
            .get("id")
            .or_else(|| other.get("tb"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    };
    let id = text.rsplit(':').next().unwrap_or("").trim();
    if id.is_empty() || id == "NONE" {
        None
    } else {
        Some(id.to_string())
    }
}
