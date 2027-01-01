//! Durable statutory annual-leave grant storage (spec 205).

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

use crate::entitlement::Grant;

#[derive(Debug, Clone, Copy)]
pub enum GrantSource {
    Daily,
    Manual,
    CatchUp,
}

impl GrantSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Manual => "manual",
            Self::CatchUp => "catch_up",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantWrite {
    Granted,
    Already,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AccrualRow {
    pub id: String,
    pub person: String,
    pub person_name: String,
    pub anniversary: String,
    pub completed_years: i64,
    pub age_band: String,
    pub base_days: i64,
    pub age_minimum_days: i64,
    pub days: i64,
    pub corrected_days: Option<i64>,
    pub source: String,
    pub granted_by: Option<String>,
    pub granted_by_name: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionRow {
    pub id: String,
    pub accrual: String,
    pub from_days: i64,
    pub days: i64,
    pub reason: String,
    pub corrected_by: String,
    pub corrected_by_name: String,
    pub created_at: DateTime<Utc>,
}

/// Add one explained grant and its allocation and balance in one retryable transaction.
pub async fn write(
    handle: &Handle,
    person: &str,
    grant: &Grant,
    source: GrantSource,
    by: Option<String>,
) -> Result<GrantWrite> {
    let anniversary = grant.service.anniversary.format("%Y-%m-%d").to_string();
    let written = handle
        .guarded(
            "IF record::exists(type::record('leave_accrual', [$person, $anniversary])) {
                 THROW '{\"code\":\"attendance.accrual_already\"}'
             };
             CREATE type::record('leave_accrual', [$person, $anniversary]) SET
                 person = type::record('app_user', $person), anniversary = $anniversary,
                 completed_years = $completed_years, age_band = $age_band,
                 base_days = $base_days, age_minimum_days = $age_minimum_days,
                 days = $days, source = $source,
                 granted_by = IF $by = '' THEN NONE ELSE type::record('app_user', $by) END;
             UPSERT type::record('leave_allocation', [$person, 'annual', $year]) SET
                 person = type::record('app_user', $person), leave_type = 'annual', year = $year,
                 days = (days ?? 0dec) + <decimal>$days,
                 note = IF note = NONE THEN 'attendance.annual_accrual' ELSE note END,
                 version = (version ?? 0) + 1;
             UPSERT type::record('leave_balance', [$person, $year]) SET
                 person = type::record('app_user', $person), year = $year,
                 manual = IF days = NONE THEN false ELSE manual END,
                 days = (days ?? 0dec) + <decimal>$days;",
        )
        .bind("person", person)
        .bind("anniversary", &anniversary)
        .bind("completed_years", grant.service.completed_years)
        .bind("age_band", grant.age_band.as_str())
        .bind("base_days", grant.service.base_days)
        .bind("age_minimum_days", grant.age_minimum_days)
        .bind("days", grant.final_days)
        .bind("year", grant.service.anniversary.year())
        .bind("source", source.as_str())
        .bind("by", by.unwrap_or_default())
        .run()
        .await;
    match written {
        Ok(_) => Ok(GrantWrite::Granted),
        Err(err) if err.code == "attendance.accrual_already" => Ok(GrantWrite::Already),
        Err(err) => Err(err),
    }
}

pub async fn recorded_anniversaries(handle: &Handle, person: &str) -> Result<HashSet<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE anniversary FROM leave_accrual
             WHERE person = type::record('app_user', $person)",
        )
        .bind(("person", person.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

const ACCRUAL_FIELDS: &str = "string::concat(record::id(person), ':', anniversary) AS id,
     record::id(person) AS person,
     person.name AS person_name, anniversary, completed_years, age_band, base_days,
     age_minimum_days, days,
     { LET $v = $this.id;
       (SELECT VALUE days FROM leave_accrual_correction WHERE accrual = $v)[0] } AS corrected_days,
     source,
     IF granted_by = NONE THEN NONE ELSE record::id(granted_by) END AS granted_by,
     granted_by.name AS granted_by_name, created_at";

pub async fn history(
    handle: &Handle,
    page: &Page,
    names: &HashMap<String, String>,
) -> Result<Vec<AccrualRow>> {
    // HR shows the current staff card name when there is one. Fall back
    // to the account name only for people without a card.
    let search = if page.searched().is_some() {
        "WHERE fn::fold_key($names[record::id(person)] ?? person.name) CONTAINS fn::fold_key($query)
            OR fn::fold_key(granted_by.name ?? '') CONTAINS fn::fold_key($query)
            OR fn::fold_key(anniversary) CONTAINS fn::fold_key($query)"
    } else {
        ""
    };
    let mut asked = handle.conn().query(format!(
        "SELECT {ACCRUAL_FIELDS} FROM leave_accrual {search} ORDER BY anniversary DESC, id DESC"
    ));
    if page.searched().is_some() {
        asked = asked.bind(("names", names.clone()));
    }
    for bind in page.query_binds() {
        asked = asked.bind(bind);
    }
    let mut response = asked.await.map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn key(id: &str) -> Result<(String, String)> {
    let id = id.trim().trim_start_matches("leave_accrual:");
    let (person, anniversary) = id
        .rsplit_once(':')
        .ok_or_else(|| AppError::not_found("attendance.no_such_accrual").on_field("id"))?;
    Ok((person.into(), anniversary.into()))
}

pub async fn get(handle: &Handle, id: &str) -> Result<Option<AccrualRow>> {
    let (person, anniversary) = key(id)?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ACCRUAL_FIELDS} FROM type::record('leave_accrual', [$person, $anniversary])"
        ))
        .bind(("person", person))
        .bind(("anniversary", anniversary))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<AccrualRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

const CORRECTION_FIELDS: &str =
    "string::concat(record::id(accrual.person), ':', accrual.anniversary) AS id,
     string::concat(record::id(accrual.person), ':', accrual.anniversary) AS accrual,
     from_days, days, reason, record::id(corrected_by) AS corrected_by,
     corrected_by.name AS corrected_by_name, created_at";

pub async fn correction(handle: &Handle, accrual: &str) -> Result<Option<CorrectionRow>> {
    let (person, anniversary) = key(accrual)?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CORRECTION_FIELDS} FROM leave_accrual_correction
             WHERE accrual = type::record('leave_accrual', [$person, $anniversary])"
        ))
        .bind(("person", person))
        .bind(("anniversary", anniversary))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<CorrectionRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// Correct or withdraw a grant once, retaining both the calculation and the reason.
pub async fn correct(
    handle: &Handle,
    accrual: &str,
    days: i64,
    reason: &str,
    by: &str,
) -> Result<CorrectionRow> {
    let id = accrual.trim().trim_start_matches("leave_accrual:");
    let grant = get(handle, id)
        .await?
        .ok_or_else(|| AppError::not_found("attendance.no_such_accrual").on_field("id"))?;
    if correction(handle, id).await?.is_some() {
        return Err(AppError::new("attendance.accrual_corrected_already").on_field("id"));
    }
    if !(0..=366).contains(&days) {
        return Err(AppError::new("attendance.bad_correction_days").on_field("days"));
    }
    let reason = reason.trim();
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(AppError::new("attendance.correction_reason_needed").on_field("reason"));
    }
    if days == grant.days {
        return Err(AppError::new("attendance.accrual_no_change").on_field("days"));
    }
    let anniversary = NaiveDate::parse_from_str(&grant.anniversary, "%Y-%m-%d")
        .map_err(|_| AppError::internal("attendance.bad_employee_date"))?;
    let delta = (days - grant.days).to_string();
    handle
        .guarded(
            "LET $grant = type::record('leave_accrual', [$person, $anniversary]);
             IF record::exists(type::record('leave_accrual_correction', [$grant])) {
                 THROW '{\"code\":\"attendance.accrual_corrected_already\",\"field\":\"id\"}'
             };
             CREATE type::record('leave_accrual_correction', [$grant]) SET
                 accrual = $grant, from_days = $from_days,
                 days = $days, reason = $reason, corrected_by = type::record('app_user', $by);
             UPSERT type::record('leave_allocation', [$person, 'annual', $year]) SET
                 person = type::record('app_user', $person), leave_type = 'annual', year = $year,
                 days = (days ?? 0dec) + <decimal>$delta,
                 note = IF note = NONE THEN 'attendance.annual_accrual' ELSE note END,
                 version = (version ?? 0) + 1;
             UPSERT type::record('leave_balance', [$person, $year]) SET
                 person = type::record('app_user', $person), year = $year,
                 manual = IF days = NONE THEN false ELSE manual END,
                 days = (days ?? 0dec) + <decimal>$delta;",
        )
        .bind("from_days", grant.days)
        .bind("days", days)
        .bind("reason", reason)
        .bind("by", by)
        .bind("person", &grant.person)
        .bind("anniversary", &grant.anniversary)
        .bind("year", anniversary.year())
        .bind("delta", delta)
        .run()
        .await?;
    correction(handle, id)
        .await?
        .ok_or_else(|| AppError::internal("attendance.accrual_correction_not_written"))
}
