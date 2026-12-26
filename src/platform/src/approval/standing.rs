//! Where the approval requests a write waits for stand.
//!
//! A write may wait for several at once, and an approved write may itself ask
//! for the next approval; then its request says `waiting` and names the next
//! one, and what became of the write is what becomes of that.

use std::collections::{BTreeMap, BTreeSet};

use crate::db::Handle;
use crate::error::{AppError, Result};

/// What became of a write that asked for an approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Standing {
    /// Approved and written, with the record it wrote when it says one.
    Done(Option<String>),
    /// Not decided, or approved and not run yet.
    Waiting,
    /// Refused by a person, or refused when it ran.
    Refused,
}

/// Where each of `waits` stands: a write's requests, as
/// `registry::Dispatched::approval` says them. None for one whose request this
/// reader cannot find.
pub(crate) async fn standings(handle: &Handle, waits: &[String]) -> Result<Vec<Option<Standing>>> {
    let mut found: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut asked: BTreeSet<String> = BTreeSet::new();
    let mut next: BTreeSet<String> = waits.iter().flat_map(|one| ids(one)).collect();
    // A request is asked after the one that names it, so this ends.
    while !next.is_empty() {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(
                "SELECT record::id(id) AS id, state, subject, ran, written
                 FROM array::map($ids, |$id| type::record('approval_request', $id))",
            )
            .bind(("ids", next.iter().cloned().collect::<Vec<_>>()))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        asked.append(&mut next);
        for row in rows {
            let Some(id) = row["id"].as_str().map(str::to_string) else {
                continue;
            };
            if row["ran"] == "waiting" {
                let named = row["written"].as_str().unwrap_or_default();
                next.extend(ids(named).filter(|id| !asked.contains(id)));
            }
            found.insert(id, row);
        }
    }
    Ok(waits.iter().map(|one| together(&found, one)).collect())
}

fn ids(requests: &str) -> impl Iterator<Item = String> {
    requests.split_whitespace().map(str::to_string)
}

/// Refused when one of them is, waiting while one of them waits, and then
/// done, with the first record one of them wrote.
fn together(found: &BTreeMap<String, serde_json::Value>, requests: &str) -> Option<Standing> {
    let mut waiting = false;
    let mut written = None;
    for request in requests.split_whitespace() {
        match of_one(found, found.get(request)?)? {
            Standing::Refused => return Some(Standing::Refused),
            Standing::Waiting => waiting = true,
            Standing::Done(id) => written = written.or(id),
        }
    }
    Some(if waiting {
        Standing::Waiting
    } else {
        Standing::Done(written)
    })
}

fn of_one(
    found: &BTreeMap<String, serde_json::Value>,
    row: &serde_json::Value,
) -> Option<Standing> {
    let written = row["written"].as_str();
    let done = Standing::Done(written.map(str::to_string));
    // A request that is not for a write runs its effect inside the decision. A
    // write runs after it, and an approved one without a result has not run.
    let of_a_write = row["subject"]
        .as_str()
        .and_then(super::gated_write)
        .is_some();
    Some(match (row["state"].as_str(), row["ran"].as_str()) {
        (Some("rejected"), _) => Standing::Refused,
        (Some("approved"), _) if !of_a_write => done,
        (Some("approved"), Some("done")) => done,
        // The approved write asked for the next approval.
        (Some("approved"), Some("waiting")) => return together(found, written?),
        (Some("approved"), Some(_)) => Standing::Refused,
        _ => Standing::Waiting,
    })
}
