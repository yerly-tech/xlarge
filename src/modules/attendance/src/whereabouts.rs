//! Where people work and who is here (spec 178). A person has a weekday rule
//! — home, the office, elsewhere — and a day's own row overrides it. The same
//! screen answers who is in now, and who was expected today and has neither
//! clocked in nor asked for leave.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::leave::{a_day, is_admin, settings, today};
use crate::model::{LocationRule, NewLocationRule, NewWorkLocation, PresenceRow, WorkLocationRow};

const PLACES: [&str; 4] = ["office", "home", "other", "off"];

fn a_place(location: &str) -> Result<String> {
    let location = location.trim().to_ascii_lowercase();
    if PLACES.contains(&location.as_str()) {
        Ok(location)
    } else {
        Err(AppError::new("attendance.bad_location").on_field("location"))
    }
}

#[derive(Debug, Clone, SurrealValue)]
struct DayRow {
    person: String,
    location: String,
    note: Option<String>,
}

#[derive(Debug, Clone, SurrealValue)]
struct RuleRow {
    person: String,
    location: String,
}

async fn day_rows(
    handle: &Handle,
    day: &str,
) -> Result<BTreeMap<String, (String, Option<String>)>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(person) AS person, location, note
             FROM work_location WHERE day = $day",
        )
        .bind(("day", day.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<DayRow> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.person, (row.location, row.note)))
        .collect())
}

async fn rule_rows(handle: &Handle, weekday: i64) -> Result<BTreeMap<String, String>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(person) AS person, location
             FROM work_location_rule WHERE weekday = $weekday",
        )
        .bind(("weekday", weekday))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RuleRow> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.person, row.location))
        .collect())
}

/// One day's locations: everybody's for a manager, one's own for anybody
/// else. A day's own row is the exception that overrides the weekday rule.
pub async fn locations(ctx: &Ctx, day: Option<String>) -> Result<Vec<WorkLocationRow>> {
    let handle = ctx.handle();
    let day = match tidy(day) {
        Some(day) => a_day(&day, "day")?.format("%Y-%m-%d").to_string(),
        None => today(ctx),
    };
    let wanted = NaiveDate::parse_from_str(&day, "%Y-%m-%d")
        .map_err(|_| AppError::new("attendance.bad_day").on_field("day"))?;
    let rows = day_rows(handle, &day).await?;
    let rules = rule_rows(handle, i64::from(wanted.weekday().number_from_monday())).await?;
    let mine = (!is_admin(ctx)).then(|| ctx.actor().to_string());
    let mut out = Vec::new();
    for user in xlarge_platform::identity::list_users(handle).await? {
        if user.state != "active" || mine.as_deref().is_some_and(|me| me != user.id) {
            continue;
        }
        let (location, source, note) = match rows.get(&user.id) {
            Some((location, note)) => (location.clone(), "day", note.clone()),
            None => match rules.get(&user.id) {
                Some(location) => (location.clone(), "rule", None),
                None => ("none".to_string(), "none", None),
            },
        };
        out.push(WorkLocationRow {
            person: user.id,
            email: user.email,
            name: Some(user.name),
            day: day.clone(),
            location,
            source: source.to_string(),
            note,
        });
    }
    out.sort_by(|a, b| a.email.cmp(&b.email));
    Ok(out)
}

/// Set one person's location on one day: the exception to their weekday rule.
/// `off` says they are not expected that day.
pub async fn set_location(ctx: &Ctx, input: NewWorkLocation) -> Result<Vec<WorkLocationRow>> {
    let handle = ctx.handle();
    let person = crate::people::person(handle, &input.person).await?;
    if person != ctx.actor() && !is_admin(ctx) {
        return Err(AppError::forbidden("attendance.not_yours"));
    }
    let day = match tidy(input.day) {
        Some(day) => a_day(&day, "day")?.format("%Y-%m-%d").to_string(),
        None => today(ctx),
    };
    let location = a_place(&input.location)?;
    ctx.handle()
        .guarded(
            "UPSERT type::record('work_location', [$person, $day]) SET
                 person = type::record('app_user', $person), day = $day,
                 location = $location, note = $note ?? NONE,
                 by = type::record('app_user', $me), version = (version ?? 0) + 1;",
        )
        .bind("person", &person)
        .bind("day", &day)
        .bind("location", location)
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await?;
    locations(ctx, Some(day)).await
}

/// The workspace's weekday rules, everybody's for a manager.
pub async fn rules(ctx: &Ctx) -> Result<Vec<LocationRule>> {
    let mine = (!is_admin(ctx)).then(|| ctx.actor().to_string());
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT string::concat(record::id(person), '-', <string> weekday) AS id,
                    record::id(person) AS person,
                    person.email AS email, weekday, location, note, version
             FROM work_location_rule
             WHERE ($mine = NONE OR person = type::record('app_user', $mine))
             ORDER BY weekday, person.email",
        )
        .bind(("mine", mine))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// A weekday's default for one person, put again where they had one.
pub async fn set_rule(ctx: &Ctx, input: NewLocationRule) -> Result<Vec<LocationRule>> {
    let handle = ctx.handle();
    let person = crate::people::person(handle, &input.person).await?;
    if !(1..=7).contains(&input.weekday) {
        return Err(AppError::new("attendance.bad_weekday").on_field("weekday"));
    }
    let location = a_place(&input.location)?;
    if location == "off" {
        return Err(AppError::new("attendance.bad_location").on_field("location"));
    }
    ctx.handle()
        .guarded(
            "UPSERT type::record('work_location_rule', [$person, $weekday]) SET
                 person = type::record('app_user', $person), weekday = $weekday,
                 location = $location, note = $note ?? NONE, version = (version ?? 0) + 1;",
        )
        .bind("person", &person)
        .bind("weekday", input.weekday)
        .bind("location", location)
        .bind("note", tidy(input.note))
        .run()
        .await?;
    rules(ctx).await
}

#[derive(Debug, Clone, SurrealValue)]
struct ClockRow {
    person: String,
    kind: String,
    at: DateTime<Utc>,
    day: String,
    corrected: bool,
}

/// Who is where today, who is in now, and who is absent without notice
/// (spec 178).
pub async fn presence(ctx: &Ctx) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let day = today(ctx);
    let date = NaiveDate::parse_from_str(&day, "%Y-%m-%d")
        .map_err(|_| AppError::new("attendance.bad_day").on_field("day"))?;
    let settings = settings(handle).await?;
    let works = settings
        .working_days
        .contains(&date.weekday().number_from_monday())
        && !settings.holidays.contains(&day);
    let yesterday = date
        .pred_opt()
        .map(|day| day.format("%Y-%m-%d").to_string())
        .unwrap_or_default();
    let rows = day_rows(handle, &day).await?;
    let rules = rule_rows(handle, i64::from(date.weekday().number_from_monday())).await?;
    let mine = (!is_admin(ctx)).then(|| ctx.actor().to_string());

    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(person) AS person, kind, at, day,
                    { LET $line = $this.id;
                      count(SELECT VALUE id FROM clock_line WHERE corrects = $line) > 0 } AS corrected
             FROM clock_line WHERE day = $day OR day = $yesterday ORDER BY at",
        )
        .bind(("day", day.clone()))
        .bind(("yesterday", yesterday.clone()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<ClockRow> = found.take(0).map_err(AppError::from)?;
    let mut by_person: BTreeMap<String, Vec<&ClockRow>> = BTreeMap::new();
    for line in &lines {
        by_person.entry(line.person.clone()).or_default().push(line);
    }

    let mut on_leave = BTreeSet::new();
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(person) AS person FROM leave_request
             WHERE state = 'approved' AND from_day <= $day AND to_day >= $day",
        )
        .bind(("day", day.clone()))
        .await
        .map_err(AppError::from)?;
    let leave: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    for row in leave {
        if let Some(person) = row["person"].as_str() {
            on_leave.insert(person.to_string());
        }
    }

    let mut out = Vec::new();
    for user in xlarge_platform::identity::list_users(handle).await? {
        if user.state != "active" || mine.as_deref().is_some_and(|me| me != user.id) {
            continue;
        }
        let (location, source) = match rows.get(&user.id) {
            Some((location, _)) => (location.clone(), "day"),
            None => match rules.get(&user.id) {
                Some(location) => (location.clone(), "rule"),
                None => ("none".to_string(), "none"),
            },
        };
        let theirs = by_person.get(&user.id).cloned().unwrap_or_default();
        let today_lines: Vec<_> = theirs.iter().filter(|line| line.day == day).collect();
        let yesterday_open = theirs
            .iter()
            .rfind(|line| line.day == yesterday && !line.corrected);
        // The clock's own answer: a break that ended its shift leaves the
        // person out, and open to being absent today.
        let stands = |line: &ClockRow| crate::clock::standing_after(&line.kind, line.at, ctx.now());
        let carried_from = yesterday_open.map_or("out", |line| stands(line));
        let now = today_lines
            .iter()
            .rfind(|line| !line.corrected)
            .map_or(carried_from, |line| stands(line));
        let carried = carried_from != "out";
        let left = on_leave.contains(&user.id);
        // Only somebody the workspace planned for is expected: no plan at
        // all is not an absence, it is a person the screen says nothing about.
        // A line left open yesterday is not an absence just because today is empty.
        let expected = works && location != "off" && location != "none";
        out.push(PresenceRow {
            person: user.id,
            email: user.email,
            name: Some(user.name),
            location,
            source: source.to_string(),
            now: now.to_string(),
            on_leave: left,
            absent_without_notice: expected && !left && today_lines.is_empty() && !carried,
        });
    }
    out.sort_by(|a, b| a.email.cmp(&b.email));
    Ok(serde_json::json!({
        "day": day,
        "workingDay": works,
        "items": out,
        "inNow": out.iter().filter(|one| one.now != "out").count(),
        "absent": out.iter().filter(|one| one.absent_without_notice).count(),
    }))
}
