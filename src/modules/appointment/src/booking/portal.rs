use chrono::{Duration, NaiveDate};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{Appointment, AppointmentRow, At, Kind, Slot, SlotFilter, TypeRow};

use super::appointments::{book, cancel_as, row, shown};
use super::settings::settings;
use super::slots::{slot, slots_of, split_slot};
use super::types::{every_type, type_row};
use super::{FIELDS, a_day, today};

// ───────────────────────────── the portal ─────────────────────────────

/// The customer a portal session was opened for.
fn customer(ctx: &Ctx) -> Result<String> {
    ctx.principal()
        .portal
        .clone()
        .ok_or_else(|| AppError::forbidden("portal.only_for_a_customer"))
}

/// What the customer is shown of an appointment: not who takes it, nor
/// what the staff noted.
fn for_the_customer(mut one: Appointment) -> Appointment {
    one.row.taker = None;
    one.row.taker_email = None;
    one.row.note = None;
    one
}

/// The customer's own appointments, the latest first, one page at a time (866).
pub async fn portal_appointments(ctx: &Ctx, page: &Page) -> Result<Listing<Appointment>> {
    let partner = customer(ctx)?;
    let mut binds = page.query_binds();
    binds.push(("partner", serde_json::json!(partner)));
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "appointment",
            fields: FIELDS,
            order_by: "starts_at",
            sort_key: xlarge_platform::page::SortKey::Time,
            newest_first: true,
            filter: &["partner = $partner"],
        },
        page,
        binds,
        |row: &AppointmentRow| Cursor::at(row.starts_at.to_rfc3339(), row.id.clone()),
    )
    .await?;
    let mut shown_rows = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        shown_rows.push(for_the_customer(shown(ctx, row).await?));
    }
    Ok(Listing {
        rows: shown_rows,
        next_cursor: listing.next_cursor,
    })
}

/// One of the customer's own; another's is one not there.
pub async fn portal_appointment(ctx: &Ctx, id: &str) -> Result<Appointment> {
    let partner = customer(ctx)?;
    let row = row(ctx.handle(), id).await?;
    if row.partner != partner {
        return Err(AppError::not_found("appointment.no_such_appointment").with("id", id));
    }
    let mut visit = for_the_customer(shown(ctx, row).await?);
    if visit.booked {
        visit.can_cancel = in_time(ctx, &visit.row, settings(ctx.handle()).await?.cancel_hours);
    }
    Ok(visit)
}

/// The types a customer may book, while the owner lets them.
pub async fn portal_kinds(ctx: &Ctx) -> Result<Listing<Kind>> {
    customer(ctx)?;
    if !settings(ctx.handle()).await?.portal_on {
        return Ok(Listing {
            rows: Vec::new(),
            next_cursor: None,
        });
    }
    let rows = every_type(ctx.handle())
        .await?
        .into_iter()
        .filter(|kind| kind.row.bookable && !kind.row.archived)
        .collect();
    Ok(Listing {
        rows,
        next_cursor: None,
    })
}

/// The open slots a customer may book: of the type asked for or of every
/// type they may book, on the day asked for or over the next two weeks;
/// searched by type, day and time; three hundred at most.
pub async fn portal_slots(ctx: &Ctx, filter: SlotFilter) -> Result<Vec<Slot>> {
    customer(ctx)?;
    if !settings(ctx.handle()).await?.portal_on {
        return Ok(Vec::new());
    }
    let rows: Vec<TypeRow> = match tidy(filter.kind) {
        Some(kind) => vec![type_row(ctx.handle(), &kind).await?],
        None => every_type(ctx.handle())
            .await?
            .into_iter()
            .map(|kind| kind.row)
            .collect(),
    };
    let days: Vec<NaiveDate> = match tidy(filter.day) {
        Some(day) => vec![a_day(&day, "day")?],
        None => (0..14)
            .map(|ahead| today(ctx) + Duration::days(ahead))
            .collect(),
    };
    let typed = tidy(filter.query).map(|query| xlarge_platform::import::fold(&query));
    let mut open = Vec::new();
    for day in days {
        for row in rows.iter().filter(|row| row.bookable && !row.archived) {
            for slot in slots_of(ctx, row, day).await? {
                let matches = typed.as_ref().is_none_or(|typed| {
                    xlarge_platform::import::fold(&format!(
                        "{} {} {}",
                        slot.type_name, slot.day, slot.time
                    ))
                    .contains(typed.as_str())
                });
                if slot.open && matches {
                    open.push(slot);
                }
            }
        }
        if open.len() >= 300 {
            break;
        }
    }
    open.truncate(300);
    open.sort_by_key(|slot| slot.starts_at);
    Ok(open)
}

/// One slot a customer may book.
pub async fn portal_slot(ctx: &Ctx, id: &str) -> Result<Slot> {
    customer(ctx)?;
    let (kind, _) = split_slot(id)?;
    let row = type_row(ctx.handle(), &kind).await?;
    if !row.bookable || !settings(ctx.handle()).await?.portal_on {
        return Err(AppError::forbidden("appointment.not_bookable"));
    }
    slot(ctx, id).await
}

/// A slot booked by the customer for themselves (868, 869).
pub async fn portal_book(ctx: &Ctx, id: &str) -> Result<Appointment> {
    let partner = customer(ctx)?;
    let (kind, local) = split_slot(id)?;
    let booked = book(ctx, &kind, &partner, &local, None, None, true).await?;
    Ok(for_the_customer(booked))
}

fn in_time(ctx: &Ctx, appointment: &AppointmentRow, hours: i64) -> bool {
    ctx.now() + Duration::hours(hours) <= appointment.starts_at
}

/// One of the customer's own cancelled, up to the owner's hours before it.
pub async fn portal_cancel(ctx: &Ctx, at: At) -> Result<Appointment> {
    let partner = customer(ctx)?;
    let was = row(ctx.handle(), &at.id).await?;
    if was.partner != partner {
        return Err(AppError::not_found("appointment.no_such_appointment").with("id", &at.id));
    }
    let hours = settings(ctx.handle()).await?.cancel_hours;
    if !in_time(ctx, &was, hours) {
        return Err(AppError::new("appointment.too_late")
            .with("hours", hours.to_string())
            .on_field("state"));
    }
    cancel_as(ctx, &was, at.version, true, None).await?;
    portal_appointment(ctx, &was.id).await
}
