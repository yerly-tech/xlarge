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

use crate::exemption::{self, ClosedLine, ExemptBases, Started};
use crate::model::{At, LineChange, LineRow, NewRun, Run, RunRow, ShortLine, ShortMonth};
use crate::rates::{self, day_text};
use crate::working::{self, Pay};

const RUN_FIELDS: &str = "record::id(id) AS id, \
     record::id(company ?? type::record('company', 'the')) AS company, \
     month, state, worked_at, closed_on, version";

const LINE_FIELDS: &str = "record::id(id) AS id, record::id(run) AS run, run.month AS month, \
     run.state AS run_state, (run.state = 'draft') AS may_change, record::id(employee) AS employee, employee_name, paid_on, days, meal_days, \
     extra, overtime_hours, overtime_pay, overtime_weeks_until, gross, meal_cash, travel_cash, total_pay, sgk_base, employee_sgk, employee_unemployment, \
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

/// The row every create, review and close of one company's year writes first
/// (`<company>_<year>`). Two of them at once collide on it, and the second
/// runs again on what the first did: the month order is checked inside the
/// transaction that moves the run, never only by a read before it.
const MEET_ON_YEAR: &str =
    "UPSERT type::record('payroll_year', $year_lock) SET writes = (writes ?? 0) + 1;";

/// What the month-order checks need: the company, the month, its year's
/// first and last months, and the year's row they meet on.
fn in_year<'a>(guarded: Guarded<'a>, company: &str, month: &str) -> Guarded<'a> {
    let year = month.get(..4).unwrap_or(month);
    guarded
        .bind("year_lock", format!("{company}_{year}"))
        .bind("company", company)
        .bind("month", month)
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
    Run {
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
    // A later month of the company's year already closed refuses this one,
    // named: this month would close after it, and the later month never
    // carried its base. Checked here, in the
    // transaction that writes the run, after the year's row.
    in_year(
        ctx.handle().guarded(format!(
            "{MEET_ON_YEAR}
             IF record::exists(type::record('payroll_month', $lock)) {{
                 THROW '{{\"code\":\"payroll.month_run\",\"field\":\"month\"}}'
             }};
             LET $later = (SELECT VALUE month FROM payroll_run
                 WHERE record::id(company ?? type::record('company', 'the')) = $company
                   AND month > $month AND month <= $year_last AND state = 'closed'
                 ORDER BY month DESC LIMIT 1);
             IF array::len($later) > 0 {{
                 THROW string::concat('{{\"code\":\"payroll.later_closed\",\"field\":\"month\",\"params\":{{\"month\":\"',
                     $later[0], '\"}}}}')
             }};
             CREATE type::record('payroll_run', $id) SET month = $month,
                 company = type::record('company', $company),
                 created_by = type::record('app_user', $me);
             CREATE type::record('payroll_month', $lock) SET
                 run = type::record('payroll_run', $id),
                 company = type::record('company', $company),
                 month = $month;"
        )),
        &company,
        &month,
    )
        .bind("id", &id)
        .bind("lock", &lock)
        .bind("me", ctx.actor())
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
/// where attendance is not granted.
async fn calendar(ctx: &Ctx) -> Result<(Vec<u32>, Vec<String>)> {
    if ctx.workspace_has("attendance") {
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
    extra: String,
    overtime_hours: String,
    overtime_pay: String,
    overtime_weeks_until: Option<String>,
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

/// The closed months of `month`'s own year: what its working counted, kept
/// with the run so it does not close once another has joined them.
fn of_the_year(closed: &[String], month: &str) -> Vec<String> {
    let year = month.get(..4).unwrap_or(month);
    closed
        .iter()
        .filter(|one| one.starts_with(year))
        .cloned()
        .collect()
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

/// A person's month cut at each card begun inside it.
///
/// `cards` are the card in force on the month's first day, if any, and those
/// begun inside the month, the earliest first; `newest` is the one in force
/// on its last day. A person paid on the first day has the whole month's
/// thirty days; one begun inside it, their own days, never more than thirty.
/// A later card pays its own days, counted on the calendar; the earliest
/// card in the month pays the rest of the month's days.
fn month_spans(
    cards: &[crate::model::CardRow],
    newest: &crate::model::CardRow,
    first: NaiveDate,
    last: NaiveDate,
) -> Result<Vec<Span>> {
    let mut starts = Vec::with_capacity(cards.len().max(1));
    for card in cards {
        starts.push((
            rates::a_day(&card.from_on, "fromOn")?.max(first),
            card.gross,
        ));
    }
    if starts.is_empty() {
        starts.push((
            rates::a_day(&newest.from_on, "fromOn")?.max(first),
            newest.gross,
        ));
    }
    starts.sort_by_key(|(from, _)| *from);
    starts.dedup_by_key(|(from, _)| *from);
    let start = starts[0].0;
    // A whole month is thirty days; one begun inside it, its own.
    let mut left = if start == first {
        30
    } else {
        ((last - start).num_days() + 1).min(30)
    };
    let mut spans = Vec::with_capacity(starts.len());
    for (n, (from, gross)) in starts.iter().enumerate().rev() {
        let until = match starts.get(n + 1) {
            Some((next, _)) => *next - chrono::Duration::days(1),
            None => last,
        };
        let days = if n == 0 {
            left
        } else {
            ((until - *from).num_days() + 1).min(left)
        };
        left -= days;
        spans.push(Span {
            from: *from,
            until,
            days,
            gross: *gross,
        });
    }
    spans.reverse();
    Ok(spans)
}

/// The last day a week may end on for its overtime to be paid in this month:
/// the month's own last day. For somebody whose last contract ends in the
/// week the month's end divides, that week's Sunday: no later month pays them.
fn weeks_until(
    contracts: &[ContractSpan],
    employee: &str,
    first: NaiveDate,
    last: NaiveDate,
) -> NaiveDate {
    let sunday = attendance::week_ends_on(last);
    let monday = sunday - Duration::days(6);
    let mut theirs = contracts
        .iter()
        .filter(|span| span.employee == employee)
        .peekable();
    if theirs.peek().is_none() {
        return last;
    }
    let ends: Option<Vec<NaiveDate>> = theirs
        .map(|span| rates::a_day(span.ends_on.as_deref()?, "endsOn").ok())
        .collect();
    match ends.and_then(|ends| ends.into_iter().max()) {
        Some(end) if end >= monday.max(first) && end <= last => sunday,
        _ => last,
    }
}

/// The days and the weeks whose overtime a month pays one person: its own
/// days, and every week that ends in it (attendance's README has the rule).
///
/// The month before says which weeks it has already paid. Its closed line
/// names the day they ran to; one worked out before that was kept
/// (payroll 9) judged the days of the divided week that were its own, and
/// what it paid of the week is not paid again.
fn overtime_period(
    person: &str,
    employee: &str,
    contracts: &[ContractSpan],
    before: Option<&ClosedLine>,
    first: NaiveDate,
    last: NaiveDate,
) -> attendance::OvertimePeriod {
    let day_before = first - Duration::days(1);
    let (weeks_after, paid_before) = match before {
        Some(line) => match line.overtime_weeks_until.as_deref() {
            Some(until) => (
                rates::a_day(until, "overtimeWeeksUntil").unwrap_or(day_before),
                None,
            ),
            None => (
                day_before,
                (line.overtime_hours * Decimal::from(60)).round().to_i64(),
            ),
        },
        // Not closed: it is worked out by the same rule before it is.
        None => (
            weeks_until(
                contracts,
                employee,
                day_before.with_day(1).unwrap_or(day_before),
                day_before,
            ),
            None,
        ),
    };
    attendance::OvertimePeriod {
        person: person.to_string(),
        from: first,
        to: last,
        weeks_after,
        weeks_until: weeks_until(contracts, employee, first, last),
        paid_before,
    }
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
    let refs = if ctx.workspace_has("employees") && !found.is_empty() {
        let ids = found
            .iter()
            .map(|card| card.employee.clone())
            .collect::<Vec<_>>();
        xlarge_module_employees::published::cards(handle, &ids)
            .await?
            .into_iter()
            .map(|person| (person.id.clone(), person))
            .collect::<HashMap<_, _>>()
    } else {
        HashMap::new()
    };
    let mut live = Vec::new();
    for card in found {
        let Some(person) = refs.get(&card.employee).filter(|person| !person.archived) else {
            continue;
        };
        live.push((card, person.clone()));
    }
    let needs_days = live.iter().any(|(card, _)| {
        typed.iter().all(|line| line.employee != card.employee)
            && (card.meal_daily > Decimal::ZERO || card.travel_daily > Decimal::ZERO)
    });
    let (week, holidays) = if needs_days {
        calendar(ctx).await?
    } else {
        (Vec::new(), Vec::new())
    };
    let last_day = day_text(last);
    let contracts = if ctx.workspace_has("employees") && !live.is_empty() {
        let ids: Vec<String> = live.iter().map(|(card, _)| card.employee.clone()).collect();
        xlarge_module_employees::published::contracts_of(handle, &ids).await?
    } else {
        Vec::new()
    };
    // One read each of the accounts, their rates and their overtime for the
    // whole run (spec 178, C41): a month's queries do not grow with the
    // roster.
    let ids: Vec<String> = live.iter().map(|(card, _)| card.employee.clone()).collect();
    // The closed months before this one, each person's and the company's, and
    // when each person started: which months the year's base and the minimum
    // wage's exemption count (`exemption.rs`).
    let closed_lines = exemption::closed_lines(handle, &ids, first).await?;
    let closed_months = exemption::closed_months(handle, &was.company, &was.month).await?;
    let mut first_cards = crate::cards::first_days(handle, &ids).await?;
    let mut hired = if ctx.workspace_has("employees") && !ids.is_empty() {
        xlarge_module_employees::published::hiring_days_of(handle, &ids).await?
    } else {
        HashMap::new()
    };
    let mut exempt_bases = ExemptBases::new(&rows);
    let users = if ctx.workspace_has("employees") && !ids.is_empty() {
        xlarge_module_employees::published::users_of(handle, &ids).await?
    } else {
        HashMap::new()
    };
    let rates = if ctx.workspace_has("employees") && !ids.is_empty() {
        xlarge_module_employees::published::hour_costs_on(handle, &ids, &last_day).await?
    } else {
        HashMap::new()
    };
    let overtime = if ctx.workspace_has("attendance") && !users.is_empty() {
        let month_before = (first - Duration::days(1)).format("%Y-%m").to_string();
        let periods: Vec<attendance::OvertimePeriod> = users
            .iter()
            .map(|(employee, user)| {
                // This company's line, or the one another company paid.
                let before = closed_lines.get(employee).and_then(|lines| {
                    lines
                        .iter()
                        .filter(|line| line.month == month_before)
                        .max_by_key(|line| line.company == was.company)
                });
                overtime_period(user, employee, &contracts, before, first, last)
            })
            .collect();
        attendance::overtime_of_people(ctx, &periods).await?
    } else {
        std::collections::BTreeMap::new()
    };
    let mut written = Vec::new();
    for (card, person) in live {
        let spans = month_spans(
            month_cards
                .get(&card.employee)
                .map_or(&[][..], Vec::as_slice),
            &card,
            first,
            last,
        )?;
        let from = spans.first().map_or(first, |span| span.from);
        let days: i64 = spans.iter().map(|span| span.days).sum();
        let kept = typed.iter().find(|line| line.employee == card.employee);
        let pending_for = pending.filter(|line| line.employee == card.employee);
        let meal_days = match pending_for.and_then(|line| line.meal_days) {
            Some(days) => days,
            None => match kept {
                Some(line) => line.meal_days,
                None if card.meal_daily > Decimal::ZERO || card.travel_daily > Decimal::ZERO => {
                    working_days(&week, &holidays, from, last)?
                }
                None => 0,
            },
        };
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
        let (overtime_hours, overtime_pay) = match users.get(&card.employee) {
            Some(user) => match overtime.get(user) {
                Some((hours, multiplier)) if *hours > Decimal::ZERO => {
                    let pay = rates.get(&card.employee).map_or(Decimal::ZERO, |kurus| {
                        Rounding::HalfUp.apply(
                            *hours * *multiplier * Decimal::from(*kurus) / Decimal::from(100),
                            2,
                        )
                    });
                    (*hours, pay)
                }
                _ => (Decimal::ZERO, Decimal::ZERO),
            },
            None => (Decimal::ZERO, Decimal::ZERO),
        };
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
        let pieces = rates::pieces(&rows, from, last)?;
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
        let before = exemption::before(
            &was.month,
            &was.company,
            &Started {
                hired_at: hired.remove(&card.employee),
                first_card: first_cards.remove(&card.employee),
            },
            closed_lines
                .get(&card.employee)
                .map_or(&[][..], Vec::as_slice),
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
            employee_name: person.name.clone(),
            days,
            meal_days,
            extra: extra.to_string(),
            overtime_hours: overtime_hours.to_string(),
            overtime_pay: overtime_pay.to_string(),
            overtime_weeks_until: ctx
                .workspace_has("attendance")
                .then(|| day_text(weeks_until(&contracts, &card.employee, first, last))),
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
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('payroll_run', $id) SET worked_at = time::now(),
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
                     meal_days = $line.meal_days, extra = <decimal> $line.extra,
                     overtime_hours = <decimal> $line.overtime_hours,
                     overtime_pay = <decimal> $line.overtime_pay,
                     overtime_weeks_until = $line.overtime_weeks_until ?? NONE,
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
        .bind("closed_before", of_the_year(&closed_months, &was.month))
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
    // Reviewed only while no earlier month of its company and year is open,
    // checked in the transaction that moves it, after the year's row.
    in_year(
        ctx.handle().guarded(format!(
            "IF $to = 'reviewed' {{ {MEET_ON_YEAR} }};
             LET $moved = (UPDATE type::record('payroll_run', $id) SET state = $to, version = version + 1
                 WHERE version = $version AND state IN $from AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             LET $earlier = IF $to = 'reviewed' {{
                 (SELECT VALUE month FROM payroll_run
                     WHERE record::id(company ?? type::record('company', 'the')) = $company
                       AND month >= $year_first AND month < $month
                       AND state IN ['draft', 'reviewed']{READ_AND}
                     ORDER BY month ASC LIMIT 1)
             }} ELSE {{ [] }};
             IF array::len($earlier) > 0 {{
                 THROW string::concat('{{\"code\":\"payroll.earlier_open\",\"field\":\"month\",\"params\":{{\"month\":\"',
                     $earlier[0], '\"}}}}')
             }};
             IF $release {{ DELETE type::record('payroll_month', $lock) }};"
        )),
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

/// Closed, once: the books told in the same statement. In the transaction
/// that closes it: no earlier month of its company and year is open, and
/// every line was worked out on the year base the closed months give now, and
/// on those same closed months, which the minimum wage's exemption counts. A
/// line worked out before an earlier month closed would close for good
/// without that month's base: the run is refused, to be
/// taken back to a draft and worked out again. So is one worked out before a
/// line said which weeks' overtime it paid: the month after could not tell.
pub async fn close(ctx: &Ctx, at: At) -> Result<Run> {
    let was = row(ctx.handle(), &at.id).await?;
    if was.state != "reviewed" {
        return Err(AppError::new("payroll.not_now").on_field("state"));
    }
    let (first, last) = month_days(&was.month)?;
    let entry = books::statement();
    let (open, companies) = company::bound(ctx.handle());
    in_year(
        ctx.handle().guarded(format!(
            "{MEET_ON_YEAR}
             LET $run = type::record('payroll_run', $id);
             LET $moved = (UPDATE $run SET state = 'closed', closed_on = $today, version = version + 1
                 WHERE version = $version AND state = 'reviewed' AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};
             LET $earlier = (SELECT VALUE month FROM payroll_run
                 WHERE record::id(company ?? type::record('company', 'the')) = $company
                   AND month >= $year_first AND month < $month
                   AND state IN ['draft', 'reviewed']{READ_AND}
                 ORDER BY month ASC LIMIT 1);
             IF array::len($earlier) > 0 {{
                 THROW string::concat('{{\"code\":\"payroll.earlier_open\",\"field\":\"month\",\"params\":{{\"month\":\"',
                     $earlier[0], '\"}}}}')
             }};
             LET $lines = (SELECT employee, overtime_weeks_until, cumulative_before, employer_cost, income_tax, stamp_tax,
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
                   AND month >= $year_first AND month < $month AND state = 'closed'{READ_AND}
                 ORDER BY month ASC);
             IF array::len($moved_base) > 0
                 OR ($run.closed_before != NONE AND $run.closed_before != $closed_now) {{
                 THROW '{{\"code\":\"payroll.prior_changed\",\"field\":\"state\"}}'
             }};
             IF $weeks_kept AND array::len($lines.filter(|$l| $l.overtime_weeks_until = NONE)) > 0 {{
                 THROW '{{\"code\":\"payroll.weeks_changed\",\"field\":\"state\"}}'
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
        &was.company,
        &was.month,
    )
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("today", day_text(ctx.today().date))
        .bind("weeks_kept", ctx.workspace_has("attendance"))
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
        let newest = cards.last().expect("a card");
        month_spans(cards, newest, day(first), day(last))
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
