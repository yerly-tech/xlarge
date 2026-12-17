//! Appointments (spec 125): the kinds a workspace offers, with their length,
//! how many at once and the hours they are offered in; the slots of their
//! grid, read, never kept; bookings by the staff or by a customer in the
//! portal, the slot's place taken once in the statement that books it; done,
//! cancelled or a no-show; on the month.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

const FIELDS: &str = "record::id(id) AS id, record::id(kind) AS kind, kind.name AS type_name, \
     partner, starts_at, ends_at, day, \
     IF taker = NONE THEN NONE ELSE record::id(taker) END AS taker, taker.email AS taker_email, \
     note, state, cancelled_by, reason, from_portal, version";

const STALE: &str = "{\"code\":\"appointment.stale\",\"field\":\"version\"}";

fn today(ctx: &Ctx) -> NaiveDate {
    ctx.today().date
}

fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("appointment.bad_day").on_field(field))
}

fn a_time(text: &str, field: &str) -> Result<NaiveTime> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map_err(|_| AppError::new("appointment.bad_time").on_field(field))
}

/// A slot's key in its row: the start, in UTC, to the second.
fn slot_key(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

mod appointments;
mod portal;
mod settings;
mod slots;
mod types;

pub use appointments::{
    appointment, assign, calendar, cancel, create, done, list, no_show, people, row,
};
pub use portal::{
    portal_appointment, portal_appointments, portal_book, portal_cancel, portal_kinds, portal_slot,
    portal_slots,
};
pub use settings::{set_settings, settings};
pub use slots::{slot, slots, slots_of};
pub use types::{create_type, kind, kinds, type_row, update_type, weekdays_of, weekdays_text};
