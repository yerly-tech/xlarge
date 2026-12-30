use chrono::NaiveDate;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};
use xlarge_platform::wire::tidy;

use crate::model::{At, Change, NewProgramme, Programme};

use super::gate::with_lock_status;
use super::{
    MATCHES_INSTRUMENT, PROGRAMME_FIELDS, THROUGH_INSTRUMENT, instrument, positive, touched,
};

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

/// One programme. Another company's is not found, as one that is not there.
pub async fn get(handle: &Handle, id: &str) -> Result<Programme> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROGRAMME_FIELDS} FROM type::record('calibration', $id)
             WHERE {THROUGH_INSTRUMENT}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Programme> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("calibration.not_found").with("id", id))
}

pub async fn update(handle: &Handle, change: Change) -> Result<Programme> {
    let interval = change.interval_days.map(positive).transpose()?;
    let (open, companies) = company::bound(handle);
    let wrote = touched(
        handle
            .guarded(format!(
                "UPDATE type::record('calibration', $id) SET
                     interval_days = IF $set_interval THEN $interval ELSE interval_days END,
                     note = IF $set_note THEN $note ?? NONE ELSE note END,
                     version = version + 1
                 WHERE version = $version AND {THROUGH_INSTRUMENT}
                 RETURN VALUE record::id(id)"
            ))
            .bind("id", &change.id)
            .bind("xl_open", open)
            .bind("xl_companies", companies)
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
    let (open, companies) = company::bound(handle);
    let wrote = touched(
        handle
            .guarded(format!(
                "UPDATE type::record('calibration', $id)
                     SET state = 'retired', version = version + 1
                     WHERE version = $version AND state = 'active' AND {THROUGH_INSTRUMENT}
                     RETURN VALUE record::id(id)"
            ))
            .bind("id", &at.id)
            .bind("xl_open", open)
            .bind("xl_companies", companies)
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
    let mut filter = vec![THROUGH_INSTRUMENT];
    if !include_retired {
        filter.push("state = 'active'");
    }
    if page.searched().is_some() {
        filter.push(MATCHES_INSTRUMENT);
    }
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    let mut listing = xlarge_platform::page::read_editor(
        handle,
        Source {
            table: "calibration",
            fields: PROGRAMME_FIELDS,
            order_by: "created_at",
            sort_key: SortKey::Time,
            newest_first: true,
            filter: &filter,
        },
        &page,
        binds,
        |row: &Programme| Cursor::at(row.created_at.to_rfc3339(), row.id.clone()),
    )
    .await?;
    // One read of the instruments on this page; only a row with a parent then
    // asks the lock to walk its ancestors.
    with_lock_status(handle, &mut listing.rows, on_day).await?;
    Ok(listing)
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
    let (open, companies) = company::bound(handle);
    let mut response = if cursor.is_some() {
        handle
            .conn()
            .query(format!(
                "SELECT {PROGRAMME_FIELDS} FROM calibration
                 WHERE state = 'active' AND current != NONE AND current.due_on <= $until
                 AND {THROUGH_INSTRUMENT}
                 AND (current.due_on > $after OR (current.due_on = $after AND id > type::record('calibration', $after_id)))
                 ORDER BY due_on ASC, id ASC LIMIT $probe"
            ))
            .bind(("until", until))
            .bind(("after", cursor.as_ref().and_then(|at| at.sort.clone())))
            .bind(("after_id", cursor.as_ref().map(|at| at.id.clone())))
            .bind(("probe", page.probe()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
    } else {
        handle
            .conn()
            .query(format!(
                "SELECT {PROGRAMME_FIELDS} FROM calibration
                 WHERE state = 'active' AND current != NONE AND current.due_on <= $until
                 AND {THROUGH_INSTRUMENT}
                 ORDER BY due_on ASC, id ASC LIMIT $probe"
            ))
            .bind(("until", until))
            .bind(("after", None::<String>))
            .bind(("after_id", None::<String>))
            .bind(("probe", page.probe()))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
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
