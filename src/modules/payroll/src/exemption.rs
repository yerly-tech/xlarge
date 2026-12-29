//! The minimum wage's income tax exemption, month by month (Income Tax General
//! Communique 319, article 6): its cumulative base counts the months a person
//! was in this job this year, from the month they started, never the months
//! before it nor a break.
//!
//! What a person's base counts and what the exemption counts must be the same
//! months. So a month counts when the person has a line in a closed run of it;
//! from the company's first closed month of the year on, a month without one
//! does not. Before that first month the company's wages were worked out
//! somewhere else, and the hiring day says whether the person was there.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::Datelike;
use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{ParameterRow, ShortMonth};
use crate::rates;
use crate::runs::{missing, month_days};
use crate::working;

#[derive(Debug, Clone, serde::Serialize, Deserialize, SurrealValue)]
pub struct CarriedWeek {
    pub sunday: String,
    pub minutes: i64,
}

/// A closed payslip can affect the balance in either direction.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub struct ClosedLine {
    pub id: String,
    pub carried_weeks: Vec<CarriedWeek>,
    pub unallocated_minutes: Option<i64>,
    pub employee: String,
    pub company: String,
    pub month: String,
    pub tax_base: Decimal,
    pub income_tax_worked: Decimal,
    pub min_wage_tax_exemption: Decimal,
    pub overtime_hours: Decimal,
    pub paid_minutes: Option<i64>,
    pub worked_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// The most recent closed line can predate both tax years.
pub async fn closed_lines(
    handle: &Handle,
    employees: &[String],
) -> Result<HashMap<String, Vec<ClosedLine>>> {
    let mut out: HashMap<String, Vec<ClosedLine>> = HashMap::new();
    if employees.is_empty() {
        return Ok(out);
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(employee) AS employee,
                    (carried_weeks ?? []) AS carried_weeks,
                    (IF carried_weeks = NONE { overtime_week.carried_minutes }) AS unallocated_minutes,
                    record::id(run.company ?? type::record('company', 'the')) AS company,
                    run.month AS month, tax_base, income_tax_worked, min_wage_tax_exemption,
                    overtime_hours, overtime_week.paid_minutes AS paid_minutes, run.worked_at AS worked_at
                 FROM payroll_line
                 WHERE record::id(employee) IN $employees AND run.state = 'closed'
                 ORDER BY month",
        )
        .bind(("employees", employees.to_vec()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ClosedLine> = found.take(0).map_err(AppError::from)?;
    for row in rows {
        out.entry(row.employee.clone()).or_default().push(row);
    }
    Ok(out)
}

/// Earlier closed months in this company, the earliest first.
pub async fn closed_months(handle: &Handle, company: &str, month: &str) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE month FROM payroll_run
                 WHERE record::id(company ?? type::record('company', 'the')) = $company
                   AND month < $month AND state = 'closed'{READ_AND}
                 ORDER BY month ASC"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("company", company.to_string()))
        .bind(("month", month.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

fn year_and_month(month: &str) -> Result<(i32, u32)> {
    let (first, _) = month_days(month)?;
    Ok((first.year(), first.month()))
}

/// When somebody started, as far as this workspace knows.
#[derive(Debug, Clone, Default)]
pub struct Started {
    /// The staff card's hiring day.
    pub hired_at: Option<String>,
    /// The first day of the person's first pay card.
    pub first_card: Option<String>,
}

impl Started {
    /// The month the person started in the job they hold in `month`: the
    /// hiring day's. A hiring day after that month is a later job's (a person
    /// hired again), so the first pay card says it, as it does for a card
    /// with no hiring day.
    fn month(&self, month: &str) -> Option<&str> {
        self.hired_at
            .as_deref()
            .and_then(|day| day.get(..7))
            .filter(|start| *start <= month)
            .or_else(|| self.first_card.as_deref().and_then(|day| day.get(..7)))
    }
}

/// The months of the year before `month` the exemption has already counted
/// for one person.
pub fn months_before(
    month: &str,
    started: &Started,
    paid: &BTreeSet<&str>,
    company_closed: &[String],
) -> Result<Vec<String>> {
    let (year, until) = year_and_month(month)?;
    let january = format!("{year:04}-01");
    let first_closed = company_closed
        .iter()
        .map(String::as_str)
        .find(|closed| *closed >= january.as_str() && *closed < month);
    Ok((1..until)
        .map(|n| format!("{year:04}-{n:02}"))
        .filter(|one| {
            if paid.contains(one.as_str()) {
                return true;
            }
            if first_closed.is_some_and(|first| first <= one.as_str()) {
                return false;
            }
            started
                .month(month)
                .is_none_or(|start| start <= one.as_str())
        })
        .collect())
}

/// The minimum wage's exempt base of each month, by the rates of its last
/// day, each worked out once for a whole run.
pub struct ExemptBases<'a> {
    rows: &'a [ParameterRow],
    known: BTreeMap<String, Decimal>,
}

impl<'a> ExemptBases<'a> {
    pub fn new(rows: &'a [ParameterRow]) -> Self {
        Self {
            rows,
            known: BTreeMap::new(),
        }
    }

    /// The bases of these months together.
    pub fn of(&mut self, months: &[String]) -> Result<Decimal> {
        let mut sum = Decimal::ZERO;
        for month in months {
            if let Some(base) = self.known.get(month) {
                sum += *base;
                continue;
            }
            let (_, last) = month_days(month)?;
            let rates = rates::rates_on(self.rows, last)?;
            let base = working::exempt_base(&rates, last).map_err(missing)?;
            self.known.insert(month.clone(), base);
            sum += base;
        }
        Ok(sum)
    }
}

/// What the closed months of one person say to a month worked out now.
pub struct Before {
    /// The income tax base of the year's closed months.
    pub base: Decimal,
    /// The minimum wage's exempt base of the months counted this year.
    pub exempt: Decimal,
    /// The closed months whose exemption was larger than the communique's,
    /// so their income tax too low, and by how much.
    pub short: Vec<ShortMonth>,
}

/// One person's closed months before `month`, weighed.
///
/// A closed month stays as it was closed. One worked out when the exemption
/// was still counted from January for everybody is only named here, with
/// what it withheld too little, so the person who runs payroll can correct
/// it with their accountant.
pub fn before(
    month: &str,
    company: &str,
    started: &Started,
    lines: &[ClosedLine],
    company_closed: &[String],
    bases: &mut ExemptBases<'_>,
) -> Result<Before> {
    let (year, _) = year_and_month(month)?;
    let january = format!("{year:04}-01");
    // Later and same-month lines matter only to divided weeks.
    let lines = &lines[..lines.partition_point(|line| line.month.as_str() < month)];
    let paid: BTreeSet<&str> = lines.iter().map(|line| line.month.as_str()).collect();
    let mut short = Vec::new();
    // The working is this company's, so are the months it is told about.
    let last_year = format!("{:04}-01", year - 1);
    for line in lines
        .iter()
        .filter(|line| line.company == company && line.month >= last_year)
    {
        let counted = months_before(&line.month, started, &paid, company_closed)?;
        let (_, last) = month_days(&line.month)?;
        let rates = rates::rates_on(bases.rows, last)?;
        let right = working::exemption(bases.of(&counted)?, line.income_tax_worked, &rates, last)
            .map_err(missing)?;
        if line.min_wage_tax_exemption > right {
            short.push(ShortMonth {
                month: line.month.clone(),
                amount: line.min_wage_tax_exemption - right,
            });
        }
    }
    Ok(Before {
        base: lines
            .iter()
            .filter(|line| line.month >= january)
            .map(|line| line.tax_base)
            .sum(),
        exempt: bases.of(&months_before(month, started, &paid, company_closed)?)?,
        short,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(
        month: &str,
        hired_at: Option<&str>,
        first_card: Option<&str>,
        paid: &[&str],
        closed: &[&str],
    ) -> Vec<String> {
        let closed: Vec<String> = closed.iter().map(|month| (*month).to_string()).collect();
        months_before(
            month,
            &Started {
                hired_at: hired_at.map(str::to_string),
                first_card: first_card.map(str::to_string),
            },
            &paid.iter().copied().collect(),
            &closed,
        )
        .expect("months")
    }

    #[test]
    fn a_month_before_the_person_started_is_not_counted() {
        let october = "2026-10";
        assert_eq!(
            counted(october, Some("2026-09-16"), None, &[], &[]),
            ["2026-09"]
        );
        // With no hiring day, the first pay card says it.
        assert_eq!(
            counted(october, None, Some("2026-08-01"), &[], &[]),
            ["2026-08", "2026-09"]
        );
        // Here since before the year: every month of it.
        assert_eq!(
            counted(october, Some("2020-01-01"), None, &[], &[]).len(),
            9
        );
        assert!(counted("2026-01", Some("2020-01-01"), None, &[], &[]).is_empty());
    }

    #[test]
    fn from_the_company_s_first_closed_month_its_lines_say_who_was_paid() {
        // Hired years ago, away from April: the company's closed months hold
        // no line, so none of them counts.
        let closed = ["2026-01", "2026-02", "2026-03", "2026-04", "2026-05"];
        assert_eq!(
            counted(
                "2026-06",
                Some("2020-01-01"),
                None,
                &["2026-01", "2026-02", "2026-03"],
                &closed
            ),
            ["2026-01", "2026-02", "2026-03"]
        );
        // The company began here in May: the months before are counted by the
        // hiring day, and last year's closed months say nothing of this one.
        assert_eq!(
            counted(
                "2026-06",
                Some("2020-01-01"),
                None,
                &["2026-05"],
                &["2025-12", "2026-05"]
            ),
            ["2026-01", "2026-02", "2026-03", "2026-04", "2026-05"]
        );
    }

    #[test]
    fn a_hiring_day_after_the_month_is_a_later_job_s() {
        // Hired again in September: March was the job before it.
        assert_eq!(
            counted("2026-03", Some("2026-09-01"), Some("2025-05-01"), &[], &[]),
            ["2026-01", "2026-02"]
        );
    }
}
