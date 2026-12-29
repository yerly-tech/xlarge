use std::collections::HashMap;

use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::page::{Cursor, Listing, Page, SortKey, Source};

use crate::model::{Programme, Usable};
use crate::published::{self, Lock};

use super::THROUGH_INSTRUMENT;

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
        THROUGH_INSTRUMENT,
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
    company::extend_binds(handle, &mut binds);
    xlarge_platform::page::read_editor(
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
pub(super) async fn with_lock_status(
    handle: &Handle,
    rows: &mut [Programme],
    on_day: &str,
) -> Result<()> {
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
