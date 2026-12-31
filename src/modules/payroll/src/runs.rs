//! A month's run (spec 130, decisions 3 to 5): draft, worked out for every
//! pay card in force, reviewed, then closed; each move at the version read;
//! a company's month run once, a cancelled run giving that company's month
//! back. Closing tells
//! the books once, in the same statement: what the wages cost against the
//! net owed, the tax withheld and the social security owed.

use std::collections::HashMap;

use chrono::{Datelike, Duration, NaiveDate};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::Serialize;
use xlarge_module_attendance::published as attendance;
use xlarge_module_employees::published::ContractSpan;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

use crate::exemption::{self, CarriedWeek, ClosedLine, ExemptBases, Started};
use crate::model::{
    At, LineChange, LineRow, NewRun, OvertimeWeek, Run, RunRow, ShortLine, ShortMonth,
};
use crate::rates::{self, day_text};
use crate::working::{self, Pay};

const RUN_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     month, state, worked_at, closed_on, version, \
     IF left_before_month != NONE THEN array::join(array::sort(left_before_month.map(|$e| $e.name ?? record::id($e))), ', ') END AS left_before_month, \
     IF unavailable != NONE THEN array::join(array::sort(unavailable.map(|$e| $e.name ?? record::id($e))), ', ') END AS unavailable, \
     IF no_pay_card != NONE THEN array::join(array::sort(no_pay_card.map(|$e| $e.name ?? record::id($e))), ', ') END AS no_pay_card, \
     missing_holiday_year";

const LINE_FIELDS: &str = "record::id(id) AS id, record::id(run) AS run, run.month AS month, \
     run.state AS run_state, (run.state = 'draft') AS may_change, record::id(employee) AS employee, employee_name, paid_on, days, meal_days, automatic_days, (meal_days > (covered_days ?? 31)) AS check_meal_days, \
     extra, overtime_hours, overtime_pay, overtime_week, \
     ((overtime_week.paid_minutes ?? 0) + (overtime_week.carried_minutes ?? 0) > 0) AS has_split_week, gross, meal_cash, travel_cash, total_pay, sgk_base, employee_sgk, employee_unemployment, \
     employer_sgk, employer_unemployment, treasury_discount, tax_exempt_allowances, \
     (tax_short ?? 0dec) AS tax_short, (tax_short_months ?? []) AS tax_short_months, \
     ((tax_short ?? 0dec) > 0dec) AS has_tax_short, \
     disability_deduction, tax_base, cumulative_before, income_tax_worked, min_wage_tax_exemption, \
     income_tax, stamp_tax_worked, stamp_tax_exemption, stamp_tax, net, employer_cost";

const STALE: &str = "{\"code\":\"payroll.stale\",\"field\":\"version\"}";

/// The lock row for one company and one month.
///
/// Company `the` keeps the id the month already had, so a row written before
/// the company field still blocks that company's second run. Another company
/// takes `<company>_<month>`. A company id starts with a letter, so it never
/// looks like a month.
fn month_lock(company: &str, month: &str) -> String {
    if company == xlarge_platform::identity::DEFAULT_COMPANY {
        month.to_string()
    } else {
        format!("{company}_{month}")
    }
}

/// A company's runs share a lock across years when weekly overtime
/// can carry over. Without attendance only the tax year matters.
const MEET_ON_ORDER: &str =
    "UPSERT type::record('payroll_year', $company) SET writes = (writes ?? 0) + 1;";

// An older draft may already exist when a later year is closed.
fn check_later() -> String {
    format!(
        "LET $later = (SELECT VALUE month FROM payroll_run
             WHERE record::id(company ?? type::record('company', 'the')) = $company
               AND month > $month AND ($across_years OR month <= $year_last)
               AND state = 'closed'{READ_AND}
             ORDER BY month DESC LIMIT 1);
         IF array::len($later) > 0 {{
             THROW string::concat('{{\"code\":\"payroll.later_closed\",\"field\":\"month\",\"params\":{{\"month\":\"',
                 $later[0], '\"}}}}')
         }};"
    )
}

fn month_order<'a>(
    guarded: Guarded<'a>,
    across_years: bool,
    company: &str,
    month: &str,
) -> Guarded<'a> {
    let year = month.get(..4).unwrap_or(month);

    guarded
        .bind("company", company)
        .bind("month", month)
        .bind("across_years", across_years)
        .bind("year_first", format!("{year}-01"))
        .bind("year_last", format!("{year}-12"))
}

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "payroll.admin")
}

/// A line's id is its run's id, an underscore, and the person's id.
fn run_of_line(id: &str) -> Option<&str> {
    let (run, person) = id.trim().split_once('_')?;
    if run.is_empty() || person.is_empty() {
        None
    } else {
        Some(run)
    }
}

pub(crate) fn month_days(month: &str) -> Result<(NaiveDate, NaiveDate)> {
    let first = NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")
        .map_err(|_| AppError::new("payroll.bad_month").on_field("month"))?;
    let next = if first.month() == 12 {
        NaiveDate::from_ymd_opt(first.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(first.year(), first.month() + 1, 1)
    }
    .ok_or_else(|| AppError::new("payroll.bad_month").on_field("month"))?;
    Ok((first, next - chrono::Duration::days(1)))
}

async fn row(handle: &Handle, id: &str) -> Result<RunRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {RUN_FIELDS} FROM type::record('payroll_run', $id) WHERE {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<RunRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("payroll.no_such_run").with("id", id))
}

async fn lines_of(handle: &Handle, run: &str) -> Result<Vec<LineRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM payroll_line WHERE run = type::record('payroll_run', $run)
                 ORDER BY employee_name"
        ))
        .bind(("run", run.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

fn shown(ctx: &Ctx, row: RunRow, lines: Vec<LineRow>) -> Run {
    let sum = |pick: fn(&LineRow) -> Decimal| lines.iter().map(pick).sum::<Decimal>();
    let admin = is_admin(ctx);
    let short: Vec<ShortLine> = lines
        .iter()
        .flat_map(|line| {
            line.tax_short_months.iter().map(|one| ShortLine {
                id: line.id.clone(),
                employee_name: line.employee_name.clone(),
                month: one.month.clone(),
                amount: one.amount,
            })
        })
        .collect();
    let checks: Vec<_> = lines
        .iter()
        .filter_map(|line| {
            let mondays = line.overtime_week.as_ref()?.check_from.as_ref()?;
            Some(format!("{} ({})", line.employee_name, mondays.join(", ")))
        })
        .collect();
    Run {
        weeks_to_check: (!checks.is_empty()).then(|| checks.join(", ")),
        tax_short: sum(|line| line.tax_short),
        has_tax_short: !short.is_empty(),
        short,
        people: lines.len() as i64,
        total_pay: sum(|line| line.total_pay),
        net: sum(|line| line.net),
        income_tax: sum(|line| line.income_tax),
        stamp_tax: sum(|line| line.stamp_tax),
        social_security: sum(|line| {
            line.employee_sgk
                + line.employee_unemployment
                + line.employer_sgk
                + line.employer_unemployment
        }),
        employer_cost: sum(|line| line.employer_cost),
        may_work_out: admin && row.state == "draft",
        may_review: admin && row.state == "draft" && !lines.is_empty(),
        may_reopen: admin && row.state == "reviewed",
        may_close: admin && row.state == "reviewed",
        may_cancel: admin && matches!(row.state.as_str(), "draft" | "reviewed"),
        lines,
        row,
    }
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Run> {
    let row = row(ctx.handle(), id).await?;
    let lines = lines_of(ctx.handle(), &row.id).await?;
    Ok(shown(ctx, row, lines))
}

/// Every run, the latest month first.
pub async fn list(ctx: &Ctx) -> Result<Vec<Run>> {
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {RUN_FIELDS} FROM payroll_run WHERE {READ_IN} ORDER BY month DESC LIMIT 600"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<RunRow> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| shown(ctx, row, Vec::new()))
        .collect())
}

/// A draft run of a month. One company has one run of that month not cancelled.
pub async fn create(ctx: &Ctx, input: NewRun) -> Result<Run> {
    let month = input.month.trim().to_string();
    month_days(&month)?;
    let id = xlarge_platform::ids::new_id();
    let company = company::write_company(ctx.handle(), None)?;
    let lock = month_lock(&company, &month);
    let (open, companies) = company::bound(ctx.handle());
    let no_later = check_later();
    // Check the month order in the transaction that creates the run.
    month_order(
        ctx.handle().guarded(format!(
            "{MEET_ON_ORDER}
             IF record::exists(type::record('payroll_month', $lock)) {{
                 THROW '{{\"code\":\"payroll.month_run\",\"field\":\"month\"}}'
             }};
             {no_later}
             CREATE type::record('payroll_run', $id) SET month = $month,
                 company = type::record('company', $company),
                 created_by = type::record('app_user', $me);
             CREATE type::record('payroll_month', $lock) SET
                 run = type::record('payroll_run', $id),
                 company = type::record('company', $company),
                 month = $month;"
        )),
        ctx.workspace_keeps_records("attendance").await?,
        &company,
        &month,
    )
    .bind("id", &id)
    .bind("lock", &lock)
    .bind("me", ctx.actor())
    .bind("xl_open", open)
    .bind("xl_companies", companies)
    .run()
    .await
    .map_err(|err| {
        if err.code == "db.duplicate" {
            AppError::new("payroll.month_run").on_field("month")
        } else {
            err
        }
    })?;
    get(ctx, &id).await
}

/// The workspace's week and holidays, read once for a run: Monday to Friday
/// where attendance has never been installed.
async fn calendar(ctx: &Ctx) -> Result<(Vec<u32>, Vec<String>)> {
    if ctx.workspace_keeps_records("attendance").await? {
        attendance::working_days(ctx.handle()).await
    } else {
        Ok((vec![1, 2, 3, 4, 5], Vec::new()))
    }
}

/// Working days of a stretch on a calendar already read.
fn working_days(
    week: &[u32],
    holidays: &[String],
    from: NaiveDate,
    until: NaiveDate,
) -> Result<i64> {
    let mut days = 0;
    let mut day = from;
    while day <= until {
        if week.contains(&day.weekday().number_from_monday()) && !holidays.contains(&day_text(day))
        {
            days += 1;
        }
        day = day
            .succ_opt()
            .ok_or_else(|| AppError::internal("payroll.no_next_day"))?;
    }
    Ok(days)
}

#[derive(Debug, Clone, Serialize)]
struct Written {
    employee: String,
    employee_name: String,
    days: i64,
    meal_days: i64,
    automatic_days: bool,
    covered_days: i64,
    through: String,
    extra: String,
    overtime_hours: String,
    overtime_pay: String,
    overtime_week: OvertimeWeek,
    closed_lines: Vec<String>,
    carried_weeks: Vec<CarriedWeek>,
    figures: serde_json::Map<String, serde_json::Value>,
    tax_short: String,
    tax_short_months: Vec<ShortMonth>,
}

pub(crate) fn missing(missing: working::Missing) -> AppError {
    if let Some(awaited) = rates::awaited_on(&missing.key, missing.day) {
        return awaited;
    }
    AppError::new("payroll.rates_missing")
        .on_field("month")
        .with("key", missing.key)
        .with("day", rates::day_text(missing.day))
}

/// A line change held until the working that uses it is written. The extra
/// and the meal days are not stored if that working fails.
struct PendingLine {
    employee: String,
    extra: Option<Decimal>,
    meal_days: Option<i64>,
}

/// One card's part of a month: its first and last day in it, the days it
/// pays, and its stored gross.
#[derive(Debug, Clone, PartialEq)]
struct Span {
    from: NaiveDate,
    until: NaiveDate,
    days: i64,
    gross: Decimal,
}

/// Clip employment to the requested dates. Count a same-day return once.
fn service(
    person: &xlarge_module_employees::published::PayrollEmployee,
    first: NaiveDate,
    last: NaiveDate,
) -> Result<Vec<(NaiveDate, NaiveDate)>> {
    let mut ranges: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    let prior = person
        .previous_service
        .iter()
        .flatten()
        .map(|s| (s.hired_at.as_deref(), Some(s.left_at.as_str())));
    for (hire, leave) in prior.chain([(person.hired_at.as_deref(), person.left_at.as_deref())]) {
        let start = hire
            .map(|d| rates::a_day(d, "hiredAt"))
            .transpose()?
            .unwrap_or(first)
            .max(first);
        let end = leave
            .map(|d| rates::a_day(d, "leftAt"))
            .transpose()?
            .unwrap_or(last)
            .min(last);
        if start > end {
            continue;
        }
        if let Some((_, previous)) = ranges.last_mut()
            && start <= *previous + Duration::days(1)
        {
            *previous = (*previous).max(end);
        } else {
            ranges.push((start, end));
        }
    }
    Ok(ranges)
}

/// Split at each change of card or break in employment. Only full months
/// count as thirty regardless of calendar length. Later cards get their
/// calendar days first, as before.
fn month_spans(
    cards: &[crate::model::CardRow],
    first: NaiveDate,
    last: NaiveDate,
    service: &[(NaiveDate, NaiveDate)],
) -> Result<Vec<Span>> {
    let mut spans = Vec::new();
    for &(start, end) in service {
        let mut until = end;
        for card in cards.iter().rev() {
            let from = rates::a_day(&card.from_on, "fromOn")?.max(start);
            if from > until {
                continue;
            }
            spans.push(Span {
                from,
                until,
                days: (until - from).num_days() + 1,
                gross: card.gross,
            });
            if from == start {
                break;
            }
            until = from - Duration::days(1);
        }
    }
    spans.sort_by_key(|span| span.from);
    let total: i64 = spans.iter().map(|s| s.days).sum();
    if total == (last - first).num_days() + 1
        && let Some(earliest) = spans.first_mut()
    {
        earliest.days += 30 - total;
    }
    Ok(spans)
}

/// Pay the final week early only if the last contract ends in its
/// part before month end. An open-ended contract keeps the person on.
fn leaves_in_last_week(contracts: &[ContractSpan], employee: &str, last: NaiveDate) -> bool {
    let sunday = attendance::week_ends_on(last);
    if sunday == last {
        return false;
    }
    let mut latest = None;
    for span in contracts.iter().filter(|span| span.employee == employee) {
        let Some(end) = span
            .ends_on
            .as_deref()
            .and_then(|s| s.parse::<NaiveDate>().ok())
        else {
            return false;
        };
        latest = latest.max(Some(end));
    }
    latest.is_some_and(|day| day >= sunday - Duration::days(6) && day <= last)
}

/// Payments for the divided weeks this run can pay: its first week,
/// the last closed month's week across a gap, and a leaver's final week.
fn previous_weeks(
    lines: &[ClosedLine],
    first: NaiveDate,
    last: NaiveDate,
    pay_last_week: bool,
) -> Result<Vec<attendance::PreviousWeek>> {
    let month = first.format("%Y-%m").to_string();
    let mut ends = std::collections::BTreeSet::from([first - Duration::days(1)]);
    if let Some(prior) = lines.iter().rev().find(|line| line.month < month) {
        ends.insert(month_days(&prior.month)?.1);
    }
    if pay_last_week {
        ends.insert(last);
    }
    let mut payments = Vec::new();
    for end in ends {
        let sunday = attendance::week_ends_on(end);
        if sunday == end {
            continue;
        }
        let early = end.format("%Y-%m").to_string();
        let later = sunday.format("%Y-%m").to_string();
        let date = day_text(sunday);
        for line in lines {
            let paid_minutes = if line.month == early {
                line.paid_minutes
            } else if line.month == later && line.paid_minutes.is_none() {
                // The old rule judged the days after month end separately.
                None
            } else if let Some(week) = line.carried_weeks.iter().find(|w| w.sunday == date) {
                Some(week.minutes)
            } else {
                continue;
            };
            payments.push(attendance::PreviousWeek {
                sunday,
                month_end: month_days(&line.month)?.1,
                paid_minutes,
                worked_at: line.worked_at,
                month_minutes: Rounding::HalfUp
                    .apply(line.overtime_hours * Decimal::from(60), 0)
                    .to_i64()
                    .unwrap_or(i64::MAX),
            });
        }
    }
    Ok(payments)
}

/// Worked out, again while a draft: a line for every pay card in force of a
/// person who is here, what was typed beside it kept. A month whose rates are
/// not all accepted, or not all there, does not work out.
pub async fn work_out(ctx: &Ctx, at: At) -> Result<Run> {
    apply_working(ctx, at, None).await
}

async fn apply_working(ctx: &Ctx, at: At, pending: Option<&PendingLine>) -> Result<Run> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if was.state != "draft" {
        return Err(AppError::new("payroll.not_draft").on_field("state"));
    }
    let (first, last) = month_days(&was.month)?;
    // From the January of the year before: a month closed too low in December
    // is said on January's working.
    let rows_from = NaiveDate::from_ymd_opt(first.year() - 1, 1, 1)
        .ok_or_else(|| AppError::internal("payroll.bad_month"))?;
    let rows = rates::rows_between(handle, rows_from, last).await?;
    // Every day of the month, by an accepted row of each rate it needs.
    rates::pieces(&rows, first, last)?;
    let settings = rates::settings(handle).await?;
    let typed: Vec<LineRow> = lines_of(handle, &was.id).await?;
    // One read of each kind for the whole run: the cards in force, the people,
    // the calendar where a meal or a travel day has to be counted, and the
    // year's closed base. One query a person would make the run wait on its
    // roster (spec 145, F3 performance).
    let found = crate::cards::in_force(handle, &day_text(last)).await?;
    // A card begun inside the month changes the pay of a person whose card
    // was in force on its first day; it is a hire only for a person who had
    // none.
    let mut month_cards: HashMap<String, Vec<crate::model::CardRow>> = HashMap::new();
    if !found.is_empty() {
        for card in crate::cards::in_force(handle, &day_text(first)).await? {
            month_cards
                .entry(card.employee.clone())
                .or_default()
                .push(card);
        }
        for card in crate::cards::begun_between(handle, &day_text(first), &day_text(last)).await? {
            month_cards
                .entry(card.employee.clone())
                .or_default()
                .push(card);
        }
    }
    let mut staff = if ctx.workspace_has("employees") {
        xlarge_module_employees::published::payroll_staff(handle)
            .await?
            .into_iter()
            .map(|person| (person.id.clone(), person))
            .collect::<HashMap<_, _>>()
    } else {
        HashMap::new()
    };
    let mut live = Vec::new();
    let mut left_before_month = Vec::new();
    let mut unavailable = Vec::new();
    let last_day = day_text(last);
    let previous_month = day_text(
        (first - Duration::days(1))
            .with_day(1)
            .expect("month begins"),
    );
    let mut final_week = std::collections::HashSet::new();
    let monday = attendance::week_ends_on(last) - Duration::days(6);
    let mut hired = HashMap::new();
    let mut employment = HashMap::new();
    let mut through = HashMap::new();
    let mut no_pay_card = Vec::new();
    for card in found {
        let Some(person) = staff.remove(&card.employee) else {
            unavailable.push(card.employee);
            continue;
        };
        if person.archived && person.left_at.is_none() {
            unavailable.push(person.id);
            continue;
        }
        let periods = service(&person, first, last)?;
        let Some(&(_, end)) = periods.last() else {
            let left = person
                .left_at
                .iter()
                .chain(person.previous_service.iter().flatten().map(|s| &s.left_at))
                .filter(|day| *day < &day_text(first))
                .max();
            if let Some(day) = left {
                if day >= &previous_month {
                    left_before_month.push(person.id);
                }
            } else {
                unavailable.push(person.id);
            }
            continue;
        };
        if end >= monday && (end < last || person.left_at.as_ref() == Some(&last_day)) {
            final_week.insert(card.employee.clone());
        }
        let mut cards = month_cards
            .remove(&card.employee)
            .unwrap_or_else(|| vec![card]);
        cards.sort_by(|a, b| a.from_on.cmp(&b.from_on));
        let spans = month_spans(&cards, first, last, &periods)?;
        let Some(last_span) = spans.last() else {
            no_pay_card.push(person.id);
            continue;
        };
        let until = day_text(last_span.until);
        let card = cards
            .into_iter()
            .rev()
            .find(|c| c.from_on <= until)
            .expect("span has a card");
        // A contract may end before the employee leaves. A divided week
        // still includes later work through Sunday, less any employment gap.
        employment.insert(
            person.id.clone(),
            service(&person, first, attendance::week_ends_on(last))?,
        );
        if let Some(day) = person.hired_at {
            hired.insert(person.id.clone(), day);
        }
        through.insert(person.id, until);
        live.push((card, person.name, spans));
    }
    for person in staff.into_values() {
        if !service(&person, first, last)?.is_empty() {
            no_pay_card.push(person.id);
        }
    }
    let needs_days = live
        .iter()
        .any(|(card, _, _)| card.meal_daily > Decimal::ZERO || card.travel_daily > Decimal::ZERO);
    let (week, holidays) = if needs_days {
        calendar(ctx).await?
    } else {
        (Vec::new(), Vec::new())
    };
    let missing_holiday_year = (needs_days
        && !holidays.iter().any(|day| day.starts_with(&was.month[..4])))
    .then(|| was.month[..4].to_owned());
    // One read each of the accounts, their rates and their overtime for the
    // whole run (spec 178, C41): a month's queries do not grow with the
    // roster.
    let ids: Vec<String> = live
        .iter()
        .map(|(card, _, _)| card.employee.clone())
        .collect();
    let contracts = if ctx.workspace_has("employees") && !ids.is_empty() {
        xlarge_module_employees::published::contracts_of(handle, &ids).await?
    } else {
        Vec::new()
    };
    // Read the month list first. A close during the line read then
    // invalidates this working even if only some inputs saw it.
    let closed_months = exemption::closed_months(handle, &was.company, &was.month).await?;
    let closed_lines = exemption::closed_lines(handle, &ids).await?;
    let mut first_cards = crate::cards::first_days(handle, &ids).await?;
    let mut exempt_bases = ExemptBases::new(&rows);
    let users = if ctx.workspace_has("employees") && !ids.is_empty() {
        xlarge_module_employees::published::users_of(handle, &ids).await?
    } else {
        HashMap::new()
    };
    let rates = if ctx.workspace_has("employees") && !ids.is_empty() {
        xlarge_module_employees::published::hour_costs_through(handle, &ids, &last_day, &through)
            .await?
    } else {
        HashMap::new()
    };
    let overtime = if ctx.workspace_keeps_records("attendance").await? && !users.is_empty() {
        let mut periods = Vec::with_capacity(users.len());
        for (employee, user) in &users {
            let lines = closed_lines.get(employee).map_or(&[][..], Vec::as_slice);
            let pay_last_week =
                final_week.contains(employee) || leaves_in_last_week(&contracts, employee, last);
            periods.push(attendance::OvertimePeriod {
                person: user.clone(),
                service: employment.remove(employee),
                from: first,
                to: last,
                pay_last_week,
                previous: previous_weeks(lines, first, last, pay_last_week)?,
            });
        }
        attendance::overtime_of_people(ctx, &periods).await?
    } else {
        std::collections::BTreeMap::new()
    };
    let mut written = Vec::new();
    for (card, person, spans) in live {
        let days: i64 = spans.iter().map(|span| span.days).sum();
        let kept = typed.iter().find(|line| line.employee == card.employee);
        let pending_for = pending.filter(|line| line.employee == card.employee);
        let override_days = pending_for.and_then(|line| line.meal_days).or_else(|| {
            kept.filter(|line| line.automatic_days != Some(true))
                .map(|line| line.meal_days)
        });
        let mut calendar_days = 0;
        if card.meal_daily > Decimal::ZERO || card.travel_daily > Decimal::ZERO {
            for span in &spans {
                calendar_days += working_days(&week, &holidays, span.from, span.until)?;
            }
        }
        let meal_days = override_days.unwrap_or(calendar_days);
        let covered_days = spans
            .iter()
            .map(|s| (s.until - s.from).num_days() + 1)
            .sum();
        // What was typed is the extra less the overtime the last working put
        // there; this working adds the period's overtime back, so working the
        // month out twice does not pay it twice (gap list C, task 41).
        // A change still waiting is that extra, and it is written only with
        // the rest of this working.
        let stored_extra = pending_for
            .and_then(|line| line.extra)
            .or_else(|| kept.map(|line| line.extra));
        let already = kept.map(|line| line.overtime_pay).unwrap_or_default();
        let typed_extra = stored_extra
            .map(|extra| (extra - already).max(Decimal::ZERO))
            .unwrap_or_default();
        let hours = users
            .get(&card.employee)
            .and_then(|user| overtime.get(user));
        let overtime_hours = hours.map_or(Decimal::ZERO, |h| h.hours);
        let overtime_pay =
            hours
                .zip(rates.get(&card.employee))
                .map_or(Decimal::ZERO, |(h, kurus)| {
                    Rounding::HalfUp.apply(
                        h.hours * h.multiplier * Decimal::from(*kurus) / Decimal::from(100),
                        2,
                    )
                });
        let overtime_week = hours
            .map(|h| OvertimeWeek {
                paid_minutes: h.last_week_minutes,
                carried_minutes: h.carried_minutes,
                check_from: (!h.check_weeks.is_empty())
                    .then(|| h.check_weeks.iter().copied().map(day_text).collect()),
            })
            .unwrap_or_default();
        let extra = typed_extra + overtime_pay;
        // Each card pays its own days of the month. Its wage is the contract
        // covering its last day in the month, when there is one; the card's
        // stored gross only when no contract covers that day. A card's own
        // first day is a different question, answered when the card is read.
        let mut gross = Decimal::ZERO;
        for span in &spans {
            let wage = xlarge_module_employees::published::wage_lira_on(
                &contracts,
                &card.employee,
                &day_text(span.until),
            )
            .unwrap_or(span.gross);
            gross += wage * Decimal::from(span.days) / Decimal::from(30);
        }
        let pay = Pay {
            gross,
            extra,
            days,
            meal_daily: card.meal_daily,
            travel_daily: card.travel_daily,
            meal_days,
            disability: card.disability,
            discount: settings.treasury_discount,
            manufacturing: settings.manufacturing,
        };
        let mut pieces = Vec::new();
        for span in &spans {
            pieces.extend(rates::pieces(&rows, span.from, span.until)?);
        }
        if pieces.is_empty() {
            return Err(missing(working::Missing {
                key: "min_wage_monthly".into(),
                day: last,
            }));
        }
        // A meal's and a travel's exemption may be missing from a workspace's
        // rates, and is then nought; one the year's file still awaits is not
        // nought, it is not known.
        for (key, daily) in [
            ("meal_tax_exempt_daily", pay.meal_daily),
            ("meal_sgk_exempt_daily", pay.meal_daily),
            ("travel_tax_exempt_daily", pay.travel_daily),
        ] {
            if daily > Decimal::ZERO
                && let Some(piece) = pieces.iter().find(|piece| !piece.rates.contains_key(key))
                && let Some(awaited) = rates::awaited_on(key, piece.from)
            {
                return Err(awaited);
            }
        }
        let history = closed_lines
            .get(&card.employee)
            .map_or(&[][..], Vec::as_slice);
        let before = exemption::before(
            &was.month,
            &was.company,
            &Started {
                hired_at: hired.remove(&card.employee),
                first_card: first_cards.remove(&card.employee),
            },
            history,
            &closed_months,
            &mut exempt_bases,
        )?;
        let worked = working::work(&pay, &pieces, before.base, before.exempt).map_err(missing)?;
        let figures = worked
            .figures()
            .into_iter()
            .map(|(name, value)| {
                (
                    name.to_string(),
                    serde_json::Value::String(value.to_string()),
                )
            })
            .collect();
        written.push(Written {
            employee: card.employee.clone(),
            employee_name: person,
            automatic_days: override_days.is_none(),
            covered_days,
            through: through.remove(&card.employee).expect("last paid day"),
            days,
            meal_days,
            extra: extra.to_string(),
            overtime_hours: overtime_hours.to_string(),
            overtime_pay: overtime_pay.to_string(),
            overtime_week,
            closed_lines: history.iter().map(|line| line.id.clone()).collect(),
            carried_weeks: hours
                .into_iter()
                .flat_map(|h| &h.carried_weeks)
                .map(|&(sunday, minutes)| CarriedWeek {
                    sunday: day_text(sunday),
                    minutes,
                })
                .collect(),
            figures,
            tax_short: before
                .short
                .iter()
                .map(|short| short.amount)
                .sum::<Decimal>()
                .to_string(),
            tax_short_months: before.short,
        });
    }
    // Resolve names on read so erasure also applies to exclusion notices.
    let ids = |people: Vec<String>| (!people.is_empty()).then_some(people);
    let mut closed_before = closed_months;
    if !ctx.workspace_keeps_records("attendance").await? {
        let year = was.month.get(..4).unwrap_or(&was.month);
        closed_before.retain(|month| month.starts_with(year));
    }
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('payroll_run', $id) SET worked_at = time::now(),
                 left_before_month = IF ($left_before_month ?? NONE) = NONE THEN NONE ELSE $left_before_month.map(|$e| type::record('employees', $e)) END,
                 unavailable = IF ($unavailable ?? NONE) = NONE THEN NONE ELSE $unavailable.map(|$e| type::record('employees', $e)) END,
                 no_pay_card = IF ($no_pay_card ?? NONE) = NONE THEN NONE ELSE $no_pay_card.map(|$e| type::record('employees', $e)) END,
                 missing_holiday_year = $missing_holiday_year ?? NONE,
                 closed_before = $closed_before, version = version + 1 WHERE version = $version AND state = 'draft' AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             DELETE payroll_line WHERE run = type::record('payroll_run', $id)
                 AND record::id(employee) NOTINSIDE $people;
             FOR $line IN $lines {{
                 LET $f = $line.figures;
                 UPSERT type::record('payroll_line', string::concat($id, '_', $line.employee))
                     SET run = type::record('payroll_run', $id),
                     employee = type::record('employees', $line.employee),
                     employee_name = $line.employee_name, paid_on = $paid_on, days = $line.days,
                     covered_days = $line.covered_days, paid_through = $line.through,
                     automatic_days = $line.automatic_days, meal_days = $line.meal_days, extra = <decimal> $line.extra,
                     overtime_hours = <decimal> $line.overtime_hours,
                     overtime_pay = <decimal> $line.overtime_pay,
                     overtime_week = $line.overtime_week,
                     closed_lines = array::sort($line.closed_lines),
                     carried_weeks = $line.carried_weeks,
                     gross = <decimal> $f.gross, meal_cash = <decimal> $f.meal_cash,
                     travel_cash = <decimal> $f.travel_cash, total_pay = <decimal> $f.total_pay,
                     sgk_base = <decimal> $f.sgk_base, employee_sgk = <decimal> $f.employee_sgk,
                     employee_unemployment = <decimal> $f.employee_unemployment,
                     employer_sgk = <decimal> $f.employer_sgk,
                     employer_unemployment = <decimal> $f.employer_unemployment,
                     treasury_discount = <decimal> $f.treasury_discount,
                     tax_exempt_allowances = <decimal> $f.tax_exempt_allowances,
                     disability_deduction = <decimal> $f.disability_deduction,
                     tax_base = <decimal> $f.tax_base, cumulative_before = <decimal> $f.cumulative_before,
                     income_tax_worked = <decimal> $f.income_tax_worked,
                     min_wage_tax_exemption = <decimal> $f.min_wage_tax_exemption,
                     income_tax = <decimal> $f.income_tax, stamp_tax_worked = <decimal> $f.stamp_tax_worked,
                     stamp_tax_exemption = <decimal> $f.stamp_tax_exemption,
                     stamp_tax = <decimal> $f.stamp_tax, net = <decimal> $f.net,
                     employer_cost = <decimal> $f.employer_cost,
                     tax_short = <decimal> $line.tax_short,
                     tax_short_months = array::map($line.tax_short_months, |$short| {{
                         month: $short.month, amount: <decimal> $short.amount }});
             }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("paid_on", day_text(last))
        .bind("left_before_month", ids(left_before_month))
        .bind("unavailable", ids(unavailable))
        .bind("no_pay_card", ids(no_pay_card))
        .bind("missing_holiday_year",missing_holiday_year)
        .bind("closed_before", closed_before)
        .bind(
            "people",
            written.iter().map(|line| line.employee.clone()).collect::<Vec<_>>(),
        )
        .bind("lines", serde_json::to_value(&written).map_err(|_| AppError::internal("payroll.bad_working"))?)
        .run()
        .await?;
    get(ctx, &was.id).await
}

/// What is typed beside a person's wage in a draft, and the run worked out
/// again with it: the payslip as it is now, its id the same (a line's id is
/// its run's and its person's).
pub async fn change_line(ctx: &Ctx, change: LineChange) -> Result<LineRow> {
    let handle = ctx.handle();
    let id = change.id.trim().to_string();
    // The company wall before the line is read or written. A run outside
    // the caller's companies is the same answer as a run that is not there.
    let run_id = run_of_line(&id)
        .ok_or_else(|| AppError::not_found("payroll.no_such_line").with("id", &change.id))?;
    let run = row(handle, run_id).await?;
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM type::record('payroll_line', $id)"
        ))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let line: Option<LineRow> = found.take(0).map_err(AppError::from)?;
    let line =
        line.ok_or_else(|| AppError::not_found("payroll.no_such_line").with("id", &change.id))?;
    if line.run != run.id {
        return Err(AppError::not_found("payroll.no_such_line").with("id", &change.id));
    }
    if line.run_state != "draft" {
        return Err(AppError::new("payroll.frozen").on_field("id"));
    }
    let extra = change.extra.map(Option::unwrap_or_default);
    if extra.is_some_and(|extra| extra.is_sign_negative()) {
        return Err(AppError::new("payroll.bad_amount").on_field("extra"));
    }
    if change
        .meal_days
        .is_some_and(|days| !(0..=31).contains(&days))
    {
        return Err(AppError::new("payroll.bad_days").on_field("mealDays"));
    }
    apply_working(
        ctx,
        At {
            id: run.id,
            version: run.version,
        },
        Some(&PendingLine {
            employee: line.employee.clone(),
            extra,
            meal_days: change.meal_days,
        }),
    )
    .await?;
    payslip(ctx, &line.id).await
}

async fn move_to(ctx: &Ctx, at: At, from: &[&str], to: &str) -> Result<Run> {
    let was = row(ctx.handle(), &at.id).await?;
    if !from.contains(&was.state.as_str()) {
        return Err(AppError::new("payroll.not_now").on_field("state"));
    }
    let release = to == "cancelled";
    let lock = month_lock(&was.company, &was.month);
    let (open, companies) = company::bound(ctx.handle());
    // Review waits for earlier open months.
    month_order(
        ctx.handle().guarded(format!(
            "IF $to = 'reviewed' {{ {MEET_ON_ORDER} }};
             LET $moved = (UPDATE type::record('payroll_run', $id) SET state = $to, version = version + 1
                 WHERE version = $version AND state IN $from AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             IF $to = 'reviewed' AND array::len(SELECT VALUE id FROM payroll_line
                 WHERE run = type::record('payroll_run', $id) AND employee.left_at != NONE
                   AND employee.left_at < (paid_through ?? paid_on) LIMIT 1) > 0 {{
                 THROW '{{\"code\":\"payroll.departure_changed\"}}'
             }};
             LET $earlier = IF $to = 'reviewed' {{
                 (SELECT VALUE month FROM payroll_run
                     WHERE record::id(company ?? type::record('company', 'the')) = $company
                       AND ($across_years OR month >= $year_first) AND month < $month
                       AND state IN ['draft', 'reviewed']{READ_AND}
                     ORDER BY month ASC LIMIT 1)
             }} ELSE {{ [] }};
             IF array::len($earlier) > 0 {{
                 THROW string::concat('{{\"code\":\"payroll.earlier_open\",\"field\":\"month\",\"params\":{{\"month\":\"',
                     $earlier[0], '\"}}}}')
             }};
             IF $release {{ DELETE type::record('payroll_month', $lock) }};"
        )),
        ctx.workspace_keeps_records("attendance").await?,
        &was.company,
        &was.month,
    )
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("to", to)
        .bind("from", from)
        .bind("release", release)
        .bind("lock", &lock)
        .run()
        .await?;
    get(ctx, &was.id).await
}

/// Reviewed: its lines frozen until it is reopened or closed.
pub async fn review(ctx: &Ctx, at: At) -> Result<Run> {
    let lines = lines_of(ctx.handle(), &at.id).await?;
    if lines.is_empty() {
        return Err(AppError::new("payroll.nothing_worked").on_field("state"));
    }
    move_to(ctx, at, &["draft"], "reviewed").await
}

/// Back to a draft, to be worked out again.
pub async fn reopen(ctx: &Ctx, at: At) -> Result<Run> {
    move_to(ctx, at, &["reviewed"], "draft").await
}

/// Cancelled, kept; its month free for another run.
pub async fn cancel(ctx: &Ctx, at: At) -> Result<Run> {
    move_to(ctx, at, &["draft", "reviewed"], "cancelled").await
}

/// Close on the same payslips used for tax and weekly overtime. Closed
/// lines are immutable, so their IDs identify the calculation inputs.
/// The employee locks, comparison and posting share one transaction.
pub async fn close(ctx: &Ctx, at: At) -> Result<Run> {
    let was = row(ctx.handle(), &at.id).await?;
    if was.state != "reviewed" {
        return Err(AppError::new("payroll.not_now").on_field("state"));
    }
    let (first, last) = month_days(&was.month)?;
    let entry = books::statement();
    let no_later = check_later();
    let (open, companies) = company::bound(ctx.handle());
    month_order(
        ctx.handle().guarded(format!(
            "{MEET_ON_ORDER}
             LET $run = type::record('payroll_run', $id);
             LET $moved = (UPDATE $run SET state = 'closed', closed_on = $today, version = version + 1
                 WHERE version = $version AND state = 'reviewed' AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             {no_later}
             LET $earlier = (SELECT VALUE month FROM payroll_run
                 WHERE record::id(company ?? type::record('company', 'the')) = $company
                   AND ($across_years OR month >= $year_first) AND month < $month
                   AND state IN ['draft', 'reviewed']{READ_AND}
                 ORDER BY month ASC LIMIT 1);
             IF array::len($earlier) > 0 {{
                 THROW string::concat('{{\"code\":\"payroll.earlier_open\",\"field\":\"month\",\"params\":{{\"month\":\"',
                     $earlier[0], '\"}}}}')
             }};
             LET $lines = (SELECT employee, closed_lines, overtime_week, cumulative_before, employer_cost, income_tax, stamp_tax,
                 employee_sgk, employee_unemployment, employer_sgk, employer_unemployment
                 FROM payroll_line WHERE run = $run);
             LET $prior = (SELECT employee, <decimal> math::sum(tax_base) AS base FROM payroll_line
                 WHERE run.state = 'closed' AND paid_on >= $year_start AND paid_on < $first
                 GROUP BY employee);
             LET $base_of = object::from_entries($prior.map(|$p| [<string> $p.employee, $p.base]));
             LET $moved_base = $lines.filter(|$l|
                 <decimal> $l.cumulative_before != <decimal> ($base_of[<string> $l.employee] ?? 0));
             LET $closed_now = (SELECT VALUE month FROM payroll_run
                 WHERE record::id(company ?? type::record('company', 'the')) = $company
                   AND ($across_years OR month >= $year_first) AND month < $month AND state = 'closed'{READ_AND}
                 ORDER BY month ASC);
             IF array::len($moved_base) > 0
                 OR ($run.closed_before != NONE AND $run.closed_before != $closed_now) {{
                 THROW '{{\"code\":\"payroll.prior_changed\",\"field\":\"state\"}}'
             }};
             IF $across_years AND array::len($lines.filter(|$l| $l.overtime_week = NONE)) > 0 {{
                 THROW '{{\"code\":\"payroll.weeks_changed\",\"field\":\"state\"}}'
             }};
             FOR $line IN $lines {{
                 UPSERT type::record('payroll_year', ['employee', record::id($line.employee)])
                     SET writes = (writes ?? 0) + 1;
             }};
             LET $history = (SELECT employee, array::group(record::id(id)) AS slips
                 FROM payroll_line WHERE employee IN $lines.employee AND run != $run
                     AND run.state = 'closed' GROUP BY employee);
             LET $by_person = object::from_entries($history.map(|$p|
                 [<string> $p.employee, array::sort($p.slips)]));
             IF $lines.any(|$l| $l.closed_lines != ($by_person[<string> $l.employee] ?? [])) {{
                 THROW '{{\"code\":\"payroll.prior_changed\",\"field\":\"state\"}}'
             }};
             IF array::len($lines) > 0 {{
                 LET $books_document = string::concat('payroll_run:', $id);
                 LET $books_amount = <decimal> math::sum($lines.employer_cost);
                 LET $books_vat = <decimal> (math::sum($lines.income_tax) + math::sum($lines.stamp_tax));
                 LET $books_other = <decimal> (math::sum($lines.employee_sgk)
                     + math::sum($lines.employee_unemployment) + math::sum($lines.employer_sgk)
                     + math::sum($lines.employer_unemployment));
                 {entry};
             }};"
        )),
        ctx.workspace_keeps_records("attendance").await?,
        &was.company,
        &was.month,
    )
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("today", day_text(ctx.today().date))
        .bind("year_start", format!("{}-01-01", first.year()))
        .bind("first", day_text(first))
        .bind("books_kind", books::kind::PAYROLL_CLOSED)
        .bind("books_day", day_text(last))
        .bind("books_reference", format!("PAYROLL {}", was.month))
        .bind("books_partner", None::<String>)
        .bind("books_company", &was.company)
        .run()
        .await?;
    get(ctx, &was.id).await
}

/// The employee card this person is, if they are one.
async fn me(ctx: &Ctx) -> Result<Option<String>> {
    if !ctx.workspace_has("employees") {
        return Ok(None);
    }
    Ok(
        xlarge_module_employees::published::of_user(ctx.handle(), ctx.actor())
            .await?
            .map(|card| card.id),
    )
}

/// This person's own payslips: their lines of closed runs, the latest first.
pub async fn mine(ctx: &Ctx) -> Result<Vec<LineRow>> {
    let Some(card) = me(ctx).await? else {
        return Ok(Vec::new());
    };
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM payroll_line
                 WHERE employee = type::record('employees', $card) AND run.state = 'closed'
                 ORDER BY paid_on DESC LIMIT 600"
        ))
        .bind(("card", card))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// One payslip: a payroll manager's any in a company they belong to,
/// anybody else's their own of a closed run.
pub async fn payslip(ctx: &Ctx, id: &str) -> Result<LineRow> {
    let id = id.trim();
    // The same wall as a run: a line is reached through its run, and a run
    // outside the caller's companies is not a payslip they can open.
    let run_id = run_of_line(id)
        .ok_or_else(|| AppError::not_found("payroll.no_such_payslip").with("id", id))?;
    match row(ctx.handle(), run_id).await {
        Ok(_) => {}
        Err(err) if err.code == "payroll.no_such_run" => {
            return Err(AppError::not_found("payroll.no_such_payslip").with("id", id));
        }
        Err(err) => return Err(err),
    }
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM type::record('payroll_line', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let line: Option<LineRow> = found.take(0).map_err(AppError::from)?;
    let line = line.ok_or_else(|| AppError::not_found("payroll.no_such_payslip").with("id", id))?;
    if is_admin(ctx) {
        return Ok(line);
    }
    let mine = me(ctx).await?;
    if line.run_state == "closed" && mine.as_deref() == Some(line.employee.as_str()) {
        Ok(line)
    } else {
        Err(AppError::not_found("payroll.no_such_payslip").with("id", id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::CardRow;

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").expect("a day")
    }

    fn card(from_on: &str, gross: i64) -> CardRow {
        CardRow {
            id: from_on.into(),
            employee: "e".into(),
            employee_name: None,
            from_on: from_on.into(),
            gross: Decimal::from(gross),
            meal_daily: Decimal::ZERO,
            travel_daily: Decimal::ZERO,
            disability: 0,
            note: None,
        }
    }

    fn days(cards: &[CardRow], first: &str, last: &str) -> Vec<i64> {
        month_spans(cards, day(first), day(last), &[(day(first), day(last))])
            .expect("spans")
            .iter()
            .map(|span| span.days)
            .collect()
    }

    #[test]
    fn a_change_inside_a_month_keeps_its_thirty_days() {
        let raised = [card("2025-06-01", 30000), card("2026-04-16", 40000)];
        assert_eq!(days(&raised, "2026-04-01", "2026-04-30"), [15, 15]);
        // A long month: the later card its calendar days, the earlier the rest.
        let raised = [card("2025-06-01", 30000), card("2026-05-16", 40000)];
        assert_eq!(days(&raised, "2026-05-01", "2026-05-31"), [14, 16]);
        // February: thirty days still.
        let raised = [card("2025-06-01", 30000), card("2026-02-16", 40000)];
        assert_eq!(days(&raised, "2026-02-01", "2026-02-28"), [17, 13]);
        // Two changes in one month.
        let twice = [
            card("2025-06-01", 30000),
            card("2026-04-11", 35000),
            card("2026-04-21", 40000),
        ];
        assert_eq!(days(&twice, "2026-04-01", "2026-04-30"), [10, 10, 10]);
    }

    #[test]
    fn a_person_begun_inside_a_month_pays_their_own_days() {
        let hired = [card("2026-01-16", 30000)];
        assert_eq!(days(&hired, "2026-01-01", "2026-01-31"), [16]);
        // Begun inside the month and raised in it: still their own days.
        let hired = [card("2026-01-16", 30000), card("2026-01-26", 40000)];
        assert_eq!(days(&hired, "2026-01-01", "2026-01-31"), [10, 6]);
    }
}
