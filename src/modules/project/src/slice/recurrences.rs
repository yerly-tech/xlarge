use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::work;

use super::{Cleared, a_day, shift, taken};

const EVERIES: &[&str] = &["day", "week", "month"];

const RECURRENCE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(task) AS task, \
     every, step, until, ended, version";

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
