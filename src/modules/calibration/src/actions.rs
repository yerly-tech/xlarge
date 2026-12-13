//! What a caller may do with calibration: ask the gate, put an instrument
//! under control, record a reading, correct one, and retire a programme.

use std::collections::HashMap;

use chrono::NaiveDate;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::tidy;

use crate::model::{
    At, ById, Change, Filter, LockAsked, NewProgramme, NewReading, Programme, Reading, ReadingsOf,
    Reissue, Usable,
};
use crate::published::{self, Lock};

const PROGRAMME_FIELDS: &str = "record::id(id) AS id, equipment.code AS equipment, \
     equipment.name AS equipment_name, interval_days, state, note, \
     IF current = NONE THEN NONE ELSE record::id(current) END AS record, \
     current.outcome AS outcome, current.calibrated_on AS calibrated_on, \
     current.due_on AS due_on, '' AS status, created_at, version";

const READING_FIELDS: &str = "record::id(id) AS id, record::id(calibration) AS calibration, \
     calibrated_on, due_on, outcome, certificate_no, note, recorded_on, revision, \
     IF revises = NONE THEN NONE ELSE record::id(revises) END AS revises, reason, created_at";

/// The instruments that may be used for a measurement today: in the register,
/// under an active programme, with a passing reading in force that has started
/// and has not run out. What a result's instrument picker offers, so a person
/// is not shown an instrument the lock would refuse.
///
/// A list, and not the lock: an instrument whose parent is out of calibration
/// is still offered here, and refused at entry, where `lock_status` walks the
/// whole tree. The picker saves a person a refusal; the lock is the rule.
pub async fn usable(handle: &Handle, page: Page, on_day: &str) -> Result<Listing<Usable>> {
    let mut filter = vec![
        "state = 'active'",
        "equipment.archived = false",
        "current.outcome = 'pass'",
        "current.calibrated_on <= $today",
        "current.due_on >= $today",
    ];
    // A picker over this list can be typed into (`docs/module-contract.md`):
    // by the instrument's code or its name.
    if page.searched().is_some() {
        filter.push(
            "(fn::fold_key(equipment.code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(equipment.name) CONTAINS fn::fold_key($query))",
        );
    }
    let mut binds = vec![("today", on_day.to_string().into())];
    binds.extend(page.query_binds());
    xlarge_platform::page::read(
        handle,
        Source {
            table: "calibration",
            fields: "record::id(equipment) AS id, equipment.code AS code, \
                     equipment.name AS name, current.due_on AS due_on, created_at",
            order_by: "created_at",
            sort_key: SortKey::Time,
            newest_first: true,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Usable| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()),
    )
    .await
}

// ─────────────────────────────── days ────────────────────────────────

fn day(text: &str, field: &'static str) -> Result<String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("calibration.not_a_day").on_field(field))
}

/// The calibration day plus the programme's interval (docs/invariants.md 792).
fn due_after(calibrated_on: &str, interval_days: i64) -> Result<String> {
    let start = NaiveDate::parse_from_str(calibrated_on, "%Y-%m-%d")
        .map_err(|_| AppError::new("calibration.not_a_day").on_field("calibratedOn"))?;
    start
        .checked_add_signed(chrono::TimeDelta::days(interval_days))
        .map(|day| day.format("%Y-%m-%d").to_string())
        .ok_or_else(|| AppError::new("calibration.interval_not_positive").on_field("intervalDays"))
}

fn positive(days: i64) -> Result<i64> {
    if days > 0 {
        Ok(days)
    } else {
        Err(AppError::new("calibration.interval_not_positive").on_field("intervalDays"))
    }
}

async fn touched(committed: xlarge_platform::db::Guarded<'_>) -> Result<bool> {
    let mut committed = committed.run().await?;
    let ids: Vec<String> = committed.answer()?;
    Ok(!ids.is_empty())
}

/// The instrument a code names, through equipment's published door.
async fn instrument(
    handle: &Handle,
    code: &str,
) -> Result<xlarge_module_equipment::published::EquipmentRef> {
    xlarge_module_equipment::published::by_code(handle, code)
        .await?
        .ok_or_else(|| {
            AppError::new("calibration.no_such_equipment")
                .with("code", code)
                .on_field("equipment")
        })
}

// ─────────────────────────────── the gate ────────────────────────────

/// The gate, by the code on the instrument, on a day (the workspace's unless
/// asked about another).
pub async fn lock_status(handle: &Handle, code: &str, on_day: &str) -> Result<Lock> {
    match xlarge_module_equipment::published::by_code(handle, code).await? {
        Some(found) => published::lock_status(handle, &found.id, on_day).await,
        None => Ok(published::judge(None, on_day)),
    }
}

/// The lock's judgement, including an enrolled ancestor, for these programmes.
async fn with_lock_status(handle: &Handle, rows: &mut [Programme], on_day: &str) -> Result<()> {
    let codes = rows
        .iter()
        .map(|row| row.equipment.clone())
        .collect::<Vec<_>>();
    let instruments = xlarge_module_equipment::published::by_codes(handle, &codes)
        .await?
        .into_iter()
        .map(|found| (found.code.clone(), found))
        .collect::<HashMap<_, _>>();
    for row in rows {
        let Some(found) = instruments.get(&row.equipment) else {
            row.status = status_word(&published::judge(None, on_day));
            continue;
        };
        row.status = if found.parent.is_some() {
            status_word(&published::lock_status(handle, &found.id, on_day).await?)
        } else {
            status_of(row, found.archived, on_day)
        };
    }
    Ok(())
}

/// What the list says about a programme today: the lock's own judgement, in
/// one word.
fn status_of(row: &Programme, archived: bool, on_day: &str) -> String {
    let instrument = published::Instrument {
        archived,
        programmes: vec![published::Programme {
            id: row.id.clone(),
            state: row.state.clone(),
            record: row.record.clone(),
            revision: None,
            outcome: row.outcome.clone(),
            calibrated_on: row.calibrated_on.clone(),
            due_on: row.due_on.clone(),
        }],
    };
    status_word(&published::judge(Some(&instrument), on_day))
}

/// The lock's answer as the one word the list shows, which the screen reads
/// out of the dictionary under `calibration.status.` — every word this can
/// give has text in both languages (`every_status_the_list_can_show_has_words`).
pub fn status_word(lock: &Lock) -> String {
    published::word(lock)
}

// ───────────────────────────── programmes ────────────────────────────

pub async fn enrol(handle: &Handle, by: &str, input: NewProgramme) -> Result<Programme> {
    let found = instrument(handle, &input.equipment).await?;
    if found.archived {
        return Err(AppError::new("calibration.instrument_archived").on_field("equipment"));
    }
    let interval = positive(input.interval_days)?;
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('calibration', $id) SET
                 equipment = type::record('equipment', $equipment),
                 interval_days = $interval, note = $note ?? NONE,
                 state = 'active', created_by = type::record('app_user', $by)",
        )
        .bind("id", &id)
        .bind("equipment", &found.id)
        .bind("interval", interval)
        .bind("note", tidy(input.note))
        .bind("by", by)
        .run()
        .await
        .map_err(|err| {
            if err.code == "db.duplicate" {
                AppError::new("calibration.already_enrolled")
                    .with("code", &found.code)
                    .on_field("equipment")
            } else {
                err
            }
        })?;
    get(handle, &id)
        .await
        .map_err(|_| AppError::internal("calibration.not_created"))
}

pub async fn get(handle: &Handle, id: &str) -> Result<Programme> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROGRAMME_FIELDS} FROM type::record('calibration', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Programme> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("calibration.not_found").with("id", id))
}

pub async fn update(handle: &Handle, change: Change) -> Result<Programme> {
    let interval = change.interval_days.map(positive).transpose()?;
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('calibration', $id) SET
                     interval_days = IF $set_interval THEN $interval ELSE interval_days END,
                     note = IF $set_note THEN $note ?? NONE ELSE note END,
                     version = version + 1
                 WHERE version = $version
                 RETURN VALUE record::id(id)",
            )
            .bind("id", &change.id)
            .bind("version", change.version)
            .bind("set_interval", interval.is_some())
            .bind("interval", interval.unwrap_or(1))
            .bind("set_note", change.note.is_some())
            .bind("note", tidy(change.note.flatten())),
    )
    .await?;
    if !wrote {
        return Err(stale_or_gone(handle, &change.id).await);
    }
    get(handle, &change.id).await
}

/// Retire a programme, for good. The instrument then answers `retired`, never
/// "not configured": an instrument once under control stays accountable.
pub async fn retire(handle: &Handle, at: At) -> Result<Programme> {
    let wrote = touched(
        handle
            .guarded(
                "UPDATE type::record('calibration', $id)
                     SET state = 'retired', version = version + 1
                     WHERE version = $version AND state = 'active'
                     RETURN VALUE record::id(id)",
            )
            .bind("id", &at.id)
            .bind("version", at.version),
    )
    .await?;
    if !wrote {
        let now = get(handle, &at.id).await?;
        if now.state == "retired" {
            return Err(AppError::new("calibration.already_retired").with("id", &at.id));
        }
        return Err(stale(&at.id));
    }
    get(handle, &at.id).await
}

async fn stale_or_gone(handle: &Handle, id: &str) -> AppError {
    match get(handle, id).await {
        Ok(_) => stale(id),
        Err(err) => err,
    }
}

fn stale(id: &str) -> AppError {
    AppError::new("calibration.stale")
        .with("id", id)
        .on_field("version")
}

/// The programmes, newest first, each with what the lock says of it today.
pub async fn list(
    handle: &Handle,
    page: Page,
    include_retired: bool,
    on_day: &str,
) -> Result<Listing<Programme>> {
    let filter: &[&str] = if include_retired {
        &[]
    } else {
        &["state = 'active'"]
    };
    let mut listing = xlarge_platform::page::read(
        handle,
        Source {
            table: "calibration",
            fields: PROGRAMME_FIELDS,
            order_by: "created_at",
            sort_key: SortKey::Time,
            newest_first: true,
            filter,
        },
        &page,
        vec![],
        |row: &Programme| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()),
    )
    .await?;
    // One read of the instruments on this page; only a row with a parent then
    // asks the lock to walk its ancestors.
    with_lock_status(handle, &mut listing.rows, on_day).await?;
    Ok(listing)
}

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
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, interval_days FROM calibration
             WHERE equipment = type::record('equipment', $id)",
        )
        .bind(("id", found.id.clone()))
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

pub async fn reading(handle: &Handle, id: &str) -> Result<Reading> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {READING_FIELDS} FROM type::record('calibration_record', $id)"
        ))
        .bind(("id", id.to_string()))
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
    xlarge_platform::page::read(
        handle,
        Source {
            table: "calibration_record",
            fields: READING_FIELDS,
            order_by: "created_at",
            sort_key: SortKey::Time,
            newest_first: true,
            filter: &["calibration = type::record('calibration', $calibration)"],
        },
        &page,
        vec![(
            "calibration",
            serde_json::Value::String(calibration.to_string()),
        )],
        |row: &Reading| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()),
    )
    .await
}

// ─────────────────────────────── the seed ────────────────────────────

/// What a workspace starts with: the alert that a reading in force has run
/// past its due day, once per reading, for the managers. The bell announces
/// the rule; the lock is what enforces it.
pub async fn seed(handle: &Handle) -> Result<usize> {
    xlarge_platform::notify::put_rule(
        handle,
        xlarge_platform::notify::NewRule {
            key: "calibration.overdue".into(),
            name: "Calibration overdue".into(),
            query: "SELECT record::id(current) AS id, equipment.code AS equipment, \
                    current.due_on AS dueOn FROM calibration \
                    WHERE state = 'active' AND current != NONE \
                    AND current.outcome = 'pass' AND current.due_on < $today"
                .into(),
            code: "calibration.alert.overdue".into(),
            level: Some(xlarge_platform::notify::Level::Warning),
            role: Some(xlarge_platform::identity::Role::Manager),
            link: Some("screen:calibration.list".into()),
        },
    )
    .await?;
    Ok(1)
}

/// The warning a week before a reading in force runs out, so the instrument is
/// calibrated before the lock stops the bench — once per reading, for the
/// managers.
pub async fn seed_due_soon(handle: &Handle) -> Result<usize> {
    xlarge_platform::notify::ensure_rule(
        handle,
        xlarge_platform::notify::NewRule {
            key: "calibration.due_soon".into(),
            name: "Calibration due within a week".into(),
            query: "SELECT record::id(current) AS id, equipment.code AS equipment, \
                    current.due_on AS dueOn FROM calibration \
                    WHERE state = 'active' AND current != NONE \
                    AND current.outcome = 'pass' AND current.due_on >= $today \
                    AND current.due_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 7d, '%Y-%m-%d')"
                .into(),
            code: "calibration.alert.due_soon".into(),
            level: Some(xlarge_platform::notify::Level::Info),
            role: Some(xlarge_platform::identity::Role::Manager),
            link: Some("screen:calibration.due".into()),
        },
    )
    .await?;
    Ok(1)
}

/// What is due: every instrument in the programme whose reading runs out
/// within `days` of `on_day`, or already has, soonest first.
pub async fn due(
    handle: &Handle,
    on_day: &str,
    days: u64,
    page: Page,
) -> Result<Listing<Programme>> {
    let until = chrono::NaiveDate::parse_from_str(on_day, "%Y-%m-%d")
        .ok()
        .and_then(|day| day.checked_add_days(chrono::Days::new(days)))
        .map_or_else(|| on_day.to_string(), |day| day.to_string());
    let cursor = page.cursor.as_deref().map(Cursor::decode).transpose()?;
    if let Some(at) = &cursor {
        let valid = at
            .sort
            .as_deref()
            .is_some_and(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok())
            && !at.id.is_empty();
        if !valid {
            return Err(AppError::new("page.bad_cursor").on_field("cursor"));
        }
    }
    let mut response = if cursor.is_some() {
        handle
            .conn()
            .query(format!(
                "SELECT {PROGRAMME_FIELDS} FROM calibration
                 WHERE state = 'active' AND current != NONE AND current.due_on <= $until
                 AND (current.due_on > $after OR (current.due_on = $after AND id > type::record('calibration', $after_id)))
                 ORDER BY due_on ASC, id ASC LIMIT $probe"
            ))
            .bind(("until", until))
            .bind(("after", cursor.as_ref().and_then(|at| at.sort.clone())))
            .bind(("after_id", cursor.as_ref().map(|at| at.id.clone())))
            .bind(("probe", page.probe()))
            .await
    } else {
        handle
            .conn()
            .query(format!(
                "SELECT {PROGRAMME_FIELDS} FROM calibration
                 WHERE state = 'active' AND current != NONE AND current.due_on <= $until
                 ORDER BY due_on ASC, id ASC LIMIT $probe"
            ))
            .bind(("until", until))
            .bind(("after", None::<String>))
            .bind(("after_id", None::<String>))
            .bind(("probe", page.probe()))
            .await
    }
    .map_err(AppError::from)?;
    let rows: Vec<Programme> = response.take(0).map_err(AppError::from)?;
    let mut listing = Listing::from_probe(rows, &page, |row: &Programme| match &row.due_on {
        Some(due_on) => Cursor::at(due_on.clone(), row.id.clone()),
        None => Cursor::absent(row.id.clone()),
    });
    with_lock_status(handle, &mut listing.rows, on_day).await?;
    Ok(listing)
}

// ─────────────────────────────── the doors ───────────────────────────

fn answer<T: serde::Serialize>(value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// What each of this module's writes is about, for the chain (spec 008): the
/// kind of record, and the field its id is in. A record's history is the
/// chain's entries about it, so a write left out here is recorded but not
/// findable from its record. A reading's answer names the programme.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "calibration.enrol",
        kind: "calibration",
        id: "id",
    },
    SubjectDef {
        action: "calibration.record",
        kind: "calibration",
        id: "calibration",
    },
    SubjectDef {
        action: "calibration.reissue",
        kind: "calibration",
        id: "calibration",
    },
    SubjectDef {
        action: "calibration.retire",
        kind: "calibration",
        id: "id",
    },
];

/// The instruments whose calibration falls due between two days, for the
/// month (spec 111): opening the instrument's own screen.
async fn due_on_the_month(
    ctx: &xlarge_platform::context::Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(equipment) AS id, current.due_on AS day,
                    string::concat(equipment.code, ' ', equipment.name) AS title,
                    'screen:equipment.item' AS screen,
                    IF current.due_on < $today THEN 'danger' ELSE 'warning' END AS tone
                 FROM calibration
                 WHERE state = 'active' AND current != NONE AND equipment != NONE
                   AND current.due_on >= $from AND current.due_on <= $to
                 ORDER BY day",
        )
        .bind(("from", range.from))
        .bind(("to", range.to))
        .bind(("today", ctx.today().to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = vec![
        ActionDef {
            name: "calibration.calendar",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The instruments whose calibration falls due between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    due_on_the_month(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "calibration.lock_status",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "May this instrument be used for a measurement on this day?",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: LockAsked = xlarge_platform::wire::read(input)?;
                    let on_day = match tidy(asked.on_day) {
                        Some(text) => day(&text, "onDay")?,
                        None => ctx.today().to_string(),
                    };
                    answer(lock_status(ctx.handle(), &asked.equipment, &on_day).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.due",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Instruments whose calibration runs out within thirty days, or already has",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    answer(due(ctx.handle(), &ctx.today().to_string(), 30, page).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.list",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of instruments under calibration control, with what the lock says today",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input)?;
                    answer(
                        list(
                            ctx.handle(),
                            page,
                            filter.include_retired,
                            &ctx.today().to_string(),
                        )
                        .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "calibration.usable",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The instruments that may be used for a measurement today",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input)?;
                    answer(usable(ctx.handle(), page, &ctx.today().to_string()).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.get",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One calibration programme by id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    answer(get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.readings",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of one programme's readings, revisions included",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let of: ReadingsOf = xlarge_platform::wire::read(input)?;
                    answer(readings(ctx.handle(), page, &of.calibration).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.enrol",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put an instrument under calibration control",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewProgramme = xlarge_platform::wire::read(input)?;
                    answer(enrol(ctx.handle(), &ctx.principal().user, input).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.update",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a programme's interval or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: Change = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &change.id).await?);
                    answer(update(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.retire",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take an instrument out of calibration control, for good",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &at.id).await?);
                    answer(retire(ctx.handle(), at).await?)
                })
            },
        },
        ActionDef {
            name: "calibration.record",
            permission: "calibration.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Record a calibration reading from its certificate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewReading = xlarge_platform::wire::read(input)?;
                    record(
                        ctx.handle(),
                        &ctx.principal().user,
                        &ctx.today().to_string(),
                        input,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "calibration.reissue",
            permission: "calibration.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Issue a corrected revision of a reading, with the reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Reissue = xlarge_platform::wire::read(input)?;
                    ctx.remember(&reading(ctx.handle(), &input.record).await?);
                    answer(
                        reissue(
                            ctx.handle(),
                            &ctx.principal().user,
                            &ctx.today().to_string(),
                            input,
                        )
                        .await?,
                    )
                })
            },
        },
        ActionDef {
            name: "calibration.figures",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The instruments under calibration control by what the lock says of them today, for the first screen's chart",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { figures(ctx.handle(), &ctx.today().to_string()).await })
            },
        },
        ActionDef {
            name: "calibration.overview",
            permission: "calibration.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Calibration on the management overview: overdue and due within a month now, and calibrations done in a period against the period before",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let period = xlarge_platform::clock::Period::handed(
                        &input,
                        "this_month",
                        ctx.today().date,
                    )?;
                    overview(ctx.handle(), ctx.today().date, &period).await
                })
            },
        },
    ];
    // What falls due inside a coming booking (spec 034).
    defs.extend(crate::bookings::definitions());
    defs
}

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
