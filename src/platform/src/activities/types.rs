use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};

use super::shared::{flag_at, number_at, optional_at, record_id_at, text_at, when_at};

/// The types every workspace starts with. The name is a dictionary code,
/// said in the reader's language when a screen asks.
const SEEDED: &[(&str, &str, &str, i64)] = &[
    ("call", "activities.type.call", "message-circle", 1),
    ("meeting", "activities.type.meeting", "calendar", 3),
    ("email", "activities.type.email", "inbox", 1),
    ("todo", "activities.type.todo", "list-checks", 0),
    ("upload", "activities.type.upload", "upload", 2),
];

pub(super) const READ: &str = "record::id(id) AS id, record_table, record_id, \
     type.code AS type_code, type.name AS type_name, type.icon AS icon, \
     summary, note, due_on, record::id(assignee) AS assignee, done, done_at, \
     feedback, version";

/// One activity, as a screen and a caller see it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub id: String,
    #[serde(rename = "type")]
    pub type_code: String,
    pub type_name: String,
    pub icon: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub due_on: String,
    pub assignee: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record_id: Option<String>,
    pub state: String,
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedback: Option<String>,
    pub version: i64,
}

/// What scheduling an activity sends.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Schedule {
    #[serde(rename = "type")]
    pub type_code: String,
    pub summary: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
    #[serde(default)]
    pub record_table: Option<String>,
    #[serde(default)]
    pub record_id: Option<String>,
}

/// Marking one done, with the note of what happened.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Done {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub feedback: Option<String>,
}

/// Moving the due day.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reschedule {
    pub id: String,
    pub version: i64,
    pub due_on: String,
}

/// Taking an open activity away.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cancel {
    pub id: String,
    pub version: i64,
}

/// A row another module already keeps, copied onto this activity so the
/// record's panel can show it. The same id is the same activity. A summary
/// longer than the column keeps the whole text in the note.
#[derive(Debug, Clone)]
pub struct Keep {
    pub id: String,
    pub type_code: String,
    pub summary: String,
    pub note: Option<String>,
    pub due_on: String,
    pub assignee: String,
    pub record_table: String,
    pub record_id: String,
    pub done: bool,
}

/// A type, as stored. `name` is the dictionary code until a screen says it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ActivityType {
    pub code: String,
    pub name: String,
    pub icon: String,
    pub default_days: i64,
}

pub(super) struct StoredType {
    pub(super) id: String,
    pub(super) default_days: i64,
    pub(super) default_assignee: Option<String>,
}

/// Write the five common types when they are not there yet.
pub async fn ensure_types(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query("SELECT code FROM activity_type")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let have: Vec<String> = rows.iter().map(|row| text_at(row, "code")).collect();
    for (code, name, icon, days) in SEEDED {
        if have.iter().any(|found| found == code) {
            continue;
        }
        // IGNORE: another process bringing this workspace forward may write the
        // same type between the look above and this write. Theirs is the type;
        // a duplicate is the same answer as having made it, and not an error.
        // A collision with that writer is waited out, as an apply is.
        crate::db::again_on_conflict_for(crate::db::SCHEMA_RETRY_FOR, || async {
            handle
                .conn()
                .query(
                    "INSERT IGNORE INTO activity_type {
                         id: type::record('activity_type', $id),
                         code: $code, name: $name, icon: $icon, default_days: $days
                     }",
                )
                .bind(("id", (*code).to_string()))
                .bind(("code", (*code).to_string()))
                .bind(("name", (*name).to_string()))
                .bind(("icon", (*icon).to_string()))
                .bind(("days", *days))
                .await
                .and_then(|response| response.check())
                .map(|_| ())
                .map_err(AppError::from)
        })
        .await?;
    }
    Ok(())
}

/// The types this workspace has, the seeded ones first in code order.
pub async fn types(handle: &Handle) -> Result<Vec<ActivityType>> {
    let mut response = handle
        .conn()
        .query("SELECT code, name, icon, default_days FROM activity_type")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let mut found: Vec<ActivityType> = rows
        .iter()
        .map(|row| ActivityType {
            code: text_at(row, "code"),
            name: text_at(row, "name"),
            icon: text_at(row, "icon"),
            default_days: number_at(row, "default_days"),
        })
        .collect();
    found.sort_by(|one, other| one.code.cmp(&other.code));
    Ok(found)
}
pub(super) fn activity_from(ctx: &Ctx, row: &Value) -> Activity {
    let done = flag_at(row, "done");
    let due_on = text_at(row, "due_on");
    let today = ctx.today().date.format("%Y-%m-%d").to_string();
    let stored_name = text_at(row, "type_name");
    Activity {
        id: text_at(row, "id"),
        type_code: text_at(row, "type_code"),
        type_name: said(ctx.language(), &stored_name),
        icon: text_at(row, "icon"),
        summary: text_at(row, "summary"),
        note: optional_at(row, "note"),
        due_on,
        assignee: text_at(row, "assignee"),
        record_table: optional_at(row, "record_table"),
        record_id: optional_at(row, "record_id"),
        state: state_of(done, &text_at(row, "due_on"), &today),
        done,
        done_at: when_at(row, "done_at"),
        feedback: optional_at(row, "feedback"),
        version: number_at(row, "version"),
    }
}

fn state_of(done: bool, due: &str, today: &str) -> String {
    if done {
        "done".into()
    } else if due < today {
        "overdue".into()
    } else if due == today {
        "today".into()
    } else {
        "planned".into()
    }
}

pub(super) fn said(language: &str, stored: &str) -> String {
    if stored.starts_with("activities.type.") {
        crate::i18n::say(language, stored, &[])
    } else {
        stored.to_string()
    }
}

pub(super) async fn stored_type(handle: &Handle, code: &str) -> Result<StoredType> {
    let code = code.trim();
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, default_days, default_assignee
             FROM activity_type WHERE code = $code LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let Some(row) = rows.into_iter().next() else {
        return Err(AppError::new("activities.not_a_type").on_field("type"));
    };
    if text_at(&row, "id").is_empty() {
        return Err(AppError::new("activities.not_a_type").on_field("type"));
    }
    Ok(StoredType {
        id: text_at(&row, "id"),
        default_days: number_at(&row, "default_days"),
        default_assignee: record_id_at(&row, "default_assignee"),
    })
}
