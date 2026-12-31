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
    /// Include the week ending after the period for someone leaving.
    pub pay_last_week: bool,
    /// Restrict this month's clock entries to days in employment.
    pub service: Option<Vec<(NaiveDate, NaiveDate)>>,
    pub previous: Vec<PreviousWeek>,
}

/// One closed payslip's contribution to a divided week.
#[derive(Debug, Clone)]
pub struct PreviousWeek {
    pub sunday: NaiveDate,
    pub month_end: NaiveDate,
    pub paid_minutes: Option<i64>,
    /// For payslips without a weekly figure, replay the old calculation.
    pub worked_at: Option<DateTime<Utc>>,
    pub month_minutes: i64,
}

/// A period's overtime: the minutes each way, the hours in total, and the
/// multiplier they are paid at.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overtime {
    pub daily_minutes: i64,
    pub weekly_minutes: i64,
    pub total_minutes: i64,
    /// Payroll records these separately from the total.
    #[serde(skip)]
    pub last_week_minutes: i64,
    #[serde(skip)]
    pub carried_minutes: i64,
    #[serde(skip)]
    pub carried_weeks: Vec<(NaiveDate, i64)>,
    #[serde(skip)]
    pub check_weeks: Vec<NaiveDate>,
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

#[derive(Debug, Deserialize, SurrealValue)]
struct PunchRow {
    person: String,
    kind: String,
    at: DateTime<Utc>,
    day: String,
    written: Option<DateTime<Utc>>,
    correction: Option<Correction>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Correction {
    written: Option<DateTime<Utc>>,
}

impl PunchRow {
    /// A later edit hides the original only from then on. A timestamp
    /// rounded to the same millisecond cannot establish the order.
    fn active_at(&self, when: DateTime<Utc>) -> Option<bool> {
        let written_by_then = |stamp: DateTime<Utc>| {
            (stamp.timestamp_millis() != when.timestamp_millis()).then_some(stamp < when)
        };
        if self.at > when || !written_by_then(self.written?)? {
            return Some(false);
        }
        match &self.correction {
            Some(change) => Some(!written_by_then(change.written?)?),
            None => Some(true),
        }
    }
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
fn day_minutes<'a>(
    punches: impl IntoIterator<Item = &'a PunchRow>,
    now: DateTime<Utc>,
    timezone: &str,
    legacy: bool,
) -> Vec<(String, i64)> {
    let mut minutes = BTreeMap::<String, i64>::new();
    let mut lines = punches.into_iter().peekable();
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
            // Older payrolls allowed a break to continue across days.
            (legacy || (line.day <= last_day && !work.ended_by_break(line.at)))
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
        if !legacy && work.ended_by_break(now) {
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
        last_week_minutes: 0,
        carried_minutes: 0,
        carried_weeks: Vec::new(),
        check_weeks: Vec::new(),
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
            pay_last_week: false,
            service: None,
            previous: Vec::new(),
        })
        .collect();
    of_periods(ctx, &periods).await
}

fn monday(day: NaiveDate) -> NaiveDate {
    week_ends_on(day) - Duration::days(6)
}

impl PreviousWeek {
    /// Version 8 split every week at the month boundary. Reproduce the
    /// month's total as a check on the clock history and the current rule.
    fn replay(&self, rows: &[PunchRow], rule: &Rule, timezone: &str) -> Option<i64> {
        if self.month_minutes == 0 {
            return Some(0);
        }
        let when = self.worked_at?;
        let first = self.month_end.with_day(1)?;
        let from = text(first - Duration::days(1));
        let through = text(self.month_end + Duration::days(1));
        let mut punches = Vec::new();
        for row in rows.iter().filter(|r| r.day >= from && r.day <= through) {
            if row.active_at(when)? {
                punches.push(row);
            }
        }
        let mut weeks = BTreeMap::<NaiveDate, Vec<i64>>::new();
        for (date, minutes) in day_minutes(punches, when, timezone, true) {
            let day = date.parse::<NaiveDate>().ok()?;
            if (first..=self.month_end).contains(&day) {
                weeks.entry(week_ends_on(day)).or_default().push(minutes);
            }
        }
        let mut total = 0;
        let mut paid = 0;
        for (sunday, days) in weeks {
            let (daily, weekly) = split(&days, rule.daily_minutes, rule.weekly_minutes);
            total += daily + weekly;
            if sunday == self.sunday {
                paid = weekly;
            }
        }
        (total == self.month_minutes).then_some(paid)
    }
}

/// Count a Sunday once, including the balance of a previous month's
/// divided week even if that Sunday fell in a skipped month.
fn weekly_due(
    period: &Period,
    sunday: NaiveDate,
    minutes: i64,
    rows: &[PunchRow],
    rule: &Rule,
    timezone: &str,
    extra: &mut Overtime,
) -> i64 {
    let early = sunday > period.to && period.pay_last_week && sunday == week_ends_on(period.to);
    let mut due = minutes;
    let mut carried = false;
    for prior in period.previous.iter().filter(|p| p.sunday == sunday) {
        carried = true;
        let paid = prior
            .paid_minutes
            .or_else(|| prior.replay(rows, rule, timezone))
            .unwrap_or_else(|| {
                // Any of the old overtime could have been in this week.
                if extra.check_weeks.last() != Some(&monday(sunday)) {
                    extra.check_weeks.push(monday(sunday));
                }
                prior.month_minutes
            });
        due = (due - paid).max(0);
    }
    if early {
        extra.last_week_minutes = due;
    } else if !carried && !(period.from..=period.to).contains(&sunday) {
        return 0;
    } else if monday(sunday) < period.from && due > 0 {
        extra.carried_minutes += due;
        extra.carried_weeks.push((sunday, due));
    }
    due
}

/// The rule and the clock history are each read once for the roster.
pub async fn of_periods(ctx: &Ctx, periods: &[Period]) -> Result<BTreeMap<String, Overtime>> {
    let rule = rule(ctx.handle()).await?;
    let mut out = BTreeMap::new();
    let mut by_person = punches(ctx, periods).await?;
    let now = ctx.now();
    for period in periods {
        let rows = by_person.remove(&period.person).unwrap_or_default();
        let current = rows
            .iter()
            .filter(|row| row.correction.is_none() && row.at <= now);
        let mut weeks = BTreeMap::<NaiveDate, Vec<i64>>::new();
        let mut extra = empty(&rule);
        for (day, minutes) in day_minutes(current, now, ctx.timezone(), false) {
            let Ok(day) = day.parse::<NaiveDate>() else {
                continue;
            };
            if day >= period.from
                && period.service.as_ref().is_some_and(|spans| {
                    !spans.iter().any(|&(from, to)| (from..=to).contains(&day))
                })
            {
                continue;
            }
            if (period.from..=period.to).contains(&day) {
                extra.daily_minutes += (minutes - rule.daily_minutes).max(0);
            }
            weeks.entry(week_ends_on(day)).or_default().push(minutes);
        }
        for (sunday, days) in weeks {
            let weekly = split(&days, rule.daily_minutes, rule.weekly_minutes).1;
            if weekly > 0 {
                extra.weekly_minutes += weekly_due(
                    period,
                    sunday,
                    weekly,
                    &rows,
                    &rule,
                    ctx.timezone(),
                    &mut extra,
                );
            }
        }
        extra.total_minutes = extra.daily_minutes + extra.weekly_minutes;
        extra.hours = Decimal::from(extra.total_minutes) / Decimal::from(60);
        out.insert(period.person.clone(), extra);
    }
    Ok(out)
}

/// Each shift needs a day either side. Read the prior divided weeks
/// separately from the current range so a gap costs no intervening months.
async fn punches(ctx: &Ctx, periods: &[Period]) -> Result<BTreeMap<String, Vec<PunchRow>>> {
    let mut by_person = BTreeMap::<String, Vec<PunchRow>>::new();
    if periods.is_empty() {
        return Ok(by_person);
    }
    let mut ranges = std::collections::BTreeSet::new();
    let mut include = |from, through| {
        ranges.insert([
            text(from - Duration::days(1)),
            text(through + Duration::days(1)),
        ]);
    };
    for period in periods {
        include(
            monday(period.from),
            if period.pay_last_week {
                week_ends_on(period.to)
            } else {
                period.to
            },
        );
        for prior in &period.previous {
            include(monday(prior.sunday), prior.sunday);
            if prior.paid_minutes.is_none() {
                let end = prior.month_end;
                include(end.with_day(1).unwrap_or(end), end);
            }
        }
    }
    let people: Vec<String> = periods.iter().map(|one| one.person.clone()).collect();
    // The server stamps each line's ULID when writing it. An ordinary
    // clock press also carries its own time. A correction can be backdated.
    const WRITE_TIME: &str = "written_at ?? (IF string::is_ulid(<string> record::id(id)) {
        time::from_ulid(<string> record::id(id))
    } ELSE IF reason = NONE AND corrects = NONE { at } ELSE { NONE })";
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "LET $persons = $people.map(|$id| type::record('app_user', $id));
             SELECT record::id(person) AS person, kind, at, day, {WRITE_TIME} AS written,
                    {{ LET $line = $this.id;
                      (SELECT {WRITE_TIME} AS written FROM clock_line WHERE corrects = $line LIMIT 1)[0] }} AS correction
             FROM clock_line
             WHERE person IN $persons
               AND {{ LET $day = $this.day; $ranges.any(|$r| $day >= $r[0] AND $day <= $r[1]) }}
             ORDER BY at, id"
        ))
        .bind(("people", people))
        .bind(("ranges", ranges.into_iter().collect::<Vec<_>>()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<PunchRow> = found.take(1).map_err(AppError::from)?;
    for row in rows {
        by_person.entry(row.person.clone()).or_default().push(row);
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
                .map(|line| PunchRow {
                    person: line.person.clone(),
                    written: None,
                    correction: None,
                    kind: line.kind.clone(),
                    day: line.day.clone(),
                    at: line.at,
                })
                .collect();
            let now = start + Duration::hours(6);
            let total: i64 = day_minutes(&punches, now, "Europe/Istanbul", false)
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
