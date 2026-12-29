use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{NewReading, Reading, Reissue};

use super::{READING_FIELDS, THROUGH_INSTRUMENT, THROUGH_PROGRAMME, day, due_after, instrument};

// ────────────────────────────── readings ─────────────────────────────

/// A reading, as a certificate gives it. It is kept whatever its day; it
/// becomes the reading in force only if it was calibrated no earlier than the
/// one in force. That decision is made inside the write, so a second reading
/// racing this one, or this one run again after a collision, decides again on
/// what is there — and every reading writes the programme's row, which is
/// where it meets a retirement (docs/invariants.md 804).
pub async fn record(
    handle: &Handle,
    by: &str,
    today: &str,
    input: NewReading,
) -> Result<serde_json::Value> {
    let found = instrument(handle, &input.equipment).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state, interval_days FROM calibration
             WHERE equipment = type::record('equipment', $id) AND {THROUGH_INSTRUMENT}"
        ))
        .bind(("id", found.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let programmes: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let Some(active) = programmes.iter().find(|p| p["state"] == "active") else {
        return Err(if programmes.is_empty() {
            AppError::new("calibration.not_enrolled")
                .with("code", &found.code)
                .on_field("equipment")
        } else {
            AppError::new("calibration.retired").on_field("equipment")
        });
    };
    let cal_id = active["id"].as_str().unwrap_or_default().to_string();
    let interval = active["interval_days"].as_i64().unwrap_or(0);
    let calibrated_on = day(&input.calibrated_on, "calibratedOn")?;
    let due_on = match tidy(input.due_on) {
        Some(text) => day(&text, "dueOn")?,
        None => due_after(&calibrated_on, interval)?,
    };
    let outcome = input.outcome;
    let certificate_no = tidy(input.certificate_no);
    let note = tidy(input.note);
    let mut committed = handle
        .guarded(
            "LET $cal = type::record('calibration', $cal_id);
             LET $new = (CREATE calibration_record SET
                 calibration = $cal, calibrated_on = $calibrated_on, due_on = $due_on,
                 outcome = $outcome, certificate_no = $certificate_no ?? NONE,
                 note = $note ?? NONE, recorded_on = $today,
                 created_by = type::record('app_user', $by)
                 RETURN VALUE id)[0];
             LET $p = (SELECT current FROM calibration WHERE id = $cal)[0];
             LET $in_force = IF $p.current = NONE THEN NONE
                 ELSE (SELECT VALUE calibrated_on FROM calibration_record WHERE id = $p.current)[0]
                 END;
             LET $newer = $in_force = NONE OR $calibrated_on >= $in_force;
             UPDATE calibration SET current = IF $newer THEN $new ELSE current END,
                 version = version + 1 WHERE id = $cal;
             RETURN { record: record::id($new), current: $newer };",
        )
        .bind("cal_id", &cal_id)
        .bind("calibrated_on", &calibrated_on)
        .bind("due_on", &due_on)
        .bind("outcome", &outcome)
        .bind("certificate_no", &certificate_no)
        .bind("note", &note)
        .bind("today", today)
        .bind("by", by)
        .run()
        .await?;
    let answer: Option<Recorded> = committed.answer()?;
    let answer = answer.ok_or_else(|| AppError::internal("calibration.not_recorded"))?;
    // What was recorded, said back in the words it was given, and whether it
    // is now the reading in force.
    Ok(serde_json::json!({
        "id": answer.record,
        "calibration": cal_id,
        "record": answer.record,
        "current": answer.current,
        "equipment": found.code,
        "calibratedOn": calibrated_on,
        "dueOn": due_on,
        "outcome": outcome,
        "certificateNo": certificate_no,
        "note": note,
    }))
}

/// What recording a reading did: the reading, and whether it is now the one in
/// force.
#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct Recorded {
    record: String,
    current: bool,
}

/// One reading. Another company's is not found, as one that is not there.
pub async fn reading(handle: &Handle, id: &str) -> Result<Reading> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {READING_FIELDS} FROM type::record('calibration_record', $id)
             WHERE {THROUGH_PROGRAMME}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Reading> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("calibration.record_not_found").with("id", id))
}

/// A corrected certificate. The reading it corrects stays as it was issued;
/// the correction is the next revision, names it, and says why. It takes the
/// old one's place as the reading in force only if the old one was in force —
/// decided inside the write, so a new reading that landed meanwhile keeps its
/// place.
pub async fn reissue(handle: &Handle, by: &str, today: &str, input: Reissue) -> Result<Reading> {
    let old = reading(handle, &input.record).await?;
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("calibration.reason_required").on_field("reason"))?;
    let calibrated_on = match tidy(input.calibrated_on) {
        Some(text) => day(&text, "calibratedOn")?,
        None => old.calibrated_on.clone(),
    };
    let due_on = match tidy(input.due_on) {
        Some(text) => day(&text, "dueOn")?,
        None => old.due_on.clone(),
    };
    let id = ids::new_id();
    handle
        .guarded(
            "LET $old = type::record('calibration_record', $old_id);
             LET $cal = type::record('calibration', $cal_id);
             CREATE type::record('calibration_record', $id) SET
                 calibration = $cal, calibrated_on = $calibrated_on, due_on = $due_on,
                 outcome = $outcome, certificate_no = $certificate_no ?? NONE,
                 note = $note ?? NONE, recorded_on = $today, revision = $revision,
                 revises = $old, reason = $reason,
                 created_by = type::record('app_user', $by);
             LET $p = (SELECT current FROM calibration WHERE id = $cal)[0];
             UPDATE calibration
                 SET current = IF $p.current = $old THEN type::record('calibration_record', $id)
                               ELSE current END,
                     version = version + 1
                 WHERE id = $cal;",
        )
        .bind("old_id", &old.id)
        .bind("cal_id", &old.calibration)
        .bind("id", &id)
        .bind("calibrated_on", &calibrated_on)
        .bind("due_on", &due_on)
        .bind("outcome", input.outcome.unwrap_or(old.outcome.clone()))
        .bind(
            "certificate_no",
            tidy(input.certificate_no).or(old.certificate_no.clone()),
        )
        .bind("note", tidy(input.note).or(old.note.clone()))
        .bind("today", today)
        .bind("revision", old.revision + 1)
        .bind("reason", reason)
        .bind("by", by)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::new("calibration.already_reissued").on_field("record")
            } else {
                err
            }
        })?;
    reading(handle, &id).await
}

/// A programme's readings, revisions included, newest first.
pub async fn readings(handle: &Handle, page: Page, calibration: &str) -> Result<Listing<Reading>> {
    let mut binds = vec![(
        "calibration",
        serde_json::Value::String(calibration.to_string()),
    )];
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read_editor(
        handle,
        Source {
            table: "calibration_record",
            fields: READING_FIELDS,
            order_by: "created_at",
            sort_key: SortKey::Time,
            newest_first: true,
            filter: &[
                "calibration = type::record('calibration', $calibration)",
                THROUGH_PROGRAMME,
            ],
        },
        &page,
        binds,
        |row: &Reading| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()),
    )
    .await
}
