//! Pay cards (spec 130): a person's gross monthly wage from a day, with what
//! is paid beside it, never changed; a later card takes over from its day.

use std::collections::HashMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{CardRow, NewCard};
use crate::rates::{a_day, day_text};

pub const FIELDS: &str = "record::id(id) AS id, record::id(employee) AS employee, \
     employee.name AS employee_name, from_on, gross, meal_daily, travel_daily, disability, note";

/// Every card, the latest first, of one person or of everybody.
///
/// Where a contract covers the card's own first day, the wage shown is that
/// contract's (whole kurus, read as lira). The stored gross stays, and is
/// what the card's days in a month pay when no contract covers its last day
/// in that month.
pub async fn list(handle: &Handle, employee: Option<&str>) -> Result<Vec<CardRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM payroll_card
                 WHERE $employee = NONE OR employee = type::record('employees', $employee)
                 ORDER BY employee_name, from_on DESC LIMIT 5000"
        ))
        .bind(("employee", employee.map(str::to_string)))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<CardRow> = found.take(0).map_err(AppError::from)?;
    shown(handle, rows).await
}

pub async fn get(handle: &Handle, id: &str) -> Result<CardRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('payroll_card', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<CardRow> = found.take(0).map_err(AppError::from)?;
    let one = one.ok_or_else(|| AppError::not_found("payroll.no_such_card").with("id", id))?;
    let mut rows = shown(handle, vec![one]).await?;
    rows.pop()
        .ok_or_else(|| AppError::internal("payroll.no_such_card"))
}

/// The wage a person is shown: the contract covering the card's first day,
/// or the gross stored on the card when no contract covers that day.
async fn shown(handle: &Handle, mut rows: Vec<CardRow>) -> Result<Vec<CardRow>> {
    if rows.is_empty() {
        return Ok(rows);
    }
    let ids: Vec<String> = rows.iter().map(|row| row.employee.clone()).collect();
    let contracts = xlarge_module_employees::published::contracts_of(handle, &ids).await?;
    for row in &mut rows {
        if let Some(wage) = xlarge_module_employees::published::wage_lira_on(
            &contracts,
            &row.employee,
            &row.from_on,
        ) {
            row.gross = wage;
        }
    }
    Ok(rows)
}

fn not_below_nought(value: Option<Decimal>, field: &str) -> Result<Decimal> {
    let value = value.unwrap_or_default();
    if value.is_sign_negative() {
        return Err(AppError::new("payroll.bad_amount").on_field(field));
    }
    Ok(value)
}

/// One card per employee and day, including late entries through departure.
pub async fn create(ctx: &Ctx, input: NewCard) -> Result<CardRow> {
    let handle = ctx.handle();
    let employee = if ctx.workspace_has("employees") {
        xlarge_module_employees::published::card(handle, &input.employee).await?
    } else {
        None
    };
    let from = day_text(a_day(&input.from_on, "fromOn")?);
    let employee = match employee {
        Some(card)
            if !card.archived
                || xlarge_module_employees::published::left_on_or_after(
                    handle, &card.id, &from,
                )
                .await? =>
        {
            card.id
        }
        _ => return Err(AppError::not_found("payroll.no_such_employee").on_field("employee")),
    };
    if input.gross <= Decimal::ZERO {
        return Err(AppError::new("payroll.bad_amount").on_field("gross"));
    }
    let meal = not_below_nought(input.meal_daily, "mealDaily")?;
    let travel = not_below_nought(input.travel_daily, "travelDaily")?;
    let disability = input.disability.unwrap_or(0);
    if !(0..=3).contains(&disability) {
        return Err(AppError::new("payroll.bad_disability").on_field("disability"));
    }
    let id = xlarge_platform::ids::new_id();
    let made = handle
        .guarded(
            "CREATE type::record('payroll_card', $id) SET employee = type::record('employees', $employee),
                 from_on = $from, gross = <decimal> $gross, meal_daily = <decimal> $meal,
                 travel_daily = <decimal> $travel, disability = $disability, note = $note ?? NONE,
                 created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("employee", &employee)
        .bind("from", from)
        .bind("gross", input.gross.to_string())
        .bind("meal", meal.to_string())
        .bind("travel", travel.to_string())
        .bind("disability", disability)
        .bind("note", tidy(input.note))
        .bind("me", ctx.actor())
        .run()
        .await;
    match made {
        Err(err) if err.code == "db.duplicate" => {
            return Err(AppError::new("payroll.card_there").on_field("fromOn"));
        }
        other => {
            other?;
        }
    }
    get(handle, &id).await
}

/// The cards begun after `first` and on or before `last`, the earliest
/// first: inside a month, a change to the pay of a person already paid on its
/// first day, or a person begun inside it.
pub async fn begun_between(handle: &Handle, first: &str, last: &str) -> Result<Vec<CardRow>> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM payroll_card
                 WHERE from_on > $first AND from_on <= $last
                 ORDER BY from_on"
        ))
        .bind(("first", first.to_string()))
        .bind(("last", last.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// One person and a day of one of their cards: the newest on or before a
/// month's last day, or the first of all.
#[derive(Debug, Deserialize, SurrealValue)]
struct DayInForce {
    employee: String,
    from_on: String,
}

/// The first day of each person's first pay card, in one read: when a person
/// whose staff card names no hiring day started. A person with no card is
/// absent.
pub async fn first_days(handle: &Handle, employees: &[String]) -> Result<HashMap<String, String>> {
    if employees.is_empty() {
        return Ok(HashMap::new());
    }
    let mut found = handle
        .conn()
        .query(
            "SELECT record::id(employee) AS employee, array::min(from_on) AS from_on
                 FROM payroll_card WHERE record::id(employee) IN $employees
                 GROUP BY employee",
        )
        .bind(("employees", employees.to_vec()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<DayInForce> = found.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.employee, row.from_on))
        .collect())
}

/// The card in force on a month's last day for each person who has one: the
/// latest from a day on or before it.
///
/// The database names that day for each person, then returns those cards.
/// There is no cap. A cap that dropped the rest would pay some people and not
/// say so (spec 145, F3 performance).
pub async fn in_force(handle: &Handle, last_day: &str) -> Result<Vec<CardRow>> {
    // The newest day is one grouped read of `payroll_card`. A sub-select in
    // the `WHERE` is re-executed per card; on 20,000 cards it had not finished
    // after several minutes (surrealdb 3.3.5, this machine).
    let mut picked = handle
        .conn()
        .query(
            "SELECT <string> employee AS employee,
                    array::max(from_on) AS from_on
             FROM payroll_card
             WHERE from_on <= $last
             GROUP BY employee",
        )
        .bind(("last", last_day.to_string()))
        .await
        .map_err(AppError::from)?;
    let days: Vec<DayInForce> = picked.take(0).map_err(AppError::from)?;
    if days.is_empty() {
        return Ok(Vec::new());
    }
    let keys: Vec<String> = days
        .iter()
        .map(|day| format!("{}|{}", day.employee, day.from_on))
        .collect();
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM payroll_card
                 WHERE string::concat(<string> employee, '|', from_on) IN $keys"
        ))
        .bind(("keys", keys))
        .await
        .map_err(AppError::from)?;
    let mut out: Vec<CardRow> = found.take(0).map_err(AppError::from)?;
    out.sort_by(|a, b| a.employee_name.cmp(&b.employee_name));
    Ok(out)
}
