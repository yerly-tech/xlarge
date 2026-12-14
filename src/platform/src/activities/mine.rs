use serde::Deserialize;
use serde_json::Value;

use crate::context::Ctx;
use crate::error::{AppError, Result};

use super::Groups;
use super::lifecycle::{get, may_touch, schedule};
use super::records::person_exists;
use super::shared::text_at;
use super::types::{Activity, READ, Schedule, activity_from};

/// A to-do the person asking keeps for themselves. It names no record, and
/// it is assigned to them. The caller cannot name somebody else.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddMine {
    #[serde(rename = "type")]
    pub type_code: String,
    pub summary: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub due_on: Option<String>,
}

/// What is still open for this person, overdue then today then planned.
pub async fn mine(ctx: &Ctx) -> Result<Groups> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {READ} FROM activity
             WHERE record::id(assignee) = $user AND done = false
             ORDER BY due_on
             LIMIT 200"
        ))
        .bind(("user", ctx.principal().user.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let mut groups = Groups {
        overdue: Vec::new(),
        today: Vec::new(),
        planned: Vec::new(),
    };
    for row in &rows {
        if row.get("id").and_then(Value::as_str).is_none() && text_at(row, "summary").is_empty() {
            continue;
        }
        let activity = activity_from(ctx, row);
        match activity.state.as_str() {
            "overdue" => groups.overdue.push(activity),
            "today" => groups.today.push(activity),
            _ => groups.planned.push(activity),
        }
    }
    Ok(groups)
}

/// One activity this person may look at. Staff see only their own.
pub async fn one(ctx: &Ctx, id: &str) -> Result<Activity> {
    let current = get(ctx, id).await?;
    may_touch(ctx, &current.assignee)?;
    Ok(current)
}

/// A personal to-do: no record, and assigned to the person asking.
pub async fn add_mine(ctx: &Ctx, input: AddMine) -> Result<Activity> {
    if !person_exists(ctx.handle(), &ctx.principal().user).await? {
        return Err(AppError::new("activities.assignee_needed").on_field("assignee"));
    }
    schedule(
        ctx,
        Schedule {
            type_code: input.type_code,
            summary: input.summary,
            note: input.note,
            due_on: input.due_on,
            assignee: Some(ctx.principal().user.clone()),
            record_table: None,
            record_id: None,
        },
    )
    .await
}

/// How many activities are still open for the person asking. The shell's
/// badge and the first screen's number. The machine that runs a job is not
/// a person, so it has none.
pub async fn open_count(ctx: &Ctx) -> Result<usize> {
    let user = ctx.principal().user.clone();
    if user.is_empty() || user == "system" {
        return Ok(0);
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "RETURN count(SELECT id FROM activity
             WHERE record::id(assignee) = $user AND done = false)",
        )
        .bind(("user", user))
        .await
        .map_err(AppError::from)?;
    let n: Option<usize> = response.take(0).map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}
