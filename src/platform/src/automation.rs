//! A rule that runs an action when something happens (spec 178).
//!
//! When a record is created, a field changes to a value, a date field is
//! reached, or a schedule is due — and a filter matches — the rule's actions
//! run once: write a field, send a mail from a template, add an activity, or
//! call a webhook with a signed body. The run is the rule's owner's, so a
//! person who may not write the record does not write it by owning a rule.
//! A rule names only a table a module opened to rules, sees only the records
//! of its owner's companies, and writes a field only through the action that
//! owns it (`open`).
//! A rule's own writes do not trigger it again. The webhook secret is sealed
//! and is not on the rule.

use std::future::Future;
use std::pin::Pin;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use surrealdb::types::SurrealValue;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity;
use crate::registry::{Dispatched, Registry};

mod actions;
mod core;
mod input;
mod open;
mod rules;
mod run;
mod text;
mod waits;

pub use core::stand_in;
pub use open::OpenTable;
pub use rules::{definitions, list};
pub use run::{after_write, due};

use input::{check_when, optional_text, optional_word, prepare, tidy_name, when_of, word};
use run::{apply, filter_ok, writer};
use text::snake_to_camel;

#[cfg(test)]
use text::strip_cards;

/// How deep one write may chase another rule. Past this, the rest waits for
/// the next pass of `automation.due`.
const MAX_DEPTH: u32 = 8;

/// A run still `started` after this long did not finish. The next pass marks
/// it refused rather than leaving a success that never happened.
const INTERRUPT_AFTER_MINUTES: i64 = 15;

/// The largest record a waiting write may keep. A bigger one is not stored.
const WAIT_BYTES: usize = 100_000;

/// Card numbers are not in `registry::SECRETS`. Folded the same way, and
/// stripped here before a webhook body leaves.
const CARD_KEYS: &[&str] = &["card", "cardnumber", "cardno", "pan", "cvv", "cvc", "ccv"];

/// Tables this engine writes itself. Considering them would run a rule on its
/// own audit.
const SKIPPED: &[&str] = &[
    "audit",
    "automation_rule",
    "automation_action",
    "automation_run",
    "automation_secret",
    "automation_wait",
    "mail",
];

tokio::task_local! {
    /// The rules currently applying on this task. A rule in the list does not
    /// run again for a write it caused.
    static GUARD: Vec<String>;
    static DEPTH: u32;
}

/// What saving a rule sends. The owner is the caller of the action, never a
/// name in this body.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Put {
    pub name: String,
    pub model: String,
    pub when: String,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default, rename = "to")]
    pub to_value: Option<String>,
    #[serde(default)]
    pub filter_field: Option<String>,
    #[serde(default)]
    pub filter_equals: Option<String>,
    #[serde(default)]
    pub every_seconds: Option<i64>,
    #[serde(default)]
    pub at_hour: Option<i64>,
    pub actions: Vec<ActionIn>,
}

/// One action of a rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionIn {
    pub kind: String,
    #[serde(default)]
    pub field: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub address: Option<String>,
    /// A ready text to write the mail from (spec 178); its subject and body
    /// replace the two below, filled from the record.
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub activity_type: Option<String>,
    #[serde(default)]
    pub activity_summary: Option<String>,
    #[serde(default, rename = "url")]
    pub webhook_url: Option<String>,
    #[serde(default)]
    pub secret: Option<String>,
}

/// Turning a rule on or off, at the version the caller last read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SetRule {
    id: String,
    version: i64,
    enabled: bool,
}

/// Removing a rule, at the version the caller last read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RemoveRule {
    id: String,
    version: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    id: String,
    name: String,
    when: String,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct RuleRow {
    id: String,
    asked_before: Option<Vec<String>>,
    owner: String,
    model: String,
    trigger: String,
    field: Option<String>,
    to_value: Option<String>,
    filter_field: Option<String>,
    filter_equals: Option<String>,
    enabled: bool,
    next_at: Option<DateTime<Utc>>,
    every_seconds: Option<i64>,
    at_hour: Option<i64>,
    version: i64,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct ActionRow {
    id: String,
    kind: String,
    field: Option<String>,
    written: Option<String>,
    address: Option<String>,
    template: Option<String>,
    subject: Option<String>,
    body: Option<String>,
    activity_type: Option<String>,
    activity_summary: Option<String>,
    webhook_url: Option<String>,
}

/// An action as the one save transaction writes it. Absent options are left
/// out, so the database sees NONE rather than NULL.
#[derive(Clone, Serialize)]
struct StoredAction {
    id: String,
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    written: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    template: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    activity_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    activity_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    webhook_url: Option<String>,
    position: i64,
}

/// A sealed webhook secret. The plaintext never reaches the transaction.
#[derive(Clone, Serialize)]
struct StoredSecret {
    id: String,
    action: String,
    sealed: String,
    key: String,
}

struct Prepared {
    action: StoredAction,
    secret: Option<StoredSecret>,
}

/// Save a rule owned by `owner`. The action that people call sets `owner` to
/// the caller. A test may name somebody else, which is how a staff rule is
/// planted: staff may not call the action.
pub async fn save(registry: &Registry, ctx: &Ctx, owner: &str, input: Put) -> Result<Value> {
    let name = tidy_name(&input.name)?;
    let model = word(&input.model, "model")?;
    let table = registry
        .rule_table(&model)
        .ok_or_else(|| AppError::new("automation.bad_name").on_field("model"))?;
    let trigger = when_of(&input.when)?;
    let field = optional_word(input.field.clone(), "field")?;
    let filter_field = optional_word(input.filter_field.clone(), "filterField")?;
    let to_value = optional_text(input.to_value.clone(), 500, "to")?;
    let filter_equals = optional_text(input.filter_equals.clone(), 500, "filterEquals")?;
    check_when(trigger, field.as_deref(), to_value.as_deref(), &input)?;
    if input.actions.is_empty() {
        return Err(AppError::new("automation.needs_action").on_field("actions"));
    }
    let _owner = identity::get_by_id(ctx.handle(), owner).await?;
    // Every action is checked, and every secret sealed, before anything is
    // written. The write is then one transaction, so a refusal keeps nothing.
    let mut actions = Vec::with_capacity(input.actions.len());
    let mut secrets = Vec::new();
    for (position, action) in input.actions.iter().enumerate() {
        let prepared = prepare(action, position)?;
        let written = &prepared.action;
        if written.kind == "write"
            && written
                .field
                .as_deref()
                .and_then(|field| table.writer(field))
                .is_none()
        {
            return Err(AppError::new("automation.needs_field").on_field("field"));
        }
        if let Some(secret) = prepared.secret {
            secrets.push(secret);
        }
        actions.push(prepared.action);
    }
    let id = crate::ids::new_id();
    let next_at = (trigger == "schedule").then(|| ctx.now());
    // A missing option is left out of the statement. Binding it as JSON null
    // arrives as NULL, and an `option` field refuses that.
    let mut sets = vec![
        "name = $name",
        "owner = type::record('app_user', $owner)",
        "asked_before = $asked_before",
        "model = $model",
        "trigger = $trigger",
        "enabled = true",
        "version = 1",
    ];
    if field.is_some() {
        sets.push("field = $field");
    }
    if to_value.is_some() {
        sets.push("to_value = $to");
    }
    if filter_field.is_some() {
        sets.push("filter_field = $filter_field");
    }
    if filter_equals.is_some() {
        sets.push("filter_equals = $filter_equals");
    }
    if next_at.is_some() {
        sets.push("next_at = <datetime> $next");
    }
    if input.every_seconds.is_some() {
        sets.push("every_seconds = $every");
    }
    if input.at_hour.is_some() {
        sets.push("at_hour = $hour");
    }
    let body = format!(
        "CREATE type::record('automation_rule', $id) SET {sets};
         FOR $action IN $actions {{
             CREATE type::record('automation_action', $action.id) SET
                 rule = type::record('automation_rule', $id), kind = $action.kind,
                 field = $action.field ?? NONE, written = $action.written ?? NONE,
                 address = $action.address ?? NONE, template = $action.template ?? NONE,
                 subject = $action.subject ?? NONE, body = $action.body ?? NONE,
                 activity_type = $action.activity_type ?? NONE,
                 activity_summary = $action.activity_summary ?? NONE,
                 webhook_url = $action.webhook_url ?? NONE, position = $action.position;
         }};
         FOR $secret IN $secrets {{
             CREATE type::record('automation_secret', $secret.id) SET
                 action = $secret.action, sealed = $secret.sealed,
                 key_id = $secret.key, set_at = <datetime> $at;
         }};",
        sets = sets.join(", "),
    );
    let mut write = ctx
        .handle()
        .guarded(body)
        .bind("id", id.clone())
        .bind("name", name.clone())
        .bind("owner", owner.to_string())
        .bind("asked_before", ctx.askers())
        .bind("model", model)
        .bind("trigger", trigger)
        .bind("actions", &actions)
        .bind("secrets", &secrets)
        .bind("at", ctx.now().to_rfc3339());
    if let Some(field) = field {
        write = write.bind("field", field);
    }
    if let Some(to_value) = to_value {
        write = write.bind("to", to_value);
    }
    if let Some(filter_field) = filter_field {
        write = write.bind("filter_field", filter_field);
    }
    if let Some(filter_equals) = filter_equals {
        write = write.bind("filter_equals", filter_equals);
    }
    if let Some(next_at) = next_at {
        write = write.bind("next", next_at.to_rfc3339());
    }
    if let Some(every) = input.every_seconds {
        write = write.bind("every", every);
    }
    if let Some(hour) = input.at_hour {
        write = write.bind("hour", hour);
    }
    write.run().await?;
    serde_json::to_value(Saved {
        id,
        name,
        when: trigger.to_string(),
    })
    .map_err(|_| AppError::internal("action.bad_output"))
}

/// Change a field as the rule's author, through the action that owns it: its
/// rules, its hooks, its approvals and its own entry in the chain. Whether it
/// waits for an approval, and so has changed nothing yet.
async fn write_field(
    registry: &Registry,
    ctx: &Ctx,
    author: &Ctx,
    rule: &RuleRow,
    id: &str,
    action: &ActionRow,
) -> Result<bool> {
    let refused = || AppError::new("automation.needs_field").on_field("field");
    let owned_by = writer(registry, rule, action).ok_or_else(refused)?;
    let field = action.field.as_deref().ok_or_else(refused)?;
    let value = action
        .written
        .clone()
        .ok_or_else(|| AppError::new("automation.needs_value").on_field("value"))?;
    // Read again: an earlier action of this rule may have moved the version.
    let now = record_json(registry, ctx, &rule.owner, &rule.model, id)
        .await?
        .ok_or_else(|| AppError::forbidden("automation.outside_company"))?;
    let mut input = serde_json::json!({ "id": id, "version": now["version"] });
    input[snake_to_camel(field)] = Value::String(value);
    let did = called(registry, author, owned_by, input).await?;
    Ok(did.approval.is_some())
}

/// A call from inside the write that set the rule off. Its type is said, so
/// the compiler does not look for it inside itself. The person's write is made
/// whatever the rule's waits for, so this is `dispatch`.
fn called<'a>(
    registry: &'a Registry,
    author: &'a Ctx,
    action: &'a str,
    input: Value,
) -> Pin<Box<dyn Future<Output = Result<Dispatched>> + Send + 'a>> {
    Box::pin(registry.dispatch(author, action, input))
}

async fn date_due(
    registry: &Registry,
    ctx: &Ctx,
    rule: &RuleRow,
    today: &crate::clock::LocalDay,
) -> Result<i64> {
    let Some(field) = rule.field.as_deref() else {
        return Ok(0);
    };
    if word(field, "field").is_err() {
        return Ok(0);
    }
    let day = today.to_string();
    let since = today.starts_at();
    let until = today.ends_at();
    let table = rule.model.clone();
    let Some(open) = registry.rule_table(&table) else {
        return Ok(0);
    };
    // An activity has no predicate of its own: each is asked below.
    let wall = open.wall.as_deref().unwrap_or_default();
    let companies = identity::companies_of(ctx.handle(), &rule.owner).await?;
    #[derive(Deserialize, SurrealValue)]
    struct IdRow {
        id: String,
    }
    let mut ran = 0_i64;
    let mut after = String::new();
    loop {
        // A plain `YYYY-MM-DD` string is the day itself; a datetime is the
        // instant that day began and ended where the workspace is, never the
        // UTC prefix the instant happens to carry.
        let read = ctx
            .handle()
            .conn()
            .query(format!(
                "SELECT record::id(id) AS id FROM type::table($table)
                 WHERE (IF type::is_datetime({field}) THEN
                            {field} >= $since AND {field} < $until
                        ELSE {field} = $day END)
                   AND record::id(id) > $after{wall}
                 ORDER BY id LIMIT 200"
            ))
            .bind(("table", table.clone()))
            .bind(("day", day.clone()))
            .bind(("since", since))
            .bind(("until", until))
            .bind(("after", after.clone()))
            .bind(("xl_companies", companies.clone()))
            .await
            .and_then(|response| response.check());
        let mut response = match read {
            Ok(response) => response,
            Err(err) => {
                tracing::error!(rule = rule.id.as_str(), error = %err, "a date rule could not be read");
                return Ok(ran);
            }
        };
        let rows: Vec<IdRow> = match response.take(0) {
            Ok(rows) => rows,
            Err(err) => {
                tracing::error!(rule = rule.id.as_str(), error = %err, "a date rule could not be read");
                return Ok(ran);
            }
        };
        if rows.is_empty() {
            break;
        }
        let page = rows.len();
        let next = rows.last().map(|row| row.id.clone()).unwrap_or_default();
        for row in rows {
            if row.id.is_empty() {
                continue;
            }
            let record = match record_json(registry, ctx, &rule.owner, &table, &row.id).await {
                Ok(Some(record)) => record,
                Ok(None) => continue,
                Err(err) => {
                    tracing::error!(rule = rule.id.as_str(), error = %err, "a dated row could not be read");
                    continue;
                }
            };
            if !filter_ok(rule, &record) {
                continue;
            }
            let key = format!("{}:{day}", row.id);
            if apply(registry, ctx, rule, &row.id, key, &record).await? {
                ran += 1;
            }
        }
        if page < 200 || next.is_empty() || next == after {
            break;
        }
        after = next;
    }
    Ok(ran)
}

/// A record as a rule of `owner`'s sees it, or none: another company's, and
/// one whose company cannot be told, are not there.
async fn record_json(
    registry: &Registry,
    ctx: &Ctx,
    owner: &str,
    model: &str,
    id: &str,
) -> Result<Option<Value>> {
    if model != "activity" {
        return row_json(registry, ctx, owner, model, id).await;
    }
    let Some(activity) = crate::activities::found(ctx, id).await? else {
        return Ok(None);
    };
    let seen = match (&activity.record_table, &activity.record_id) {
        (Some(table), Some(record)) => row_json(registry, ctx, owner, table, record)
            .await?
            .is_some(),
        // A to-do about no record is its person's, and of their companies.
        _ => {
            let theirs = identity::companies_of(ctx.handle(), &activity.assignee).await?;
            let mine = identity::companies_of(ctx.handle(), owner).await?;
            theirs.iter().any(|company| mine.contains(company))
        }
    };
    if !seen {
        return Ok(None);
    }
    serde_json::to_value(activity)
        .map(Some)
        .map_err(|_| AppError::internal("action.bad_output"))
}

async fn row_json(
    registry: &Registry,
    ctx: &Ctx,
    owner: &str,
    model: &str,
    id: &str,
) -> Result<Option<Value>> {
    let Some(wall) = registry
        .rule_table(model)
        .and_then(|open| open.wall.as_deref())
    else {
        return Ok(None);
    };
    let companies = identity::companies_of(ctx.handle(), owner).await?;
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT * FROM type::table($table) WHERE record::id(id) = $id{wall} LIMIT 1"
        ))
        .bind(("table", model.to_string()))
        .bind(("id", id.to_string()))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|mut row| {
        if let Some(object) = row.as_object_mut() {
            object.insert("id".into(), Value::String(id.to_string()));
        }
        row
    }))
}

#[cfg(test)]
mod card_tests;
