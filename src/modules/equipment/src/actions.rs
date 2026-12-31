//! What a caller may do with an instrument, the work done on it, and its plans.

use chrono::NaiveDate;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

mod doors;
mod maintenance;
mod plans;
mod register;
mod stages;

pub(crate) use doors::COMPANY;
pub use doors::{SUBJECTS, definitions, seed_plan_due_soon};
pub use maintenance::{create_request, move_request, request, requests, update_request};
pub use plans::{
    create_plan, plan, plans, raise_due_requests, raise_one, set_plan_archived, update_plan,
};
pub use register::{create, get, list, set_archived, update};
pub use stages::{
    add_stage, seed_stages, set_stage_archived, stage_definitions, stage_label, stages,
    update_stage,
};

/// What a meter counts (spec 034); none is no meter.
fn meter_unit(given: Option<String>) -> Result<Option<String>> {
    match tidy(given) {
        None => Ok(None),
        Some(unit)
            if ["hours", "cycles", "km", "kwh", "gas_m3", "water_m3"].contains(&unit.as_str()) =>
        {
            Ok(Some(unit))
        }
        Some(unit) => Err(AppError::new("equipment.unknown_meter_unit")
            .with("unit", unit)
            .on_field("meterUnit")),
    }
}

/// A meter interval as the query takes it: text it casts, or none.
fn meter_interval(given: Option<rust_decimal::Decimal>) -> Result<Option<String>> {
    match given {
        None => Ok(None),
        Some(n) if n > rust_decimal::Decimal::ZERO => Ok(Some(n.to_string())),
        Some(_) => {
            Err(AppError::new("equipment.meter_interval_not_positive").on_field("intervalMeter"))
        }
    }
}

// ─────────────────────────────── days ────────────────────────────────

/// A day as a person means it: parsed, so 31 February is refused with a code,
/// and written back zero-padded.
fn day(text: &str, field: &'static str) -> Result<String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("equipment.not_a_day").on_field(field))
}

/// A day this many days after another.
fn days_after(day_text: &str, days: i64) -> Result<String> {
    let start = NaiveDate::parse_from_str(day_text, "%Y-%m-%d")
        .map_err(|_| AppError::internal("equipment.not_a_day"))?;
    start
        .checked_add_signed(chrono::TimeDelta::days(days))
        .map(|day| day.format("%Y-%m-%d").to_string())
        .ok_or_else(|| AppError::new("equipment.interval_not_positive").on_field("intervalDays"))
}

fn positive(days: i64) -> Result<i64> {
    if days > 0 {
        Ok(days)
    } else {
        Err(AppError::new("equipment.interval_not_positive").on_field("intervalDays"))
    }
}

/// The ids a guarded write touched: its last statement answers them.
async fn touched(committed: xlarge_platform::db::Guarded<'_>) -> Result<bool> {
    let mut committed = committed.run().await?;
    let ids: Vec<String> = committed.answer()?;
    Ok(!ids.is_empty())
}

// ─────────────────────────────── the seed ────────────────────────────

/// What a workspace starts with: the tree key two first parent changes race on.
///
/// This is the body `seed::once` runs, so it runs once per workspace ever. The
/// hourly run that raises due work used to be declared in here and is not
/// starting data; it is in `seed` in `src/lib.rs`, outside the once, where it
/// is re-applied. `no_module_declares_a_job_inside_its_seed` is what keeps it
/// there.
pub async fn seed(handle: &Handle) -> Result<usize> {
    let company_id = company::write_company(handle, None)?;
    let tree = if company_id == "the" {
        "only".to_string()
    } else {
        company_id.clone()
    };
    handle
        .guarded(
            "UPSERT type::record('equipment_tree', $tree)
                 SET company = type::record('company', $company), at = time::now()",
        )
        .bind("tree", tree)
        .bind("company", company_id)
        .run()
        .await?;
    Ok(1 + seed_stages(handle).await?)
}

// ─────────────────────────────── the doors ───────────────────────────

fn answer<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

use xlarge_platform::registry::WriteCompany;
use xlarge_platform::wire::read;

pub const WRITE_COMPANIES: &[WriteCompany] = &[
    by_equipment("equipment.create_request"),
    by_equipment("equipment.create_plan"),
    // A part follows the asset it is part of; an asset of its own is new.
    WriteCompany {
        action: "equipment.create",
        fields: &["parent"],
        resolve: |ctx, input| {
            Box::pin(async move {
                match tidy(read(input["parent"].clone())?) {
                    Some(code) => register::equipment_company(ctx.handle(), &code, "parent")
                        .await
                        .map(Some),
                    None => Ok(None),
                }
            })
        },
    },
    WriteCompany {
        action: "equipment.report_fault",
        fields: &["equipment"],
        resolve: |ctx, input| {
            Box::pin(async move {
                match tidy(read(input["equipment"].clone())?) {
                    Some(code) => register::equipment_company(ctx.handle(), &code, "equipment")
                        .await
                        .map(Some),
                    None => Ok(None),
                }
            })
        },
    },
    WriteCompany {
        action: "equipment.book",
        fields: &["id", "equipment"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let id = crate::bookings::instrument(
                    ctx.handle(),
                    read(input["id"].clone())?,
                    read(input["equipment"].clone())?,
                )
                .await?;
                Ok(Some(get(ctx.handle(), &id).await?.company))
            })
        },
    },
    WriteCompany {
        action: "equipment.add_team_member",
        fields: &["team"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let team: String = read(input["team"].clone())?;
                Ok(Some(crate::teams::team(ctx.handle(), &team).await?.company))
            })
        },
    },
];

const fn by_equipment(action: &'static str) -> WriteCompany {
    WriteCompany {
        action,
        fields: &["equipment"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let code: String = read(input["equipment"].clone())?;
                register::equipment_company(ctx.handle(), &code, "equipment")
                    .await
                    .map(Some)
            })
        },
    }
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[
            ("equipment.archive_stage", "id", "maintenance_stage"),
            ("equipment.restore_stage", "id", "maintenance_stage"),
            ("equipment.update_stage", "id", "maintenance_stage"),
        ],
        current: &[
            "equipment.add_stage",
            "equipment.create_team",
            "equipment.raise_due_requests",
        ],
    };
