// ─────────────────────────────── tasks ───────────────────────────────

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::wire::tidy;

use crate::model::{HoursRow, NewTask, TaskChange, TaskRow};

use super::projects::{a_task, costs_of, hours_of, project_row};
use super::{STATES, TASK_FIELDS, a_day, a_worker, today, visible_hours};

pub async fn task_row(handle: &Handle, id: &str) -> Result<TaskRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TASK_FIELDS} FROM type::record('project_task', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<TaskRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_task"))
}

/// A task as its own screen shows it: with its project's name and state and
/// its hours.
pub async fn task(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let row = task_row(handle, id).await?;
    let project = project_row(handle, &row.project).await?;
    let hours: Vec<HoursRow> = hours_of(handle, &project.id)
        .await?
        .into_iter()
        .filter(|line| line.task == row.id)
        .collect();
    let costs = costs_of(ctx, &hours).await?;
    let task = a_task(row, &hours, &today(ctx), &costs);
    let mut shown =
        serde_json::to_value(&task).map_err(|_| AppError::internal("action.bad_output"))?;
    shown["projectName"] = serde_json::json!(project.name);
    shown["active"] = serde_json::json!(project.state == "active");
    shown["items"] = serde_json::to_value(visible_hours(ctx, &hours))
        .map_err(|_| AppError::internal("action.bad_output"))?;
    Ok(shown)
}

/// The person a task was given to is told, once for each task and person.
async fn tell(handle: &Handle, task: &TaskRow, project: &str, person: &str) {
    let mut told = Message::to(To::Person(person.to_string()), "project.told.task_given")
        .with(serde_json::json!({ "task": task.name, "project": project }))
        .pointing_at("screen:project.task");
    told.rule = Some(format!("project.task_given:{}:{person}", task.id));
    told.about = Some(task.id.clone());
    if let Err(err) = notify::raise(handle, told).await {
        tracing::warn!(code = %err.code, "a person was not told a task was given to them");
    }
}

fn a_priority(priority: Option<i64>) -> Result<Option<i64>> {
    match priority {
        Some(given) if !(0..=3).contains(&given) => {
            Err(AppError::new("project.bad_priority").on_field("priority"))
        }
        other => Ok(other),
    }
}

fn planned(hours: Option<Decimal>) -> Result<Option<Decimal>> {
    match hours {
        Some(given) if given < Decimal::ZERO => {
            Err(AppError::new("project.bad_hours").on_field("plannedHours"))
        }
        other => Ok(other),
    }
}

/// A task under an active project (1092), to do (1118).
pub async fn add_task(ctx: &Ctx, input: NewTask) -> Result<TaskRow> {
    let handle = ctx.handle();
    let project = project_row(handle, &input.id).await?;
    company::write_company(handle, Some(&project.company))?;
    if project.state != "active" {
        return Err(AppError::new("project.closed").on_field("state"));
    }
    let assignee = match tidy(input.assignee) {
        Some(email) => Some(a_worker(handle, &email, "assignee", &project.company).await?),
        None => None,
    };
    let parent = match tidy(input.parent) {
        Some(parent) => Some(crate::plan::check_parent(handle, &project.id, &parent).await?),
        None => None,
    };
    crate::plan::seed_stages(handle, &project.id).await?;
    let stage = crate::plan::stage_for(handle, &project.id, "todo").await?;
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
                 priority = $priority,
                 planned_hours = <decimal>$planned,
                 deadline = $deadline ?? NONE,
                 note = $note ?? NONE;
             IF $assignee {
                 CREATE project_task_assignee SET
                     company = type::record('company', $company),
                     task = type::record('project_task', $id),
                     person = type::record('app_user', $assignee),
                     place = 0;
             };",
        )
        .bind("id", &id)
        .bind("company", &project.company)
        .bind("project", &project.id)
        .bind("name", input.name.trim())
        .bind("assignee", assignee.clone())
        .bind("stage", &stage)
        .bind("parent", parent)
        .bind("priority", a_priority(input.priority)?.unwrap_or(0))
        .bind(
            "planned",
            planned(input.planned_hours)?
                .unwrap_or(Decimal::ZERO)
                .to_string(),
        )
        .bind("deadline", a_day(input.deadline, "deadline")?)
        .bind("note", tidy(input.note))
        .run()
        .await?;
    let row = task_row(handle, &id).await?;
    if let Some(assignee) = assignee
        && assignee != ctx.principal().user
    {
        tell(handle, &row, &project.name, &assignee).await;
    }
    Ok(row)
}

/// A task changed where it is read: only the fields named, at the version
/// read. Its state goes forward or back among to do, doing and done (1124);
/// the person it is given to is told.
pub async fn update_task(ctx: &Ctx, change: TaskChange) -> Result<TaskRow> {
    let handle = ctx.handle();
    let before = task_row(handle, &change.id).await?;
    company::write_company(handle, Some(&before.company))?;
    if let Some(state) = &change.state
        && !STATES.contains(&state.as_str())
    {
        return Err(AppError::new("project.bad_state").on_field("state"));
    }
    let assignee = match change.assignee.map(tidy) {
        Some(Some(email)) => Some(Some(
            a_worker(handle, &email, "assignee", &before.company).await?,
        )),
        Some(None) => Some(None),
        None => None,
    };
    let deadline = match change.deadline {
        Some(day) => Some(a_day(day, "deadline")?),
        None => None,
    };
    let stage = match change.state.as_deref() {
        Some(state) => {
            crate::plan::seed_stages(handle, &before.project).await?;
            Some(crate::plan::stage_for(handle, &before.project, state).await?)
        }
        None => None,
    };
    if change.state.as_deref() == Some("done") && before.state != "done" {
        crate::slice::ensure_unblocked(handle, &before.id).await?;
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('project_task', $id) SET
                 name = $name ?? name,
                 assignee = IF $set_assignee = false THEN assignee
                            ELSE IF $assignee THEN type::record('app_user', $assignee) ELSE NONE END,
                 stage = IF $set_stage THEN type::record('project_stage', $stage) ELSE stage END,
                 state = $state ?? state,
                 priority = $priority ?? priority,
                 planned_hours = IF $planned THEN <decimal>$planned ELSE planned_hours END,
                 deadline = IF $set_deadline THEN $deadline ?? NONE ELSE deadline END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("name", tidy(change.name))
        .bind("set_assignee", assignee.is_some())
        .bind("assignee", assignee.clone().flatten())
        .bind("set_stage", stage.is_some())
        .bind("stage", stage)
        .bind("state", change.state)
        .bind("priority", a_priority(change.priority)?)
        .bind(
            "planned",
            planned(change.planned_hours)?.map(|hours| hours.to_string()),
        )
        .bind("set_deadline", deadline.is_some())
        .bind("deadline", deadline.flatten())
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .run()
        .await?;
    let row = task_row(handle, &change.id).await?;
    if let Some(person) = assignee.clone().flatten() {
        if row.assignee != before.assignee && person != ctx.principal().user {
            let project = project_row(handle, &row.project).await?;
            tell(handle, &row, &project.name, &person).await;
        }
        crate::plan::note_assignee(handle, &row.id, &person).await?;
    }
    if before.state != "done" && row.state == "done" {
        crate::slice::spawn_next(ctx, &row.id).await?;
    }
    Ok(row)
}
