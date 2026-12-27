//! The company's events (spec 111): for everybody, a department or a team,
//! with who is coming; changed and cancelled by whoever organised them or a
//! manager, those coming told of a cancellation.

use chrono::{DateTime, Duration, NaiveDate, Utc};
use xlarge_platform::clock::{LocalDay, instant, stamp};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    Answer, Answering, Cancelling, Event, EventChange, EventFilter, EventRow, NewEvent,
};

const FIELDS: &str = "record::id(id) AS id, title, starts_at, ends_at, all_day, day, last_day, \
     place, note, audience, department, team, record::id(organiser) AS organiser, \
     fn::named(organiser) AS organiser_email, state, reason, event_type, \
     { LET $event_id = $this.id; \
         count(SELECT VALUE id FROM event_answer WHERE event = $event_id AND coming = true) } AS coming, \
     version";

/// Stages still open for tickets, answers, sessions and a cancellation
/// (spec 190). `planned` is the name a workspace had before this board.
pub fn is_open(state: &str) -> bool {
    matches!(state, "new" | "booked" | "announced" | "planned")
}

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "company_events.admin")
}

pub async fn row(handle: &Handle, id: &str) -> Result<EventRow> {
    let mut found = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('event', $id)"))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<EventRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("company_events.no_such_event").with("id", id))
}

async fn answers(handle: &Handle, id: &str) -> Result<Vec<Answer>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(person) AS person, person.email AS email, person.name AS name,
                    coming, at FROM event_answer
                 WHERE event = type::record('event', $id) ORDER BY at",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

fn when(row: &EventRow, timezone: &str) -> String {
    if row.all_day {
        if row.day == row.last_day {
            row.day.clone()
        } else {
            format!("{} – {}", row.day, row.last_day)
        }
    } else {
        // The day and the time of each, without the zone's name `stamp` adds.
        let parts = |at: DateTime<Utc>| {
            let stamped = stamp(at, timezone);
            let mut words = stamped.split(' ');
            (
                words.next().unwrap_or_default().to_string(),
                words.next().unwrap_or_default().to_string(),
            )
        };
        let ((day, from), (end_day, to)) = (parts(row.starts_at), parts(row.ends_at));
        if day == end_day {
            format!("{day} {from} – {to}")
        } else {
            format!("{day} {from} – {end_day} {to}")
        }
    }
}

/// One event, with who answered and this person's answer.
pub async fn event(ctx: &Ctx, id: &str) -> Result<Event> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let answers = answers(handle, id).await?;
    let mine = answers
        .iter()
        .find(|answer| answer.person == ctx.actor())
        .map(|answer| answer.coming);
    let for_whom = match (row.audience.as_str(), &row.team) {
        ("team", Some(team)) if ctx.workspace_has("teams") => {
            xlarge_module_teams::published::name_of(handle, team).await?
        }
        _ => None,
    };
    let planned = is_open(&row.state);
    let sessions = crate::sessions::shown(handle, id, ctx.timezone()).await?;
    let booths = crate::exhibit::booths(handle, id).await?;
    let spots = crate::booths::spots(handle, id).await?;
    let sponsors = crate::exhibit::sponsors(handle, id).await?;
    let questions = crate::questions::of_event(handle, id).await?;
    let registration_answers = crate::questions::answers_of(handle, id).await?;
    Ok(Event {
        when: when(&row, ctx.timezone()),
        row,
        for_whom,
        answers,
        mine,
        planned,
        sessions,
        booths,
        spots,
        sponsors,
        questions,
        registration_answers,
    })
}

/// The events, the latest to start first, by state, searched by title and
/// place.
pub async fn list(ctx: &Ctx, filter: EventFilter) -> Result<Listing<EventRow>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(title) CONTAINS fn::fold_key($query) OR fn::fold_key(place ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "event",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &EventRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("company_events.bad_day").on_field(field))
}

/// When an event is: two moments where the workspace is, or one whole day.
fn moments(ctx: &Ctx, input: &NewEvent) -> Result<(DateTime<Utc>, DateTime<Utc>, bool)> {
    let timezone = ctx.timezone();
    if let Some(day) = tidy(input.day.clone()) {
        let local = LocalDay {
            date: a_day(&day, "day")?,
            timezone: timezone.to_string(),
        };
        return Ok((
            local.starts_at(),
            local.ends_at() - Duration::seconds(1),
            true,
        ));
    }
    let moment = |text: &Option<String>, field: &str| {
        tidy(text.clone())
            .and_then(|text| instant(&text, timezone))
            .ok_or_else(|| AppError::new("company_events.bad_moment").on_field(field))
    };
    let start = moment(&input.starts_at, "startsAt")?;
    let end = match tidy(input.ends_at.clone()) {
        Some(_) => moment(&input.ends_at, "endsAt")?,
        None => start + Duration::hours(1),
    };
    if end < start {
        return Err(AppError::new("company_events.ends_before_it_starts").on_field("endsAt"));
    }
    Ok((start, end, false))
}

/// A new event, on the board as `new` (spec 190; 1046's first state), for
/// everybody, a department or a team.
pub async fn create(ctx: &Ctx, input: NewEvent) -> Result<Event> {
    let handle = ctx.handle();
    let (start, end, all_day) = moments(ctx, &input)?;
    let audience = tidy(input.audience.clone()).unwrap_or_else(|| "everybody".into());
    let (department, team) = match audience.as_str() {
        "everybody" => (None, None),
        "department" => {
            let department = tidy(input.department.clone()).ok_or_else(|| {
                AppError::new("company_events.which_department").on_field("department")
            })?;
            if !ctx.workspace_has("departments") {
                return Err(
                    AppError::not_found("company_events.no_such_department").on_field("department")
                );
            }
            let found = xlarge_module_departments::published::by_id(handle, &department).await?;
            let Some(found) = found else {
                return Err(
                    AppError::not_found("company_events.no_such_department").on_field("department")
                );
            };
            (Some(found.id), None)
        }
        "team" => {
            let team = tidy(input.team.clone())
                .ok_or_else(|| AppError::new("company_events.which_team").on_field("team"))?;
            if !ctx.workspace_has("teams")
                || xlarge_module_teams::published::name_of(handle, &team)
                    .await?
                    .is_none()
            {
                return Err(AppError::not_found("company_events.no_such_team").on_field("team"));
            }
            (None, Some(team))
        }
        other => {
            return Err(AppError::new("company_events.bad_audience")
                .with("given", other)
                .on_field("audience"));
        }
    };
    let timezone = ctx.timezone();
    let event_type = tidy(input.event_type.clone());
    // Tickets, questions and mails are written in the same transaction as the
    // event. A copy that fails rolls the event back with it. The event table
    // refuses a later delete, so a second commit cannot undo the first.
    let copied = copied_from_type(handle, event_type.as_deref()).await?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('event', $id) SET title = $title,
                 starts_at = <datetime>$start, ends_at = <datetime>$end, all_day = $all_day,
                 day = $day, last_day = $last_day, place = $place ?? NONE, note = $note ?? NONE,
                 audience = $audience, department = $department ?? NONE, team = $team ?? NONE,
                 event_type = $event_type ?? NONE,
                 organiser = type::record('app_user', $me);
             FOR $ticket IN $tickets {
                 CREATE type::record('event_ticket_type', $ticket.id) SET
                     event = type::record('event', $id), name = $ticket.name,
                     price_kurus = $ticket.price, seat_limit = $ticket.seats;
             };
             FOR $question IN $questions {
                 CREATE type::record('event_question', $question.id) SET
                     event = type::record('event', $id), prompt = $question.prompt,
                     kind = $question.kind, scope = $question.scope,
                     choices = $question.choices;
             };
             FOR $mail IN $mails {
                 CREATE type::record('event_mail', $mail.id) SET
                     event = type::record('event', $id), moment = $mail.moment,
                     offset_n = $mail.offset_n, offset_unit = $mail.offset_unit,
                     template = $mail.template;
             };",
        )
        .bind("id", &id)
        .bind("title", input.title.trim())
        .bind("start", start)
        .bind("end", end)
        .bind("all_day", all_day)
        .bind("day", LocalDay::of(start, timezone).to_string())
        .bind("last_day", LocalDay::of(end, timezone).to_string())
        .bind("place", tidy(input.place))
        .bind("note", tidy(input.note))
        .bind("audience", &audience)
        .bind("department", department)
        .bind("team", team)
        .bind("event_type", event_type.clone())
        .bind("me", ctx.actor())
        .bind("tickets", copied.tickets)
        .bind("questions", copied.questions)
        .bind("mails", copied.mails)
        .run()
        .await?;
    event(ctx, &id).await
}

/// What a type copies onto a new event, with fresh ids.
///
/// No type copies nothing. A type with no tickets copies one free ticket
/// named after the type, the same rule as `types::copy_tickets`.
async fn copied_from_type(handle: &Handle, event_type: Option<&str>) -> Result<CopiedFromType> {
    let Some(kind) = event_type else {
        return Ok(CopiedFromType::none());
    };
    let kind = crate::types::one(handle, kind).await?;
    let defaults = crate::types::tickets(handle, &kind.id).await?;
    let tickets = if defaults.is_empty() {
        vec![serde_json::json!({
            "id": ids::new_id(),
            "name": kind.name,
            "price": 0,
            "seats": kind.seat_limit,
        })]
    } else {
        defaults
            .into_iter()
            .map(|ticket| {
                serde_json::json!({
                    "id": ids::new_id(),
                    "name": ticket.name,
                    "price": ticket.price_kurus,
                    "seats": ticket.seat_limit,
                })
            })
            .collect()
    };
    let questions = crate::types::questions(handle, &kind.id)
        .await?
        .into_iter()
        .map(|question| {
            serde_json::json!({
                "id": ids::new_id(),
                "prompt": question.prompt,
                "kind": question.kind,
                "scope": question.scope,
                "choices": question.choices,
            })
        })
        .collect();
    let mails = crate::types::mails(handle, &kind.id)
        .await?
        .into_iter()
        .map(|mail| {
            serde_json::json!({
                "id": ids::new_id(),
                "moment": mail.moment,
                "offset_n": mail.offset_n,
                "offset_unit": mail.offset_unit,
                "template": mail.template,
            })
        })
        .collect();
    Ok(CopiedFromType {
        tickets,
        questions,
        mails,
    })
}

struct CopiedFromType {
    tickets: Vec<serde_json::Value>,
    questions: Vec<serde_json::Value>,
    mails: Vec<serde_json::Value>,
}

impl CopiedFromType {
    fn none() -> Self {
        Self {
            tickets: Vec::new(),
            questions: Vec::new(),
            mails: Vec::new(),
        }
    }
}

pub(crate) fn may_change(ctx: &Ctx, row: &EventRow) -> Result<()> {
    if is_admin(ctx) || row.organiser == ctx.actor() {
        Ok(())
    } else {
        Err(AppError::forbidden("company_events.not_yours"))
    }
}

/// An event's title, place or note at the version read, or it marked done
/// (1059); the organiser's or a manager's.
pub async fn update(ctx: &Ctx, change: EventChange) -> Result<Event> {
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    may_change(ctx, &was)?;
    ctx.remember(&was);
    if let Some(state) = &change.state
        && !matches!(state.as_str(), "new" | "booked" | "announced" | "done")
    {
        return Err(AppError::new("company_events.not_now").on_field("state"));
    }
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('event', $id) SET
                 title = $title ?? title,
                 place = IF $set_place THEN $place ?? NONE ELSE place END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 state = $state ?? state,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"company_events.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("title", tidy(change.title))
        .bind("set_place", change.place.is_some())
        .bind("place", tidy(change.place.flatten()))
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("state", change.state)
        .run()
        .await?;
    event(ctx, &change.id).await
}

/// Whether this person is one an event is for: anybody, a member of its
/// team, or somebody whose staff card is in its department.
async fn is_for(ctx: &Ctx, row: &EventRow) -> Result<bool> {
    let handle = ctx.handle();
    Ok(match row.audience.as_str() {
        "team" => match (&row.team, ctx.workspace_has("teams")) {
            (Some(team), true) => xlarge_module_teams::published::members_of(handle, team)
                .await?
                .iter()
                .any(|member| member == ctx.actor()),
            _ => false,
        },
        "department" => match (&row.department, ctx.workspace_has("employees")) {
            (Some(department), true) => {
                xlarge_module_employees::published::department_of_user(handle, ctx.actor())
                    .await?
                    .as_deref()
                    == Some(department.as_str())
            }
            _ => false,
        },
        _ => true,
    })
}

/// This person's answer: coming or not, changed by answering again.
pub async fn answer(ctx: &Ctx, input: Answering) -> Result<Event> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    if !is_open(&was.state) {
        return Err(AppError::new("company_events.not_planned").on_field("coming"));
    }
    if !is_for(ctx, &was).await? && was.organiser != ctx.actor() {
        return Err(AppError::forbidden("company_events.not_for_you"));
    }
    handle
        .guarded(
            "LET $answer = type::record('event_answer', [$event, $me]);
             UPSERT $answer SET event = type::record('event', $event),
                 person = type::record('app_user', $me), coming = $coming;",
        )
        .bind("event", &input.id)
        .bind("me", ctx.actor())
        .bind("coming", input.coming)
        .run()
        .await?;
    event(ctx, &input.id).await
}

/// Cancelled, with the reason, and those coming told, each once.
pub async fn cancel(ctx: &Ctx, input: Cancelling) -> Result<Event> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_change(ctx, &was)?;
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("company_events.reason_needed").on_field("reason"))?;
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('event', $id) SET state = 'cancelled',
                 reason = $reason, version = version + 1
                 WHERE version = $version AND state IN ['new', 'booked', 'announced', 'planned'] RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"company_events.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &input.id)
        .bind("version", input.version)
        .bind("reason", &reason)
        .run()
        .await?;
    let now = event(ctx, &input.id).await?;
    for answer in now.answers.iter().filter(|answer| answer.coming) {
        if answer.person == ctx.actor() {
            continue;
        }
        xlarge_platform::notify::raise(
            handle,
            Message::to(
                To::Person(answer.person.clone()),
                "company_events.alert.cancelled",
            )
            .with(serde_json::json!({
                "title": now.row.title,
                "when": now.when,
                "reason": reason,
            }))
            .pointing_at("screen:company_events.event")
            .once_about(
                format!("company_events.cancelled@{}", answer.person),
                now.row.id.clone(),
            )
            .sent_by(ctx.actor().to_string()),
        )
        .await?;
    }
    Ok(now)
}

/// The events between two days, for the month (spec 111): on the day they
/// start, at their moment unless they take the day, not cancelled.
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, day, IF all_day THEN NONE ELSE starts_at END AS start,
                    IF all_day THEN NONE ELSE ends_at END AS end, title,
                    'screen:company_events.event' AS screen,
                    IF state = 'done' THEN 'success' ELSE 'info' END AS tone
                 FROM event
                 WHERE state != 'cancelled' AND day <= $to AND last_day >= $from
                 ORDER BY starts_at",
        )
        .bind(("from", range.from))
        .bind(("to", range.to))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}
