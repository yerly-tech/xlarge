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
    /// Approved, and nobody saw the write end: its reply was lost, or the
    /// server stopped before it ran or while it did. The decision stands and
    /// nothing runs the write by itself. Whoever asked looks whether it is
    /// there, and asks again if it is not, which is another request and
    /// another yes.
    Unknown,
}

/// How long an approved write may take to say how it went. It runs inside the
/// decider's own request, which the door cuts off long before this.
const RUNS_WITHIN: &str = "1m";

/// Where each of `waits` stands: a write's requests, as
/// `registry::Dispatched::approval` says them. None for one whose request this
/// reader may not see: a request belongs to a company, as an inbox reads it
/// (`waiting::of_their_companies`), and somebody outside that company is not told
/// what was decided there, at any step of the way. Whoever shows a standing
/// counts such a one as waiting.
pub(crate) async fn standings(handle: &Handle, waits: &[String]) -> Result<Vec<Option<Standing>>> {
    let mut found: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut asked: BTreeSet<String> = BTreeSet::new();
    let mut next: BTreeSet<String> = waits.iter().flat_map(|one| ids(one)).collect();
    let (every, mine) = crate::company::bound(handle);
    // A request is asked after the one that names it, so this ends.
    while !next.is_empty() {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(format!(
                "SELECT record::id(id) AS id, state, subject, ran, written,
                        resolved_at < time::now() - {RUNS_WITHIN} AS overdue
                 FROM array::map($ids, |$id| type::record('approval_request', $id))
                 WHERE $every
                       OR record::id(company ?? type::record('company', 'the')) IN $mine",
            ))
            .bind(("every", every))
            .bind(("mine", mine.clone()))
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

/// Refused when one of them is, whatever the others are: the write is not made
/// then. None when this reader cannot find one of the rest. Waiting while one
/// waits, then unknown while nobody knows of one, and then done, with the first
/// record one of them wrote. The same in whichever order they are named.
fn together(found: &BTreeMap<String, serde_json::Value>, requests: &str) -> Option<Standing> {
    let (mut unseen, mut waiting, mut unknown) = (false, false, false);
    let mut written = None;
    for request in requests.split_whitespace() {
        match found.get(request).and_then(|row| of_one(found, row)) {
            Some(Standing::Refused) => return Some(Standing::Refused),
            None => unseen = true,
            Some(Standing::Waiting) => waiting = true,
            Some(Standing::Unknown) => unknown = true,
            Some(Standing::Done(id)) => written = written.or(id),
        }
    }
    if unseen {
        return None;
    }
    Some(if waiting {
        Standing::Waiting
    } else if unknown {
        Standing::Unknown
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
        (Some("approved"), Some("db.outcome_unknown")) => Standing::Unknown,
        (Some("approved"), Some(_)) => Standing::Refused,
        (Some("approved"), None) if row["overdue"] == true => Standing::Unknown,
        _ => Standing::Waiting,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_s_requests_say_the_same_in_any_order() {
        let row = |state: &str, ran: Option<&str>| serde_json::json!({ "state": state, "subject": "action:a.b", "ran": ran, "written": null });
        let found = BTreeMap::from([
            ("refused".to_string(), row("rejected", None)),
            ("waits".to_string(), row("pending", None)),
            ("done".to_string(), row("approved", Some("done"))),
            (
                "lost".to_string(),
                row("approved", Some("db.outcome_unknown")),
            ),
            ("known".to_string(), row("approved", Some("stock.short"))),
        ]);
        for (one, other, want) in [
            ("refused", "unseen", Some(Standing::Refused)),
            ("refused", "waits", Some(Standing::Refused)),
            ("refused", "done", Some(Standing::Refused)),
            ("waits", "unseen", None),
            ("done", "unseen", None),
            ("done", "waits", Some(Standing::Waiting)),
            ("lost", "waits", Some(Standing::Waiting)),
            ("lost", "done", Some(Standing::Unknown)),
            ("lost", "lost", Some(Standing::Unknown)),
            ("lost", "refused", Some(Standing::Refused)),
            ("known", "lost", Some(Standing::Refused)),
        ] {
            assert_eq!(together(&found, &format!("{one} {other}")), want);
            assert_eq!(together(&found, &format!("{other} {one}")), want);
        }
    }
}
