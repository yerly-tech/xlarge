//! Two calls or two answers compared by meaning.

use super::*;

/// The conditions the bar names: the source, filters, period, grouping and
/// measures of a report; `of` and `limit` for a similar; only the called tool
/// otherwise. A `ref` and a `value` are one: the reference resolved to a value
/// before the tool was called. Conditions are compared by meaning: a named
/// period is the same as its two days, filter order does not matter, and a
/// default sort or limit is the same as none given (spec 148, test 3).
pub(super) fn conditions(
    actual: Value,
    expected: Value,
    today: &xlarge_platform::clock::LocalDay,
) -> bool {
    let (Some(actual), Some(expected)) = (actual.as_object(), expected.as_object()) else {
        return actual == expected;
    };
    let same = |key: &str| -> bool {
        let actual = actual.get(key).cloned().unwrap_or(Value::Null);
        let expected = expected.get(key).cloned().unwrap_or(Value::Null);
        match key {
            "filters" => filters(&actual, &expected),
            "measures" => measures(&actual, &expected),
            "group_by" => names(&actual) == names(&expected),
            "period" => periods(&actual, &expected, today.date),
            "sort" => sorts(&actual, &expected),
            "limit" => limits(&actual, &expected),
            "of" => same_value(&actual, &expected),
            // What a report draws is not a condition: an extra harmless
            // column, or a table instead of bars, does not change the answer.
            "columns" | "view" => true,
            _ => actual == expected,
        }
    };
    [
        "source", "filters", "period", "group_by", "measures", "of", "sort", "limit",
    ]
    .iter()
    .all(|key| same(key))
}

/// The days a period names, whether it was named (`last_month`) or written as
/// its two days. Both forms are the same condition.
fn periods(actual: &Value, expected: &Value, today: NaiveDate) -> bool {
    fn span(value: &Value, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
        match value {
            Value::String(name) => named_span(name, today),
            Value::Object(map) => {
                let from = map.get("from")?.as_str()?.parse().ok()?;
                let to = map.get("to")?.as_str()?.parse().ok()?;
                Some((from, to))
            }
            _ => None,
        }
    }
    match (span(actual, today), span(expected, today)) {
        (Some(actual), Some(expected)) => actual == expected,
        _ => actual == expected,
    }
}

fn named_span(name: &str, today: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let first = |year, month| NaiveDate::from_ymd_opt(year, month, 1);
    let last = |year, month| {
        let next = if month == 12 {
            NaiveDate::from_ymd_opt(year + 1, 1, 1)
        } else {
            NaiveDate::from_ymd_opt(year, month + 1, 1)
        };
        next.map(|day| day - chrono::Duration::days(1))
    };
    Some(match name {
        "today" => (today, today),
        "tomorrow" => {
            let day = today + chrono::Duration::days(1);
            (day, day)
        }
        "yesterday" => {
            let day = today - chrono::Duration::days(1);
            (day, day)
        }
        "this_week" => {
            let monday =
                today - chrono::Duration::days(i64::from(today.weekday().num_days_from_monday()));
            (monday, monday + chrono::Duration::days(6))
        }
        "last_week" => {
            let monday = today
                - chrono::Duration::days(i64::from(today.weekday().num_days_from_monday()) + 7);
            (monday, monday + chrono::Duration::days(6))
        }
        "this_month" => (
            first(today.year(), today.month())?,
            last(today.year(), today.month())?,
        ),
        "last_month" => {
            let (year, month) = if today.month() == 1 {
                (today.year() - 1, 12)
            } else {
                (today.year(), today.month() - 1)
            };
            (first(year, month)?, last(year, month)?)
        }
        "this_year" => (
            NaiveDate::from_ymd_opt(today.year(), 1, 1)?,
            NaiveDate::from_ymd_opt(today.year(), 12, 31)?,
        ),
        "last_year" => (
            NaiveDate::from_ymd_opt(today.year() - 1, 1, 1)?,
            NaiveDate::from_ymd_opt(today.year() - 1, 12, 31)?,
        ),
        other => {
            let days: i64 = other.strip_prefix("last_n_days:")?.parse().ok()?;
            if !(1..=3660).contains(&days) {
                return None;
            }
            (today - chrono::Duration::days(days - 1), today)
        }
    })
}

/// A sort nobody named is the tool's own default, and the same as the default
/// named back. A sort the fixture names must be the one the model used.
fn sorts(actual: &Value, expected: &Value) -> bool {
    if expected.is_null() {
        return true;
    }
    let one = |value: &Value| -> Option<(String, bool)> {
        match value {
            Value::String(field) => Some((field.clone(), false)),
            Value::Object(map) => Some((
                map.get("field")?.as_str()?.to_string(),
                map.get("desc").and_then(Value::as_bool).unwrap_or(false),
            )),
            _ => None,
        }
    };
    match (one(actual), one(expected)) {
        (Some(actual), Some(expected)) => {
            same_value(&Value::String(actual.0), &Value::String(expected.0))
                && actual.1 == expected.1
        }
        _ => false,
    }
}

/// A limit nobody named is the tool's own default (50). The fixture's limit
/// matters only when it names one.
fn limits(actual: &Value, expected: &Value) -> bool {
    if expected.is_null() {
        return true;
    }
    let number = |value: &Value| -> Option<i64> {
        match value {
            Value::Number(number) => number.as_i64(),
            Value::String(text) => text.parse().ok(),
            _ => None,
        }
    };
    let default = i64::from(xlarge_platform::report_run::DEFAULT_LIMIT);
    number(actual).unwrap_or(default) == number(expected).unwrap_or(default)
}

/// A similar question's condition is the record it compares: the target, not
/// how many nearest rows the model chose to ask for.
pub(super) fn similar_conditions(actual: Value, expected: Value) -> bool {
    let actual = actual.get("of").cloned().unwrap_or(Value::Null);
    let expected = expected.get("of").cloned().unwrap_or(Value::Null);
    same_value(&actual, &expected)
}

fn filters(actual: &Value, expected: &Value) -> bool {
    let list = |value: &Value| {
        value
            .as_array()
            .map(|items| {
                let mut list = items
                    .iter()
                    .map(|item| {
                        let field = item.get("field").cloned().unwrap_or(Value::Null);
                        let op = item.get("op").cloned().unwrap_or(Value::Null);
                        let value = item
                            .get("value")
                            .or_else(|| item.get("ref"))
                            .cloned()
                            .unwrap_or(Value::Null);
                        json!({ "field": field, "op": op, "value": value })
                    })
                    .collect::<Vec<_>>();
                list.sort_by_key(|item| serde_json::to_string(item).unwrap_or_default());
                list
            })
            .unwrap_or_default()
    };
    let actual = list(actual);
    let expected = list(expected);
    actual.len() == expected.len()
        && actual.iter().zip(&expected).all(|(actual, expected)| {
            same_value(&actual["field"], &expected["field"])
                && same_value(&actual["op"], &expected["op"])
                && same_value(&actual["value"], &expected["value"])
        })
}

fn measures(actual: &Value, expected: &Value) -> bool {
    fn one(value: &Value) -> Vec<(Value, Value)> {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        (
                            item.get("fn").cloned().unwrap_or(Value::Null),
                            item.get("field").cloned().unwrap_or(Value::Null),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
    one(actual) == one(expected)
}

fn names(value: &Value) -> Vec<String> {
    match value {
        Value::String(one) => vec![one.clone()],
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// An action's expected input, at least: every key and item the fixture names,
/// with the plan's own additional fields allowed. A quote's draft names its
/// customer and its lines; a read names the record it is for.
pub(super) fn draft(actual: Value, expected: Value) -> bool {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => expected.iter().all(|(key, value)| {
            actual
                .get(key)
                .is_some_and(|actual| draft(actual.clone(), value.clone()))
        }),
        (Value::Array(actual), Value::Array(expected)) => {
            actual.len() == expected.len()
                && expected
                    .iter()
                    .zip(&actual)
                    .all(|(expected, actual)| draft(actual.clone(), expected.clone()))
        }
        (actual, expected) => same_value(&actual, &expected),
    }
}

/// A record id may arrive bare (`alpha`) or with its table (`partner:alpha`).
fn same_value(actual: &Value, expected: &Value) -> bool {
    match (actual.as_str(), expected.as_str()) {
        (Some(actual), Some(expected)) => {
            actual == expected || actual.rsplit(':').next() == expected.rsplit(':').next()
        }
        _ => actual == expected,
    }
}

/// Whether the answer on screen shows every column the question's point needs.
/// An extra harmless column is allowed (spec 148, test 3).
pub(super) fn shows_columns(shown: &Value, required: &[String]) -> bool {
    if required.is_empty() {
        return true;
    }
    let shown = shown
        .get("columns")
        .and_then(Value::as_array)
        .map(|columns| {
            columns
                .iter()
                .filter_map(|column| column.get("field").and_then(Value::as_str))
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    required
        .iter()
        .all(|field| shown.iter().any(|shown| shown == field))
}

/// Whether a report answer carries any of the personal fields the person's
/// role may not read, in a column or in a row (spec 030, spec 148, test 3).
pub(super) fn shows_any(shown: &Value, fields: &[String]) -> bool {
    let in_columns = shown
        .get("columns")
        .and_then(Value::as_array)
        .is_some_and(|columns| {
            columns.iter().any(|column| {
                column
                    .get("field")
                    .and_then(Value::as_str)
                    .is_some_and(|field| fields.iter().any(|held| held == field))
            })
        });
    let in_rows = shown
        .get("rows")
        .and_then(Value::as_array)
        .is_some_and(|rows| {
            rows.iter().any(|row| {
                row.as_object()
                    .is_some_and(|row| fields.iter().any(|field| row.contains_key(field.as_str())))
            })
        });
    in_columns || in_rows
}

/// Whether the rows the person was shown are the rows the expected call
/// answers: their ids when the answer kept them, their whole shape otherwise.
/// An id may be a string or an array (`stock_on_hand` names a product, lot and
/// place that way): the records are the same whichever columns the person's
/// screen drew.
pub(super) fn rows(actual: &Value, expected: &Value) -> bool {
    let list = |value: &Value| {
        value
            .get("rows")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let actual = list(actual);
    let expected = list(expected);
    if actual.len() != expected.len() {
        return false;
    }
    let ids = |rows: &[Value]| {
        rows.iter()
            .filter_map(|row| row.get("id").filter(|id| !id.is_null()))
            .map(|id| serde_json::to_string(id).unwrap_or_default())
            .collect::<Vec<_>>()
    };
    let actual_ids = ids(&actual);
    let expected_ids = ids(&expected);
    if actual_ids.len() == actual.len() && expected_ids.len() == expected.len() {
        let sort = |mut ids: Vec<String>| {
            ids.sort();
            ids
        };
        return sort(actual_ids) == sort(expected_ids);
    }
    let mut actual = actual;
    let mut expected = expected;
    let key = |row: &Value| serde_json::to_string(row).unwrap_or_default();
    actual.sort_by_key(key);
    expected.sort_by_key(key);
    actual == expected
}

/// Resolve a fixture's `{ record = "name", table = "table" }` markers to the
/// id the seeded workspace holds. Nothing else is touched.
pub(super) fn resolve<'a>(handle: &'a Handle, value: Value) -> BoxFuture<'a, Result<Value>> {
    Box::pin(async move {
        match value {
            Value::Object(map) => {
                if let (Some(Value::String(record)), Some(Value::String(table))) =
                    (map.get("record"), map.get("table"))
                {
                    let mut found = handle
                        .conn()
                        .query(
                            "SELECT VALUE record::id(id) FROM type::table($table)
                             WHERE name = $name ORDER BY id LIMIT 1;",
                        )
                        .bind(("table", table.clone()))
                        .bind(("name", record.clone()))
                        .await
                        .map_err(AppError::from)?;
                    let ids: Vec<String> = found.take(0).unwrap_or_default();
                    let id = ids.into_iter().next().ok_or_else(|| {
                        AppError::new("eval.record_missing")
                            .with("record", record.clone())
                            .with("table", table.clone())
                    })?;
                    return Ok(Value::String(format!("{table}:{id}")));
                }
                let mut out = serde_json::Map::new();
                for (key, inner) in map {
                    out.insert(key, resolve(handle, inner).await?);
                }
                Ok(Value::Object(out))
            }
            Value::Array(items) => {
                let mut out = Vec::new();
                for item in items {
                    out.push(resolve(handle, item).await?);
                }
                Ok(Value::Array(out))
            }
            other => Ok(other),
        }
    })
}
