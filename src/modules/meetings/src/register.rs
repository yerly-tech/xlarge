//! The register of meetings (spec 124): numbered, with who attends, an
//! agenda and the minutes; planned, then held with its minutes or cancelled
//! with why, by whoever organised it or a manager, those attending told; on
//! the month with every other dated thing. And the action items decided in
//! them: a person, a due day and what to do, closed and reopened, deleted
//! only while open, overdue on the person's bell once.

use chrono::{DateTime, Duration, Utc};
use xlarge_platform::clock::{LocalDay, instant, stamp};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::notify::{Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    ActionAt, ActionFilter, ActionItem, ActionRow, Attendee, Cancelling, Holding, Inviting,
    Meeting, MeetingChange, MeetingFilter, MeetingRow, NewAction, NewMeeting, Pickable,
};

/// The meetings' numbers: TOP-2026-0001.
pub const SERIES: &str = "meetings.meeting";

const FIELDS: &str = "record::id(id) AS id, code, title, starts_at, ends_at, day, place, agenda, \
     minutes, record::id(organiser) AS organiser, fn::named(organiser) AS organiser_email, deal, state, \
     reason, { LET $meeting = $this.id; \
         count(SELECT VALUE id FROM meeting_action WHERE meeting = $meeting AND state = 'open') } \
     AS open_actions, version";

const ACTION_FIELDS: &str = "record::id(id) AS id, record::id(meeting) AS meeting, \
     meeting.code AS meeting_code, meeting.title AS meeting_title, record::id(person) AS person, \
     person.email AS email, due_on, text, state, closed_on, version";

const STALE: &str = "{\"code\":\"meetings.stale\",\"field\":\"version\"}";

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "meetings.admin")
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "TOP-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

pub async fn row(handle: &Handle, id: &str) -> Result<MeetingRow> {
    let mut found = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('meeting', $id)"))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<MeetingRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("meetings.no_such_meeting").with("id", id))
}

async fn attendees(handle: &Handle, id: &str) -> Result<Vec<Attendee>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE attendees.map(|$a| {
                 person: record::id($a), email: $a.email, name: $a.name
             }) FROM type::record('meeting', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let lists: Vec<Vec<Attendee>> = found.take(0).map_err(AppError::from)?;
    Ok(lists.into_iter().next().unwrap_or_default())
}

fn standing(row: &ActionRow, today: &str) -> String {
    match row.state.as_str() {
        "open" if row.due_on.as_str() < today => "overdue".into(),
        state => state.into(),
    }
}

fn is_open(row: &ActionRow) -> bool {
    row.state == "open"
}

fn item(row: ActionRow, today: &str) -> ActionItem {
    ActionItem {
        standing: standing(&row, today),
        open: is_open(&row),
        closed: row.state == "closed",
        row,
    }
}

async fn actions_of(ctx: &Ctx, id: &str) -> Result<Vec<ActionItem>> {
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {ACTION_FIELDS} FROM meeting_action
                 WHERE meeting = type::record('meeting', $id) ORDER BY due_on, id"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ActionRow> = found.take(0).map_err(AppError::from)?;
    let day = today(ctx);
    Ok(rows.into_iter().map(|row| item(row, &day)).collect())
}

fn when(row: &MeetingRow, timezone: &str) -> String {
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

fn planned(row: &MeetingRow) -> bool {
    row.state == "planned"
}
fn not_cancelled(row: &MeetingRow) -> bool {
    row.state != "cancelled"
}
fn may_remove(row: &MeetingRow, person: &str) -> bool {
    person != row.organiser
}

/// One meeting, with who attends and its action items.
pub async fn meeting(ctx: &Ctx, id: &str) -> Result<Meeting> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let attendees = attendees(handle, &row.id).await?;
    let actions = actions_of(ctx, &row.id).await?;
    let may = may_change(ctx, &row).is_ok();
    let may_plan = may && planned(&row);
    let removable: Vec<_> = attendees
        .iter()
        .filter(|a| may_plan && a.email.is_some() && may_remove(&row, &a.person))
        .cloned()
        .collect();
    Ok(Meeting {
        may_plan,
        may_uninvite: !removable.is_empty(),
        removable,
        may_add_action: may && not_cancelled(&row),
        when: when(&row, ctx.timezone()),
        planned: planned(&row),
        open: not_cancelled(&row),
        row,
        attendees,
        actions,
    })
}

/// The meetings, the latest first, by state, searched by number, title and
/// place.
pub async fn list(ctx: &Ctx, filter: MeetingFilter) -> Result<Listing<MeetingRow>> {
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
            "(fn::fold_key(code) CONTAINS fn::fold_key($query)
              OR fn::fold_key(title) CONTAINS fn::fold_key($query)
              OR fn::fold_key(place ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "meeting",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &MeetingRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

fn moment(ctx: &Ctx, typed: &str, field: &str) -> Result<DateTime<Utc>> {
    instant(typed, ctx.timezone())
        .ok_or_else(|| AppError::new("meetings.bad_moment").on_field(field))
}

fn a_day(text: &str, field: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("meetings.bad_day").on_field(field))
}

/// An account, by its e-mail, that may be invited or given an action item.
pub(crate) async fn person(ctx: &Ctx, email: &str, field: &str) -> Result<String> {
    let user = xlarge_platform::identity::get_user(ctx.handle(), email.trim())
        .await
        .map_err(|_| AppError::not_found("meetings.no_such_person").on_field(field))?;
    // Invited and not signed in yet is somebody too; one switched off or
    // erased is nobody to invite.
    if matches!(user.state.as_str(), "disabled" | "deleted") {
        return Err(AppError::new("meetings.no_such_person").on_field(field));
    }
    Ok(user.id)
}

async fn tell(
    ctx: &Ctx,
    whom: &str,
    code: &str,
    meeting: &Meeting,
    extra: serde_json::Value,
    once: &str,
) -> Result<()> {
    if whom == ctx.actor() {
        return Ok(());
    }
    let mut params = serde_json::json!({
        "code": meeting.row.code,
        "title": meeting.row.title,
        "when": meeting.when,
    });
    if let (Some(params), Some(extra)) = (params.as_object_mut(), extra.as_object()) {
        params.extend(extra.clone());
    }
    xlarge_platform::notify::raise(
        ctx.handle(),
        Message::to(To::Person(whom.to_string()), code)
            .with(params)
            .pointing_at("screen:meetings.meeting")
            .once_about(format!("{once}@{whom}"), meeting.row.id.clone())
            .sent_by(ctx.actor().to_string()),
    )
    .await
    .map(|_| ())
}

/// A new meeting, numbered and planned, its organiser attending; an hour
/// long unless its end is given.
pub async fn create(ctx: &Ctx, input: NewMeeting) -> Result<Meeting> {
    let handle = ctx.handle();
    let start = moment(ctx, &input.starts_at, "startsAt")?;
    let end = match tidy(input.ends_at) {
        Some(typed) => moment(ctx, &typed, "endsAt")?,
        None => start + Duration::hours(1),
    };
    if end < start {
        return Err(AppError::new("meetings.ends_before_it_starts").on_field("endsAt"));
    }
    the_series(handle).await?;
    let period = series::period_at(series::Reset::Yearly, start, ctx.timezone());
    let take = series::taking(SERIES, &period, "code")?;
    let id = xlarge_platform::ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, SERIES, &period, async {
        handle
            .conn()
            .query("SELECT VALUE code FROM meeting")
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('meeting', $id) SET code = $code, title = $title,
                 starts_at = <datetime> $start, ends_at = <datetime> $end, day = $day,
                 place = $place ?? NONE, agenda = $agenda ?? NONE,
                 attendees = [type::record('app_user', $me)],
                 organiser = type::record('app_user', $me);"
        ))
        .bind("id", &id)
        .bind("title", input.title.trim())
        .bind("start", start)
        .bind("end", end)
        .bind("day", LocalDay::of(start, ctx.timezone()).to_string())
        .bind("place", tidy(input.place))
        .bind("agenda", tidy(input.agenda))
        .bind("me", ctx.actor())
        .run()
        .await?;
    meeting(ctx, &id).await
}

/// A meeting planned from a deal. The deal and everyone attending are written
/// in the same statement as the meeting, so a failure leaves nothing and a
/// retry does not find a meeting that names no deal. The bell comes after:
/// the row is already kept, and handing a failed bell back would make the
/// caller plan another.
pub(crate) async fn plan_for_deal(
    ctx: &Ctx,
    deal: &str,
    title: &str,
    starts_at: &str,
    ends_at: Option<String>,
    people: &[String],
) -> Result<Meeting> {
    let handle = ctx.handle();
    let start = moment(ctx, starts_at, "startsAt")?;
    let end = match tidy(ends_at) {
        Some(typed) => moment(ctx, &typed, "endsAt")?,
        None => start + Duration::hours(1),
    };
    if end < start {
        return Err(AppError::new("meetings.ends_before_it_starts").on_field("endsAt"));
    }
    let mut attending = vec![ctx.actor().to_string()];
    for person in people {
        if !attending.iter().any(|one| one == person) {
            attending.push(person.clone());
        }
    }
    the_series(handle).await?;
    let period = series::period_at(series::Reset::Yearly, start, ctx.timezone());
    let take = series::taking(SERIES, &period, "code")?;
    let id = xlarge_platform::ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, SERIES, &period, async {
        handle
            .conn()
            .query("SELECT VALUE code FROM meeting")
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('meeting', $id) SET code = $code, title = $title,
                 starts_at = <datetime> $start, ends_at = <datetime> $end, day = $day,
                 deal = $deal,
                 attendees = $people.map(|$person| type::record('app_user', $person)),
                 organiser = type::record('app_user', $me);"
        ))
        .bind("id", &id)
        .bind("title", title.trim())
        .bind("start", start)
        .bind("end", end)
        .bind("day", LocalDay::of(start, ctx.timezone()).to_string())
        .bind("deal", deal.to_string())
        .bind("people", &attending)
        .bind("me", ctx.actor())
        .run()
        .await?;
    let now = meeting(ctx, &id).await?;
    for attendee in &now.attendees {
        let _ = tell(
            ctx,
            &attendee.person,
            "meetings.alert.invited",
            &now,
            serde_json::json!({}),
            "meetings.invited",
        )
        .await;
    }
    Ok(now)
}

pub(crate) fn may_change(ctx: &Ctx, row: &MeetingRow) -> Result<()> {
    if is_admin(ctx) || row.organiser == ctx.actor() {
        Ok(())
    } else {
        Err(AppError::forbidden("meetings.not_yours"))
    }
}

/// A meeting's title, place or agenda while it is planned, or its minutes
/// once held, at the version read; the organiser's or a manager's.
pub async fn update(ctx: &Ctx, change: MeetingChange) -> Result<Meeting> {
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    may_change(ctx, &was)?;
    let plans = change.title.is_some() || change.place.is_some() || change.agenda.is_some();
    if plans && !planned(&was) {
        return Err(AppError::new("meetings.not_planned").on_field("state"));
    }
    if change.minutes.is_some() && !not_cancelled(&was) {
        return Err(AppError::new("meetings.cancelled").on_field("minutes"));
    }
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('meeting', $id) SET
                 title = $title ?? title,
                 place = IF $set_place THEN $place ?? NONE ELSE place END,
                 agenda = IF $set_agenda THEN $agenda ?? NONE ELSE agenda END,
                 minutes = $minutes ?? minutes,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("title", tidy(change.title))
        .bind("set_place", change.place.is_some())
        .bind("place", tidy(change.place.flatten()))
        .bind("set_agenda", change.agenda.is_some())
        .bind("agenda", tidy(change.agenda.flatten()))
        .bind("minutes", tidy(change.minutes))
        .run()
        .await?;
    meeting(ctx, &was.id).await
}

/// Planned to held with its minutes, at the version read and from planned
/// only (899, 959).
pub async fn hold(ctx: &Ctx, input: Holding) -> Result<Meeting> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_change(ctx, &was)?;
    let minutes = tidy(Some(input.minutes))
        .ok_or_else(|| AppError::new("meetings.minutes_needed").on_field("minutes"))?;
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('meeting', $id) SET state = 'held',
                 minutes = $minutes, version = version + 1
                 WHERE version = $version AND state = 'planned' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("minutes", minutes)
        .run()
        .await?;
    meeting(ctx, &was.id).await
}

/// Planned to cancelled with the reason, those attending told, each once.
pub async fn cancel(ctx: &Ctx, input: Cancelling) -> Result<Meeting> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_change(ctx, &was)?;
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("meetings.reason_needed").on_field("reason"))?;
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('meeting', $id) SET state = 'cancelled',
                 reason = $reason, version = version + 1
                 WHERE version = $version AND state = 'planned' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("reason", &reason)
        .run()
        .await?;
    let now = meeting(ctx, &was.id).await?;
    for attendee in &now.attendees {
        tell(
            ctx,
            &attendee.person,
            "meetings.alert.cancelled",
            &now,
            serde_json::json!({ "reason": reason }),
            "meetings.cancelled",
        )
        .await?;
    }
    Ok(now)
}

/// One more who attends a planned meeting, told once; somebody already
/// attending is no change.
pub async fn invite(ctx: &Ctx, input: Inviting) -> Result<Meeting> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_change(ctx, &was)?;
    if !planned(&was) {
        return Err(AppError::new("meetings.not_planned").on_field("person"));
    }
    let whom = person(ctx, &input.person, "person").await?;
    // Already attending is no change. An update that left the version where
    // it was would be refused by the version rule, so this writes nothing.
    let current = meeting(ctx, &was.id).await?;
    if current
        .attendees
        .iter()
        .any(|attendee| attendee.person == whom)
    {
        return Ok(current);
    }
    // At the state read, in the statement: a cancellation at once refuses it.
    handle
        .guarded(format!(
            "LET $added = (UPDATE type::record('meeting', $id)
                 SET attendees += type::record('app_user', $whom), version = version + 1
                 WHERE state = 'planned' RETURN VALUE id);
             IF array::len($added) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("whom", &whom)
        .run()
        .await?;
    let now = meeting(ctx, &was.id).await?;
    tell(
        ctx,
        &whom,
        "meetings.alert.invited",
        &now,
        serde_json::json!({}),
        "meetings.invited",
    )
    .await?;
    Ok(now)
}

/// One less who attends a planned meeting; the organiser always attends.
pub async fn uninvite(ctx: &Ctx, input: Inviting) -> Result<Meeting> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_change(ctx, &was)?;
    if !planned(&was) {
        return Err(AppError::new("meetings.not_planned").on_field("person"));
    }
    let whom = person(ctx, &input.person, "person").await?;
    if !may_remove(&was, &whom) {
        return Err(AppError::new("meetings.organiser_attends").on_field("person"));
    }
    handle
        .guarded(format!(
            "LET $taken = (UPDATE type::record('meeting', $id)
                 SET attendees -= type::record('app_user', $whom), version = version + 1
                 WHERE state = 'planned' RETURN VALUE id);
             IF array::len($taken) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("whom", &whom)
        .run()
        .await?;
    meeting(ctx, &was.id).await
}

// ───────────────────────────── action items ─────────────────────────────

pub async fn action_row(handle: &Handle, id: &str) -> Result<ActionRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {ACTION_FIELDS} FROM type::record('meeting_action', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<ActionRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("meetings.no_such_action").with("id", id))
}

/// One action item, with where it stands today.
pub async fn action(ctx: &Ctx, id: &str) -> Result<ActionItem> {
    let row = action_row(ctx.handle(), id).await?;
    Ok(item(row, &today(ctx)))
}

/// An action item decided in a meeting not cancelled: a person, a due day
/// and what to do; the person told once.
pub async fn add_action(ctx: &Ctx, input: NewAction) -> Result<Meeting> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_change(ctx, &was)?;
    let whom = person(ctx, &input.person, "person").await?;
    let due = a_day(&input.due_on, "dueOn")?;
    let text = tidy(Some(input.text))
        .filter(|text| text.chars().count() <= 1000)
        .ok_or_else(|| AppError::new("meetings.say_it").on_field("text"))?;
    let id = xlarge_platform::ids::new_id();
    handle
        .guarded(
            "IF type::record('meeting', $meeting).state = 'cancelled' {
                 THROW '{\"code\":\"meetings.cancelled\",\"field\":\"state\"}'
             };
             CREATE type::record('meeting_action', $id) SET
                 meeting = type::record('meeting', $meeting),
                 person = type::record('app_user', $whom), due_on = $due, text = $text,
                 created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("meeting", &was.id)
        .bind("whom", &whom)
        .bind("due", &due)
        .bind("text", &text)
        .bind("me", ctx.actor())
        .run()
        .await?;
    let now = meeting(ctx, &was.id).await?;
    tell(
        ctx,
        &whom,
        "meetings.alert.given",
        &now,
        serde_json::json!({ "text": text, "due": due }),
        &format!("meetings.given.{id}"),
    )
    .await?;
    Ok(now)
}

/// Whoever it is given to, whoever organised the meeting, or a manager.
pub(crate) async fn may_move(ctx: &Ctx, action: &ActionRow) -> Result<()> {
    if is_admin(ctx) || action.person == ctx.actor() {
        return Ok(());
    }
    let meeting = row(ctx.handle(), &action.meeting).await?;
    may_change(ctx, &meeting)
}

async fn step(ctx: &Ctx, at: ActionAt, from: &str, to: &str) -> Result<ActionItem> {
    let handle = ctx.handle();
    let was = action_row(handle, &at.id).await?;
    may_move(ctx, &was).await?;
    // Closing writes the day it was closed; reopening clears it (960).
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('meeting_action', $id) SET state = $to,
                 closed_on = IF $to = 'closed' THEN $today ELSE NONE END,
                 version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("from", from)
        .bind("to", to)
        .bind("today", today(ctx))
        .run()
        .await?;
    action(ctx, &was.id).await
}

pub async fn close_action(ctx: &Ctx, at: ActionAt) -> Result<ActionItem> {
    step(ctx, at, "open", "closed").await
}

pub async fn reopen_action(ctx: &Ctx, at: ActionAt) -> Result<ActionItem> {
    step(ctx, at, "closed", "open").await
}

/// An open action item deleted by whoever organised its meeting or a
/// manager; one already gone deletes nothing and is no fault (910). Answers
/// how many went and the meeting it was of.
pub async fn delete_action(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let Ok(was) = action_row(handle, id).await else {
        return Ok(serde_json::json!({ "deleted": 0 }));
    };
    let meeting = row(handle, &was.meeting).await?;
    may_change(ctx, &meeting)?;
    if !is_open(&was) {
        return Err(AppError::new("meetings.closed_is_kept").on_field("state"));
    }
    let gone = handle
        .guarded(
            "LET $gone = (DELETE type::record('meeting_action', $id) WHERE state = 'open' RETURN BEFORE);
             IF array::len($gone) = 0 { THROW '{\"code\":\"meetings.gone\"}' };",
        )
        .bind("id", &was.id)
        .run()
        .await;
    let deleted = match gone {
        Ok(_) => 1,
        Err(err) if err.code == "meetings.gone" => 0,
        Err(err) => return Err(err),
    };
    Ok(serde_json::json!({
        "deleted": deleted,
        "next": { "screen": "screen:meetings.meeting", "about": { "id": meeting.id } },
    }))
}

/// The action items, soonest due first: this person's or everybody's, open
/// (overdue among them), overdue, closed or all; searched by what to do.
/// A page, by due day and id. Overdue and the search are in the query, so a
/// later page is not a slice of a capped list.
pub async fn actions(ctx: &Ctx, filter: ActionFilter) -> Result<Listing<ActionItem>> {
    let everybody = tidy(filter.whose).as_deref() == Some("everybody");
    let wanted = tidy(filter.standing).unwrap_or_else(|| "open".into());
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let day = today(ctx);
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    binds.push(("me", serde_json::json!(ctx.actor().to_string())));
    binds.push(("today", serde_json::json!(day.clone())));
    if !everybody {
        conditions.push("person = type::record('app_user', $me)");
    }
    match wanted.as_str() {
        "overdue" => conditions.push("state = 'open' AND due_on < $today"),
        "open" => conditions.push("state = 'open'"),
        "closed" => conditions.push("state = 'closed'"),
        _ => {}
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(text) CONTAINS fn::fold_key($query)
              OR fn::fold_key(meeting.code ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    let found = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "meeting_action",
            fields: ACTION_FIELDS,
            order_by: "due_on",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ActionRow| Cursor::at(row.due_on.clone(), row.id.clone()),
    )
    .await?;
    Ok(Listing {
        rows: found.rows.into_iter().map(|row| item(row, &day)).collect(),
        next_cursor: found.next_cursor,
    })
}

/// Everybody who may sign in, to invite or to give an action item to.
pub async fn people(handle: &Handle, page: &Page) -> Result<Listing<Pickable>> {
    let listing = xlarge_platform::identity::people_for_work(handle, page).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Pickable {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

/// The meetings between two days, for the month (spec 111), not cancelled.
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, day, starts_at AS start, ends_at AS end,
                    string::concat(code, ' ', title) AS title,
                    'screen:meetings.meeting' AS screen,
                    IF state = 'held' THEN 'success' ELSE 'info' END AS tone
                 FROM meeting
                 WHERE state != 'cancelled' AND day >= $from AND day <= $to
                 ORDER BY starts_at",
        )
        .bind(("from", range.from))
        .bind(("to", range.to))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

/// The bell: an open action item past its day, to its person, once.
pub async fn bell_rules(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "meetings.overdue".into(),
            name: "An action item past its day".into(),
            query: "SELECT string::concat(record::id(id), '@overdue') AS id, text, \
                    due_on AS due, meeting.code AS code, record::id(person) AS to \
                    FROM meeting_action WHERE state = 'open' AND due_on < $today"
                .into(),
            code: "meetings.alert.overdue".into(),
            level: Some(Level::Warning),
            role: Some(Role::Staff),
            link: Some("screen:meetings.actions".into()),
        },
    )
    .await
    .map(|_| ())
}
