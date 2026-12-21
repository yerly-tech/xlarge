//! Writing calendar events: adding, changing, and answering an invitation.

use xlarge_platform::clock::LocalDay;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use super::{
    Answering, EVENT_FIELDS, EventChange, EventMade, Invitation, KeptEvent, KeptInvite, NewEvent,
    moment, reminded, stored_rule, title_of, write_event,
};

pub async fn add(ctx: &Ctx, input: NewEvent) -> Result<EventMade> {
    let title = title_of(&input.title)?;
    let start = moment(ctx, &input.starts_at, "startsAt")?;
    let end = moment(ctx, &input.ends_at, "endsAt")?;
    write_event(
        ctx,
        &title,
        start,
        end,
        input.rrule.as_deref(),
        input.reminders,
        &input.people,
    )
    .await
}

/// Move or change one event. Its reminders follow it: a reminder is read from
/// the event's start each time the job runs, so a moved event is reminded at
/// its new time and its old one sends nothing.
pub async fn update(ctx: &Ctx, change: EventChange) -> Result<EventMade> {
    let id = change.id.trim().trim_start_matches("calendar_event:");
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {EVENT_FIELDS} FROM type::record('calendar_event', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let event: Option<KeptEvent> = found.take(0).map_err(AppError::from)?;
    let Some(event) = event else {
        return Err(AppError::not_found("meetings.no_such_event").with("id", id));
    };
    if event.organiser != ctx.actor() {
        return Err(AppError::forbidden("meetings.not_yours"));
    }
    let title = match change.title {
        Some(title) => title_of(&title)?,
        None => event.title.clone(),
    };
    let start = match change.starts_at.as_deref() {
        Some(typed) => moment(ctx, typed, "startsAt")?,
        None => event.starts_at,
    };
    let end = match change.ends_at.as_deref() {
        Some(typed) => moment(ctx, typed, "endsAt")?,
        None => event.ends_at,
    };
    if end < start {
        return Err(AppError::new("meetings.ends_before_it_starts").on_field("endsAt"));
    }
    let rrule = match change.rrule.as_deref() {
        Some(text) if text.trim().is_empty() => None,
        Some(text) => stored_rule(Some(text))?,
        None => event.rrule,
    };
    let keep_reminders = change.reminders.is_none();
    let reminders = match change.reminders {
        Some(reminders) => reminded(reminders)?,
        None => Vec::new(),
    };
    let day = LocalDay::of(start, ctx.timezone()).to_string();
    ctx.handle()
        .guarded(
            "LET $moved = (UPDATE type::record('calendar_event', $id) SET title = $title,
                 starts_at = <datetime> $start, ends_at = <datetime> $end, day = $day,
                 rrule = $rrule ?? NONE, reminders = IF $keep THEN reminders ELSE $reminders END,
                 version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"meetings.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", id.to_string())
        .bind("version", change.version)
        .bind("title", title.clone())
        .bind("start", start)
        .bind("end", end)
        .bind("day", day)
        .bind("rrule", rrule.clone())
        .bind(
            "reminders",
            serde_json::to_value(&reminders)
                .map_err(|_| AppError::internal("meetings.bad_reminder"))?,
        )
        .bind("keep", keep_reminders)
        .run()
        .await?;
    Ok(EventMade {
        id: id.to_string(),
        title,
        rrule,
    })
}

pub async fn answer(ctx: &Ctx, input: Answering) -> Result<Invitation> {
    let answer = match input.answer.trim().to_ascii_lowercase().as_str() {
        "accepted" => "accepted",
        "declined" => "declined",
        _ => return Err(AppError::new("meetings.bad_answer").on_field("answer")),
    };
    let event = input.event.trim().trim_start_matches("calendar_event:");
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, person.email AS email, answer FROM calendar_invite
                 WHERE event = type::record('calendar_event', $event)
                   AND person = type::record('app_user', $me)",
        )
        .bind(("event", event.to_string()))
        .bind(("me", ctx.actor().to_string()))
        .await
        .map_err(AppError::from)?;
    let invite: Option<KeptInvite> = found.take(0).map_err(AppError::from)?;
    let Some(invite) = invite else {
        return Err(AppError::new("meetings.not_invited").on_field("event"));
    };
    ctx.handle()
        .guarded(
            "UPDATE type::record('calendar_invite', $id) SET answer = $answer, version = version + 1;",
        )
        .bind("id", &invite.id)
        .bind("answer", answer)
        .run()
        .await?;
    Ok(Invitation {
        id: invite.id,
        event: event.to_string(),
        answer: answer.to_string(),
    })
}
