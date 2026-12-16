//! Dependencies, milestones, recurring tasks and templates (spec 183, the
//! second slice). A milestone carries a day and nothing else: billing by
//! milestone is out. No figure here is money.

use std::collections::HashSet;

use chrono::{Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{self, Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::{self, tidy};

use crate::model::{NewTask, TaskRow};
use crate::work;

const EVERIES: &[&str] = &["day", "week", "month"];

const MILESTONE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(project) AS project, \
     name, deadline, reached_on, version";
const RECURRENCE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(task) AS task, \
     every, step, until, ended, version";
const TEMPLATE_FIELDS: &str =
    "record::id(id) AS id, record::id(company ?? company:the) AS company, name, version";
const LINE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(template) AS template, \
     name, place, parent_place, planned_hours, priority, version";

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Dependency {
    pub id: String,
    pub waits_on: String,
    pub name: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Milestone {
    pub id: String,
    pub company: String,
    pub project: String,
    pub name: String,
    pub deadline: Option<String>,
    pub reached_on: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Recurrence {
    pub id: String,
    pub company: String,
    pub task: String,
    pub every: String,
    pub step: i64,
    pub until: Option<String>,
    pub ended: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub company: String,
    pub name: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TemplateLine {
    pub id: String,
    pub company: String,
    pub template: String,
    pub name: String,
    pub place: i64,
    pub parent_place: Option<i64>,
    pub planned_hours: Decimal,
    pub priority: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewDependency {
    pub task: String,
    pub waits_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfTask {
    pub task: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewMilestone {
    pub project: String,
    pub name: String,
    #[serde(default)]
    pub deadline: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReachMilestone {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub reached_on: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlaceMilestone {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub milestone: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MilestoneQuery {
    #[serde(flatten)]
    page: Page,
    #[serde(default)]
    project: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetRecurrence {
    pub task: String,
    pub every: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub step: i64,
    #[serde(default)]
    pub until: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTemplate {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTemplateLine {
    pub template: String,
    pub name: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub place: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub parent_place: Option<i64>,
    #[serde(default)]
    pub planned_hours: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub priority: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OfTemplate {
    pub template: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyTemplate {
    pub project: String,
    pub template: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub id: String,
    pub tasks: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleared {
    pub id: String,
    pub removed: bool,
}

fn taken(err: AppError, code: &str, field: &str) -> AppError {
    if err.code == "db.duplicate" {
        AppError::new(code).on_field(field)
    } else {
        err
    }
}

fn short_name(text: String, empty: &str, field: &str) -> Result<String> {
    let name = tidy(Some(text)).ok_or_else(|| AppError::new(empty).on_field(field))?;
    if name.chars().count() > 60 {
        return Err(AppError::new("project.name_too_long").on_field(field));
    }
    Ok(name)
}

fn line_name(text: String) -> Result<String> {
    let name =
        tidy(Some(text)).ok_or_else(|| AppError::new("project.line_needed").on_field("name"))?;
    if name.chars().count() > 200 {
        return Err(AppError::new("project.name_too_long").on_field("name"));
    }
    Ok(name)
}

fn a_day(text: Option<String>, field: &str) -> Result<Option<String>> {
    match tidy(text) {
        None => Ok(None),
        Some(day) => NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map(|date| Some(date.format("%Y-%m-%d").to_string()))
            .map_err(|_| AppError::new("project.bad_day").on_field(field)),
    }
}

fn shift(day: &str, every: &str, step: i64) -> Result<String> {
    let date = NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|_| AppError::new("project.bad_day").on_field("deadline"))?;
    let next = match every {
        "day" => date.checked_add_signed(chrono::Duration::days(step)),
        "week" => date.checked_add_signed(chrono::Duration::days(step.saturating_mul(7))),
        "month" => {
            let months = u32::try_from(step).unwrap_or(0);
            date.checked_add_months(Months::new(months))
        }
        _ => return Err(AppError::new("project.bad_every").on_field("every")),
    };
    let next = next.ok_or_else(|| AppError::new("project.bad_day").on_field("deadline"))?;
    Ok(next.format("%Y-%m-%d").to_string())
}

async fn edges(handle: &Handle, project: &str) -> Result<Vec<(String, String)>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(task) AS task, record::id(waits_on) AS waits_on
             FROM project_task_dependency
             WHERE task.project = type::record('project', $project) {READ_AND}"
        ))
        .bind(("project", project.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let task = row["task"].as_str()?.to_string();
            let waits = row["waits_on"].as_str()?.to_string();
            Some((task, waits))
        })
        .collect())
}

/// `from` already waits, through any chain, on `target`.
fn reaches(edges: &[(String, String)], from: &str, target: &str) -> bool {
    let mut seen = HashSet::new();
    let mut stack = vec![from.to_string()];
    while let Some(at) = stack.pop() {
        if at == target {
            return true;
        }
        if !seen.insert(at.clone()) {
            continue;
        }
        for (task, waits) in edges {
            if task == &at {
                stack.push(waits.clone());
            }
        }
    }
    false
}

/// A task is not marked done while one it waits on is still open.
pub async fn ensure_unblocked(handle: &Handle, task: &str) -> Result<()> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE id FROM project_task_dependency
             WHERE task = type::record('project_task', $task) AND waits_on.state != 'done' {READ_AND}"
        ))
        .bind(("task", task.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let open: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if open.is_empty() {
        Ok(())
    } else {
        Err(AppError::new("project.blocked").on_field("state"))
    }
}

pub async fn dependencies(handle: &Handle, task: &str) -> Result<Vec<Dependency>> {
    let _ = work::task_row(handle, task).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(waits_on) AS waits_on,
                    waits_on.name AS name, waits_on.state AS state
             FROM project_task_dependency
             WHERE task = type::record('project_task', $task) {READ_AND}
             ORDER BY waits_on.name"
        ))
        .bind(("task", task.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_dependency(handle: &Handle, input: NewDependency) -> Result<Dependency> {
    let task = work::task_row(handle, &input.task).await?;
    let waits = work::task_row(handle, &input.waits_on).await?;
    company::write_company(handle, Some(&task.company))?;
    if task.id == waits.id || task.project != waits.project {
        return Err(AppError::new("project.bad_dependency").on_field("waitsOn"));
    }
    let known = edges(handle, &task.project).await?;
    if reaches(&known, &waits.id, &task.id) {
        return Err(AppError::new("project.dependency_cycle").on_field("waitsOn"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "UPSERT project_dependency_lock:only SET at = time::now();
             CREATE type::record('project_task_dependency', $id) SET
                 company = type::record('company', $company),
                 task = type::record('project_task', $task),
                 waits_on = type::record('project_task', $waits)",
        )
        .bind("id", &id)
        .bind("company", &task.company)
        .bind("task", &task.id)
        .bind("waits", &waits.id)
        .run()
        .await
        .map_err(|err| taken(err, "project.dependency_already", "waitsOn"))?;
    let rows = dependencies(handle, &task.id).await?;
    rows.into_iter()
        .find(|row| row.id == id)
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

pub async fn remove_dependency(handle: &Handle, input: NewDependency) -> Result<Cleared> {
    let task = work::task_row(handle, &input.task).await?;
    company::write_company(handle, Some(&task.company))?;
    let waits = work::task_row(handle, &input.waits_on).await?;
    let before = dependencies(handle, &task.id).await?;
    let had = before.iter().any(|row| row.waits_on == waits.id);
    handle
        .guarded(
            "DELETE project_task_dependency
             WHERE task = type::record('project_task', $task)
               AND waits_on = type::record('project_task', $waits)",
        )
        .bind("task", &task.id)
        .bind("waits", &waits.id)
        .run()
        .await?;
    Ok(Cleared {
        id: task.id,
        removed: had,
    })
}

async fn read_milestone(handle: &Handle, id: &str) -> Result<Milestone> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {MILESTONE_FIELDS} FROM type::record('project_milestone', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Milestone> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_milestone").with("id", id))
}

pub async fn milestones(
    handle: &Handle,
    page: &Page,
    project: Option<&str>,
) -> Result<Listing<Milestone>> {
    let mut filter = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    if project.is_some() {
        filter.push("project = type::record('project', $project)");
    }
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(project) = project {
        binds.push(("project", serde_json::json!(project)));
    }
    page::read(
        handle,
        Source {
            table: "project_milestone",
            fields: MILESTONE_FIELDS,
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        page,
        binds,
        |row: &Milestone| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

pub async fn add_milestone(handle: &Handle, input: NewMilestone) -> Result<Milestone> {
    let project = work::project_row(handle, &input.project).await?;
    company::write_company(handle, Some(&project.company))?;
    let name = short_name(input.name, "project.milestone_needed", "name")?;
    let deadline = a_day(input.deadline, "deadline")?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_milestone', $id) SET
                 company = type::record('company', $company),
                 project = type::record('project', $project),
                 name = $name,
                 deadline = $deadline ?? NONE",
        )
        .bind("id", &id)
        .bind("company", &project.company)
        .bind("project", &project.id)
        .bind("name", name)
        .bind("deadline", deadline)
        .run()
        .await
        .map_err(|err| taken(err, "project.milestone_taken", "name"))?;
    read_milestone(handle, &id).await
}

pub async fn reach_milestone(handle: &Handle, input: ReachMilestone) -> Result<Milestone> {
    let before = read_milestone(handle, &input.id).await?;
    company::write_company(handle, Some(&before.company))?;
    if before.version != input.version {
        return Err(AppError::new("project.stale").on_field("version"));
    }
    let reached = match input.reached_on {
        Some(day) => Some(a_day(day, "reachedOn")?),
        None => None,
    };
    if reached.is_none() {
        return read_milestone(handle, &before.id).await;
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('project_milestone', $id) SET
                 reached_on = IF $set THEN $reached ?? NONE ELSE reached_on END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &before.id)
        .bind("version", input.version)
        .bind("set", true)
        .bind("reached", reached.flatten())
        .run()
        .await?;
    read_milestone(handle, &before.id).await
}

pub async fn place_milestone(ctx: &Ctx, input: PlaceMilestone) -> Result<TaskRow> {
    let handle = ctx.handle();
    let task = work::task_row(handle, &input.id).await?;
    company::write_company(handle, Some(&task.company))?;
    if task.version != input.version {
        return Err(AppError::new("project.stale").on_field("version"));
    }
    let milestone = match input.milestone {
        Some(Some(id)) => {
            let row = read_milestone(handle, &id).await?;
            if row.project != task.project {
                return Err(AppError::new("project.milestone_other_project").on_field("milestone"));
            }
            Some(row.id)
        }
        Some(None) => None,
        None => return Ok(task),
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('project_task', $id) SET
                 milestone = IF $milestone THEN type::record('project_milestone', $milestone) ELSE NONE END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &task.id)
        .bind("version", input.version)
        .bind("milestone", milestone)
        .run()
        .await?;
    work::task_row(handle, &task.id).await
}

async fn recurrence_of(handle: &Handle, task: &str) -> Result<Option<Recurrence>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {RECURRENCE_FIELDS} FROM project_recurrence
             WHERE task = type::record('project_task', $task) {READ_AND} LIMIT 1"
        ))
        .bind(("task", task.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Recurrence> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

pub async fn set_recurrence(ctx: &Ctx, input: SetRecurrence) -> Result<Recurrence> {
    let handle = ctx.handle();
    let task = work::task_row(handle, &input.task).await?;
    company::write_company(handle, Some(&task.company))?;
    if !EVERIES.contains(&input.every.as_str()) {
        return Err(AppError::new("project.bad_every").on_field("every"));
    }
    if !(1..=366).contains(&input.step) {
        return Err(AppError::new("project.bad_step").on_field("step"));
    }
    let until = a_day(input.until, "until")?;
    let existing = recurrence_of(handle, &task.id).await?;
    let id = existing
        .as_ref()
        .map(|row| row.id.clone())
        .unwrap_or_else(ids::new_id);
    if let Some(row) = &existing {
        handle
            .guarded(
                "LET $changed = (UPDATE type::record('project_recurrence', $id) SET
                     every = $every, step = $step, until = $until ?? NONE, ended = false,
                     version = version + 1
                 WHERE version = $version RETURN VALUE id);
                 IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
            )
            .bind("id", &id)
            .bind("version", row.version)
            .bind("every", &input.every)
            .bind("step", input.step)
            .bind("until", until.clone())
            .run()
            .await?;
    } else {
        handle
            .guarded(
                "CREATE type::record('project_recurrence', $id) SET
                     company = type::record('company', $company),
                     task = type::record('project_task', $task),
                     every = $every, step = $step, until = $until ?? NONE, ended = false",
            )
            .bind("id", &id)
            .bind("company", &task.company)
            .bind("task", &task.id)
            .bind("every", &input.every)
            .bind("step", input.step)
            .bind("until", until)
            .run()
            .await
            .map_err(|err| taken(err, "project.recurrence_already", "task"))?;
    }
    // spawn_next moves the rule onto the task it opens. Read it there.
    // When no next task is opened the rule stays on this one.
    let sits_on = if task.state == "done" {
        spawn_next(ctx, &task.id)
            .await?
            .unwrap_or_else(|| task.id.clone())
    } else {
        task.id.clone()
    };
    recurrence_of(handle, &sits_on)
        .await?
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

pub async fn clear_recurrence(handle: &Handle, task: &str) -> Result<Cleared> {
    let task = work::task_row(handle, task).await?;
    company::write_company(handle, Some(&task.company))?;
    let had = recurrence_of(handle, &task.id).await?.is_some();
    handle
        .guarded(
            "DELETE project_recurrence
             WHERE task = type::record('project_task', $task)",
        )
        .bind("task", &task.id)
        .run()
        .await?;
    Ok(Cleared {
        id: task.id,
        removed: had,
    })
}

/// The next occurrence of a task just marked done. The rule moves onto it,
/// so a second call for the same task opens nothing.
pub async fn spawn_next(ctx: &Ctx, task_id: &str) -> Result<Option<String>> {
    let handle = ctx.handle();
    let task = work::task_row(handle, task_id).await?;
    company::write_company(handle, Some(&task.company))?;
    if task.state != "done" {
        return Ok(None);
    }
    let Some(rule) = recurrence_of(handle, &task.id).await? else {
        return Ok(None);
    };
    if rule.ended {
        return Ok(None);
    }
    let base = task
        .deadline
        .clone()
        .unwrap_or_else(|| ctx.today().date.format("%Y-%m-%d").to_string());
    let next = shift(&base, &rule.every, rule.step)?;
    if rule
        .until
        .as_ref()
        .is_some_and(|until| next.as_str() > until.as_str())
    {
        handle
            .guarded(
                "LET $changed = (UPDATE type::record('project_recurrence', $id) SET
                     ended = true, version = version + 1
                 WHERE version = $version RETURN VALUE id);
                 IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
            )
            .bind("id", &rule.id)
            .bind("version", rule.version)
            .run()
            .await?;
        return Ok(None);
    }
    crate::plan::seed_stages(handle, &task.project).await?;
    let stage = crate::plan::stage_for(handle, &task.project, "todo").await?;
    let (open, companies) = company::bound(handle);
    let mut copied = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(person) AS person, place FROM project_task_assignee
             WHERE task = type::record('project_task', $task) {READ_AND} ORDER BY place;
             SELECT record::id(tag) AS tag FROM project_task_tag
             WHERE task = type::record('project_task', $task) {READ_AND};
             SELECT IF milestone = NONE THEN NONE ELSE record::id(milestone) END AS milestone,
                    note, priority, <string>planned_hours AS planned
             FROM project_task WHERE id = type::record('project_task', $task) {READ_AND};"
        ))
        .bind(("task", task.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let people: Vec<serde_json::Value> = copied.take(0).map_err(AppError::from)?;
    let tags: Vec<serde_json::Value> = copied.take(1).map_err(AppError::from)?;
    let detail: Vec<serde_json::Value> = copied.take(2).map_err(AppError::from)?;
    let detail = detail.first();
    let milestone = detail
        .and_then(|row| row["milestone"].as_str())
        .map(str::to_string);
    let note = detail
        .and_then(|row| row["note"].as_str())
        .map(str::to_string);
    let priority = detail.and_then(|row| row["priority"].as_i64()).unwrap_or(0);
    let planned = detail
        .and_then(|row| row["planned"].as_str())
        .map(str::to_string)
        .unwrap_or_else(|| "0".into());
    let assignee = people
        .first()
        .and_then(|row| row["person"].as_str())
        .map(str::to_string);
    let tag_ids: Vec<String> = tags
        .iter()
        .filter_map(|row| row["tag"].as_str().map(str::to_string))
        .collect();
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_task', $id) SET
                 company = type::record('company', $company),
                 project = type::record('project', $project),
                 name = $name,
                 assignee = IF $assignee THEN type::record('app_user', $assignee) ELSE NONE END,
                 stage = type::record('project_stage', $stage),
                 parent = IF $parent THEN type::record('project_task', $parent) ELSE NONE END,
                 milestone = IF $milestone THEN type::record('project_milestone', $milestone) ELSE NONE END,
                 state = 'todo',
                 priority = $priority,
                 planned_hours = <decimal>$planned,
                 deadline = $deadline,
                 note = $note ?? NONE;
             FOR $row IN $people {
                 CREATE project_task_assignee SET
                     company = type::record('company', $company),
                     task = type::record('project_task', $id),
                     person = type::record('app_user', $row.person),
                     place = $row.place;
             };
             FOR $tag IN $tags {
                 CREATE project_task_tag SET
                     company = type::record('company', $company),
                     task = type::record('project_task', $id),
                     tag = type::record('project_tag', $tag);
             };
             LET $moved = (UPDATE type::record('project_recurrence', $rule) SET
                 task = type::record('project_task', $id),
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &id)
        .bind("company", &task.company)
        .bind("project", &task.project)
        .bind("name", &task.name)
        .bind("assignee", assignee)
        .bind("stage", &stage)
        .bind("parent", task.parent.clone())
        .bind("milestone", milestone)
        .bind("priority", priority)
        .bind("planned", planned)
        .bind("deadline", &next)
        .bind("note", note)
        .bind("people", people)
        .bind("tags", tag_ids)
        .bind("rule", &rule.id)
        .bind("version", rule.version)
        .run()
        .await?;
    Ok(Some(id))
}

async fn read_template(handle: &Handle, id: &str) -> Result<Template> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {TEMPLATE_FIELDS} FROM type::record('project_template', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Template> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_template").with("id", id))
}

pub async fn templates(handle: &Handle, page: &Page) -> Result<Listing<Template>> {
    let mut filter = vec![READ_IN];
    if page.searched().is_some() {
        filter.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    page::read(
        handle,
        Source {
            table: "project_template",
            fields: TEMPLATE_FIELDS,
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        page,
        {
            let mut binds = page.query_binds();
            company::extend_binds(handle, &mut binds);
            binds
        },
        |row: &Template| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

pub async fn add_template(handle: &Handle, input: NewTemplate) -> Result<Template> {
    let company_id = company::write_company(handle, None)?;
    let name = short_name(input.name, "project.template_needed", "name")?;
    let id = ids::new_id();
    handle
        .guarded("CREATE type::record('project_template', $id) SET company = type::record('company', $company), name = $name")
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("name", name)
        .run()
        .await
        .map_err(|err| taken(err, "project.template_taken", "name"))?;
    read_template(handle, &id).await
}

pub async fn template_lines(handle: &Handle, template: &str) -> Result<Vec<TemplateLine>> {
    let _ = read_template(handle, template).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM project_template_line
             WHERE template = type::record('project_template', $template) {READ_AND}
             ORDER BY place"
        ))
        .bind(("template", template.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub async fn add_template_line(handle: &Handle, input: NewTemplateLine) -> Result<TemplateLine> {
    let template = read_template(handle, &input.template).await?;
    company::write_company(handle, Some(&template.company))?;
    let name = line_name(input.name)?;
    if input.place < 0 {
        return Err(AppError::new("project.bad_template_line").on_field("place"));
    }
    if let Some(parent) = input.parent_place {
        if parent < 0 || parent >= input.place {
            return Err(AppError::new("project.bad_template_parent").on_field("parentPlace"));
        }
        let lines = template_lines(handle, &template.id).await?;
        let found = lines.iter().find(|line| line.place == parent);
        if found.is_none_or(|line| line.parent_place.is_some()) {
            return Err(AppError::new("project.bad_template_parent").on_field("parentPlace"));
        }
    }
    let priority = input.priority.unwrap_or(0);
    if !(0..=3).contains(&priority) {
        return Err(AppError::new("project.bad_priority").on_field("priority"));
    }
    let planned = input.planned_hours.unwrap_or(Decimal::ZERO);
    if planned < Decimal::ZERO {
        return Err(AppError::new("project.bad_hours").on_field("plannedHours"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_template_line', $id) SET
                 company = type::record('company', $company),
                 template = type::record('project_template', $template),
                 name = $name,
                 place = $place,
                 parent_place = $parent ?? NONE,
                 planned_hours = <decimal>$planned,
                 priority = $priority",
        )
        .bind("id", &id)
        .bind("company", &template.company)
        .bind("template", &template.id)
        .bind("name", name)
        .bind("place", input.place)
        .bind("parent", input.parent_place)
        .bind("planned", planned.to_string())
        .bind("priority", priority)
        .run()
        .await
        .map_err(|err| taken(err, "project.template_place_taken", "place"))?;
    let lines = template_lines(handle, &template.id).await?;
    lines
        .into_iter()
        .find(|line| line.id == id)
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

pub async fn apply_template(ctx: &Ctx, input: ApplyTemplate) -> Result<Applied> {
    let handle = ctx.handle();
    let project = work::project_row(handle, &input.project).await?;
    company::write_company(handle, Some(&project.company))?;
    if project.state != "active" {
        return Err(AppError::new("project.closed").on_field("state"));
    }
    let template = read_template(handle, &input.template).await?;
    if template.company != project.company {
        return Err(AppError::forbidden("project.company_mismatch").on_field("template"));
    }
    let lines = template_lines(handle, &template.id).await?;
    if lines.is_empty() {
        return Err(AppError::new("project.template_empty").on_field("template"));
    }
    let mut made: Vec<(i64, String)> = Vec::new();
    let mut tasks = Vec::new();
    for line in &lines {
        let parent = match line.parent_place {
            None => None,
            Some(place) => Some(
                made.iter()
                    .find(|(at, _)| *at == place)
                    .map(|(_, id)| id.clone())
                    .ok_or_else(|| {
                        AppError::new("project.bad_template_parent").on_field("parentPlace")
                    })?,
            ),
        };
        let task = work::add_task(
            ctx,
            NewTask {
                id: project.id.clone(),
                name: line.name.clone(),
                assignee: None,
                parent,
                priority: Some(line.priority),
                planned_hours: Some(line.planned_hours),
                deadline: None,
                note: None,
            },
        )
        .await?;
        made.push((line.place, task.id.clone()));
        tasks.push(task.id);
    }
    Ok(Applied {
        id: project.id,
        tasks,
    })
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "project.dependencies",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tasks one task waits on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OfTask = wire::read(input)?;
                    crate::actions::out(&dependencies(ctx.handle(), &asked.task).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_dependency",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task waits on another task of the same project",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewDependency = wire::read(input)?;
                    crate::actions::out(&add_dependency(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.remove_dependency",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task no longer waits on another",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewDependency = wire::read(input)?;
                    crate::actions::out(&remove_dependency(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.milestones",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A project's milestones, or every milestone, searched by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: MilestoneQuery = wire::read(input)?;
                    crate::actions::out(
                        &milestones(ctx.handle(), &asked.page, asked.project.as_deref()).await?,
                    )
                })
            },
        },
        ActionDef {
            name: "project.add_milestone",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A named day on a project, with no amount and no bill",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewMilestone = wire::read(input)?;
                    crate::actions::out(&add_milestone(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.reach_milestone",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The day a milestone was reached, or clearing that day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ReachMilestone = wire::read(input)?;
                    crate::actions::out(&reach_milestone(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.place_milestone",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a task on a milestone of its own project, or take it off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PlaceMilestone = wire::read(input)?;
                    ctx.remember(&work::task_row(ctx.handle(), &input.id).await?);
                    crate::actions::out(&place_milestone(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "project.set_recurrence",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task repeats by the day, the week or the month until a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetRecurrence = wire::read(input)?;
                    crate::actions::out(&set_recurrence(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "project.clear_recurrence",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task no longer repeats",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OfTask = wire::read(input)?;
                    crate::actions::out(&clear_recurrence(ctx.handle(), &asked.task).await?)
                })
            },
        },
        ActionDef {
            name: "project.templates",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Task templates, searched by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = wire::read(input)?;
                    crate::actions::out(&templates(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_template",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A named list of tasks that fills a project",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTemplate = wire::read(input)?;
                    crate::actions::out(&add_template(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.template_lines",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tasks a template will open, in order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OfTemplate = wire::read(input)?;
                    crate::actions::out(&template_lines(ctx.handle(), &asked.template).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_template_line",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "One task on a template, optionally under an earlier line",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTemplateLine = wire::read(input)?;
                    crate::actions::out(&add_template_line(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.apply_template",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Fill an active project with a template's tasks",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplyTemplate = wire::read(input)?;
                    crate::actions::out(&apply_template(&ctx, input).await?)
                })
            },
        },
    ]
}
