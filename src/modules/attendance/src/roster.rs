//! Shifts, the roster and handovers (spec 112): a manager puts a person on
//! one shift a day; leave approved on that day takes them off it, which the
//! roster says rather than forgets; one shift hands the next a note, which is
//! acknowledged once.

use chrono::{Datelike, Duration, NaiveDate};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::leave::{a_day, is_admin, today};
use crate::model::{HandingOver, Handover, NewShift, Putting, RosterRow, Shift, TakingOff, Week};

const SHIFT_FIELDS: &str = "record::id(id) AS id, name, starts, ends, ends <= starts AS overnight, \
     active, version";

fn an_hour(text: &str, field: &str) -> Result<String> {
    chrono::NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map(|time| time.format("%H:%M").to_string())
        .map_err(|_| AppError::new("attendance.bad_hour").on_field(field))
}

pub async fn shifts(handle: &Handle) -> Result<Vec<Shift>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {SHIFT_FIELDS} FROM shift ORDER BY starts, name"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// A shift by its id or its name.
async fn a_shift(handle: &Handle, named: &str) -> Result<Shift> {
    let named = named.trim().trim_start_matches("shift:");
    shifts(handle)
        .await?
        .into_iter()
        .find(|shift| shift.id == named || shift.name.eq_ignore_ascii_case(named))
        .ok_or_else(|| AppError::not_found("attendance.no_such_shift").on_field("shift"))
}

pub async fn add_shift(ctx: &Ctx, input: NewShift) -> Result<Shift> {
    let starts = an_hour(&input.starts, "starts")?;
    let ends = an_hour(&input.ends, "ends")?;
    let id = ids::new_id();
    ctx.handle()
        .guarded(
            "IF count(SELECT VALUE id FROM shift WHERE name_key = string::lowercase(string::trim($name))) > 0 {
                 THROW '{\"code\":\"attendance.shift_taken\",\"field\":\"name\"}'
             };
             CREATE type::record('shift', $id) SET name = $name, starts = $starts, ends = $ends;",
        )
        .bind("id", &id)
        .bind("name", input.name.trim())
        .bind("starts", starts)
        .bind("ends", ends)
        .run()
        .await?;
    a_shift(ctx.handle(), &id).await
}

/// The Monday of the week a day is in.
fn monday_of(day: NaiveDate) -> NaiveDate {
    day - Duration::days(i64::from(day.weekday().num_days_from_monday()))
}

/// A week's roster, Monday to Sunday, each person on their shift, and on
/// leave where approved leave covers the day.
pub async fn roster(ctx: &Ctx, week: Week) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let day = match week.day {
        Some(day) if !day.trim().is_empty() => a_day(&day, "day")?,
        _ => ctx.today().date,
    };
    let monday = monday_of(day);
    let sunday = monday + Duration::days(6);
    let mine = (!is_admin(ctx)).then(|| ctx.actor().to_string());
    let mut found = handle
        .conn()
        .query(
            "SELECT string::concat(record::id(person), '@', day) AS id,
                    record::id(person) AS person, person.email AS email,
                    person.name AS name, day, record::id(shift) AS shift, shift.name AS shift_name,
                    shift.starts AS starts, shift.ends AS ends,
                    { LET $person = $this.person;
                        LET $day = $this.day;
                        count(SELECT VALUE id FROM leave_request
                            WHERE person = $person AND state = 'approved'
                              AND from_day <= $day AND to_day >= $day) > 0 } AS on_leave
                 FROM roster WHERE day >= $from AND day <= $to
                   AND ($mine = NONE OR person = type::record('app_user', $mine))
                 ORDER BY day, starts, email",
        )
        .bind(("from", monday.format("%Y-%m-%d").to_string()))
        .bind(("to", sunday.format("%Y-%m-%d").to_string()))
        .bind(("mine", mine))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RosterRow> = found.take(0).map_err(AppError::from)?;
    let mut items = serde_json::json!(&rows);
    for (i, row) in rows.iter().enumerate() {
        items[i]["label"] = format!("{} · {} · {}", row.day, row.email, row.shift_name).into();
    }
    Ok(serde_json::json!({
        "monday": monday.format("%Y-%m-%d").to_string(),
        "sunday": sunday.format("%Y-%m-%d").to_string(),
        // Not `rows`: an answer with rows is read as a list, and the week's
        // days would be lost.
        "day": day.to_string(),
        "items": items,
    }))
}

/// A person on a shift on a day: one shift a person a day, the day's row put
/// again where they had another.
pub async fn put_on(ctx: &Ctx, input: Putting) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let person = crate::people::person(handle, &input.person).await?;
    let day = a_day(&input.day, "day")?.format("%Y-%m-%d").to_string();
    let shift = a_shift(handle, &input.shift).await?;
    if !shift.active {
        return Err(AppError::new("attendance.shift_not_in_use").on_field("shift"));
    }
    handle
        .guarded(
            "UPSERT type::record('roster', [$person, $day]) SET
                 person = type::record('app_user', $person), day = $day,
                 shift = type::record('shift', $shift), by = type::record('app_user', $me);",
        )
        .bind("person", &person)
        .bind("day", &day)
        .bind("shift", &shift.id)
        .bind("me", ctx.actor())
        .run()
        .await?;
    roster(ctx, Week { day: Some(day) }).await
}

/// A person off the roster on a day.
pub async fn take_off(ctx: &Ctx, input: TakingOff) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let person = crate::people::person(handle, &input.person).await?;
    let day = a_day(&input.day, "day")?.format("%Y-%m-%d").to_string();
    handle
        .guarded("DELETE type::record('roster', [$person, $day]);")
        .bind("person", &person)
        .bind("day", &day)
        .run()
        .await?;
    roster(ctx, Week { day: Some(day) }).await
}

/// The minutes a person is planned on the roster in the week of a day.
pub async fn planned_minutes(handle: &Handle, person: &str, monday: NaiveDate) -> Result<i64> {
    let mut found = handle
        .conn()
        .query(
            "SELECT shift.starts AS starts, shift.ends AS ends FROM roster
                 WHERE person = type::record('app_user', $person) AND day >= $from AND day <= $to",
        )
        .bind(("person", person.to_string()))
        .bind(("from", monday.format("%Y-%m-%d").to_string()))
        .bind((
            "to",
            (monday + Duration::days(6)).format("%Y-%m-%d").to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let minutes = |hour: &str| {
        chrono::NaiveTime::parse_from_str(hour, "%H:%M")
            .map(|time| i64::from(time.hour()) * 60 + i64::from(time.minute()))
            .unwrap_or(0)
    };
    use chrono::Timelike;
    Ok(rows
        .iter()
        .map(|row| {
            let starts = minutes(row["starts"].as_str().unwrap_or("00:00"));
            let ends = minutes(row["ends"].as_str().unwrap_or("00:00"));
            if ends <= starts {
                ends + 24 * 60 - starts
            } else {
                ends - starts
            }
        })
        .sum())
}

const HANDOVER_FIELDS: &str = "record::id(id) AS id, record::id(shift) AS shift, \
     shift.name AS shift_name, day, note, by.email AS by, at, \
     IF acknowledged_by = NONE THEN NONE ELSE acknowledged_by.email END AS acknowledged_by, \
     acknowledged_at";

/// The latest handovers, newest first.
pub async fn handovers(handle: &Handle) -> Result<Vec<Handover>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {HANDOVER_FIELDS} FROM handover ORDER BY at DESC LIMIT 50"
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// A note one shift hands the next, today.
pub async fn hand_over(ctx: &Ctx, input: HandingOver) -> Result<Vec<Handover>> {
    let handle = ctx.handle();
    let shift = a_shift(handle, &input.shift).await?;
    handle
        .guarded(
            "CREATE type::record('handover', $id) SET shift = type::record('shift', $shift),
                 day = $day, note = $note, by = type::record('app_user', $me);",
        )
        .bind("id", ids::new_id())
        .bind("shift", &shift.id)
        .bind("day", today(ctx))
        .bind("note", input.note.trim())
        .bind("me", ctx.actor())
        .run()
        .await?;
    handovers(handle).await
}

/// A handover read and acknowledged, once, by somebody other than who wrote
/// it.
pub async fn acknowledge(ctx: &Ctx, id: &str) -> Result<Vec<Handover>> {
    let handle = ctx.handle();
    handle
        .guarded(
            "LET $h = type::record('handover', $id);
             IF !record::exists($h) { THROW '{\"code\":\"attendance.no_such_handover\"}' };
             IF $h.by = type::record('app_user', $me) {
                 THROW '{\"code\":\"attendance.own_handover\"}'
             };
             IF $h.acknowledged_by != NONE { THROW '{\"code\":\"attendance.acknowledged\"}' };
             UPDATE $h SET acknowledged_by = type::record('app_user', $me), acknowledged_at = time::now();",
        )
        .bind("id", id)
        .bind("me", ctx.actor())
        .run()
        .await?;
    handovers(handle).await
}

/// One's own shifts between two days, for the month (spec 111).
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT string::concat(record::id(person), '@', day) AS id, day,
                    string::concat(shift.name, ' ', shift.starts, '–', shift.ends) AS title,
                    'screen:attendance.clock' AS screen, 'neutral' AS tone
                 FROM roster
                 WHERE person = type::record('app_user', $me) AND day >= $from AND day <= $to",
        )
        .bind(("me", ctx.actor().to_string()))
        .bind(("from", range.from))
        .bind(("to", range.to))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}
