use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::NewPosition;

use super::*;

// ─────────────────────────────── the seed ────────────────────────────

/// The positions a laboratory and production workspace starts with, in
/// English like every other seed; a workspace renames or archives what it
/// does not want.
const DEFAULT_POSITIONS: [(&str, &str, &str, i64); 13] = [
    ("GENERAL_MANAGER", "General Manager", "white", 10),
    ("LAB_MANAGER", "Laboratory Manager", "white", 20),
    ("QUALITY_MANAGER", "Quality Manager", "white", 30),
    ("PRODUCTION_MANAGER", "Production Manager", "white", 40),
    ("ENGINEER", "Engineer", "white", 50),
    ("ANALYST", "Analyst", "white", 60),
    ("LAB_TECHNICIAN", "Laboratory Technician", "white", 70),
    ("SAMPLE_RECEPTION", "Sample Reception", "white", 80),
    ("PRODUCTION_OPERATOR", "Production Operator", "blue", 90),
    (
        "MAINTENANCE_TECHNICIAN",
        "Maintenance Technician",
        "blue",
        100,
    ),
    ("WAREHOUSE_CLERK", "Warehouse Clerk", "blue", 110),
    ("ACCOUNTANT", "Accountant", "white", 120),
    ("SUPPORT_STAFF", "Support Staff", "blue", 130),
];

/// What a workspace starts with: the reporting-line key, and each default
/// position whose code is not taken yet.
///
/// Idempotent position by position, because `seed::once` lets two first grants
/// both run this (seed.rs). A code already there is skipped, and a write that
/// loses to a concurrent seeder — whatever it is called when it loses — is
/// looked up again and counted as there if it is.
pub async fn seed(handle: &Handle) -> Result<usize> {
    handle
        .guarded(
            "UPSERT employees_reporting_line:only SET at = time::now();
             UPSERT employment_contract_lock:only SET at = time::now();",
        )
        .run()
        .await?;
    seed_skills(handle).await?;
    crate::contracts::seed(handle).await?;
    seed_positions(handle).await
}

/// One skill type and one skill, so the catalogue and the card's form have a
/// first row. Sown once with the positions. Two servers may sow at once: the
/// one whose write the code's unique index refuses takes the other's row.
async fn seed_skills(handle: &Handle) -> Result<()> {
    let type_id = match type_coded(handle, "TECH").await? {
        Some(id) => id,
        None => {
            let id = ids::new_id();
            let made = handle
                .guarded(
                    "CREATE type::record('skill_type', $id) SET
                         code = 'TECH', name = 'Technical';",
                )
                .bind("id", &id)
                .run()
                .await;
            match made {
                Ok(_) => id,
                Err(refusal) => type_coded(handle, "TECH").await?.ok_or(refusal)?,
            }
        }
    };
    if skill_coded(handle, "HPLC").await?.is_some() {
        return Ok(());
    }
    let made = handle
        .guarded(
            "CREATE type::record('skill', $id) SET
                 code = 'HPLC', name = 'HPLC operation',
                 type = type::record('skill_type', $type_id), level = 3;",
        )
        .bind("id", ids::new_id())
        .bind("type_id", &type_id)
        .run()
        .await;
    if let Err(refusal) = made
        && skill_coded(handle, "HPLC").await?.is_none()
    {
        return Err(refusal);
    }
    Ok(())
}

/// The row of `skill_type` that carries this code.
async fn type_coded(handle: &Handle, code: &str) -> Result<Option<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM skill_type WHERE code = $code LIMIT 1")
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The row of `skill` that carries this code.
async fn skill_coded(handle: &Handle, code: &str) -> Result<Option<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM skill WHERE code = $code LIMIT 1")
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

pub async fn seed_positions(handle: &Handle) -> Result<usize> {
    let mut added = 0;
    for (code, name, collar, sort_order) in DEFAULT_POSITIONS {
        if position_named(handle, code).await.is_ok() {
            continue;
        }
        let made = add_position(
            handle,
            NewPosition {
                code: code.to_string(),
                name: name.to_string(),
                collar: collar.to_string(),
                sort_order: Some(sort_order),
            },
        )
        .await;
        match made {
            Ok(_) => added += 1,
            Err(refusal) => {
                if position_named(handle, code).await.is_err() {
                    return Err(refusal);
                }
            }
        }
    }
    Ok(added)
}
