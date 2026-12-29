use chrono::NaiveDate;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Programme;

use super::gate::with_lock_status;
use super::{PROGRAMME_FIELDS, THROUGH_INSTRUMENT, THROUGH_PROGRAMME};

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
    let (mut overdue, mut due_soon) = (0u64, 0u64);
    for_each_active(handle, &on_day, |row| match row.status.as_str() {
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
    })
    .await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN {{
                 done: count(SELECT VALUE id FROM calibration_record
                     WHERE calibrated_on >= $from AND calibrated_on <= $to
                       AND {THROUGH_PROGRAMME}),
                 before: count(SELECT VALUE id FROM calibration_record
                     WHERE calibrated_on >= $before_from AND calibrated_on <= $before_to
                       AND {THROUGH_PROGRAMME}),
             }}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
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

/// What the lock says today of every instrument under control, counted by
/// its word (spec 038): the first screen's donut, in the order the list's
/// tones run from good to bad. A word nobody has is left out.
pub async fn figures(handle: &Handle, on_day: &str) -> Result<serde_json::Value> {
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
    for_each_active(handle, on_day, |row| {
        *counted.entry(row.status).or_default() += 1;
    })
    .await?;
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

async fn for_each_active(
    handle: &Handle,
    on_day: &str,
    mut visit: impl FnMut(Programme),
) -> Result<()> {
    const CHUNK: usize = 4_000;
    let mut after = None;
    let (open, companies) = company::bound(handle);
    loop {
        let cursor = if after.is_some() {
            "AND id > type::record('calibration', $after)"
        } else {
            ""
        };
        let mut response = handle
            .conn()
            .query(format!(
                "SELECT {PROGRAMME_FIELDS} FROM calibration
                 WHERE state = 'active' AND {THROUGH_INSTRUMENT} {cursor}
                 ORDER BY id LIMIT {CHUNK}"
            ))
            .bind(("after", after))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?;
        let mut rows: Vec<Programme> = response.take(0).map_err(AppError::from)?;
        let Some(last) = rows.last() else {
            return Ok(());
        };
        after = Some(last.id.clone());
        let finished = rows.len() < CHUNK;
        with_lock_status(handle, &mut rows, on_day).await?;
        for row in rows {
            visit(row);
        }
        if finished {
            return Ok(());
        }
    }
}
