//! Group a list the person may already read (spec 178).
//!
//! The rows come from that list's own action, paged, so a count is of the
//! list and not of the page on the screen, and the permission of the list
//! still applies. A field name is only a key of the JSON row: nothing here
//! is put into a query.

use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::page::MAX_LIMIT;
use crate::registry::{self, ActionDef, ActionKind};
use crate::report::defused;

/// How many pages of the largest page one grouping will read. Past that the
/// answer says it is partial, rather than reading a whole year into memory.
const PAGES: usize = 10;

/// What a grouping is asked for.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GroupAsk {
    pub action: String,
    #[serde(default)]
    pub input: Value,
    pub by: Vec<String>,
    #[serde(default)]
    pub money: Vec<String>,
}

/// What a pivot is asked for. One measure: `count`, or `sum:` and a field.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PivotAsk {
    pub action: String,
    #[serde(default)]
    pub input: Value,
    pub row: String,
    pub column: String,
    pub measure: String,
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "views.group",
            permission: "views.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Group a list by one or two fields, with a count and sums of money in kuruş",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { group(&ctx, crate::wire::read(input)?).await })
            },
        },
        ActionDef {
            name: "views.pivot",
            permission: "views.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Pivot a list into rows, columns and one measure, and export it as CSV",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { pivot(&ctx, crate::wire::read(input)?).await })
            },
        },
    ]
}

/// Read the named list and fold it. The list's own permission is checked
/// again by the call, and this action refuses to call itself.
pub async fn group(ctx: &Ctx, ask: GroupAsk) -> Result<Value> {
    let registry = registry::calling().ok_or_else(|| AppError::internal("views.not_a_list"))?;
    list_action(&registry, &ask.action)?;
    fields_ok(&ask.by, 1, 2)?;
    fields_ok(&ask.money, 0, 8)?;
    let (rows, partial) = read_rows(ctx, &registry, &ask.action, ask.input).await?;
    Ok(serde_json::json!({
        "groups": fold(&rows, &ask.by, &ask.money, crate::money::own_places(ctx).await?)?,
        "partial": partial,
    }))
}

/// Read the named list and fold it into one measure on two axes. The CSV is
/// the same table, so an export is not a second read and not a second permission.
pub async fn pivot(ctx: &Ctx, ask: PivotAsk) -> Result<Value> {
    let registry = registry::calling().ok_or_else(|| AppError::internal("views.not_a_list"))?;
    list_action(&registry, &ask.action)?;
    if !field_name(&ask.row) {
        return Err(AppError::new("views.bad_field").on_field("row"));
    }
    if !field_name(&ask.column) {
        return Err(AppError::new("views.bad_field").on_field("column"));
    }
    if !measure_ok(&ask.measure) {
        return Err(AppError::new("views.bad_field").on_field("measure"));
    }
    let (rows, partial) = read_rows(ctx, &registry, &ask.action, ask.input).await?;
    let places = crate::money::own_places(ctx).await?;
    let mut table = pivot_of(&rows, &ask.row, &ask.column, &ask.measure, places)?;
    if let Some(object) = table.as_object_mut() {
        object.insert("partial".into(), Value::Bool(partial));
    }
    Ok(table)
}

pub(crate) fn list_action(registry: &registry::Registry, action: &str) -> Result<()> {
    if action == "views.group"
        || action == "views.pivot"
        || registry
            .get(action)
            .is_ok_and(|found| found.kind != ActionKind::Read)
        || registry.get(action).is_err()
    {
        Err(AppError::new("views.not_a_list").with("action", action))
    } else {
        Ok(())
    }
}

pub(crate) async fn read_rows(
    ctx: &Ctx,
    registry: &registry::Registry,
    action: &str,
    input: Value,
) -> Result<(Vec<Value>, bool)> {
    let mut input = match input {
        Value::Object(map) => map,
        Value::Null => Map::new(),
        _ => return Err(AppError::new("views.bad_field").on_field("input")),
    };
    input.insert("limit".into(), Value::from(MAX_LIMIT));
    input.remove("cursor");
    let mut rows = Vec::new();
    let mut partial = false;
    for page in 0..PAGES {
        let result = registry
            .call(ctx, action, Value::Object(input.clone()))
            .await?;
        let Some(page_rows) = result.get("rows").and_then(Value::as_array) else {
            return Err(AppError::new("views.not_a_list").with("action", action));
        };
        rows.extend(page_rows.iter().cloned());
        match result.get("nextCursor").filter(|cursor| !cursor.is_null()) {
            Some(_) if page + 1 == PAGES => partial = true,
            Some(cursor) => {
                input.insert("cursor".into(), cursor.clone());
            }
            None => break,
        }
    }
    Ok((rows, partial))
}

fn measure_ok(measure: &str) -> bool {
    measure == "count" || measure.strip_prefix("sum:").is_some_and(field_name)
}

/// One group's key, how many rows, and each money field as whole minor units
/// at `places`.
pub fn fold(rows: &[Value], by: &[String], money: &[String], places: u32) -> Result<Vec<Value>> {
    let mut grouped: BTreeMap<Vec<String>, (i64, Vec<i64>)> = BTreeMap::new();
    for row in rows {
        let key = by
            .iter()
            .map(|field| text_at(row, field))
            .collect::<Vec<_>>();
        let entry = grouped
            .entry(key)
            .or_insert_with(|| (0, vec![0; money.len()]));
        entry.0 = entry
            .0
            .checked_add(1)
            .ok_or_else(|| AppError::new("views.bad_amount"))?;
        for (at, field) in money.iter().enumerate() {
            let add = kurus_of(row.get(field).unwrap_or(&Value::Null), places)?;
            entry.1[at] = entry.1[at]
                .checked_add(add)
                .ok_or_else(|| AppError::new("views.bad_amount"))?;
        }
    }
    Ok(grouped
        .into_iter()
        .map(|(key, (count, sums))| {
            let mut money_sums = Map::new();
            for (field, sum) in money.iter().zip(sums) {
                money_sums.insert(field.clone(), Value::String(sum.to_string()));
            }
            serde_json::json!({ "values": key, "count": count, "sums": money_sums })
        })
        .collect())
}

/// Rows by columns, one measure. A count is how many rows. A sum is whole
/// minor units at `places`. Missing pairs are zero. Keys are ordered, and a blank key is `""`.
pub fn pivot_of(
    rows: &[Value],
    row: &str,
    column: &str,
    measure: &str,
    places: u32,
) -> Result<Value> {
    let sum_field = match measure {
        "count" => None,
        other => {
            let Some(field) = other.strip_prefix("sum:") else {
                return Err(AppError::new("views.bad_field").on_field("measure"));
            };
            if !field_name(field) {
                return Err(AppError::new("views.bad_field").on_field("measure"));
            }
            Some(field)
        }
    };
    let mut totals: BTreeMap<(String, String), i64> = BTreeMap::new();
    let mut row_keys = BTreeSet::new();
    let mut column_keys = BTreeSet::new();
    for record in rows {
        let row_key = text_at(record, row);
        let column_key = text_at(record, column);
        row_keys.insert(row_key.clone());
        column_keys.insert(column_key.clone());
        let add = match sum_field {
            None => 1,
            Some(field) => kurus_of(record.get(field).unwrap_or(&Value::Null), places)?,
        };
        let entry = totals.entry((row_key, column_key)).or_insert(0);
        *entry = entry
            .checked_add(add)
            .ok_or_else(|| AppError::new("views.bad_amount"))?;
    }
    let row_list: Vec<String> = row_keys.into_iter().collect();
    let column_list: Vec<String> = column_keys.into_iter().collect();
    let cells: Vec<Vec<String>> = row_list
        .iter()
        .map(|row_key| {
            column_list
                .iter()
                .map(|column_key| {
                    totals
                        .get(&(row_key.clone(), column_key.clone()))
                        .copied()
                        .unwrap_or(0)
                        .to_string()
                })
                .collect()
        })
        .collect();
    let csv = csv_of(&row_list, &column_list, &cells)?;
    Ok(serde_json::json!({
        "rows": row_list,
        "columns": column_list,
        "cells": cells,
        "measure": measure,
        "csv": csv,
    }))
}

fn bad_output<E>(_: E) -> AppError {
    AppError::internal("action.bad_output")
}

fn csv_of(rows: &[String], columns: &[String], cells: &[Vec<String>]) -> Result<String> {
    let mut writer = csv::WriterBuilder::new().from_writer(Vec::new());
    let mut header = Vec::with_capacity(columns.len() + 1);
    header.push(String::new());
    header.extend(columns.iter().map(|column| defused(column)));
    writer.write_record(&header).map_err(bad_output)?;
    for (row, line) in rows.iter().zip(cells) {
        let mut record = Vec::with_capacity(line.len() + 1);
        record.push(defused(row));
        record.extend(line.iter().map(|cell| defused(cell)));
        writer.write_record(&record).map_err(bad_output)?;
    }
    writer.flush().map_err(bad_output)?;
    let bytes = writer.into_inner().map_err(bad_output)?;
    String::from_utf8(bytes).map_err(bad_output)
}

fn text_at(row: &Value, field: &str) -> String {
    match row.get(field) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(other) => other.to_string(),
    }
}

/// A decimal string as whole minor units at `places`, half up. A JSON float is
/// refused: an amount is never one.
pub fn kurus_of(value: &Value, places: u32) -> Result<i64> {
    if value.is_null() {
        return Ok(0);
    }
    let decimal = match value {
        Value::String(text) if text.trim().is_empty() => return Ok(0),
        Value::String(text) => Decimal::from_str(text.trim())
            .map_err(|_| AppError::new("views.bad_amount").on_field("money"))?,
        Value::Number(number) => {
            let Some(whole) = number.as_i64() else {
                return Err(AppError::new("views.bad_amount").on_field("money"));
            };
            Decimal::from(whole)
        }
        _ => return Err(AppError::new("views.bad_amount").on_field("money")),
    };
    let rounded = decimal.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    10_i64
        .checked_pow(places)
        .and_then(|scale| rounded.checked_mul(Decimal::from(scale)))
        .and_then(|minor| minor.to_i64())
        .ok_or_else(|| AppError::new("views.bad_amount").on_field("money"))
}

pub fn fields_ok(names: &[String], least: usize, most: usize) -> Result<()> {
    if names.len() > most {
        return Err(AppError::new("views.too_many").on_field("by"));
    }
    if names.len() < least || names.iter().any(|name| !field_name(name)) {
        return Err(AppError::new("views.bad_field").on_field("by"));
    }
    Ok(())
}

/// A key of a JSON row: letters, digits, an underscore. Never a query.
pub fn field_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && name.len() <= 41
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
