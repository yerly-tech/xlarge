//! What another module may ask of this one, without reading its table.
//!
//! Contract rule 10: a module reaches another module's tables only through what
//! that module publishes. A laboratory result is entered by a person, and the
//! question that matters is whether that person — the one at work, not the
//! account — may run the method: so the module that holds results asks this one
//! which card an account belongs to, and asks `lab_methods` the rest.
//!
//! Absent is `None`, never a refusal: the caller knows why it asked, and names
//! its own refusal.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The account picker asks by name so a build without this module can
/// still offer accounts. A workspace that never had the module has no such
/// table, and nobody who left. No card or account state leaves the server.
pub fn wire() {
    xlarge_platform::lookup::answer("employees.departed_accounts", |handle, _| {
        Box::pin(async move {
            let ids: Vec<String> = match handle
                .conn()
                .query(
                    "SELECT VALUE record::id(user) FROM employees
                     WHERE archived = true AND user != NONE",
                )
                .await
                .and_then(|mut response| response.take(0))
            {
                Ok(ids) => ids,
                Err(err) if err.to_string().contains("table 'employees' does not exist") => {
                    Vec::new()
                }
                Err(err) => return Err(err.into()),
            };
            xlarge_platform::lookup::reply(ids)
        })
    });
}

/// A person at work, as much of them as another module needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct EmployeeRef {
    pub id: String,
    pub name: String,
    /// Archived means left: a card that is still here and a person who is not.
    pub archived: bool,
}

#[derive(Deserialize, SurrealValue)]
pub struct Service {
    pub hired_at: Option<String>,
    pub left_at: String,
}

/// Payroll needs the leaving day even after the employee has been archived.
#[derive(Deserialize, SurrealValue)]
pub struct PayrollEmployee {
    pub previous_service: Option<Vec<Service>>,
    pub id: String,
    pub name: String,
    pub archived: bool,
    pub left_at: Option<String>,
    pub hired_at: Option<String>,
}

pub async fn payroll_staff(handle: &Handle) -> Result<Vec<PayrollEmployee>> {
    let mut found = handle
        .conn()
        .query("SELECT record::id(id) AS id, name, archived, left_at, hired_at, previous_service FROM employees")
        .await?;
    Ok(found.take(0)?)
}

/// The service facts annual-leave accrual needs, without opening the staff card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct AnnualLeaveEmployee {
    pub employee: String,
    pub person: String,
    pub hired_at: Option<String>,
}

/// Every current staff card linked to an account, for statutory annual leave.
pub async fn annual_leave_staff(handle: &Handle) -> Result<Vec<AnnualLeaveEmployee>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS employee, record::id(user) AS person, hired_at
             FROM employees WHERE archived = false AND user != NONE ORDER BY id",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The card an account belongs to, if it belongs to one. One at most: the
/// link is unique, so an account is never two people.
pub async fn of_user(handle: &Handle, user: &str) -> Result<Option<EmployeeRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, archived FROM employees
             WHERE user = type::record('app_user', $user) LIMIT 1",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<EmployeeRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The account a card is linked to, if it is (spec 110: a person's open jobs
/// on their card).
pub async fn user_of(handle: &Handle, card: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(user) FROM type::record('employees', $card)
             WHERE user != NONE",
        )
        .bind(("card", card.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The department an account's card is in, if it has a card in one (spec
/// 111: who an event for a department is for).
pub async fn department_of_user(handle: &Handle, user: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(department) FROM employees
             WHERE user = type::record('app_user', $user) AND department != NONE LIMIT 1",
        )
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// One card, by its id: whom an asset is in the custody of, or who drives a
/// vehicle (spec 114).
pub async fn card(handle: &Handle, id: &str) -> Result<Option<EmployeeRef>> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, name, archived FROM type::record('employees', $id)")
        .bind(("id", id.trim().trim_start_matches("employees:").to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<EmployeeRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// A late pay card may cover days up to and including the departure.
pub async fn left_on_or_after(handle: &Handle, id: &str, from: &str) -> Result<bool> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE left_at FROM ONLY type::record('employees',$id)")
        .bind(("id", id.to_owned()))
        .await?;
    let left: Option<String> = found.take(0)?;
    Ok(left.as_deref().is_some_and(|day| day >= from))
}

/// The cards named, in one read. An id that is not a card is absent, as
/// `card` returns none for it.
pub async fn cards(handle: &Handle, ids: &[String]) -> Result<Vec<EmployeeRef>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query(
            "LET $cards = $ids.map(|$id| type::record('employees', $id));
             SELECT record::id(id) AS id, name, archived FROM employees
             WHERE id IN $cards",
        )
        .bind(("ids", ids.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    response.take(1).map_err(AppError::from)
}

/// What one hour of this person's time costs on `on`, in whole kurus.
///
/// The latest rate whose `valid_from` is on or before that day. None when
/// no rate is in force yet, which includes a day before the first one.
/// Typed by hand on `employee_hour_cost`. This read does not look at a pay
/// card: salary is not on the employee card (decision of 2026-09-18), and
/// the figure is never derived from payroll (spec 178). Timesheet and
/// manufacturing call this.
pub async fn hour_cost(handle: &Handle, employee: &str, on: &str) -> Result<Option<i64>> {
    let employee = employee.trim().trim_start_matches("employees:").to_string();
    let on = NaiveDate::parse_from_str(on.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("employees.not_a_day").on_field("on"))?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE kurus FROM employee_hour_cost
             WHERE employee = type::record('employees', $employee)
               AND valid_from <= $on
             ORDER BY valid_from DESC
             LIMIT 1",
        )
        .bind(("employee", employee))
        .bind(("on", on))
        .await
        .map_err(AppError::from)?;
    let found: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// The accounts of the cards named, in one read: card id to account id. A card
/// with no account is absent (spec 178, C41: payroll reads the month's
/// overtime for the people who sign in).
pub async fn users_of(
    handle: &Handle,
    employees: &[String],
) -> Result<std::collections::HashMap<String, String>> {
    if employees.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let mut response = handle
        .conn()
        .query(
            "LET $cards = $ids.map(|$id| type::record('employees', $id));
             SELECT record::id(id) AS id, record::id(user) AS user FROM employees
             WHERE id IN $cards AND user != NONE",
        )
        .bind(("ids", employees.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        user: String,
    }
    let rows: Vec<Row> = response.take(1).map_err(AppError::from)?;
    Ok(rows.into_iter().map(|row| (row.id, row.user)).collect())
}

/// The hiring day of each card named, in one read: payroll counts the minimum
/// wage's exemption from its month. A card with no hiring day is absent.
pub async fn hiring_days_of(
    handle: &Handle,
    employees: &[String],
) -> Result<std::collections::HashMap<String, String>> {
    if employees.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let mut response = handle
        .conn()
        .query(
            "LET $cards = $ids.map(|$id| type::record('employees', $id));
             SELECT record::id(id) AS id, hired_at FROM employees
             WHERE id IN $cards AND hired_at != NONE",
        )
        .bind(("ids", employees.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        hired_at: String,
    }
    let rows: Vec<Row> = response.take(1).map_err(AppError::from)?;
    Ok(rows.into_iter().map(|row| (row.id, row.hired_at)).collect())
}

/// What one hour of each card's time costs on `on`, in whole kurus, in one
/// read: the latest rate whose `valid_from` is on or before that day. A card
/// with no rate in force is absent (spec 178, C41 and C53).
pub async fn hour_costs_on(
    handle: &Handle,
    employees: &[String],
    on: &str,
) -> Result<std::collections::HashMap<String, i64>> {
    hour_costs_through(handle, employees, on, &std::collections::HashMap::new()).await
}

/// As above, capped at the last paid day for each departing employee.
pub async fn hour_costs_through(
    handle: &Handle,
    employees: &[String],
    on: &str,
    through: &std::collections::HashMap<String, String>,
) -> Result<std::collections::HashMap<String, i64>> {
    if employees.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let on = NaiveDate::parse_from_str(on.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("employees.not_a_day").on_field("on"))?;
    let mut response = handle
        .conn()
        .query(
            "LET $cards = $ids.map(|$id| type::record('employees', $id));
             SELECT record::id(employee) AS employee, kurus, valid_from FROM employee_hour_cost
             WHERE employee IN $cards
               AND valid_from <= $on
             ORDER BY valid_from DESC",
        )
        .bind(("ids", employees.to_vec()))
        .bind(("on", on))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        employee: String,
        kurus: i64,
        valid_from: String,
    }
    let rows: Vec<Row> = response.take(1).map_err(AppError::from)?;
    let mut out = std::collections::HashMap::new();
    for row in rows {
        if through
            .get(&row.employee)
            .is_none_or(|end| row.valid_from <= *end)
        {
            out.entry(row.employee).or_insert(row.kurus);
        }
    }
    Ok(out)
}

/// What one hour of this account's time costs on `on`, in whole kurus: the
/// card the account belongs to, and its rate. None when the account has no
/// card or no rate is in force (spec 178, C53: a timesheet line's cost).
pub async fn hour_cost_of_user(handle: &Handle, user: &str, on: &str) -> Result<Option<i64>> {
    let Some(card) = of_user(handle, user).await? else {
        return Ok(None);
    };
    hour_cost(handle, &card.id, on).await
}

/// A position of the workspace's, by its code (spec 119: an opening names
/// one).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct PositionRef {
    pub code: String,
    pub name: String,
}

pub async fn position(handle: &Handle, code: &str) -> Result<Option<PositionRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT code, name FROM positions
                 WHERE code = string::uppercase(string::trim($code)) LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<PositionRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// A skill of the workspace's, by its code (spec 178: an applicant's
/// skills).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct SkillRef {
    pub id: String,
    pub code: String,
    pub name: String,
}

pub async fn skill_by_id(handle: &Handle, id: &str) -> Result<Option<SkillRef>> {
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, code, name FROM type::record('skill', $id)")
        .bind(("id", id.trim().trim_start_matches("skill:").to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<SkillRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

pub async fn skill(handle: &Handle, code: &str) -> Result<Option<SkillRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name FROM skill
             WHERE code = string::uppercase(string::trim($code)) LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<SkillRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// A staff card asked for by another module (spec 119: an applicant hired),
/// made as `employees.create` makes one; the department and the position by
/// their codes.
#[derive(Debug, Clone)]
pub struct NewCard {
    pub name: String,
    pub department: Option<String>,
    pub position: Option<String>,
    pub hired_at: Option<String>,
}

pub async fn create_card(handle: &Handle, by: &str, card: NewCard) -> Result<EmployeeRef> {
    let made = crate::actions::create(
        handle,
        by,
        crate::model::NewEmployee {
            name: card.name,
            phone: None,
            position: card.position,
            department: card.department,
            manager: None,
            hired_at: card.hired_at,
        },
    )
    .await?;
    Ok(EmployeeRef {
        id: made.id,
        name: made.name,
        archived: made.archived,
    })
}

/// A training somebody finished, written on their résumé once (spec 178).
/// The trainings module calls this after it writes the record, with the
/// record's id as the source so a second pass adds no second line.
pub async fn record_training(
    handle: &Handle,
    employee: &str,
    title: &str,
    day: &str,
    source: &str,
) -> Result<()> {
    crate::skills::record_training(handle, employee, title, day, source).await
}

/// The accounts of the staff cards in a department that have not left (spec
/// 128: whom an announcement for a department reaches).
pub async fn users_in_department(handle: &Handle, department: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(user) FROM employees
             WHERE department = type::record('departments', $department)
               AND user != NONE AND archived = false",
        )
        .bind((
            "department",
            department
                .trim()
                .trim_start_matches("departments:")
                .to_string(),
        ))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// One engagement, as payroll needs it: who, which days, and the wage in
/// whole kurus (spec 178).
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub struct ContractSpan {
    pub employee: String,
    pub starts_on: String,
    pub ends_on: Option<String>,
    pub wage_kurus: i64,
}

/// Every contract of the people named, in one read. An empty list asks nothing.
pub async fn contracts_of(handle: &Handle, employees: &[String]) -> Result<Vec<ContractSpan>> {
    if employees.is_empty() {
        return Ok(Vec::new());
    }
    let mut response = handle
        .conn()
        .query(
            "LET $cards = $ids.map(|$id| type::record('employees', $id));
             SELECT record::id(employee) AS employee, starts_on, ends_on, wage_kurus
             FROM employment_contract
             WHERE employee IN $cards
             ORDER BY id",
        )
        .bind(("ids", employees.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    response.take(1).map_err(AppError::from)
}

/// The wage in lira of the contract that covers `day`, when one does.
/// One hundred kurus is one lira. None when no contract covers the day, so
/// the caller keeps the figure it already stored.
pub fn wage_lira_on(spans: &[ContractSpan], employee: &str, day: &str) -> Option<Decimal> {
    let hit = spans.iter().find(|span| {
        span.employee == employee
            && span.starts_on.as_str() <= day
            && span.ends_on.as_deref().is_none_or(|end| end >= day)
    })?;
    Some(Decimal::from(hit.wage_kurus) / Decimal::from(100))
}
