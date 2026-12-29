//! What a caller may do with an employee's card and with a position.

use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// A card, with every name read through its link at the moment of asking.
///
/// `record::id` refuses NONE, so every optional link is guarded before its id
/// is taken. A dot through an empty link is NONE, which is what an empty
/// column should read as.
const FIELDS: &str = "record::id(id) AS id, name, phone, \
     IF position = NONE THEN NONE ELSE position.code END AS position, \
     position.name AS position_name, position.collar AS position_collar, \
     IF department = NONE THEN NONE ELSE department.code END AS department, \
     department.name AS department_name, \
     IF manager = NONE THEN NONE ELSE record::id(manager) END AS manager, \
     manager.name AS manager_name, \
     IF heads = NONE THEN NONE ELSE heads.code END AS heads, heads.name AS heads_name, \
     hired_at, left_at, \
     IF workplace = NONE THEN NONE ELSE record::id(workplace) END AS workplace, \
     workplace.name AS workplace_name, \
     IF leaving_reason = NONE THEN NONE ELSE record::id(leaving_reason) END AS leaving_reason, \
     leaving_reason.name AS leaving_reason_name, \
     IF user = NONE THEN NONE ELSE record::id(user) END AS user, \
     user.email AS user_email, \
     record::id(created_by) AS created_by, fn::named(created_by) AS created_by_email, \
     archived, version, \
     { LET $card = id; (SELECT VALUE record::id(tag) FROM employee_tag_link WHERE employee = $card) } AS tags";

/// The directory's allow-list. Names, never ids or codes, and nothing else:
/// no dates, no account, and no column another module adds to this table.
const DIRECTORY_FIELDS: &str = "record::id(id) AS id, name, phone, \
     position.name AS position, department.name AS department, \
     manager.name AS manager, archived";

const POSITION_FIELDS: &str =
    "record::id(id) AS id, code, name, collar, sort_order, archived, version";

/// Every field of an employee that is somebody's personal data. On every
/// action of this module, so no action can forget it (`lib.rs` tests that).
pub const PERSONAL: &[&str] = &["phone"];

// ─────────────────────── lookups more than one part uses ──────────────

/// A position code, to the id of the row it names. Archived ones too: an old
/// card still names the position it was in.
async fn position_named(handle: &Handle, code: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM positions
             WHERE code = string::uppercase(string::trim($code)) LIMIT 1",
        )
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found.into_iter().next().ok_or_else(|| {
        AppError::new("employees.no_such_position")
            .with("code", code)
            .on_field("position")
    })
}

/// The row for this person on this exact day, if one was typed.
async fn hour_cost_on_day(
    handle: &Handle,
    employee: &str,
    valid_from: &str,
) -> Result<Option<HourCostRow>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, kurus, version FROM employee_hour_cost
             WHERE employee = type::record('employees', $employee)
               AND valid_from = $valid_from
             ORDER BY id LIMIT 1",
        )
        .bind(("employee", employee.to_string()))
        .bind(("valid_from", valid_from.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<HourCostRow> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

#[derive(Debug, serde::Deserialize, SurrealValue)]
struct HourCostRow {
    id: String,
    kurus: i64,
    version: i64,
}

mod cards;
mod doors;
mod hour_cost;
mod positions;
mod seed;

pub use cards::{
    create, directory, get, head_of, leave, link_user, list, name_head, rehire, unlinked_accounts,
    update,
};
pub(crate) use cards::{day, stale, touched};
pub use doors::{SUBJECTS, definitions};
pub(crate) use doors::{answer, author};
pub use hour_cost::{hour_cost, set_hour_cost};
pub use positions::{add_position, position, positions, set_position_archived, update_position};
pub use seed::{seed, seed_positions};

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "employees.add_contract",
            "employees.add_leaving_reason",
            "employees.add_position",
            "employees.add_resume",
            "employees.add_skill",
            "employees.add_skill_type",
            "employees.add_tag",
            "employees.add_workplace",
            "employees.create",
            "employees.link_user",
            "employees.set_hour_cost",
            "employees.set_position_skill",
            "employees.set_settings",
            "employees.set_skill",
            "employees.take_off_position_skill",
            "employees.take_off_resume",
            "employees.take_off_skill",
            "employees.update_skill",
        ],
    };
