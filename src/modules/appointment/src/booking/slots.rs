use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use xlarge_platform::clock::instant;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{Slot, SlotFilter, TypeRow};

use super::types::{every_type, type_row};
use super::{a_day, a_time, slot_key, today};

/// How many slots one type may cut one day into: five-minute slots round
/// the clock, and no more.
const MOST_SLOTS: usize = 288;

// ───────────────────────────── slots ─────────────────────────────

/// The starts a type's grid has on a day, where the workspace is: from its
/// opening, one length after another, each ending by its closing; none on a
/// day it is not offered or once it is put away.
pub(super) fn grid(
    row: &TypeRow,
    day: NaiveDate,
    timezone: &str,
) -> Vec<(String, String, DateTime<Utc>)> {
    let weekday = i64::from(day.weekday().number_from_monday());
    if row.archived || !row.days.contains(&weekday) || row.minutes <= 0 {
        return Vec::new();
    }
    let (Ok(opens), Ok(closes)) = (a_time(&row.opens, "opens"), a_time(&row.closes, "closes"))
    else {
        return Vec::new();
    };
    let step = Duration::minutes(row.minutes);
    let mut starts = Vec::new();
    let mut at = opens;
    while at + step <= closes && starts.len() < MOST_SLOTS {
        let local = day.and_time(at).format("%Y-%m-%dT%H:%M").to_string();
        if let Some(instant) = instant(&local, timezone) {
            starts.push((at.format("%H:%M").to_string(), local, instant));
        }
        let (next, wrapped) = at.overflowing_add_signed(step);
        if wrapped != 0 {
            break;
        }
        at = next;
    }
    starts
}

/// What each slot of a type has taken, by its key.
async fn taken(handle: &Handle, kind: &str, keys: &[String]) -> Result<Vec<(String, i64)>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = handle
        .conn()
        .query(
            "LET $slots = $keys.map(|$k| type::record('appointment_slot', [$kind, $k]));
             SELECT record::id(id)[1] AS key, taken FROM appointment_slot
                 WHERE id IN $slots",
        )
        .bind(("kind", kind.to_string()))
        .bind(("keys", keys.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(1).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| Some((row["key"].as_str()?.to_string(), row["taken"].as_i64()?)))
        .collect())
}

/// The slots of a type on a day, with the places left in each.
pub async fn slots_of(ctx: &Ctx, row: &TypeRow, day: NaiveDate) -> Result<Vec<Slot>> {
    let starts = grid(row, day, ctx.timezone());
    let keys: Vec<String> = starts.iter().map(|(_, _, at)| slot_key(*at)).collect();
    let taken = taken(ctx.handle(), &row.id, &keys).await?;
    let now = ctx.now();
    Ok(starts
        .into_iter()
        .map(|(time, local, at)| {
            let used = taken
                .iter()
                .find(|(key, _)| *key == slot_key(at))
                .map_or(0, |(_, used)| *used);
            let free = (row.capacity - used).max(0);
            Slot {
                id: [row.id.as_str(), "@", &local].concat(),
                kind: row.id.clone(),
                type_name: row.name.clone(),
                day: day.format("%Y-%m-%d").to_string(),
                time,
                starts_at: at,
                capacity: row.capacity,
                free,
                full: free == 0,
                open: free > 0 && at > now,
            }
        })
        .collect())
}

/// The slots of the type asked for on the day asked for, today unless
/// given; the first type in use when none is asked.
pub async fn slots(ctx: &Ctx, filter: SlotFilter, only_bookable: bool) -> Result<Vec<Slot>> {
    let day = match tidy(filter.day) {
        Some(day) => a_day(&day, "day")?,
        None => today(ctx),
    };
    let row = match tidy(filter.kind) {
        Some(kind) => Some(type_row(ctx.handle(), &kind).await?),
        None => every_type(ctx.handle())
            .await?
            .into_iter()
            .map(|kind| kind.row)
            .find(|row| !row.archived && (row.bookable || !only_bookable)),
    };
    match row {
        Some(row) if !only_bookable || row.bookable => slots_of(ctx, &row, day).await,
        _ => Ok(Vec::new()),
    }
}

/// One slot, by its id.
pub async fn slot(ctx: &Ctx, id: &str) -> Result<Slot> {
    let (kind, local) = split_slot(id)?;
    let row = type_row(ctx.handle(), &kind).await?;
    let day = a_day(&local[..10.min(local.len())], "id")?;
    let found = slots_of(ctx, &row, day).await?;
    found
        .into_iter()
        .find(|one| one.id == id.trim())
        .ok_or_else(|| AppError::new("appointment.off_the_grid").on_field("startsAt"))
}

pub(super) fn split_slot(id: &str) -> Result<(String, String)> {
    id.trim()
        .split_once('@')
        .map(|(kind, local)| (kind.to_string(), local.to_string()))
        .ok_or_else(|| AppError::not_found("appointment.no_such_slot").on_field("id"))
}
