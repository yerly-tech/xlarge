use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::context::Ctx;
use crate::error::{AppError, Result};

use super::records::{person_exists, record_of};
use super::shared::{number_at, optional_at, optional_text, plus_days, required_text, text_at};
use super::types::{said, stored_type};

/// A plan as the list shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanRow {
    pub id: String,
    pub name: String,
    pub version: i64,
}

/// One step of a plan.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlanLine {
    pub id: String,
    #[serde(rename = "type")]
    pub type_code: String,
    pub type_name: String,
    pub offset_days: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub position: i64,
}

/// A plan and its steps, in the order they are launched.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: String,
    pub name: String,
    pub version: i64,
    pub lines: Vec<PlanLine>,
}

/// Naming a plan.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddPlan {
    pub name: String,
}

/// One step on a plan. `offset_days` arrives as text from a form and as a
/// number from a caller; both are a whole number of days.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AddLine {
    pub id: String,
    #[serde(rename = "type")]
    pub type_code: String,
    #[serde(default)]
    pub offset_days: Value,
    #[serde(default)]
    pub summary: Option<String>,
}

/// Launching every step of a plan on one record. The record does not have
/// to exist yet: the activities remember it by kind and id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Launch {
    pub id: String,
    pub record_table: String,
    pub record_id: String,
}

/// What a launch made. The record is echoed so a form can see what it sent.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Launched {
    pub record_table: String,
    pub record_id: String,
    pub count: i64,
}

/// The plans this workspace has, by name.
pub async fn plans(ctx: &Ctx) -> Result<Vec<PlanRow>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, version FROM activity_plan
             ORDER BY name LIMIT 200",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .iter()
        .filter(|row| !text_at(row, "id").is_empty())
        .map(|row| PlanRow {
            id: text_at(row, "id"),
            name: text_at(row, "name"),
            version: number_at(row, "version"),
        })
        .collect())
}

/// One plan and its steps. Missing is `activities.no_such_plan`.
pub async fn plan(ctx: &Ctx, id: &str) -> Result<Plan> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT record::id(id) AS id, name, version FROM type::record('activity_plan', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    let Some(row) = rows
        .into_iter()
        .next()
        .filter(|row| !text_at(row, "id").is_empty())
    else {
        return Err(AppError::not_found("activities.no_such_plan"));
    };
    Ok(Plan {
        id: text_at(&row, "id"),
        name: text_at(&row, "name"),
        version: number_at(&row, "version"),
        lines: lines_of(ctx, id).await?,
    })
}

/// Name a plan. It starts with no steps.
pub async fn add_plan(ctx: &Ctx, input: AddPlan) -> Result<Plan> {
    let name = plan_name(&input.name)?;
    let id = crate::ids::new_id();
    ctx.handle()
        .conn()
        .query("CREATE type::record('activity_plan', $id) SET name = $name, version = 1")
        .bind(("id", id.clone()))
        .bind(("name", name))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    plan(ctx, &id).await
}

/// Add a step. The offset is days after the launch, and may be negative.
pub async fn add_line(ctx: &Ctx, input: AddLine) -> Result<PlanLine> {
    plan(ctx, &input.id).await?;
    let kind = stored_type(ctx.handle(), &input.type_code).await?;
    let offset = offset_of(&input.offset_days)?;
    let summary = optional_text(input.summary, 200, "summary", "activities.summary_too_long")?;
    let position = next_position(ctx, &input.id).await?;
    let id = crate::ids::new_id();
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('activity_plan_line', $id) SET
                 plan = type::record('activity_plan', $plan),
                 type = type::record('activity_type', $type),
                 offset_days = $offset, summary = $summary, position = $position",
        )
        .bind(("id", id.clone()))
        .bind(("plan", input.id))
        .bind(("type", kind.id))
        .bind(("offset", offset))
        .bind(("summary", summary.clone()))
        .bind(("position", position))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(PlanLine {
        id,
        type_code: input.type_code.trim().to_string(),
        type_name: String::new(),
        offset_days: offset,
        summary,
        position,
    })
}

/// Launch every step on one record, as ordinary activities assigned to the
/// person asking. An empty plan launches nothing. The steps are one
/// transaction: a later step the database refuses leaves none of them.
pub async fn launch(ctx: &Ctx, input: Launch) -> Result<Launched> {
    let found = plan(ctx, &input.id).await?;
    if found.lines.is_empty() {
        return Err(AppError::new("activities.plan_empty"));
    }
    let (table, record) = record_of(Some(input.record_table), Some(input.record_id))?;
    let (Some(table), Some(record)) = (table, record) else {
        return Err(AppError::new("activities.record_half").on_field("record"));
    };
    if !person_exists(ctx.handle(), &ctx.principal().user).await? {
        return Err(AppError::new("activities.assignee_needed").on_field("assignee"));
    }
    let mut steps = Vec::with_capacity(found.lines.len());
    for line in &found.lines {
        let kind = stored_type(ctx.handle(), &line.type_code).await?;
        let summary = line.summary.clone().unwrap_or_else(|| found.name.clone());
        let summary = required_text(&summary, 200, "summary", "activities.summary_needed")?;
        let due = plus_days(ctx.today().date, line.offset_days)?;
        steps.push(serde_json::json!({
            "id": crate::ids::new_id(),
            "type_id": kind.id,
            "summary": summary,
            "due": due,
        }));
    }
    ctx.handle()
        .guarded(
            "FOR $row IN $rows {
                 CREATE type::record('activity', $row.id) SET
                     record_table = $table, record_id = $record,
                     type = type::record('activity_type', $row.type_id),
                     summary = $row.summary, note = NONE, due_on = $row.due,
                     assignee = type::record('app_user', $assignee),
                     done = false, version = 1;
             };",
        )
        .bind("rows", &steps)
        .bind("table", &table)
        .bind("record", &record)
        .bind("assignee", &ctx.principal().user)
        .run()
        .await?;
    Ok(Launched {
        record_table: table,
        record_id: record,
        count: found.lines.len() as i64,
    })
}
async fn lines_of(ctx: &Ctx, plan_id: &str) -> Result<Vec<PlanLine>> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, type.code AS type_code, type.name AS type_name,
                    offset_days, summary, position
             FROM activity_plan_line
             WHERE plan = type::record('activity_plan', $plan)
             ORDER BY position",
        )
        .bind(("plan", plan_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .iter()
        .filter(|row| !text_at(row, "id").is_empty())
        .map(|row| PlanLine {
            id: text_at(row, "id"),
            type_code: text_at(row, "type_code"),
            type_name: said(ctx.language(), &text_at(row, "type_name")),
            offset_days: number_at(row, "offset_days"),
            summary: optional_at(row, "summary"),
            position: number_at(row, "position"),
        })
        .collect())
}

async fn next_position(ctx: &Ctx, plan_id: &str) -> Result<i64> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "RETURN count(SELECT id FROM activity_plan_line
             WHERE plan = type::record('activity_plan', $plan))",
        )
        .bind(("plan", plan_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let n: Option<usize> = response.take(0).map_err(AppError::from)?;
    Ok(n.unwrap_or(0) as i64)
}

fn plan_name(raw: &str) -> Result<String> {
    let text = crate::wire::tidy(Some(raw.to_string())).unwrap_or_default();
    if text.is_empty() {
        return Err(AppError::new("activities.name_needed").on_field("name"));
    }
    if text.chars().count() > 80 {
        return Err(AppError::new("activities.name_too_long").on_field("name"));
    }
    Ok(text)
}

fn offset_of(value: &Value) -> Result<i64> {
    let parsed = match value {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    };
    match parsed {
        Some(days) if (-365..=3650).contains(&days) => Ok(days),
        _ => Err(AppError::new("activities.offset").on_field("offsetDays")),
    }
}
