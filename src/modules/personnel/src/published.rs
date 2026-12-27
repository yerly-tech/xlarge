//! What another module may ask of personnel without reading its private cards.

use serde::Deserialize;
use std::collections::HashMap;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

#[derive(Deserialize, SurrealValue)]
struct BirthDay {
    employee: String,
    birth_day: String,
}

/// Birth dates for annual-leave age bands. The dates are not copied by the caller.
pub async fn annual_leave_birth_days(
    handle: &Handle,
    employees: &[String],
) -> Result<HashMap<String, String>> {
    if employees.is_empty() {
        return Ok(HashMap::new());
    }
    let mut response = handle
        .conn()
        .query(
            "LET $cards = $employees.map(|$id| type::record('employees', $id));
             SELECT record::id(employee) AS employee, birth_day FROM personnel_card
             WHERE employee IN $cards
               AND birth_day != NONE",
        )
        .bind(("employees", employees.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<BirthDay> = response.take(1).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| (row.employee, row.birth_day))
        .collect())
}
