//! What another module may ask of this one, without reading its tables
//! (contract rule 10): the workspace's working days and holidays (spec 125:
//! the days an appointment type is offered on, when it names none).

use chrono::Datelike;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};

pub use crate::accrual::{AccrualRow, CorrectionRow, GrantSource, GrantWrite};
pub use crate::entitlement::{AgeBand, Entitlement, Grant, Service, anniversary, entitlement};

/// The working days, Monday 1 to Sunday 7, and the holidays as days.
///
/// A workspace resource calendar replaces the fixed week. A day that
/// calendar's leave covers completely is a holiday too, so a caller that
/// only knows days still skips it.
pub async fn working_days(handle: &Handle) -> Result<(Vec<u32>, Vec<String>)> {
    let settings = crate::leave::settings(handle).await?;
    let Some(bound) = crate::calendar::workspace(handle).await? else {
        return Ok((settings.working_days, settings.holidays));
    };
    let days = bound.hours.weekdays();
    if days.is_empty() {
        return Ok((settings.working_days, settings.holidays));
    }
    let mut holidays = settings.holidays;
    holidays.extend(crate::calendar::full_days_off(&bound));
    holidays.sort();
    holidays.dedup();
    Ok((days, holidays))
}

/// Whether a working calendar with this id is in the workspace (spec 178).
/// A contract stores the id and asks here rather than reading the table.
pub async fn calendar_exists(handle: &Handle, id: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("RETURN record::exists(type::record('resource_calendar', $id))")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or(false))
}

/// Hours logged on a task, kept as a timesheet row (spec 178, C43). The
/// caller names the line: its id, the person's address, the day and the
/// hours. This module does not read the caller's tables. The row is hours,
/// not pay.
pub async fn note_work_hours(
    handle: &Handle,
    id: &str,
    person: &str,
    day: &str,
    hours: &str,
) -> Result<()> {
    crate::entries::note_hours(
        handle,
        Some(&serde_json::json!({
            "id": id,
            "person": person,
            "day": day,
            "hours": hours,
        })),
    )
    .await
}

/// Add a project line's attendance row to the caller's transaction. `person`
/// is the account id already checked by the caller.
pub fn note_work_hours_in<'a>(
    transaction: Guarded<'a>,
    id: &str,
    person: &str,
    day: &str,
    hours: &str,
) -> Guarded<'a> {
    crate::entries::note_hours_in(transaction, id, person, day, hours)
}

/// The timesheet row of a logged line that was removed.
pub async fn forget_work_hours(handle: &Handle, id: &str) -> Result<()> {
    crate::entries::forget_hours(handle, &serde_json::json!({ "id": id })).await
}

/// Add removal of a project line's attendance row to the same transaction.
pub fn forget_work_hours_in<'a>(transaction: Guarded<'a>, id: &str) -> Guarded<'a> {
    crate::entries::forget_hours_in(transaction, id)
}

pub use crate::overtime::{Period as OvertimePeriod, week_ends_on};

/// A person's overtime hours between two days, and the rule's multiplier
/// (spec 178, C41): each day's own, and that of every week that ended in
/// them. Nought for a person with no lines.
pub async fn overtime_hours(
    ctx: &Ctx,
    person: &str,
    from: &str,
    to: &str,
) -> Result<(rust_decimal::Decimal, rust_decimal::Decimal)> {
    crate::overtime::hours_of(ctx, person, from, to).await
}

/// The overtime of several accounts in one read, each its own period (spec
/// 178, C41): payroll's month asks this once, puts the hours on the month's
/// extra, and its queries do not grow with the roster.
pub async fn overtime_of_people(
    ctx: &Ctx,
    periods: &[OvertimePeriod],
) -> Result<std::collections::BTreeMap<String, (rust_decimal::Decimal, rust_decimal::Decimal)>> {
    let found = crate::overtime::of_periods(ctx, periods).await?;
    Ok(found
        .into_iter()
        .map(|(person, overtime)| (person, (overtime.hours, overtime.multiplier)))
        .collect())
}

/// Minutes the work centre's calendar plans on `day` (`YYYY-MM-DD`).
/// The centre is named by its id, then by its code. `Ok(None)` when it
/// has no calendar, the day is not a date, or this workspace has not
/// migrated attendance. `Ok(Some(0))` when the calendar does not work
/// that weekday (spec 178).
pub async fn centre_minutes(
    handle: &Handle,
    centre_id: &str,
    centre_code: &str,
    day: &str,
) -> Result<Option<i64>> {
    let Ok(date) = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return Ok(None);
    };
    let weekday = date.weekday().number_from_monday();
    let bound = match crate::calendar::for_centre(handle, centre_id).await {
        Ok(Some(bound)) => Some(bound),
        Ok(None) => match crate::calendar::for_centre(handle, centre_code).await {
            Ok(bound) => bound,
            Err(_) => return Ok(None),
        },
        Err(_) => return Ok(None),
    };
    Ok(bound.map(|bound| crate::calendar::minutes_of_weekday(&bound.hours, weekday)))
}

/// Write one statutory annual-leave grant without opening attendance's tables.
pub async fn write_annual_leave(
    handle: &Handle,
    person: &str,
    grant: &Grant,
    source: GrantSource,
    by: Option<String>,
) -> Result<GrantWrite> {
    crate::accrual::write(handle, person, grant, source, by).await
}

/// Anniversaries already granted, for an administrative catch-up preview.
pub async fn annual_leave_anniversaries(
    handle: &Handle,
    person: &str,
) -> Result<std::collections::HashSet<String>> {
    crate::accrual::recorded_anniversaries(handle, person).await
}

/// The statutory grants and their explanation for the HR history screen.
pub async fn annual_leave_history(handle: &Handle) -> Result<Vec<AccrualRow>> {
    crate::accrual::history(handle).await
}

/// One statutory grant, with the calculation exactly as it was recorded.
pub async fn annual_leave_grant(handle: &Handle, id: &str) -> Result<Option<AccrualRow>> {
    crate::accrual::get(handle, id).await
}

/// The append-only correction of a grant, if it has one.
pub async fn annual_leave_correction(
    handle: &Handle,
    accrual: &str,
) -> Result<Option<CorrectionRow>> {
    crate::accrual::correction(handle, accrual).await
}

/// Correct or withdraw a grant without deleting its history.
pub async fn correct_annual_leave(
    handle: &Handle,
    accrual: &str,
    days: i64,
    reason: &str,
    by: &str,
) -> Result<CorrectionRow> {
    crate::accrual::correct(handle, accrual, days, reason, by).await
}
