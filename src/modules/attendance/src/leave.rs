//! Leave (spec 112): asked for days, counted on the workspace's working days,
//! decided once by a manager, withdrawn by the person before it starts; a
//! person's annual balance for a year, and who is on leave today.
//!
//! Two live requests of one person never overlap. The guard is the person's
//! own row (`attendance_turn`), moved in the transaction that writes a
//! request after asking whether one overlaps: two at once meet on it, and the
//! second goes again and finds the first (`just rehearse leave`).

use chrono::{Datelike, NaiveDate, NaiveTime};
use rust_decimal::Decimal;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::delegation::{self, LeaveAsked, LeaveLending};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{
    Asking, At, Balance, Granting, Leave, LeaveRow, Mine, Refusing, Settings, SettingsChange,
    Shortening,
};

pub const KINDS: [&str; 4] = ["annual", "sick", "unpaid", "other"];

/// The longest one request is: a year and a day.
const MOST_DAYS: i64 = 366;

/// A leave asked for: refused when it overlaps one of the person's that is
/// asked or approved. `$delegate` and `$leave` are the platform's.
const ASKED: &str = "UPSERT type::record('attendance_turn', $me) SET turns += 1;
     IF count(SELECT VALUE id FROM leave_request
         WHERE person = type::record('app_user', $me)
           AND state IN ['asked', 'first_approved', 'approved']
           AND from_day <= $to AND to_day >= $from_day) > 0 {
         THROW '{\"code\":\"attendance.overlaps\",\"field\":\"from\"}'
     };
     CREATE type::record('leave_request', $leave) SET person = type::record('app_user', $me),
         kind = $kind, leave_type = $type_key ?? NONE, unit = $unit,
         from_time = $from_time ?? NONE, to_time = $to_time ?? NONE,
         hours = IF ($hours ?? NONE) = NONE THEN NONE ELSE <decimal>$hours END,
         steps = $steps, from_day = $from_day, to_day = $to, half_first = $half_first,
         half_last = $half_last, days = <decimal>$days, note = $note ?? NONE,
         delegate = IF ($delegate ?? NONE) = NONE THEN NONE
                    ELSE type::record('app_user', $delegate) END;";

/// The leave's own update when an approval writes its delegation (spec 167):
/// one statement list handed to `delegation::lend_for_leave`, where
/// `$delegation` is the row it wrote or NONE. It is the same guard the plain
/// approval keeps — the version and `asked` — so a stale decision moves
/// nothing and writes no delegation either.
const APPROVED_WITH_DELEGATION: &str =
    "LET $moved = (UPDATE type::record('leave_request', $leave) SET
     state = 'approved', reason = NONE, decided_by = type::record('app_user', $decider),
     decided_at = time::now(), version = version + 1, delegation = $delegation
     WHERE version = $version AND state IN ['asked', 'first_approved'] RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"attendance.stale\",\"field\":\"version\"}' };";

/// Refused, or approved where nobody is named to lend to, by the same guard.
const DECIDED: &str = "LET $moved = (UPDATE type::record('leave_request', $leave) SET
     state = $to, reason = $reason ?? NONE, decided_by = type::record('app_user', $decider),
     decided_at = time::now(), version = version + 1
     WHERE version = $version AND state IN ['asked', 'first_approved'] RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"attendance.stale\",\"field\":\"version\"}' };";

/// Withdrawn, guarded by the version and its state (spec 112). The delegation,
/// when there is one, is ended in the same batch by the platform.
const WITHDRAWN: &str = "LET $moved = (UPDATE type::record('leave_request', $leave) SET
     state = 'withdrawn', version = version + 1
     WHERE version = $version AND state IN ['asked', 'first_approved', 'approved']
     RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"attendance.stale\",\"field\":\"version\"}' };";

/// Shortened, with the delegation replaced in the same batch (spec 167).
const SHORTENED_WITH_DELEGATION: &str =
    "LET $moved = (UPDATE type::record('leave_request', $leave) SET
     to_day = $to, days = <decimal>$days, version = version + 1, delegation = $delegation
     WHERE version = $version AND state = 'approved' RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"attendance.stale\",\"field\":\"version\"}' };";

/// Shortened where there is no delegate left to lend to; any delegation the
/// leave still points at is ended and kept.
const SHORTENED: &str = "LET $moved = (UPDATE type::record('leave_request', $leave) SET
     to_day = $to, days = <decimal>$days, version = version + 1
     WHERE version = $version AND state = 'approved' RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"attendance.stale\",\"field\":\"version\"}' };";

const FIELDS: &str = "record::id(id) AS id, record::id(person) AS person, person.email AS email, \
     person.name AS name, kind, leave_type, unit, from_time, to_time, hours, steps, \
     IF first_by = NONE THEN NONE ELSE first_by.email END AS first_by, first_at, \
     from_day, to_day, half_first, half_last, days, note, \
     IF delegate = NONE THEN NONE ELSE delegate.email END AS delegate, \
     IF delegate = NONE THEN NONE ELSE record::id(delegate) END AS delegate_id, \
     IF delegation = NONE THEN NONE ELSE record::id(delegation) END AS delegation, state, reason, \
     IF decided_by = NONE THEN NONE ELSE decided_by.email END AS decided_by, decided_at, \
     created_at, version";

pub fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "attendance.admin")
}

pub fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

pub fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("attendance.bad_day").on_field(field))
}

fn an_hour(text: &str, field: &str) -> Result<NaiveTime> {
    NaiveTime::parse_from_str(text.trim(), "%H:%M")
        .map_err(|_| AppError::new("attendance.bad_hour").on_field(field))
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct KeptSettings {
    working_days: Vec<i64>,
    holidays: Vec<String>,
}

pub async fn settings(handle: &Handle) -> Result<Settings> {
    let mut found = handle
        .conn()
        .query("SELECT working_days, holidays FROM type::record('attendance_settings', 'the')")
        .await
        .map_err(AppError::from)?;
    let kept: Option<KeptSettings> = found.take(0).map_err(AppError::from)?;
    Ok(match kept {
        Some(kept) => Settings {
            working_days: kept
                .working_days
                .into_iter()
                .filter_map(|day| u32::try_from(day).ok())
                .collect(),
            holidays: kept.holidays,
        },
        None => Settings {
            working_days: vec![1, 2, 3, 4, 5],
            holidays: Vec::new(),
        },
    })
}

/// The owner's working days and holidays.
pub async fn set_settings(handle: &Handle, change: SettingsChange) -> Result<Settings> {
    let was = settings(handle).await?;
    let working_days = match change.working_days {
        None => was.working_days,
        Some(given) => {
            let bad = || AppError::new("attendance.bad_working_days").on_field("workingDays");
            let numbers: Vec<u32> = match given {
                serde_json::Value::Array(items) => {
                    let mut numbers = Vec::with_capacity(items.len());
                    for item in &items {
                        if let Some(day) = item.as_u64() {
                            numbers.push(u32::try_from(day).map_err(|_| bad())?);
                        } else if let Some(text) = item.as_str() {
                            numbers.push(text.trim().parse::<u32>().map_err(|_| bad())?);
                        }
                    }
                    numbers
                }
                serde_json::Value::String(text) => text
                    .split(|c: char| c == ',' || c.is_whitespace())
                    .filter(|part| !part.is_empty())
                    .map(|part| part.parse::<u32>())
                    .collect::<std::result::Result<_, _>>()
                    .map_err(|_| {
                        AppError::new("attendance.bad_working_days").on_field("workingDays")
                    })?,
                _ => Vec::new(),
            };
            let mut numbers: Vec<u32> = numbers
                .into_iter()
                .filter(|n| (1..=7).contains(n))
                .collect();
            numbers.sort_unstable();
            numbers.dedup();
            if numbers.is_empty() {
                return Err(AppError::new("attendance.bad_working_days").on_field("workingDays"));
            }
            numbers
        }
    };
    let holidays = match change.holidays {
        None => was.holidays,
        Some(text) => {
            let mut days = Vec::new();
            for part in text
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter(|p| !p.is_empty())
            {
                days.push(a_day(part, "holidays")?.format("%Y-%m-%d").to_string());
            }
            days.sort();
            days.dedup();
            days
        }
    };
    handle
        .guarded(
            "UPSERT type::record('attendance_settings', 'the') SET
                 working_days = $working_days, holidays = $holidays;",
        )
        .bind("working_days", &working_days)
        .bind("holidays", &holidays)
        .run()
        .await?;
    settings(handle).await
}

/// Days of leave, on the person's calendar when they have one and on the
/// workspace calendar otherwise. With neither, the fixed working week.
async fn counted(
    handle: &Handle,
    person: &str,
    from: NaiveDate,
    to: NaiveDate,
    half_first: bool,
    half_last: bool,
) -> Result<Decimal> {
    let settings = settings(handle).await?;
    let bound = crate::calendar::for_person(handle, person).await?;
    Ok(crate::calendar::counted_days(
        &settings,
        bound.as_ref(),
        from,
        to,
        half_first,
        half_last,
    ))
}

/// The working days from one day to another, both counted, less half of each
/// half day that falls on a working day.
pub fn working_days(
    settings: &Settings,
    from: NaiveDate,
    to: NaiveDate,
    half_first: bool,
    half_last: bool,
) -> Decimal {
    let works = |day: NaiveDate| {
        settings
            .working_days
            .contains(&day.weekday().number_from_monday())
            && !settings
                .holidays
                .contains(&day.format("%Y-%m-%d").to_string())
    };
    let mut days = Decimal::ZERO;
    let mut day = from;
    while day <= to {
        if works(day) {
            days += Decimal::ONE;
        }
        day = day.succ_opt().expect("a day follows");
    }
    let half = Decimal::new(5, 1);
    if half_first && works(from) {
        days -= half;
    }
    if half_last && works(to) && (to != from || !half_first) {
        days -= half;
    }
    days
}

pub async fn row(handle: &Handle, id: &str) -> Result<LeaveRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('leave_request', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<LeaveRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("attendance.no_such_request").with("id", id))
}

/// One request, for its person or a manager.
pub async fn leave(ctx: &Ctx, id: &str) -> Result<Leave> {
    let row = row(ctx.handle(), id).await?;
    if row.person != ctx.actor() && !is_admin(ctx) {
        return Err(AppError::not_found("attendance.no_such_request").with("id", id));
    }
    let today = today(ctx);
    // Whether the person it names gets, or got, anything of it.
    let approved = row.state == "approved";
    let awaiting = matches!(row.state.as_str(), "asked" | "first_approved");
    let named = row.delegate_id.as_deref().filter(|_| approved || awaiting);
    let (gone, lends) = match named {
        None => (false, false),
        Some(delegate) => {
            let found =
                delegation::leave_lends(ctx.handle(), id, delegate, row.delegation.as_deref())
                    .await?;
            // A row the approval wrote stays theirs to use when they are back.
            let gone = found.gone && row.delegation.is_none();
            (gone, found.lends && !gone)
        }
    };
    let missing_holiday_years = missing_holidays(ctx.handle(), std::iter::once(&row)).await?;
    Ok(Leave {
        missing_holiday_years,
        asked: row.state == "asked",
        awaiting,
        withdrawable: row.person == ctx.actor()
            && matches!(row.state.as_str(), "asked" | "first_approved" | "approved")
            && row.from_day.as_str() > today.as_str(),
        delegate_gone: approved && gone,
        lends,
        lends_nothing: named.is_some() && !lends,
        row,
    })
}

/// Leave for days, asked by the person themselves: counted, and refused when
/// it overlaps one of theirs that is asked or approved.
pub async fn ask(ctx: &Ctx, input: Asking) -> Result<Leave> {
    let kind = input.kind.trim().to_string();
    let kept_type = crate::leave_types::types(ctx.handle(), true)
        .await?
        .into_iter()
        .find(|kept| kept.key == kind);
    // An old request may still name one of the four words; a new one names a
    // configured type, which is the only thing that can carry steps and a
    // least number of days.
    if kept_type.is_none() && !KINDS.contains(&kind.as_str()) {
        return Err(AppError::new("attendance.bad_kind").on_field("kind"));
    }
    let from = a_day(&input.from, "from")?;
    let to = a_day(&input.to, "to")?;
    if to < from {
        return Err(AppError::new("attendance.ends_before_it_starts").on_field("to"));
    }
    if (to - from).num_days() >= MOST_DAYS {
        return Err(AppError::new("attendance.too_long").on_field("to"));
    }
    let unit = input
        .unit
        .as_deref()
        .unwrap_or("day")
        .trim()
        .to_ascii_lowercase();
    if !matches!(unit.as_str(), "day" | "hour") {
        return Err(AppError::new("attendance.bad_unit").on_field("unit"));
    }
    let mut from_time = None;
    let mut to_time = None;
    let mut hours = None;
    let half_first = input.half_first.unwrap_or(false);
    let half_last = input.half_last.unwrap_or(false);
    if unit == "hour" {
        if from != to {
            return Err(AppError::new("attendance.hours_one_day").on_field("to"));
        }
        let starts = an_hour(input.from_time.as_deref().unwrap_or_default(), "fromTime")?;
        let ends = an_hour(input.to_time.as_deref().unwrap_or_default(), "toTime")?;
        let minutes = (ends - starts).num_minutes();
        if minutes <= 0 {
            return Err(AppError::new("attendance.ends_before_it_starts").on_field("toTime"));
        }
        let counted = Decimal::from(minutes) / Decimal::from(60);
        from_time = Some(starts.format("%H:%M").to_string());
        to_time = Some(ends.format("%H:%M").to_string());
        hours = Some(counted);
    }
    // The person named to decide this leave's approvals (spec 167): another
    // person of this workspace, checked the way a manual lend is (spec 025).
    // Naming one is a lend, so only a person who may lend may name one.
    let delegate = match tidy(input.delegate) {
        None => None,
        Some(named) => {
            if !xlarge_platform::permission::allows_for(ctx.principal(), "approvals.approve") {
                return Err(
                    AppError::forbidden("approvals.not_allowed_to_lend").on_field("delegate")
                );
            }
            let person = xlarge_platform::identity::get_user(ctx.handle(), &named)
                .await
                .map_err(|_| {
                    AppError::not_found("approvals.no_such_person").on_field("delegate")
                })?;
            if person.id == ctx.actor() {
                return Err(AppError::new("approvals.lend_to_oneself").on_field("delegate"));
            }
            Some(person.id)
        }
    };
    let days = if unit == "hour" {
        // An hour of leave is a part of a working day; it counts for the
        // balance at an eight-hour day.
        (hours.unwrap_or_default() / Decimal::from(8))
            .round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
    } else {
        counted(ctx.handle(), ctx.actor(), from, to, half_first, half_last).await?
    };
    if days <= Decimal::ZERO {
        return Err(AppError::new("attendance.no_working_day").on_field("from"));
    }
    let steps = kept_type.as_ref().map_or(1, |kept| kept.steps);
    if let Some(kept) = &kept_type
        && kept.mandatory_days > 0
        && unit == "day"
        && days < Decimal::from(kept.mandatory_days)
    {
        return Err(AppError::new("attendance.mandatory_days")
            .with("days", kept.mandatory_days.to_string())
            .on_field("to"));
    }
    let id = ids::new_id();
    delegation::ask_for_leave(
        ctx,
        LeaveAsked {
            leave: &id,
            delegate: delegate.as_deref(),
            update: ASKED,
            binds: vec![
                ("me", json!(ctx.actor())),
                ("kind", json!(kind)),
                ("type_key", json!(kept_type.as_ref().map(|kept| &kept.key))),
                ("unit", json!(unit)),
                ("from_time", json!(from_time)),
                ("to_time", json!(to_time)),
                ("hours", json!(hours.map(|hours| hours.to_string()))),
                ("steps", json!(steps)),
                ("from_day", json!(from.format("%Y-%m-%d").to_string())),
                ("to", json!(to.format("%Y-%m-%d").to_string())),
                ("half_first", json!(half_first)),
                ("half_last", json!(half_last)),
                ("days", json!(days.to_string())),
                ("note", json!(tidy(input.note))),
            ],
        },
    )
    .await?;
    leave(ctx, &id).await
}

async fn decide(ctx: &Ctx, at: At, to: &str, reason: Option<String>) -> Result<Leave> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if !matches!(was.state.as_str(), "asked" | "first_approved") {
        return Err(AppError::new("attendance.decided").on_field("state"));
    }
    // What the leave looked like before, so the chain carries it. It is read
    // here because only the handler knows what it is about to touch.
    ctx.remember(&was);
    // A type that asks for two approvals takes the first here; the second
    // decides it. A refusal ends it from either step (spec 178).
    let first_step = to == "approved" && was.state == "asked" && was.steps >= 2;
    if first_step {
        handle
            .guarded(
                "LET $moved = (UPDATE type::record('leave_request', $id) SET
                     state = 'first_approved', first_by = type::record('app_user', $me),
                     first_at = time::now(), version = version + 1
                     WHERE version = $version AND state = 'asked' RETURN VALUE id);
                 IF array::len($moved) = 0 { THROW '{\"code\":\"attendance.stale\",\"field\":\"version\"}' };",
            )
            .bind("id", &at.id)
            .bind("version", at.version)
            .bind("me", ctx.actor())
            .run()
            .await?;
        return leave(ctx, &at.id).await;
    }
    if to == "approved"
        && let Some(delegate) = was.delegate_id.as_deref()
    {
        // The approval and the delegation are one transaction: a server that
        // stops leaves neither (spec 167).
        delegation::lend_for_leave(
            ctx,
            LeaveLending {
                lender: &was.person,
                leave: &at.id,
                delegate: Some(delegate),
                from: a_day(&was.from_day, "from")?,
                to: a_day(&was.to_day, "to")?,
                half_first: was.half_first,
                half_last: was.half_last,
                end: None,
                ended_by: ctx.actor(),
                update: APPROVED_WITH_DELEGATION,
                binds: vec![
                    ("version", json!(at.version)),
                    ("decider", json!(ctx.actor())),
                ],
            },
        )
        .await?;
    } else {
        delegation::end_for_leave(
            ctx,
            delegation::LeaveEnding {
                leave: &at.id,
                delegation: None,
                ended_by: ctx.actor(),
                update: DECIDED,
                binds: vec![
                    ("version", json!(at.version)),
                    ("to", json!(to)),
                    ("reason", json!(reason)),
                    ("decider", json!(ctx.actor())),
                ],
            },
        )
        .await?;
    }
    leave(ctx, &at.id).await
}

/// Approved, once (528), by a manager, who is recorded with the moment (477).
pub async fn approve(ctx: &Ctx, at: At) -> Result<Leave> {
    decide(ctx, at, "approved", None).await
}

/// Refused, once, with the reason.
pub async fn refuse(ctx: &Ctx, input: Refusing) -> Result<Leave> {
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("attendance.reason_needed").on_field("reason"))?;
    decide(
        ctx,
        At {
            id: input.id,
            version: input.version,
        },
        "refused",
        Some(reason),
    )
    .await
}

/// Withdrawn by its person before it starts; an approved leave's delegation
/// ends with it, in the same transaction (spec 167).
pub async fn withdraw(ctx: &Ctx, at: At) -> Result<Leave> {
    let was = leave(ctx, &at.id).await?;
    if was.row.person != ctx.actor() {
        return Err(AppError::forbidden("attendance.not_yours"));
    }
    if !was.withdrawable {
        return Err(AppError::new("attendance.started").on_field("state"));
    }
    ctx.remember(&was.row);
    delegation::end_for_leave(
        ctx,
        delegation::LeaveEnding {
            leave: &at.id,
            delegation: was.row.delegation.as_deref(),
            ended_by: ctx.actor(),
            update: WITHDRAWN,
            binds: vec![("version", json!(at.version))],
        },
    )
    .await?;
    // The days written at approval go when the leave does, including the old end.
    crate::entries::sync_leave(
        ctx.handle(),
        &was.row.person,
        &was.row.from_day,
        &was.row.to_day,
    )
    .await?;
    leave(ctx, &at.id).await
}

/// An approved leave's last day moved earlier by its person, before that day,
/// with at least one working day left; its live delegation is ended and a
/// replacement written for the shorter range, in one transaction (spec 167).
pub async fn shorten(ctx: &Ctx, input: Shortening) -> Result<Leave> {
    let handle = ctx.handle();
    let was = leave(ctx, &input.id).await?;
    if was.row.person != ctx.actor() {
        return Err(AppError::forbidden("attendance.not_yours"));
    }
    if was.row.state != "approved" {
        return Err(AppError::new("attendance.not_approved").on_field("state"));
    }
    let from = a_day(&was.row.from_day, "from")?;
    let was_to = a_day(&was.row.to_day, "to")?;
    let to = a_day(&input.to, "to")?;
    if to >= was_to {
        return Err(AppError::new("attendance.not_shorter").on_field("to"));
    }
    if to <= ctx.today().date {
        return Err(AppError::new("attendance.started").on_field("to"));
    }
    if to < from {
        return Err(AppError::new("attendance.ends_before_it_starts").on_field("to"));
    }
    let days = counted(
        handle,
        &was.row.person,
        from,
        to,
        was.row.half_first,
        was.row.half_last,
    )
    .await?;
    if days <= Decimal::ZERO {
        return Err(AppError::new("attendance.no_working_day").on_field("to"));
    }
    ctx.remember(&was.row);
    let to_day = to.format("%Y-%m-%d").to_string();
    let binds = vec![
        ("version", json!(input.version)),
        ("to", json!(to_day)),
        ("days", json!(days.to_string())),
    ];
    match (
        was.row.delegation.as_deref(),
        was.row.delegate_id.as_deref(),
    ) {
        (Some(delegation), Some(delegate)) => {
            delegation::lend_for_leave(
                ctx,
                LeaveLending {
                    lender: &was.row.person,
                    leave: &input.id,
                    delegate: Some(delegate),
                    from,
                    to,
                    half_first: was.row.half_first,
                    half_last: was.row.half_last,
                    end: Some(delegation),
                    ended_by: ctx.actor(),
                    update: SHORTENED_WITH_DELEGATION,
                    binds,
                },
            )
            .await?;
        }
        (delegation, _) => {
            delegation::end_for_leave(
                ctx,
                delegation::LeaveEnding {
                    leave: &input.id,
                    delegation,
                    ended_by: ctx.actor(),
                    update: SHORTENED,
                    binds,
                },
            )
            .await?;
        }
    }
    // Rebuild across the old end so the days given back are deleted.
    crate::entries::sync_leave(handle, &was.row.person, &was.row.from_day, &was.row.to_day).await?;
    leave(ctx, &input.id).await
}

/// Requests, newest first: one person's, or everybody's for a manager, by
/// state.
pub async fn requests(
    handle: &Handle,
    person: Option<&str>,
    state: Option<&str>,
    query: Option<&str>,
) -> Result<Vec<LeaveRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM leave_request
                 WHERE ($person = NONE OR person = type::record('app_user', $person))
                   AND ($state = NONE OR state = $state)
                   AND ($query = NONE OR string::contains(string::lowercase(person.email ?? ''), $query)
                        OR string::contains(string::lowercase(person.name ?? ''), $query))
                 ORDER BY created_at DESC LIMIT 200"
        ))
        .bind(("person", person.map(str::to_string)))
        .bind(("state", state.filter(|s| *s != "all").map(str::to_string)))
        .bind((
            "query",
            query
                .map(str::trim)
                .filter(|q| !q.is_empty())
                .map(str::to_lowercase),
        ))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

#[derive(SurrealValue)]
struct AnnualLeave {
    from_day: String,
    to_day: String,
    half_first: bool,
    days: Decimal,
}

/// Keep the approved total, including hourly leave. Only a request that
/// crosses New Year needs its working days divided between years.
pub async fn balance(handle: &Handle, person: &str, year: i32) -> Result<Balance> {
    use std::collections::BTreeMap;
    #[derive(SurrealValue)]
    struct AnnualGrant {
        year: i32,
        days: Decimal,
        manual: Option<bool>,
    }
    let last = NaiveDate::from_ymd_opt(year, 12, 31)
        .ok_or_else(|| AppError::new("attendance.bad_year"))?;
    let mut found = handle
        .conn()
        .query(
            "SELECT year, days, manual FROM leave_balance
             WHERE person = type::record('app_user', $person) AND year <= $year;
         SELECT from_day, to_day, half_first, days FROM leave_request
             WHERE person = type::record('app_user', $person) AND kind = 'annual'
               AND state = 'approved' AND from_day <= $last;",
        )
        .bind(("person", person.to_owned()))
        .bind(("year", year))
        .bind(("last", last.to_string()))
        .await?
        .check()?;
    let balances: Vec<AnnualGrant> = found.take(0)?;
    let leaves: Vec<AnnualLeave> = found.take(1)?;
    // Derive carry on read, so a correction or a shortened leave changes
    // every later year up to the next explicit balance. Never post it again.
    let mut years = BTreeMap::<i32, (Option<AnnualGrant>, Decimal)>::new();
    years.entry(year).or_default();
    for grant in balances {
        let y = grant.year;
        years.entry(y).or_default().0 = Some(grant);
    }
    for leave in leaves {
        let from = a_day(&leave.from_day, "from")?;
        let to = a_day(&leave.to_day, "to")?;
        let mut days = leave.days;
        if from.year() != to.year() {
            let december = NaiveDate::from_ymd_opt(from.year(), 12, 31).expect("December");
            days = counted(handle, person, from, december, leave.half_first, false)
                .await?
                .min(leave.days);
            if to <= last {
                years.entry(to.year()).or_default().1 += leave.days - days;
            }
        }
        years.entry(from.year()).or_default().1 += days;
    }
    let mut granted = Decimal::ZERO;
    let mut taken = Decimal::ZERO;
    let mut carried = Decimal::ZERO;
    let mut check_carry = false;
    for (period, (grant, used)) in years {
        carried = granted - taken;
        granted = carried;
        if let Some(grant) = grant {
            // Older totals have no provenance. Even an exact match with
            // the statutory grant could be a manager's replacement.
            if grant.manual != Some(false) {
                check_carry = grant.manual.is_none() && (check_carry || !carried.is_zero());
                carried = Decimal::ZERO;
                granted = Decimal::ZERO;
            }
            granted += grant.days;
        } else if period < year && used > carried.max(Decimal::ZERO) {
            // Leave can consume known carry, but an absent grant is not
            // evidence that the person borrowed from the following year.
            check_carry = true;
            taken = carried.max(Decimal::ZERO);
            continue;
        }
        taken = used;
    }
    Ok(Balance {
        check_carry,
        carried,
        year,
        granted,
        taken,
        left: granted - taken,
    })
}

async fn missing_holidays<'a>(
    handle: &Handle,
    rows: impl Iterator<Item = &'a LeaveRow>,
) -> Result<Option<String>> {
    let mut years = std::collections::BTreeSet::new();
    for row in rows.filter(|row| row.unit == "day") {
        years.extend(a_day(&row.from_day, "from")?.year()..=a_day(&row.to_day, "to")?.year());
    }
    if years.is_empty() {
        return Ok(None);
    }
    let holidays = settings(handle).await?.holidays;
    let missing: Vec<_> = years
        .into_iter()
        .map(|year| year.to_string())
        .filter(|year| !holidays.iter().any(|day| day.starts_with(year)))
        .collect();
    Ok((!missing.is_empty()).then(|| missing.join(", ")))
}

/// One person's own requests and this year's balance.
pub async fn mine(ctx: &Ctx) -> Result<Mine> {
    let rows = requests(ctx.handle(), Some(ctx.actor()), None, None).await?;
    let pending = rows
        .iter()
        .filter(|row| matches!(row.state.as_str(), "asked" | "first_approved"));
    Ok(Mine {
        missing_holiday_years: missing_holidays(ctx.handle(), pending).await?,
        rows,
        balance: balance(ctx.handle(), ctx.actor(), ctx.today().date.year()).await?,
        may_delegate: xlarge_platform::permission::allows_for(ctx.principal(), "approvals.approve"),
    })
}

/// A person's days of annual leave for a year, granted by a manager.
pub async fn set_balance(ctx: &Ctx, input: Granting) -> Result<Balance> {
    let person = crate::people::person(ctx.handle(), &input.person).await?;
    let year = i32::try_from(input.year)
        .ok()
        .filter(|year| (2000..=2100).contains(year))
        .ok_or_else(|| AppError::new("attendance.bad_year").on_field("year"))?;
    ctx.handle()
        .guarded(
            "UPSERT type::record('leave_balance', [$person, $year]) SET
                 person = type::record('app_user', $person), year = $year, manual = true, days = <decimal>$days;",
        )
        .bind("person", &person)
        .bind("year", i64::from(year))
        .bind("days", input.days.to_string())
        .run()
        .await?;
    balance(ctx.handle(), &person, year).await
}

/// Who is on leave today: approved leave whose days cover today (482).
pub async fn on_leave_today(ctx: &Ctx) -> Result<Vec<LeaveRow>> {
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM leave_request
                 WHERE state = 'approved' AND from_day <= $today AND to_day >= $today
                 ORDER BY to_day"
        ))
        .bind(("today", today(ctx)))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// Whether a person is on approved leave on a day.
pub async fn on_leave(handle: &Handle, person: &str, day: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query(
            "RETURN count(SELECT VALUE id FROM leave_request
                 WHERE person = type::record('app_user', $person) AND state = 'approved'
                   AND from_day <= $day AND to_day >= $day) > 0;",
        )
        .bind(("person", person.to_string()))
        .bind(("day", day.to_string()))
        .await
        .map_err(AppError::from)?;
    let on: Option<bool> = found.take(0).map_err(AppError::from)?;
    Ok(on.unwrap_or(false))
}

/// Approved leave between two days, for the month (spec 111): a manager's
/// everybody's, anybody else's their own.
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mine = (!is_admin(ctx)).then(|| ctx.actor().to_string());
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, from_day, to_day,
                    string::concat(person.name ?? person.email, ' · ', kind) AS title
                 FROM leave_request
                 WHERE state = 'approved' AND from_day <= $to AND to_day >= $from
                   AND ($mine = NONE OR person = type::record('app_user', $mine))",
        )
        .bind(("from", range.from.clone()))
        .bind(("to", range.to.clone()))
        .bind(("mine", mine))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    // One item a day of the month it covers.
    let mut items = Vec::new();
    for row in rows {
        let (Some(first), Some(last)) = (row["from_day"].as_str(), row["to_day"].as_str()) else {
            continue;
        };
        let (Ok(mut day), Ok(last)) = (a_day(first, "from"), a_day(last, "to")) else {
            continue;
        };
        while day <= last {
            let shown = day.format("%Y-%m-%d").to_string();
            if shown >= range.from && shown <= range.to {
                items.push(serde_json::json!({
                    "id": row["id"], "day": shown, "title": row["title"],
                    "screen": "screen:attendance.request", "tone": "warning",
                }));
            }
            day = day.succ_opt().expect("a day follows");
        }
    }
    Ok(serde_json::json!({ "rows": items }))
}
