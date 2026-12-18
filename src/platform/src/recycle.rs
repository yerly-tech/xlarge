//! A rule that archives or deletes old rows (spec 178). Once a night every
//! enabled rule runs. A preview reads the same rows and writes nothing.
//! A table that holds a secret is refused. Exactly N days old is not older.
//! The write repeats the age check, and a company-tagged table repeats the
//! company wall, so a row that is no longer old or no longer theirs stays.
//! A rule names only a datetime field this table stores; one saved with any
//! other is switched off, not run. A row whose date is NONE is open, not old.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

/// The owner's: a rule can delete any ordinary table.
const OWNER: &str = "platform.admin";

const DAYS_MOST: i64 = 36_500;
const VALUE_MOST: usize = 200;
/// How many rows one pass of one rule touches. The next night takes the rest.
const PASS: &str = "1000";

/// One rule, as a screen reads it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub id: String,
    pub table: String,
    pub time_field: String,
    pub days: i64,
    pub filter_field: Option<String>,
    pub filter_value: Option<String>,
    pub mode: String,
    pub enabled: bool,
}

/// How many rows the night changed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub archived: i64,
    pub deleted: i64,
    /// Rules switched off because the field they name is no longer a stored
    /// datetime; the night leaves their rows alone and names each one.
    pub switched_off: Vec<String>,
}

/// What a screen sends to save a rule.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRule {
    #[serde(default)]
    pub id: Option<String>,
    pub table: String,
    pub time_field: String,
    pub days: i64,
    #[serde(default)]
    pub filter_field: Option<String>,
    #[serde(default)]
    pub filter_value: Option<String>,
    pub mode: String,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct OnlyId {
    id: String,
}

/// A table or a field name: a lowercase identifier, nothing a caller could
/// turn into a second statement.
fn word(raw: &str, field: &str) -> Result<String> {
    let name = raw.trim();
    let ok = (1..=41).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if !ok {
        let code = if field == "table" {
            "platform.recycle_bad_table"
        } else {
            "platform.recycle_bad_field"
        };
        return Err(AppError::new(code).on_field(field));
    }
    Ok(name.to_string())
}

fn kept_secret(table: &str) -> bool {
    crate::surql::PRIVATE.contains(&table) || crate::door::KEPT_OUT.contains(&table)
}

/// Whether the definition SurrealDB shows for a field is a plain datetime.
/// `option<datetime>`, a union and an array all hold NONE or not-a-datetime
/// somewhere, so they are not a clock a nightly rule may subtract days from.
fn plain_datetime(definition: &str) -> bool {
    let lower = definition.to_ascii_lowercase();
    let Some((_, after)) = lower.split_once(" type ") else {
        return false;
    };
    let Some(after) = after.trim_start().strip_prefix("datetime") else {
        return false;
    };
    let rest = after.trim_start();
    rest.is_empty()
        || rest.starts_with(";")
        || [
            "default",
            "value",
            "assert",
            "readonly",
            "reference",
            "comment",
            "permissions",
        ]
        .iter()
        .any(|modifier| rest.starts_with(modifier))
}

/// Whether this table really stores `time_field` as a datetime. A rule may
/// name only such a field: a missing one, a text one and an optional one all
/// leave a row whose date is NONE, and NONE orders before a datetime.
async fn field_is_datetime(handle: &Handle, table: &str, time_field: &str) -> Result<bool> {
    let mut database = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?;
    let database: Option<serde_json::Value> = database.take(0).map_err(AppError::from)?;
    let Some(database) = database else {
        return Ok(false);
    };
    if database
        .get("tables")
        .and_then(|tables| tables.get(table))
        .is_none()
    {
        return Ok(false);
    }
    let mut response = handle
        .conn()
        .query(format!("INFO FOR TABLE {table};"))
        .await
        .map_err(AppError::from)?;
    let shown: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let Some(definition) = shown
        .first()
        .and_then(|table| table.get("fields"))
        .and_then(|fields| fields.get(time_field))
        .and_then(|field| field.as_str())
    else {
        return Ok(false);
    };
    Ok(plain_datetime(definition))
}

fn clause(time_field: &str, filter_field: Option<&str>, archive: bool) -> Result<String> {
    let time_field = word(time_field, "timeField")?;
    // `<datetime>` so a cutoff that crossed JSON in a guarded write is still
    // a datetime. A native datetime bind is unchanged by the cast.
    let mut sql = format!(
        "WHERE {time_field} IS NOT NONE AND type::is_datetime({time_field}) AND {time_field} < <datetime>$cut"
    );
    if archive {
        sql.push_str(" AND archived != true");
    }
    if let Some(field) = filter_field {
        let field = word(field, "filterField")?;
        sql.push_str(&format!(" AND {field} = $equals"));
    }
    Ok(sql)
}

struct Checked {
    table: String,
    time_field: String,
    days: i64,
    filter_field: Option<String>,
    filter_value: Option<String>,
    mode: String,
    enabled: bool,
}

fn checked(input: &NewRule) -> Result<Checked> {
    let table = word(&input.table, "table")?;
    if kept_secret(&table) {
        return Err(AppError::new("platform.recycle_private").on_field("table"));
    }
    let time_field = word(&input.time_field, "timeField")?;
    if !(1..=DAYS_MOST).contains(&input.days) {
        return Err(AppError::new("platform.recycle_bad_days").on_field("days"));
    }
    if !matches!(input.mode.as_str(), "archive" | "delete") {
        return Err(AppError::new("platform.recycle_bad_mode").on_field("mode"));
    }
    let filter_field = match input.filter_field.as_deref().map(str::trim) {
        Some(field) if !field.is_empty() => Some(word(field, "filterField")?),
        _ => None,
    };
    let filter_value = match input.filter_value.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => {
            if value.chars().count() > VALUE_MOST {
                return Err(AppError::new("platform.recycle_bad_filter").on_field("filterValue"));
            }
            Some(value.to_string())
        }
        _ => None,
    };
    if filter_field.is_some() != filter_value.is_some() {
        return Err(AppError::new("platform.recycle_bad_filter").on_field("filterField"));
    }
    Ok(Checked {
        table,
        time_field,
        days: input.days,
        filter_field,
        filter_value,
        mode: input.mode.clone(),
        enabled: input.enabled.unwrap_or(true),
    })
}

/// Every rule.
pub async fn list(handle: &Handle) -> Result<Vec<Rule>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, table, time_field, days, filter_field,
                    filter_value, mode, enabled
             FROM recycle_rule ORDER BY table, id",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn one(handle: &Handle, id: &str) -> Result<Rule> {
    list(handle)
        .await?
        .into_iter()
        .find(|rule| rule.id == id)
        .ok_or_else(|| AppError::not_found("platform.recycle_no_such"))
}

/// Save a rule. A new one is made when no id is given.
pub async fn save(handle: &Handle, input: &NewRule) -> Result<Rule> {
    let checked = checked(input)?;
    if !field_is_datetime(handle, &checked.table, &checked.time_field).await? {
        return Err(AppError::new("platform.recycle_not_a_datetime").on_field("timeField"));
    }
    let id = match input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(id) => {
            if one(handle, id).await.is_err() {
                return Err(AppError::not_found("platform.recycle_no_such"));
            }
            id.to_string()
        }
        None => crate::ids::new_id(),
    };
    handle
        .guarded(
            "UPSERT type::record('recycle_rule', $id) SET
                 table = $table, time_field = $time_field, days = $days,
                 filter_field = $filter_field ?? NONE, filter_value = $filter_value ?? NONE,
                 mode = $mode, enabled = $enabled;",
        )
        .bind("id", id.clone())
        .bind("table", checked.table)
        .bind("time_field", checked.time_field)
        .bind("days", checked.days)
        .bind("filter_field", checked.filter_field)
        .bind("filter_value", checked.filter_value)
        .bind("mode", checked.mode)
        .bind("enabled", checked.enabled)
        .run()
        .await?;
    one(handle, &id).await
}

/// Remove a rule.
pub async fn remove(handle: &Handle, id: &str) -> Result<()> {
    let _rule = one(handle, id).await?;
    handle
        .guarded("DELETE type::record('recycle_rule', $id);")
        .bind("id", id.to_string())
        .run()
        .await?;
    Ok(())
}

fn cutoff(now: DateTime<Utc>, days: i64) -> Result<DateTime<Utc>> {
    now.checked_sub_signed(Duration::days(days))
        .ok_or_else(|| AppError::new("platform.recycle_bad_days").on_field("days"))
}

/// The company wall on a tagged table (spec 189). Empty for every other
/// table, so a rule on a shared list is unchanged.
fn company_wall(table: &str) -> &'static str {
    if crate::company::TAGGED.contains(&table) {
        crate::company::READ_AND
    } else {
        ""
    }
}

async fn matching(handle: &Handle, rule: &Rule, now: DateTime<Utc>) -> Result<Vec<String>> {
    let archive = rule.mode == "archive";
    let clause = clause(&rule.time_field, rule.filter_field.as_deref(), archive)?;
    let cut = cutoff(now, rule.days)?;
    let wall = company_wall(&rule.table);
    let mut request = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM type::table($table) {clause}{wall} ORDER BY id LIMIT {PASS}"
        ))
        .bind(("table", rule.table.clone()))
        .bind(("cut", cut))
        .bind(("equals", rule.filter_value.clone().unwrap_or_default()));
    if !wall.is_empty() {
        let (open, companies) = crate::company::bound(handle);
        request = request
            .bind(("xl_open", open))
            .bind(("xl_companies", companies));
    }
    let mut response = request.await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The rows a rule would change, and nothing is written.
pub async fn preview(handle: &Handle, id: &str, now: DateTime<Utc>) -> Result<Vec<String>> {
    let rule = one(handle, id).await?;
    if !field_is_datetime(handle, &rule.table, &rule.time_field).await? {
        return Err(AppError::new("platform.recycle_not_a_datetime").on_field("timeField"));
    }
    matching(handle, &rule, now).await
}

async fn apply_one(handle: &Handle, rule: &Rule, now: DateTime<Utc>) -> Result<i64> {
    let archive = rule.mode == "archive";
    let clause = clause(&rule.time_field, rule.filter_field.as_deref(), archive)?;
    let wall = company_wall(&rule.table);
    let cut = cutoff(now, rule.days)?;
    let equals = rule.filter_value.clone().unwrap_or_default();
    let ids = matching(handle, rule, now).await?;
    let count = i64::try_from(ids.len()).unwrap_or(i64::MAX);
    // The id was chosen by the read above. The write says the age again, and
    // the company again for a tagged table: a row whose date or company
    // moved since the read is not this rule's to change.
    let predicate = clause.trim_start_matches("WHERE");
    for id in ids {
        let sql = if archive {
            format!(
                "UPDATE type::table($table) SET archived = true \
                 WHERE id = type::record($table, $id) AND {predicate}{wall};"
            )
        } else {
            format!(
                "DELETE type::table($table) \
                 WHERE id = type::record($table, $id) AND {predicate}{wall};"
            )
        };
        let mut write = handle
            .guarded(sql)
            .bind("table", rule.table.clone())
            .bind("id", id)
            .bind("cut", cut)
            .bind("equals", equals.clone());
        if !wall.is_empty() {
            let (open, companies) = crate::company::bound(handle);
            write = write.bind("xl_open", open).bind("xl_companies", companies);
        }
        write.run().await?;
    }
    Ok(count)
}

async fn switch_off(handle: &Handle, id: &str) -> Result<()> {
    handle
        .guarded("UPDATE type::record($table, $id) SET enabled = false;")
        .bind("table", "recycle_rule")
        .bind("id", id.to_string())
        .run()
        .await?;
    Ok(())
}

/// Apply every enabled rule. A disabled rule is left for a preview.
pub async fn apply(handle: &Handle, now: DateTime<Utc>) -> Result<Outcome> {
    let mut archived = 0_i64;
    let mut deleted = 0_i64;
    let mut switched_off = Vec::new();
    for rule in list(handle).await? {
        if !rule.enabled {
            continue;
        }
        if !field_is_datetime(handle, &rule.table, &rule.time_field).await? {
            switch_off(handle, &rule.id).await?;
            tracing::warn!(
                rule = rule.id.as_str(),
                table = rule.table.as_str(),
                field = rule.time_field.as_str(),
                code = "platform.recycle_not_a_datetime",
                "a recycle rule names a field that is not a stored datetime, and is switched off"
            );
            switched_off.push(rule.id.clone());
            continue;
        }
        let count = apply_one(handle, &rule, now).await?;
        if rule.mode == "archive" {
            archived += count;
        } else {
            deleted += count;
        }
    }
    Ok(Outcome {
        archived,
        deleted,
        switched_off,
    })
}

pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    vec![
        ActionDef {
            name: "platform.recycle_rules",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The rules that archive or delete old rows",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(
                    async move { Ok(serde_json::json!({ "items": list(ctx.handle()).await? })) },
                )
            },
        },
        ActionDef {
            name: "platform.save_recycle",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save a rule that archives or deletes rows older than a number of days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: NewRule = crate::wire::read(input)?;
                    if let Some(id) = asked.id.as_deref()
                        && let Ok(before) = one(ctx.handle(), id).await
                    {
                        ctx.remember(&before);
                    }
                    serde_json::to_value(save(ctx.handle(), &asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "platform.remove_recycle",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Remove an archive or delete rule",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OnlyId = crate::wire::read(input)?;
                    if let Ok(before) = one(ctx.handle(), &asked.id).await {
                        ctx.remember(&before);
                    }
                    remove(ctx.handle(), &asked.id).await?;
                    Ok(serde_json::json!({ "id": asked.id }))
                })
            },
        },
        ActionDef {
            name: "platform.recycle_preview",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Which rows a rule would archive or delete, without changing them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OnlyId = crate::wire::read(input)?;
                    let ids = preview(ctx.handle(), &asked.id, ctx.now()).await?;
                    Ok(serde_json::json!({ "ids": ids, "count": ids.len() }))
                })
            },
        },
        ActionDef {
            name: "platform.recycle",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Archive or delete the rows every enabled rule says are old",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    serde_json::to_value(apply(ctx.handle(), ctx.now()).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
    ]
}
