use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity::Role;

use super::records::{assignee_of, found, record_of};
use super::shared::{a_day, optional_text, plus_days, required_text};
use super::types::{Activity, Done, Reschedule, Schedule, stored_type};

/// Schedule an activity. A record is named by its kind and its id, both, or
/// neither (a personal to-do). The assignee is the one sent, else the type's
/// default, else the person asking when that person is an account here.
pub async fn schedule(ctx: &Ctx, input: Schedule) -> Result<Activity> {
    let kind = stored_type(ctx.handle(), &input.type_code).await?;
    let summary = required_text(&input.summary, 200, "summary", "activities.summary_needed")?;
    let note = optional_text(input.note, 4000, "note", "activities.note_too_long")?;
    let (record_table, record_id) = record_of(input.record_table, input.record_id)?;
    let due_on = match crate::wire::tidy(input.due_on) {
        Some(day) => a_day(&day)?,
        None => plus_days(ctx.today().date, kind.default_days)?,
    };
    let assignee = assignee_of(ctx, input.assignee, kind.default_assignee).await?;
    let id = crate::ids::new_id();
    ctx.handle()
        .conn()
        .query(
            "CREATE type::record('activity', $id) SET
                 record_table = $table, record_id = $record,
                 type = type::record('activity_type', $type),
                 summary = $summary, note = $note, due_on = $due,
                 assignee = type::record('app_user', $assignee),
                 done = false, version = 1",
        )
        .bind(("id", id.clone()))
        .bind(("table", record_table))
        .bind(("record", record_id))
        .bind(("type", kind.id))
        .bind(("summary", summary))
        .bind(("note", note))
        .bind(("due", due_on))
        .bind(("assignee", assignee))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    get(ctx, &id).await
}

/// One activity. Missing is `activities.no_such`.
pub async fn get(ctx: &Ctx, id: &str) -> Result<Activity> {
    found(ctx, id)
        .await?
        .ok_or_else(|| AppError::not_found("activities.no_such"))
}

/// Mark it done and keep what was said about it. A second time is refused.
pub async fn done(ctx: &Ctx, input: Done) -> Result<Activity> {
    let current = open_for(ctx, &input.id, input.version).await?;
    ctx.remember(&current);
    let feedback = optional_text(
        input.feedback,
        2000,
        "feedback",
        "activities.feedback_too_long",
    )?;
    ctx.handle()
        .conn()
        .query(
            "LET $done = (UPDATE type::record('activity', $id) SET
                 done = true, done_at = $done_at, feedback = $feedback,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 { THROW '{\"code\":\"activities.stale\",\"field\":\"version\"}' };",
        )
        .bind(("id", input.id.clone()))
        .bind(("done_at", ctx.now()))
        .bind(("feedback", feedback))
        .bind(("version", input.version))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    wrote(ctx, &input.id, input.version).await
}

/// Move the due day of an activity that is still open.
pub async fn reschedule(ctx: &Ctx, input: Reschedule) -> Result<Activity> {
    let current = open_for(ctx, &input.id, input.version).await?;
    ctx.remember(&current);
    let due_on = a_day(&input.due_on)?;
    ctx.handle()
        .conn()
        .query(
            "LET $done = (UPDATE type::record('activity', $id) SET
                 due_on = $due, version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($done) = 0 { THROW '{\"code\":\"activities.stale\",\"field\":\"version\"}' };",
        )
        .bind(("id", input.id.clone()))
        .bind(("due", due_on))
        .bind(("version", input.version))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    wrote(ctx, &input.id, input.version).await
}

pub(super) async fn open_for(ctx: &Ctx, id: &str, version: i64) -> Result<Activity> {
    let current = get(ctx, id).await?;
    if current.done {
        return Err(AppError::new("activities.already_done"));
    }
    if current.version != version {
        return Err(AppError::conflict("activities.stale").on_field("version"));
    }
    may_touch(ctx, &current.assignee)?;
    Ok(current)
}

/// Staff may finish, move or cancel only what is assigned to them. The
/// action is `.own`, which they can call; whose row it is is decided here.
pub(super) fn may_touch(ctx: &Ctx, assignee: &str) -> Result<()> {
    if ctx.principal().role == Role::Staff && ctx.principal().user != assignee {
        Err(AppError::forbidden("activities.not_yours"))
    } else {
        Ok(())
    }
}

async fn wrote(ctx: &Ctx, id: &str, expected: i64) -> Result<Activity> {
    let current = get(ctx, id).await?;
    if current.version == expected {
        return Err(AppError::conflict("activities.stale").on_field("version"));
    }
    Ok(current)
}
