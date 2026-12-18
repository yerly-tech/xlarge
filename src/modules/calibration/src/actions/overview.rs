use chrono::NaiveDate;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Programme;

use super::PROGRAMME_FIELDS;
use super::gate::with_lock_status;

/// What the lock says today of every instrument under control, counted by
/// its word (spec 038): the first screen's donut, in the order the list's
/// tones run from good to bad. A word nobody has is left out.
/// How far ahead the management overview looks for calibrations falling due
/// (spec 038): a month, the time it takes to book an outside laboratory.
pub const DUE_SOON_DAYS: i64 = 30;

/// Calibration on the management overview (spec 038): the instruments the
/// lock calls overdue today and those in date whose calibration falls due in
/// the next month, now; and the calibrations done in the period — readings
/// by the day they were calibrated — against the period of the same length
/// before.
pub async fn overview(
    handle: &Handle,
    today: NaiveDate,
    period: &xlarge_platform::clock::Period,
) -> Result<serde_json::Value> {
    use xlarge_platform::clock::Period;

    let on_day = today.to_string();
    let horizon = (today + chrono::Duration::days(DUE_SOON_DAYS)).to_string();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROGRAMME_FIELDS} FROM calibration WHERE state = 'active' ORDER BY id LIMIT 10000"
        ))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Programme> = response.take(0).map_err(AppError::from)?;
    with_lock_status(handle, &mut rows, &on_day).await?;
    let (mut overdue, mut due_soon) = (0u64, 0u64);
    for row in &rows {
        match row.status.as_str() {
            "overdue" => overdue += 1,
            "in_date"
                if row
                    .due_on
                    .as_deref()
                    .is_some_and(|due| due <= horizon.as_str()) =>
            {
                due_soon += 1;
            }
            _ => {}
        }
    }
    let mut response = handle
        .conn()
        .query(
            "RETURN {
                 done: count(SELECT VALUE id FROM calibration_record
                     WHERE calibrated_on >= $from AND calibrated_on <= $to),
                 before: count(SELECT VALUE id FROM calibration_record
                     WHERE calibrated_on >= $before_from AND calibrated_on <= $before_to),
             }",
        )
        .bind(("from", period.from.to_string()))
        .bind(("to", period.to.to_string()))
        .bind(("before_from", period.before_from.to_string()))
        .bind(("before_to", period.before_to.to_string()))
        .await
        .map_err(AppError::from)?;
    let counted: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let counted = counted.unwrap_or_default();
    let number = |key: &str| {
        counted
            .get(key)
            .and_then(|value| value.as_u64())
            .unwrap_or(0)
    };
    Ok(serde_json::json!({
        "overdue": overdue,
        "dueSoon": due_soon,
        "done": number("done"),
        "doneChange": Period::change(number("done"), number("before")),
    }))
}

pub async fn figures(handle: &Handle, on_day: &str) -> Result<serde_json::Value> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROGRAMME_FIELDS} FROM calibration WHERE state = 'active' ORDER BY id LIMIT 10000"
        ))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Programme> = response.take(0).map_err(AppError::from)?;
    with_lock_status(handle, &mut rows, on_day).await?;
    let order = [
        "in_date",
        "not_yet_valid",
        "missing",
        "overdue",
        "failed",
        "parent_not_usable",
        "no_such_equipment",
        "archived",
        "retired",
    ];
    let mut counted = std::collections::BTreeMap::<String, u64>::new();
    for row in &rows {
        *counted.entry(row.status.clone()).or_default() += 1;
    }
    let mut points: Vec<serde_json::Value> = order
        .iter()
        .filter_map(|word| {
            counted
                .remove(*word)
                .map(|count| serde_json::json!({ "label": word, "value": count }))
        })
        .collect();
    // A word the order does not name yet is still counted, last.
    points.extend(
        counted
            .into_iter()
            .map(|(word, count)| serde_json::json!({ "label": word, "value": count })),
    );
    Ok(serde_json::json!({ "byStatus": points }))
}
