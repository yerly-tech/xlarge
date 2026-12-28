//! Bookings (spec 034): an instrument held for somebody from one instant to
//! another, for a purpose.
//!
//! What a booking may be is the schema's (`equipment_booking_*`): not ending
//! before it starts, not for an instrument put away or out of service, not
//! over another live booking of the instrument, and cancelled once, never
//! deleted. Every booking writes the instrument's key row, as a fault that
//! stops it does, so two at once collide and the second, run again, sees the
//! first. What is here reads the times where the workspace is, refuses a
//! booking that is already over by the workspace's clock, and tells a booker
//! whose booking somebody else cancelled.

use chrono::{DateTime, Utc};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{self, Level, Message, To};
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::tidy;

use crate::model::{At, Booking, BookingFilter, ById, NewBooking};

const BOOKING_FIELDS: &str = "record::id(id) AS id, record::id(company ?? type::record('company', 'the')) AS company, \
     record::id(equipment) AS equipment_id, equipment.code AS equipment, \
     equipment.name AS equipment_name, purpose, note, starts_at, ends_at, \
     record::id(booked_by) AS booked_by, booked_by.email AS booked_by_name, state, \
     cancelled_at, IF cancelled_by = NONE THEN NONE ELSE record::id(cancelled_by) END AS cancelled_by, \
     created_at, version, state = 'booked' AS live, \
     { LET $equipment = $this.equipment; \
         count(SELECT id FROM equipment_fault WHERE equipment = $equipment \
               AND stops_use = true AND state != 'resolved' LIMIT 1) > 0 } AS out_of_service";

/// How far ahead the bookings screen looks: the coming thirty days.
const AHEAD_DAYS: i64 = 30;

/// The instrument a booking names: by its id from its own screen, or by its
/// code from the bookings screen.
pub(crate) async fn instrument(
    handle: &Handle,
    id: Option<String>,
    code: Option<String>,
) -> Result<String> {
    match (tidy(id), tidy(code)) {
        (Some(id), _) => Ok(id),
        (None, Some(code)) => crate::published::by_code(handle, &code)
            .await?
            .map(|found| found.id)
            .ok_or_else(|| {
                AppError::new("equipment.no_such_equipment")
                    .with("code", code)
                    .on_field("equipment")
            }),
        (None, None) => Err(AppError::new("equipment.no_such_equipment")
            .with("code", "")
            .on_field("equipment")),
    }
}

/// One of the two times a booking is typed with, read where the workspace is.
fn when(typed: &str, timezone: &str, field: &str) -> Result<DateTime<Utc>> {
    xlarge_platform::clock::instant(typed, timezone).ok_or_else(|| {
        AppError::new("equipment.booking_time_unreadable")
            .with("typed", typed)
            .on_field(field)
    })
}

/// A booking by the person signed in. `now` is the workspace's clock: a
/// booking that is over by it is refused, one already under way is not.
pub async fn book(
    handle: &Handle,
    by: &str,
    now: DateTime<Utc>,
    timezone: &str,
    input: NewBooking,
) -> Result<Booking> {
    let starts_at = when(&input.starts_at, timezone, "startsAt")?;
    let ends_at = when(&input.ends_at, timezone, "endsAt")?;
    if ends_at <= starts_at {
        return Err(AppError::new("equipment.booking_ends_before_it_starts").on_field("endsAt"));
    }
    if ends_at <= now {
        return Err(AppError::new("equipment.booking_in_the_past").on_field("endsAt"));
    }
    let instrument = instrument(handle, input.id, input.equipment).await?;
    let equipment = crate::published::by_id(handle, &instrument)
        .await?
        .ok_or_else(|| {
            AppError::not_found("equipment.no_such_equipment")
                .with("code", &instrument)
                .on_field("equipment")
        })?;
    let company_id = company::write_company(handle, Some(&equipment.company))?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('equipment_booking', $id) SET
                 company = type::record('company', $company),
                 equipment = type::record('equipment', $equipment),
                 purpose = $purpose, note = $note ?? NONE,
                 starts_at = type::datetime($starts_at), ends_at = type::datetime($ends_at),
                 booked_by = type::record('app_user', $by)",
        )
        .bind("id", &id)
        .bind("company", company_id)
        .bind("equipment", &instrument)
        .bind("purpose", input.purpose)
        .bind("note", tidy(input.note))
        .bind("starts_at", starts_at.to_rfc3339())
        .bind("ends_at", ends_at.to_rfc3339())
        .bind("by", by)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.invalid_value" && err.field.as_deref() == Some("equipment") {
                AppError::new("equipment.no_such_equipment")
                    .with("code", &instrument)
                    .on_field("equipment")
            } else {
                err
            }
        })?;
    booking(handle, &id)
        .await
        .map_err(|_| AppError::internal("equipment.booking_not_created"))
}

pub async fn booking(handle: &Handle, id: &str) -> Result<Booking> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {BOOKING_FIELDS} FROM type::record('equipment_booking', $id) WHERE {}",
            READ_IN
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Booking> = response.take(0).map_err(AppError::from)?;
    let mut rows: Vec<Booking> = row.into_iter().collect();
    named(handle, &mut rows).await?;
    rows.pop()
        .ok_or_else(|| AppError::not_found("equipment.booking_not_found").with("id", id))
}

/// Each booker by the name on their employee's card, asked of what employees
/// publishes once per person on the page; the address the platform publishes
/// stays where they have no card.
async fn named(handle: &Handle, rows: &mut [Booking]) -> Result<()> {
    let mut known: std::collections::HashMap<String, Option<String>> = Default::default();
    for row in rows.iter_mut() {
        if !known.contains_key(&row.booked_by) {
            let card = xlarge_module_employees::published::of_user(handle, &row.booked_by).await?;
            known.insert(row.booked_by.clone(), card.map(|card| card.name));
        }
        if let Some(Some(name)) = known.get(&row.booked_by) {
            row.booked_by_name = Some(name.clone());
        }
    }
    Ok(())
}

/// A booking cancelled at the version the caller saw, which frees its time.
/// A booker whose booking somebody else cancelled is told.
pub async fn cancel(handle: &Handle, by: &str, at: At) -> Result<Booking> {
    let held = booking(handle, &at.id).await?;
    company::write_company(handle, Some(&held.company))?;
    let mut committed = handle
        .guarded(
            "UPDATE type::record('equipment_booking', $id) SET
                 state = 'cancelled', cancelled_at = time::now(),
                 cancelled_by = type::record('app_user', $by), version = version + 1
             WHERE version = $version AND state = 'booked'
             RETURN VALUE record::id(id)",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("by", by)
        .run()
        .await?;
    let ids: Vec<String> = committed.answer()?;
    if ids.is_empty() {
        let now = booking(handle, &at.id).await?;
        return Err(if now.state == "cancelled" {
            AppError::conflict("equipment.booking_cancelled_already").on_field("state")
        } else {
            AppError::new("equipment.stale")
                .with("id", &at.id)
                .on_field("version")
        });
    }
    let done = booking(handle, &at.id).await?;
    if done.booked_by != by {
        let mut told = Message::to(
            To::Person(done.booked_by.clone()),
            "equipment.notice.booking_cancelled",
        )
        .at(Level::Warning);
        told.params = Some(serde_json::json!({
            "equipment": done.equipment,
            "purpose": done.purpose,
        }));
        told.link = Some("screen:equipment.bookings".into());
        told.about = Some(format!("equipment_booking:{}", done.id));
        if let Err(err) = notify::raise(handle, told).await {
            tracing::warn!(code = %err.code, "a booker was not told their booking was cancelled");
        }
    }
    Ok(done)
}

/// A page of the live bookings that have not ended by `now` and begin within
/// the coming thirty days, the soonest first; narrowed to one instrument.
pub async fn list(
    handle: &Handle,
    now: DateTime<Utc>,
    page: Page,
    filter: BookingFilter,
) -> Result<Listing<Booking>> {
    let mut conditions: Vec<&str> = vec![
        "state = 'booked'",
        "ends_at > type::datetime($now)",
        "starts_ns < time::nano(type::datetime($until))",
        READ_IN,
    ];
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    binds.push(("now", serde_json::Value::String(now.to_rfc3339())));
    binds.push((
        "until",
        serde_json::Value::String((now + chrono::Duration::days(AHEAD_DAYS)).to_rfc3339()),
    ));
    let narrowed = if filter.of.is_some() || filter.equipment.is_some() {
        Some(instrument(handle, filter.of, filter.equipment).await?)
    } else {
        None
    };
    if let Some(id) = narrowed {
        conditions.push("equipment = type::record('equipment', $equipment)");
        binds.push(("equipment", serde_json::Value::String(id)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(purpose) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(equipment.code) CONTAINS fn::fold_key($query))",
        );
    }
    let mut listing = xlarge_platform::page::read_editor(
        handle,
        Source {
            table: "equipment_booking",
            fields: BOOKING_FIELDS,
            order_by: "starts_at",
            sort_key: SortKey::Time,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &Booking| Cursor::at(row.starts_at.to_rfc3339(), row.id.clone()),
    )
    .await?;
    named(handle, &mut listing.rows).await?;
    Ok(listing)
}

fn answer<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "equipment.bookings",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The live bookings of the coming thirty days, the soonest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: BookingFilter = xlarge_platform::wire::read(input)?;
                    answer(list(ctx.handle(), ctx.now(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.booking",
            permission: "equipment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One booking, and whether its instrument is out of service now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    answer(booking(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "equipment.book",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Book an instrument from one time to another, typed where the workspace is",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewBooking = xlarge_platform::wire::read(input)?;
                    answer(
                        book(
                            ctx.handle(),
                            &ctx.principal().user,
                            ctx.now(),
                            ctx.timezone(),
                            input,
                        )
                        .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "equipment.cancel_booking",
            permission: "equipment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a booking, which frees its time; a booker somebody else cancelled for is told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&booking(ctx.handle(), &at.id).await?);
                    answer(cancel(ctx.handle(), &ctx.principal().user, at).await?)
                })
            },
        },
    ]
}
