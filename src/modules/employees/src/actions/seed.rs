use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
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
/// first row. Sown once with the positions.
async fn seed_skills(handle: &Handle) -> Result<()> {
    // A second seeder can win either unique code. Link to the winning
    // type even when its id differs from the one we just offered.
    handle
        .guarded(
            "INSERT IGNORE INTO skill_type { id: type::record('skill_type', $type_id),
                 code: 'TECH', name: 'Technical' };
             LET $tech = (SELECT VALUE id FROM skill_type WHERE code = 'TECH' LIMIT 1)[0];
             INSERT IGNORE INTO skill { id: type::record('skill', $skill_id),
                 code: 'HPLC', name: 'HPLC operation', type: $tech, level: 3 };",
        )
        .bind("type_id", ids::new_id())
        .bind("skill_id", ids::new_id())
        .run()
        .await?;
    Ok(())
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
