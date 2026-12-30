use chrono::{DateTime, Duration, Utc};
use xlarge_platform::clock::{LocalDay, instant, stamp};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    Appointment, AppointmentRow, Assigning, At, Booking, Cancelling, Filter, Pickable, TypeRow,
};

use super::settings::settings;
use super::slots::grid;
use super::types::{limited, type_row};
use super::{FIELDS, STALE, a_day, slot_key, today};

const NOT_NOW: &str = "{\"code\":\"appointment.not_now\",\"field\":\"state\"}";

// ───────────────────────────── appointments ─────────────────────────────

pub async fn row(handle: &Handle, id: &str) -> Result<AppointmentRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('appointment', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<AppointmentRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("appointment.no_such_appointment").with("id", id))
}

fn when(row: &AppointmentRow, timezone: &str) -> String {
    let from = stamp(row.starts_at, timezone);
    let to = stamp(row.ends_at, timezone);
    let day_and_time = |text: &str| {
        let mut words = text.split(' ');
        (
            words.next().unwrap_or_default().to_string(),
            words.next().unwrap_or_default().to_string(),
        )
    };
    let ((day, start), (_, end)) = (day_and_time(&from), day_and_time(&to));
    format!("{day} {start} – {end}")
}

pub(super) async fn shown(ctx: &Ctx, row: AppointmentRow) -> Result<Appointment> {
    let partner_name = xlarge_module_partners::published::by_id(ctx.handle(), &row.partner)
        .await?
        .map(|partner| partner.name);
    Ok(Appointment {
        when: when(&row, ctx.timezone()),
        booked: row.state == "booked",
        can_cancel: false,
        partner_name,
        row,
    })
}

pub async fn appointment(ctx: &Ctx, id: &str) -> Result<Appointment> {
    let row = row(ctx.handle(), id).await?;
    shown(ctx, row).await
}

/// The appointments of a day, or from today on, soonest first, by state,
/// searched by type and note.
pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<Appointment>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    match tidy(filter.day) {
        Some(day) => {
            conditions.push("day = $day");
            binds.push((
                "day",
                serde_json::json!(a_day(&day, "day")?.format("%Y-%m-%d").to_string()),
            ));
        }
        None => {
            conditions.push("day >= $from");
            binds.push((
                "from",
                serde_json::json!(today(ctx).format("%Y-%m-%d").to_string()),
            ));
        }
    }
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(kind.name) CONTAINS fn::fold_key($query)
              OR fn::fold_key(note ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "appointment",
            fields: FIELDS,
            order_by: "starts_at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &AppointmentRow| Cursor::at(row.starts_at.to_rfc3339(), row.id.clone()),
    )
    .await?;
    let mut rows = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        rows.push(shown(ctx, row).await?);
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

/// An account, by its e-mail, that may take an appointment.
async fn person(ctx: &Ctx, email: &str) -> Result<String> {
    let user = xlarge_platform::identity::get_user(ctx.handle(), email.trim())
        .await
        .map_err(|_| AppError::not_found("appointment.no_such_person").on_field("taker"))?;
    if matches!(user.state.as_str(), "disabled" | "deleted") {
        return Err(AppError::new("appointment.no_such_person").on_field("taker"));
    }
    Ok(user.id)
}

/// Where a start lies on a type's grid (869), and its slot's key.
fn on_the_grid(
    ctx: &Ctx,
    row: &TypeRow,
    starts_at: &str,
) -> Result<(DateTime<Utc>, DateTime<Utc>, String)> {
    let at = instant(starts_at, ctx.timezone())
        .ok_or_else(|| AppError::new("appointment.bad_moment").on_field("startsAt"))?;
    let day = LocalDay::of(at, ctx.timezone()).date;
    let on = grid(row, day, ctx.timezone())
        .into_iter()
        .any(|(_, _, start)| start == at);
    if !on {
        return Err(AppError::new("appointment.off_the_grid").on_field("startsAt"));
    }
    if at <= ctx.now() {
        return Err(AppError::new("appointment.in_the_past").on_field("startsAt"));
    }
    Ok((
        at,
        at + Duration::minutes(row.minutes),
        day.format("%Y-%m-%d").to_string(),
    ))
}

/// A booking on a type's grid: the slot's place taken where one is left,
/// the customer holding it once, and whoever takes it free then, all in the
/// statement that books it (867, 869, 870, 1061, 1089, 1116).
pub(super) async fn book(
    ctx: &Ctx,
    kind: &str,
    partner: &str,
    starts_at: &str,
    taker: Option<String>,
    note: Option<String>,
    from_portal: bool,
) -> Result<Appointment> {
    let handle = ctx.handle();
    let row = type_row(handle, kind).await?;
    if row.archived {
        return Err(AppError::new("appointment.put_away").on_field("kind"));
    }
    if from_portal && (!row.bookable || !settings(handle).await?.portal_on) {
        return Err(AppError::forbidden("appointment.not_bookable"));
    }
    if xlarge_module_partners::published::by_id(handle, partner)
        .await?
        .is_none()
    {
        return Err(AppError::not_found("appointment.no_such_partner").on_field("partner"));
    }
    let (start, end, day) = on_the_grid(ctx, &row, starts_at)?;
    let taker = match taker {
        Some(email) => Some(person(ctx, &email).await?),
        None => None,
    };
    let key = slot_key(start);
    let note = limited(note, "note", 1000)?;
    let id = xlarge_platform::ids::new_id();
    let made = handle
        .guarded(
            "LET $counted = (UPSERT type::record('appointment_slot', [$kind, $key])
                 SET taken += 1 RETURN VALUE taken);
             IF $counted[0] > $capacity { THROW '{\"code\":\"appointment.full\",\"field\":\"startsAt\"}' };
             IF ($taker ?? NONE) != NONE {
                 UPSERT type::record('appointment_taker_day', [$taker, $day]) SET touched += 1;
                 IF array::len(SELECT VALUE id FROM appointment
                         WHERE taker = type::record('app_user', $taker) AND state = 'booked'
                           AND starts_at < <datetime> $end AND ends_at > <datetime> $start) > 0 {
                     THROW '{\"code\":\"appointment.taker_busy\",\"field\":\"taker\"}'
                 };
             };
             CREATE type::record('appointment', $id) SET
                 kind = type::record('appointment_type', $kind), partner = $partner,
                 starts_at = <datetime> $start, ends_at = <datetime> $end, day = $day,
                 taker = IF ($taker ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $taker) END,
                 note = $note ?? NONE, from_portal = $portal, holds = $holds,
                 created_by = IF $portal THEN NONE ELSE type::record('app_user', $me) END;",
        )
        .bind("id", &id)
        .bind("kind", &row.id)
        .bind("key", &key)
        .bind("capacity", row.capacity)
        .bind("taker", taker)
        .bind("day", &day)
        .bind("start", start)
        .bind("end", end)
        .bind("partner", partner)
        .bind("note", note)
        .bind("portal", from_portal)
        .bind("holds", format!("{}|{key}|{partner}", row.id))
        .bind("me", ctx.actor())
        .run()
        .await;
    if let Err(err) = made {
        if err.code == "db.duplicate" || (err.status == 409 && err.code != "db.conflict") {
            return Err(AppError::conflict("appointment.booked_already").on_field("startsAt"));
        }
        return Err(err);
    }
    appointment(ctx, &id).await
}

/// A booking by the staff, for any type in use, a customer may book or not.
pub async fn create(ctx: &Ctx, input: Booking) -> Result<Appointment> {
    let partner = input
        .partner
        .trim()
        .trim_start_matches("partner:")
        .to_string();
    book(
        ctx,
        &input.kind,
        &partner,
        &input.starts_at,
        tidy(input.taker),
        input.note,
        false,
    )
    .await
}

/// Done or a no-show, from booked at the version read (1097).
async fn close(ctx: &Ctx, at: At, to: &str) -> Result<Appointment> {
    let was = row(ctx.handle(), &at.id).await?;
    ctx.handle()
        .guarded(format!(
            "LET $r = (SELECT version, state FROM ONLY type::record('appointment', $id));
             IF $r.version != $version {{ THROW '{STALE}' }};
             IF $r.state != 'booked' {{ THROW '{NOT_NOW}' }};
             LET $moved = (UPDATE type::record('appointment', $id) SET state = $to, holds = NONE,
                 version = version + 1
                 WHERE version = $version AND state = 'booked' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("to", to)
        .run()
        .await?;
    appointment(ctx, &was.id).await
}

pub async fn done(ctx: &Ctx, at: At) -> Result<Appointment> {
    close(ctx, at, "done").await
}

pub async fn no_show(ctx: &Ctx, at: At) -> Result<Appointment> {
    close(ctx, at, "no_show").await
}

/// Cancelled from booked at the version read, who cancelled kept, and the
/// slot's place given back in the same statement (874).
pub(super) async fn cancel_as(
    ctx: &Ctx,
    was: &AppointmentRow,
    version: i64,
    by_customer: bool,
    reason: Option<String>,
) -> Result<()> {
    let reason = limited(reason, "reason", 500)?;
    ctx.handle()
        .guarded(format!(
            "LET $r = (SELECT version, state FROM ONLY type::record('appointment', $id));
             IF $r.version != $version {{ THROW '{STALE}' }};
             IF $r.state != 'booked' {{ THROW '{NOT_NOW}' }};
             LET $moved = (UPDATE type::record('appointment', $id) SET state = 'cancelled',
                 holds = NONE, cancelled_by = $by, reason = $reason ?? NONE,
                 cancelled_by_user = IF $customer THEN NONE ELSE type::record('app_user', $me) END,
                 version = version + 1
                 WHERE version = $version AND state = 'booked' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             UPDATE type::record('appointment_slot', [$kind, $key]) SET taken -= 1 WHERE taken > 0;"
        ))
        .bind("id", &was.id)
        .bind("version", version)
        .bind("by", if by_customer { "customer" } else { "staff" })
        .bind("customer", by_customer)
        .bind("reason", reason)
        .bind("me", ctx.actor())
        .bind("kind", &was.kind)
        .bind("key", slot_key(was.starts_at))
        .run()
        .await
        .map(|_| ())
}

pub async fn cancel(ctx: &Ctx, input: Cancelling) -> Result<Appointment> {
    let was = row(ctx.handle(), &input.id).await?;
    cancel_as(ctx, &was, input.version, false, input.reason).await?;
    appointment(ctx, &was.id).await
}

/// Who takes a booked appointment, named, changed or cleared at the version
/// read; free then, the appointment itself left out of the question (1062).
pub async fn assign(ctx: &Ctx, input: Assigning) -> Result<Appointment> {
    let was = row(ctx.handle(), &input.id).await?;
    if was.state != "booked" {
        return Err(AppError::new("appointment.not_booked").on_field("state"));
    }
    let taker = match tidy(input.taker) {
        Some(email) => Some(person(ctx, &email).await?),
        None => None,
    };
    ctx.handle()
        .guarded(format!(
            "IF ($taker ?? NONE) != NONE {{
                 UPSERT type::record('appointment_taker_day', [$taker, $day]) SET touched += 1;
                 IF array::len(SELECT VALUE id FROM appointment
                         WHERE taker = type::record('app_user', $taker) AND state = 'booked'
                           AND id != type::record('appointment', $id)
                           AND starts_at < <datetime> $end AND ends_at > <datetime> $start) > 0 {{
                     THROW '{{\"code\":\"appointment.taker_busy\",\"field\":\"taker\"}}'
                 }};
             }};
             LET $moved = (UPDATE type::record('appointment', $id) SET
                 taker = IF ($taker ?? NONE) = NONE THEN NONE ELSE type::record('app_user', $taker) END,
                 version = version + 1
                 WHERE version = $version AND state = 'booked' RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("taker", taker)
        .bind("day", &was.day)
        .bind("start", was.starts_at)
        .bind("end", was.ends_at)
        .run()
        .await?;
    appointment(ctx, &was.id).await
}

/// Everybody who may sign in, to take an appointment.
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

/// The appointments between two days, for the month (spec 111), not
/// cancelled.
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, day, starts_at AS start, ends_at AS end,
                    kind.name AS title, 'screen:appointment.appointment' AS screen,
                    IF state = 'done' THEN 'success' ELSE IF state = 'no_show' THEN 'warning' ELSE 'info' END AS tone
                 FROM appointment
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
