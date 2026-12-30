//! Statutory annual-leave due runs and previewed catch-up (spec 205).
//! Attendance owns the calculation and durable write; employees and personnel own its facts.

use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use xlarge_module_attendance::published::{
    self, AccrualRow, CorrectionRow, Entitlement, Grant, GrantSource, GrantWrite, Service,
};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DueRun {
    #[serde(default)]
    pub person: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatchUpInput {
    pub person: String,
    pub first_anniversary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingInformation {
    pub person: String,
    pub employee: String,
    pub anniversary: Option<NaiveDate>,
    pub field: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunReport {
    pub granted: usize,
    pub already: usize,
    pub needs_information: Vec<MissingInformation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CatchUpState {
    WouldGrant,
    AlreadyGranted,
    NeedsBirthDate,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpRow {
    pub service: Service,
    pub state: CatchUpState,
    pub grant: Option<Grant>,
    pub anniversary: NaiveDate,
    pub completed_years: u32,
    pub base_days: u16,
    pub age_band: Option<String>,
    pub age_minimum_days: Option<u16>,
    pub days: Option<u16>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpPreview {
    pub person: String,
    pub employee: String,
    pub name: String,
    pub first_anniversary: String,
    pub items: Vec<CatchUpRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DueState {
    Due,
    NeedsHireDate,
    NeedsBirthDate,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DueRow {
    pub id: String,
    pub person: String,
    pub employee: String,
    pub name: String,
    pub state: DueState,
    pub anniversary: Option<NaiveDate>,
    pub completed_years: Option<u32>,
    pub base_days: Option<u16>,
    pub age_band: Option<String>,
    pub age_minimum_days: Option<u16>,
    pub days: Option<u16>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuePage {
    pub rows: Vec<DueRow>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnualPerson {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRow {
    #[serde(flatten)]
    pub grant: AccrualRow,
    pub effective_days: i64,
    pub corrected: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    pub rows: Vec<HistoryRow>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccrualDetail {
    #[serde(flatten)]
    pub grant: AccrualRow,
    pub effective_days: i64,
    pub correction: Option<CorrectionRow>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CatchUpKey {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CatchUpScreenInput {
    person: String,
    first_anniversary: String,
    #[serde(rename = "id")]
    _id: Option<String>,
}

impl From<CatchUpScreenInput> for CatchUpInput {
    fn from(input: CatchUpScreenInput) -> Self {
        Self {
            person: input.person,
            first_anniversary: input.first_anniversary,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CorrectionInput {
    pub id: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub days: i64,
    pub reason: String,
}

#[derive(Debug)]
struct Employment {
    employee: String,
    person: String,
    hire_date: Option<NaiveDate>,
    birth_date: Option<NaiveDate>,
}

async fn account(handle: &Handle, named: &str) -> Result<String> {
    let named = named.trim().trim_start_matches("app_user:");
    let found = if named.contains('@') {
        identity::get_user(handle, named).await
    } else {
        identity::get_by_id(handle, named).await
    };
    match found {
        Ok(user) if user.state != "deleted" => Ok(user.id),
        _ => Err(AppError::not_found("attendance.no_such_person")
            .with("person", named)
            .on_field("person")),
    }
}

fn parse_stored_day(text: &str, field: &str, person: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| {
        AppError::new("attendance.bad_employee_date")
            .with("person", person)
            .on_field(field)
    })
}

async fn employment(handle: &Handle, person: Option<&str>) -> Result<Vec<Employment>> {
    let named = match person {
        Some(person) => Some(account(handle, person).await?),
        None => None,
    };
    let mut rows = xlarge_module_employees::published::annual_leave_staff(handle).await?;
    if let Some(named) = &named {
        rows.retain(|row| &row.person == named);
        if rows.is_empty() {
            return Err(AppError::not_found("attendance.no_such_employee")
                .with("person", named)
                .on_field("person"));
        }
    }
    let ids: Vec<String> = rows.iter().map(|row| row.employee.clone()).collect();
    let mut birth_days = crate::published::annual_leave_birth_days(handle, &ids).await?;
    rows.into_iter()
        .map(|row| {
            let person = row.person;
            let hire_date = row
                .hired_at
                .as_deref()
                .map(|day| parse_stored_day(day, "hiredAt", &person))
                .transpose()?;
            let birth_date = birth_days
                .remove(&row.employee)
                .map(|day| parse_stored_day(&day, "birthDay", &person))
                .transpose()?;
            Ok(Employment {
                employee: row.employee,
                person,
                hire_date,
                birth_date,
            })
        })
        .collect()
}

async fn staff_names(handle: &Handle) -> Result<HashMap<String, String>> {
    let staff = xlarge_module_employees::published::annual_leave_staff(handle).await?;
    let ids: Vec<String> = staff.iter().map(|row| row.employee.clone()).collect();
    let names: HashMap<String, String> = xlarge_module_employees::published::cards(handle, &ids)
        .await?
        .into_iter()
        .map(|card| (card.id, card.name))
        .collect();
    Ok(staff
        .into_iter()
        .map(|row| {
            let name = names
                .get(&row.employee)
                .cloned()
                .unwrap_or_else(|| row.person.clone());
            (row.person, name)
        })
        .collect())
}

fn calculate(employment: &Employment, hire_date: NaiveDate, on: NaiveDate) -> Result<Entitlement> {
    published::entitlement(hire_date, employment.birth_date, on).map_err(|_| {
        AppError::internal("attendance.date_out_of_range").with("person", &employment.person)
    })
}

fn missing(
    employment: &Employment,
    anniversary: Option<NaiveDate>,
    field: &str,
) -> MissingInformation {
    MissingInformation {
        person: employment.person.clone(),
        employee: employment.employee.clone(),
        anniversary,
        field: field.into(),
    }
}

/// Grant today's due anniversaries. The system runs this daily; an admin may run it manually.
pub async fn run_due(ctx: &Ctx, input: DueRun) -> Result<RunReport> {
    let on = ctx.today().date;
    let source = if ctx.principal().is_system() {
        GrantSource::Daily
    } else {
        GrantSource::Manual
    };
    let by = (!ctx.principal().is_system()).then(|| ctx.actor().to_string());
    let mut report = RunReport::default();
    for person in employment(ctx.handle(), input.person.as_deref()).await? {
        let Some(hire_date) = person.hire_date else {
            report
                .needs_information
                .push(missing(&person, None, "hireDate"));
            continue;
        };
        match calculate(&person, hire_date, on)? {
            Entitlement::NotDue => {}
            Entitlement::NeedsBirthDate { service } => report.needs_information.push(missing(
                &person,
                Some(service.anniversary),
                "birthDate",
            )),
            Entitlement::Due { grant } => {
                match published::write_annual_leave(
                    ctx.handle(),
                    &person.person,
                    &grant,
                    source,
                    by.clone(),
                )
                .await?
                {
                    GrantWrite::Granted => report.granted += 1,
                    GrantWrite::Already => report.already += 1,
                }
            }
        }
    }
    Ok(report)
}

/// Employees who can have a catch-up preview: current, linked and with a hire date.
pub async fn annual_people(ctx: &Ctx, page: &Page) -> Result<Listing<AnnualPerson>> {
    let names = staff_names(ctx.handle()).await?;
    let searched = page.searched().map(str::to_lowercase);
    let rows = xlarge_module_employees::published::annual_leave_staff(ctx.handle())
        .await?
        .into_iter()
        .filter(|row| row.hired_at.is_some())
        .map(|row| AnnualPerson {
            name: names
                .get(&row.person)
                .cloned()
                .unwrap_or_else(|| row.person.clone()),
            id: row.person,
        })
        .filter(|row| {
            searched
                .as_ref()
                .is_none_or(|query| row.name.to_lowercase().contains(query))
        })
        .collect();
    Ok(Listing::of_all(rows, page))
}

/// List today's grants and missing information without writing anything.
pub async fn annual_due(ctx: &Ctx) -> Result<DuePage> {
    let staff = employment(ctx.handle(), None).await?;
    let names = staff_names(ctx.handle()).await?;
    let mut rows = Vec::new();
    for person in staff {
        let name = names
            .get(&person.person)
            .cloned()
            .unwrap_or_else(|| person.person.clone());
        let mut row = DueRow {
            id: person.person.clone(),
            person: person.person.clone(),
            employee: person.employee.clone(),
            name,
            state: DueState::NeedsHireDate,
            anniversary: None,
            completed_years: None,
            base_days: None,
            age_band: None,
            age_minimum_days: None,
            days: None,
        };
        let Some(hire_date) = person.hire_date else {
            rows.push(row);
            continue;
        };
        let calculated = calculate(&person, hire_date, ctx.today().date)?;
        let service = match calculated {
            Entitlement::NotDue => continue,
            Entitlement::NeedsBirthDate { service } => {
                row.state = DueState::NeedsBirthDate;
                service
            }
            Entitlement::Due { grant } => {
                if published::annual_leave_anniversaries(ctx.handle(), &person.person)
                    .await?
                    .contains(&grant.service.anniversary.format("%Y-%m-%d").to_string())
                {
                    continue;
                }
                row.state = DueState::Due;
                row.age_band = Some(grant.age_band.as_str().into());
                row.age_minimum_days = Some(grant.age_minimum_days);
                row.days = Some(grant.final_days);
                grant.service
            }
        };
        row.anniversary = Some(service.anniversary);
        row.completed_years = Some(service.completed_years);
        row.base_days = Some(service.base_days);
        rows.push(row);
    }
    Ok(DuePage { rows })
}

/// Show every selected missed anniversary before any catch-up is written.
pub async fn preview_catch_up(ctx: &Ctx, input: CatchUpInput) -> Result<CatchUpPreview> {
    let people = employment(ctx.handle(), Some(&input.person)).await?;
    let person = people
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("attendance.no_such_employee").on_field("person"))?;
    let hire_date = person.hire_date.ok_or_else(|| {
        AppError::new("attendance.hire_date_needed")
            .with("person", &person.person)
            .on_field("hiredAt")
    })?;
    let first =
        NaiveDate::parse_from_str(input.first_anniversary.trim(), "%Y-%m-%d").map_err(|_| {
            AppError::new("attendance.bad_first_anniversary").on_field("firstAnniversary")
        })?;
    let today = ctx.today().date;
    let completed_years = u32::try_from(first.year() - hire_date.year())
        .ok()
        .filter(|years| *years > 0)
        .ok_or_else(|| {
            AppError::new("attendance.bad_first_anniversary").on_field("firstAnniversary")
        })?;
    if first > today
        || published::anniversary(hire_date, completed_years).map_err(|_| {
            AppError::new("attendance.bad_first_anniversary").on_field("firstAnniversary")
        })? != first
    {
        return Err(AppError::new("attendance.bad_first_anniversary").on_field("firstAnniversary"));
    }
    let recorded = published::annual_leave_anniversaries(ctx.handle(), &person.person).await?;
    let mut items = Vec::new();
    let mut years = completed_years;
    loop {
        let anniversary = published::anniversary(hire_date, years)
            .map_err(|_| AppError::internal("attendance.date_out_of_range"))?;
        if anniversary > today {
            break;
        }
        let (service, grant) = match calculate(&person, hire_date, anniversary)? {
            Entitlement::NotDue => {
                years = years
                    .checked_add(1)
                    .ok_or_else(|| AppError::internal("attendance.date_out_of_range"))?;
                continue;
            }
            Entitlement::NeedsBirthDate { service } => (service, None),
            Entitlement::Due { grant } => (grant.service, Some(grant)),
        };
        let state = if recorded.contains(&anniversary.format("%Y-%m-%d").to_string()) {
            CatchUpState::AlreadyGranted
        } else if grant.is_some() {
            CatchUpState::WouldGrant
        } else {
            CatchUpState::NeedsBirthDate
        };
        items.push(CatchUpRow {
            anniversary: service.anniversary,
            completed_years: service.completed_years,
            base_days: service.base_days,
            age_band: grant.as_ref().map(|one| one.age_band.as_str().into()),
            age_minimum_days: grant.as_ref().map(|one| one.age_minimum_days),
            days: grant.as_ref().map(|one| one.final_days),
            service,
            state,
            grant,
        });
        years = years
            .checked_add(1)
            .ok_or_else(|| AppError::internal("attendance.date_out_of_range"))?;
    }
    let name = xlarge_module_employees::published::card(ctx.handle(), &person.employee)
        .await?
        .map(|card| card.name)
        .unwrap_or_else(|| person.person.clone());
    Ok(CatchUpPreview {
        person: person.person,
        employee: person.employee,
        name,
        first_anniversary: input.first_anniversary,
        items,
    })
}

/// Apply a previously previewable selection; each anniversary uses the due run's unique writer.
pub async fn catch_up(ctx: &Ctx, input: CatchUpInput) -> Result<RunReport> {
    let preview = preview_catch_up(ctx, input).await?;
    let by = (!ctx.principal().is_system()).then(|| ctx.actor().to_string());
    let mut report = RunReport::default();
    for row in preview.items {
        match row.state {
            CatchUpState::AlreadyGranted => report.already += 1,
            CatchUpState::NeedsBirthDate => {
                report.needs_information.push(MissingInformation {
                    person: preview.person.clone(),
                    employee: preview.employee.clone(),
                    anniversary: Some(row.service.anniversary),
                    field: "birthDate".into(),
                });
            }
            CatchUpState::WouldGrant => {
                let grant = row
                    .grant
                    .as_ref()
                    .ok_or_else(|| AppError::internal("attendance.accrual_preview_changed"))?;
                match published::write_annual_leave(
                    ctx.handle(),
                    &preview.person,
                    grant,
                    GrantSource::CatchUp,
                    by.clone(),
                )
                .await?
                {
                    GrantWrite::Granted => report.granted += 1,
                    GrantWrite::Already => report.already += 1,
                }
            }
        }
    }
    Ok(report)
}

/// Reopen exactly the catch-up preview selected on the due screen.
pub async fn catch_up_from_key(ctx: &Ctx, key: CatchUpKey) -> Result<CatchUpPreview> {
    let (person, first_anniversary) = key
        .id
        .rsplit_once(':')
        .ok_or_else(|| AppError::new("attendance.bad_first_anniversary").on_field("id"))?;
    preview_catch_up(
        ctx,
        CatchUpInput {
            person: person.into(),
            first_anniversary: first_anniversary.into(),
        },
    )
    .await
}

/// The HR history, with corrected totals but the original grants intact.
pub async fn annual_history(ctx: &Ctx, page: &Page) -> Result<HistoryPage> {
    let names = staff_names(ctx.handle()).await?;
    let rows = published::annual_leave_history(ctx.handle(), page, &names)
        .await?
        .into_iter()
        .map(|mut grant| {
            if let Some(name) = names.get(&grant.person) {
                grant.person_name = name.clone();
            }
            let corrected_days = grant.corrected_days;
            HistoryRow {
                effective_days: corrected_days.unwrap_or(grant.days),
                corrected: corrected_days.is_some(),
                grant,
            }
        })
        .collect();
    Ok(HistoryPage { rows })
}

/// One grant's calculation, author, source and append-only correction.
pub async fn annual_detail(ctx: &Ctx, id: &str) -> Result<AccrualDetail> {
    let mut grant = published::annual_leave_grant(ctx.handle(), id)
        .await?
        .ok_or_else(|| AppError::not_found("attendance.no_such_accrual").on_field("id"))?;
    if let Some(name) = staff_names(ctx.handle()).await?.get(&grant.person) {
        grant.person_name = name.clone();
    }
    let correction = published::annual_leave_correction(ctx.handle(), &grant.id).await?;
    let effective_days = grant.corrected_days.unwrap_or(grant.days);
    Ok(AccrualDetail {
        grant,
        effective_days,
        correction,
    })
}

/// Apply the admin's explained correction or withdrawal.
pub async fn correct_annual(ctx: &Ctx, input: CorrectionInput) -> Result<CorrectionRow> {
    published::correct_annual_leave(
        ctx.handle(),
        &input.id,
        input.days,
        &input.reason,
        ctx.actor(),
    )
    .await
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn preview_out(preview: &CatchUpPreview) -> Result<serde_json::Value> {
    let mut value = out(preview)?;
    value["next"] = serde_json::json!({
        "screen": "screen:personnel.annual_catch_up",
        "about": {
            "id": format!("{}:{}", preview.person, preview.first_anniversary),
        },
    });
    Ok(value)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "personnel.annual_people",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "List current employees with a hire date for annual-leave catch-up",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&annual_people(&ctx, &read::<Page>(input)?).await?) })
            },
        },
        ActionDef {
            name: "personnel.annual_due",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Show today's statutory annual-leave grants and missing information without writing",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&annual_due(&ctx).await?) }),
        },
        ActionDef {
            name: "personnel.accrue_annual",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Grant today's due statutory annual leave once per person and hire anniversary",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&run_due(&ctx, read::<DueRun>(input)?).await?) })
            },
        },
        ActionDef {
            name: "personnel.preview_annual_catch_up",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Preview missed statutory annual-leave grants from a stated hire anniversary",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    preview_out(&preview_catch_up(&ctx, read::<CatchUpInput>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.catch_up_annual",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Apply previewed missed statutory annual-leave grants without duplicating an anniversary",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&catch_up(&ctx, read::<CatchUpScreenInput>(input)?.into()).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.annual_catch_up",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Reopen one selected statutory annual-leave catch-up preview",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&catch_up_from_key(&ctx, read::<CatchUpKey>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "personnel.annual_history",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "List statutory annual-leave grants with their effective corrected days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&annual_history(&ctx, &read::<Page>(input)?).await?) })
            },
        },
        ActionDef {
            name: "personnel.annual_accrual",
            permission: "attendance.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Explain one statutory annual-leave grant, its author, source and correction",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let key = read::<CatchUpKey>(input)?;
                    out(&annual_detail(&ctx, &key.id).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.correct_annual",
            permission: "attendance.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Correct or withdraw a statutory annual-leave grant with a reason, retaining its history",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&correct_annual(&ctx, read(input)?).await?) })
            },
        },
    ]
}
