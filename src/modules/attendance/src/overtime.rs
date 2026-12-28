//! Overtime (spec 178, C41): a day beyond the daily minutes and a week beyond
//! the weekly ones, each hour at the workspace's multiplier. The Turkish
//! default is forty-five hours a week at one and a half. The minutes are read
//! from the clock's lines, never stored; payroll asks for them and puts them
//! on the month's extra.
//!
//! A day's overtime belongs to its day. A week is judged whole, Monday to
//! Sunday, whichever days are asked about, and its overtime belongs to its
//! Sunday: a period has it when that Sunday is in it. So months that follow
//! each other have every week once.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::clock::LocalDay;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

/// What the workspace counts as a long day, a long week and what each hour
/// beyond them is worth.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub daily_minutes: i64,
    pub weekly_minutes: i64,
    pub multiplier: Decimal,
    pub version: i64,
}

impl Default for Rule {
    fn default() -> Self {
        Rule {
            daily_minutes: 480,
            weekly_minutes: 2700,
            multiplier: Decimal::new(15, 1),
            version: 0,
        }
    }
}

/// One person's period: the days whose own overtime it has, and the weeks.
#[derive(Debug, Clone)]
pub struct Period {
    pub person: String,
    pub from: NaiveDate,
    pub to: NaiveDate,
    /// The weeks whose Sunday is after this day,
    pub weeks_after: NaiveDate,
    /// and no later than this one.
    pub weeks_until: NaiveDate,
    /// The weekly overtime of the week `from` divides was, until payroll 9,
    /// counted on each side by itself. When the days before `from` were paid
    /// that way, the minutes of overtime they were paid in all: what they had
    /// of the week's is taken off, never more than this. None when they were
    /// not.
    pub paid_before: Option<i64>,
}

/// A period's overtime: the minutes each way, the hours in total, and the
/// multiplier they are paid at.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overtime {
    pub daily_minutes: i64,
    pub weekly_minutes: i64,
    pub total_minutes: i64,
    pub hours: Decimal,
    pub multiplier: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asked {
    #[serde(default)]
    pub person: Option<String>,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetRule {
    #[serde(default)]
    pub daily_minutes: Option<i64>,
    #[serde(default)]
    pub weekly_minutes: Option<i64>,
    #[serde(default)]
    pub multiplier: Option<Decimal>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToLeave {
    #[serde(default)]
    pub person: Option<String>,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub year: Option<i64>,
}

struct Punch {
    kind: String,
    at: DateTime<Utc>,
    day: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PunchRow {
    person: String,
    kind: String,
    at: DateTime<Utc>,
    day: String,
    corrected: bool,
}

fn end_of_day(date: NaiveDate, timezone: &str) -> DateTime<Utc> {
    LocalDay {
        date,
        timezone: timezone.to_string(),
    }
    .ends_at()
}

/// The Sunday of the week `day` is in.
pub fn week_ends_on(day: NaiveDate) -> NaiveDate {
    day + Duration::days(i64::from(6 - day.weekday().num_days_from_monday()))
}

/// Credit a shift to the day it began. A manager can correct an out to
/// a break or the reverse, so either start can also be a return from lunch.
///
/// A shift ends by the end of the day after it began. One without an out by
/// then stops at its own midnight, so what a day has is told by its own lines
/// and the next day's, whichever range they are read for. A break longer than
/// the rest between two shifts ended the shift where it began.
fn day_minutes(punches: &[Punch], now: DateTime<Utc>, timezone: &str) -> Vec<(String, i64)> {
    let mut minutes = BTreeMap::<String, i64>::new();
    let mut lines = punches.iter().peekable();
    while let Some(first) = lines.next() {
        if !matches!(first.kind.as_str(), "in" | "back") {
            continue;
        }
        let mut work = crate::clock::Worked::default();
        work.record(&first.kind, first.at);
        let date = NaiveDate::parse_from_str(&first.day, "%Y-%m-%d").ok();
        let cap = date.map_or(now, |date| end_of_day(date, timezone).min(now));
        let last_day = date
            .and_then(|date| date.succ_opt())
            .map_or_else(|| first.day.clone(), text);
        let mut credit = None;
        // A later day's in replaces a forgotten running shift. While on
        // break, the same punch resumes the shift even after midnight.
        while let Some(line) = lines.next_if(|line| {
            line.day <= last_day
                && !work.ended_by_break(line.at)
                && !(line.kind == "in" && line.day != first.day && work.running())
        }) {
            // Keep the total at local midnight until an out confirms
            // that the hours after midnight belong to this shift too.
            if line.at >= cap && credit.is_none() {
                credit = Some(work.minutes_at(cap));
            }
            work.record(&line.kind, line.at);
            if line.kind == "out" {
                credit = Some(work.minutes_at(line.at));
                break;
            }
        }
        if work.ended_by_break(now) {
            credit = Some(work.minutes_at(now));
        }
        *minutes.entry(first.day.clone()).or_default() +=
            credit.unwrap_or_else(|| work.minutes_at(cap));
    }
    minutes.into_iter().collect()
}

/// This week's overtime, in minutes: the day's beyond the daily minutes, and
/// the week's beyond the weekly minutes, not counting a minute twice.
pub fn split(days: &[i64], daily: i64, weekly: i64) -> (i64, i64) {
    let daily_extra: i64 = days.iter().map(|minutes| (minutes - daily).max(0)).sum();
    let total: i64 = days.iter().sum();
    let weekly_extra = (total - weekly - daily_extra).max(0);
    (daily_extra, weekly_extra)
}

pub async fn rule(handle: &Handle) -> Result<Rule> {
    let mut found = handle
        .conn()
        .query(
            "SELECT daily_minutes, weekly_minutes, multiplier, version
             FROM type::record('overtime_rule', 'the')",
        )
        .await
        .map_err(AppError::from)?;
    let kept: Option<Rule> = found.take(0).map_err(AppError::from)?;
    Ok(kept.unwrap_or_default())
}

pub async fn set_rule(handle: &Handle, change: SetRule) -> Result<Rule> {
    let was = rule(handle).await?;
    let daily = change.daily_minutes.unwrap_or(was.daily_minutes);
    let weekly = change.weekly_minutes.unwrap_or(was.weekly_minutes);
    let multiplier = change.multiplier.unwrap_or(was.multiplier);
    if !(0..=1440).contains(&daily) {
        return Err(AppError::new("attendance.bad_overtime").on_field("dailyMinutes"));
    }
    if !(0..=10080).contains(&weekly) {
        return Err(AppError::new("attendance.bad_overtime").on_field("weeklyMinutes"));
    }
    if !(Decimal::ONE..=Decimal::from(5)).contains(&multiplier) {
        return Err(AppError::new("attendance.bad_multiplier").on_field("multiplier"));
    }
    handle
        .guarded(
            "UPSERT type::record('overtime_rule', 'the') SET
                 daily_minutes = $daily, weekly_minutes = $weekly,
                 multiplier = <decimal>$multiplier, version = (version ?? 0) + 1;",
        )
        .bind("daily", daily)
        .bind("weekly", weekly)
        .bind("multiplier", multiplier.to_string())
        .run()
        .await?;
    rule(handle).await
}

fn a_day(text: &str, field: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("attendance.bad_day").on_field(field))
}

fn text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

fn empty(rule: &Rule) -> Overtime {
    Overtime {
        daily_minutes: 0,
        weekly_minutes: 0,
        total_minutes: 0,
        hours: Decimal::ZERO,
        multiplier: rule.multiplier,
    }
}

/// One person's overtime between two days, both counted: each day's own, and
/// that of every week that ended in them.
pub async fn of_person(ctx: &Ctx, person: &str, from: &str, to: &str) -> Result<Overtime> {
    let mut all = of_people(ctx, &[person.to_string()], from, to).await?;
    Ok(all
        .remove(person)
        .unwrap_or_else(|| empty(&Rule::default())))
}

/// The overtime of several people between the same two days, keyed by their
/// account.
pub async fn of_people(
    ctx: &Ctx,
    people: &[String],
    from: &str,
    to: &str,
) -> Result<BTreeMap<String, Overtime>> {
    let from = a_day(from, "from")?;
    let to = a_day(to, "to")?;
    if to < from || (to - from).num_days() > 366 {
        return Err(AppError::new("attendance.bad_range").on_field("to"));
    }
    let periods: Vec<Period> = people
        .iter()
        .map(|person| Period {
            person: person.clone(),
            from,
            to,
            weeks_after: from - Duration::days(1),
            weeks_until: to,
            paid_before: None,
        })
        .collect();
    of_periods(ctx, &periods).await
}

/// The overtime of each person's own period in one read, keyed by their
/// account. The rule is read once, and the clock's lines once: a payroll month
/// asks this and its queries do not grow with the roster.
pub async fn of_periods(ctx: &Ctx, periods: &[Period]) -> Result<BTreeMap<String, Overtime>> {
    let rule = rule(ctx.handle()).await?;
    let mut out = BTreeMap::new();
    // From the Monday of the first week to the last day anything is asked of.
    let monday_of = |day: NaiveDate| week_ends_on(day) - Duration::days(6);
    let (Some(since), Some(through)) = (
        periods.iter().map(|one| monday_of(one.from)).min(),
        periods.iter().map(|one| one.to.max(one.weeks_until)).max(),
    ) else {
        return Ok(out);
    };
    let mut by_person = punches(ctx, periods, since, through).await?;
    for period in periods {
        let punches = by_person.remove(&period.person).unwrap_or_default();
        let mut weeks: BTreeMap<NaiveDate, Vec<(NaiveDate, i64)>> = BTreeMap::new();
        for (day, minutes) in day_minutes(&punches, ctx.now(), ctx.timezone()) {
            let Ok(day) = NaiveDate::parse_from_str(&day, "%Y-%m-%d") else {
                continue;
            };
            weeks
                .entry(week_ends_on(day))
                .or_default()
                .push((day, minutes));
        }
        let mut extra = empty(&rule);
        for (sunday, days) in weeks {
            let of = |wanted: &dyn Fn(NaiveDate) -> bool| {
                let minutes: Vec<i64> = days
                    .iter()
                    .filter(|(day, _)| wanted(*day))
                    .map(|(_, minutes)| *minutes)
                    .collect();
                split(&minutes, rule.daily_minutes, rule.weekly_minutes)
            };
            extra.daily_minutes += of(&|day| day >= period.from && day <= period.to).0;
            if sunday <= period.weeks_after || sunday > period.weeks_until {
                continue;
            }
            let paid = match period.paid_before {
                Some(paid) if monday_of(sunday) < period.from => {
                    of(&|day| day < period.from).1.min(paid)
                }
                _ => 0,
            };
            extra.weekly_minutes += (of(&|_| true).1 - paid).max(0);
        }
        extra.total_minutes = extra.daily_minutes + extra.weekly_minutes;
        extra.hours = Decimal::new(extra.total_minutes, 0) / Decimal::new(60, 0);
        out.insert(period.person.clone(), extra);
    }
    Ok(out)
}

/// The lines that count, of everybody in these periods, oldest first.
async fn punches(
    ctx: &Ctx,
    periods: &[Period],
    since: NaiveDate,
    through: NaiveDate,
) -> Result<BTreeMap<String, Vec<Punch>>> {
    // Read one local day on either side. A return after midnight may
    // belong to yesterday, and a final shift can close tomorrow.
    let since = since.pred_opt().unwrap_or(since);
    let through = through.succ_opt().unwrap_or(through);
    let people: Vec<String> = periods.iter().map(|one| one.person.clone()).collect();
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "LET $persons = $people.map(|$id| type::record('app_user', $id));
             SELECT record::id(person) AS person, kind, at, day,
                    { LET $line = $this.id;
                      count(SELECT VALUE id FROM clock_line WHERE corrects = $line) > 0 } AS corrected
             FROM clock_line
             WHERE person IN $persons
               AND day >= $from AND day <= $through
             ORDER BY at, id",
        )
        .bind(("people", people))
        .bind(("from", text(since)))
        .bind(("through", text(through)))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<PunchRow> = found.take(1).map_err(AppError::from)?;
    let mut by_person: BTreeMap<String, Vec<Punch>> = BTreeMap::new();
    for row in rows {
        if row.corrected || row.at > ctx.now() {
            continue;
        }
        by_person.entry(row.person).or_default().push(Punch {
            kind: row.kind,
            at: row.at,
            day: row.day,
        });
    }
    Ok(by_person)
}

/// The overtime of the signed-in person, or of another when a manager asks.
pub async fn overtime(ctx: &Ctx, asked: Asked) -> Result<Overtime> {
    let person = match xlarge_platform::wire::tidy(asked.person) {
        Some(named) => {
            let person = crate::people::person(ctx.handle(), &named).await?;
            if person != ctx.actor() && !crate::leave::is_admin(ctx) {
                return Err(AppError::forbidden("attendance.not_that_person").on_field("person"));
            }
            person
        }
        None => ctx.actor().to_string(),
    };
    of_person(ctx, &person, &asked.from, &asked.to).await
}

/// Overtime hours the month has, for payroll. None when attendance is not
/// granted is the caller's to decide; a person with no lines has nought.
pub async fn hours_of(ctx: &Ctx, person: &str, from: &str, to: &str) -> Result<(Decimal, Decimal)> {
    let found = of_person(ctx, person, from, to).await?;
    Ok((found.hours, found.multiplier))
}

/// The period's overtime, turned into hours of compensatory leave on the
/// person's own request: a leave allocation of the `compensatory` type for
/// the year, its hours the overtime's and its days the eighth of them.
pub async fn turn_into_leave(ctx: &Ctx, asked: ToLeave) -> Result<serde_json::Value> {
    let person = match xlarge_platform::wire::tidy(asked.person) {
        Some(named) => {
            let person = crate::people::person(ctx.handle(), &named).await?;
            if person != ctx.actor() && !crate::leave::is_admin(ctx) {
                return Err(AppError::forbidden("attendance.not_that_person").on_field("person"));
            }
            person
        }
        None => ctx.actor().to_string(),
    };
    let found = of_person(ctx, &person, &asked.from, &asked.to).await?;
    if found.total_minutes <= 0 {
        return Err(AppError::new("attendance.no_overtime").on_field("from"));
    }
    let year = asked
        .year
        .unwrap_or_else(|| i64::from(ctx.today().date.year()));
    if !(2000..=2100).contains(&year) {
        return Err(AppError::new("attendance.bad_year").on_field("year"));
    }
    let hours = found.hours;
    let days = hours / Decimal::from(8);
    ctx.handle()
        .guarded(
            "UPSERT type::record('leave_allocation', [$person, 'compensatory', $year]) SET
                 person = type::record('app_user', $person), leave_type = 'compensatory',
                 year = $year, hours = <decimal>$hours, days = <decimal>$days,
                 note = $note, version = (version ?? 0) + 1;",
        )
        .bind("person", person)
        .bind("year", year)
        .bind("hours", hours.to_string())
        .bind("days", days.to_string())
        .bind(
            "note",
            format!("overtime {} .. {}", asked.from.trim(), asked.to.trim()),
        )
        .run()
        .await?;
    Ok(serde_json::json!({
        "hours": hours.to_string(),
        "days": days.to_string(),
        "year": year,
        "type": "compensatory",
    }))
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "attendance.overtime_rule",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The daily and weekly minutes, and what an hour beyond them is paid",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&rule(ctx.handle()).await?) }),
        },
        ActionDef {
            name: "attendance.set_overtime_rule",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set when a day and a week are long, and the overtime multiplier",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetRule = read(input)?;
                    out(&set_rule(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.overtime",
            permission: "attendance.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A person's overtime between two days, by the day and by the week",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Asked = read(input)?;
                    out(&overtime(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "attendance.turn_overtime_into_leave",
            permission: "attendance.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Turn a period's overtime into hours of compensatory leave",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ToLeave = read(input)?;
                    turn_into_leave(&ctx, asked).await
                })
            },
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_corrections_match_the_clock() {
        use crate::model::Line;

        let start = "2026-10-30T08:00:00Z".parse::<DateTime<Utc>>().unwrap();
        let kinds = ["in", "back", "break", "out"];
        // A manager can enter any sequence. End each one with an out so
        // the special midnight rule for forgotten shifts does not apply.
        for mut sequence in 0..kinds.len().pow(5) {
            let mut lines = Vec::new();
            for hour in 0..=5 {
                let kind = if hour == 5 {
                    "out"
                } else {
                    kinds[sequence % kinds.len()]
                };
                sequence /= kinds.len();
                lines.push(Line {
                    id: hour.to_string(),
                    person: "employee".into(),
                    email: "employee@example.com".into(),
                    kind: kind.into(),
                    at: start + Duration::hours(hour),
                    day: "2026-10-30".into(),
                    by: None,
                    corrects: None,
                    reason: None,
                    corrected: false,
                });
            }
            let punches: Vec<_> = lines
                .iter()
                .map(|line| Punch {
                    kind: line.kind.clone(),
                    day: line.day.clone(),
                    at: line.at,
                })
                .collect();
            let now = start + Duration::hours(6);
            let total: i64 = day_minutes(&punches, now, "Europe/Istanbul")
                .into_iter()
                .map(|(_, minutes)| minutes)
                .sum();
            assert_eq!(total, crate::clock::worked(&lines, now), "{lines:?}");
        }
    }

    #[test]
    fn a_long_day_is_overtime_and_a_long_week_is_not_counted_twice() {
        // Five eight-hour days: nothing.
        assert_eq!(split(&[480, 480, 480, 480, 480], 480, 2700), (0, 0));
        // Two nine-hour days: two hours by the day, and the week is under 45.
        assert_eq!(split(&[540, 540, 480, 480, 480], 480, 2700), (120, 0));
        // Six eight-hour days: the week's three hours over forty-five.
        assert_eq!(split(&[480, 480, 480, 480, 480, 480], 480, 2700), (0, 180));
        // Ten-hour days: all ten hours are the day's, and the week's five are
        // already inside them.
        assert_eq!(split(&[600, 600, 600, 600, 600], 480, 2700), (600, 0));
    }

    #[test]
    fn the_turkish_default_is_forty_five_hours_at_time_and_a_half() {
        let rule = Rule::default();
        assert_eq!(rule.weekly_minutes, 45 * 60);
        assert_eq!(rule.multiplier, Decimal::new(15, 1));
        let found = Rule {
            daily_minutes: 480,
            weekly_minutes: 2700,
            multiplier: Decimal::new(15, 1),
            version: 0,
        };
        assert_eq!(found.multiplier.to_string(), "1.5");
    }

    #[test]
    fn an_empty_period_has_no_overtime() {
        assert_eq!(split(&[], 480, 2700), (0, 0));
    }
}
