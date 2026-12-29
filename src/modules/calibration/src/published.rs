//! The hard entry gate of phase 3: may this instrument be used for a
//! measurement on this day?
//!
//! One question, three answers, and never an error for a "no": a caller that
//! uses `?` on the result fails closed only when the database itself failed.
//!
//! - **Allowed**, with the identity of the reading that allows it, so the
//!   caller can record which calibration a result was measured under.
//! - **Denied**, with a code that says why and, where there is one, the day it
//!   stopped being usable.
//! - **Not configured**: nobody ever put this instrument under calibration
//!   control. That is not permission. `Lock::permits` is true for `Allowed`
//!   alone, and a laboratory result must ask it — an instrument nobody enrolled
//!   is an instrument nobody knows to be in calibration (docs/invariants.md
//!   812; roadmap P2, "locked also when no calibration exists").
//!
//! The lock reads the **day**, never a stored state: nothing advances a
//! "valid" into "overdue" overnight, so there is nothing to have forgotten to
//! advance. The day is the workspace's (`ctx.today()`), passed in.
//!
//! An instrument that is part of another — a detector of a chromatograph — is
//! usable only while every enrolled instrument above it is.
//!
//! **Inside a caller's transaction.** This is a plain query, not a statement a
//! caller can put in its own transaction, and a database function is refused
//! (contract rule 10; ADR 0014, idiom 18). A caller that must hold the gate at
//! its commit — phase 3's result entry — writes an event of its own over the
//! fields calibration publishes and judges them the way `judge` does;
//! `lock_cases` is the table both are held to. A result reads calibration and
//! writes nothing calibration reads, so either order of the two writes gives
//! the same answer (the two-writers argument of contract rule 10).

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::actions::THROUGH_INSTRUMENT;

/// What the gate answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum Lock {
    #[serde(rename_all = "camelCase")]
    Allowed {
        /// The programme and the reading that allow it, and which revision.
        calibration: String,
        record: String,
        revision: i64,
        calibrated_on: String,
        due_on: String,
        on_day: String,
    },
    #[serde(rename_all = "camelCase")]
    Denied {
        code: String,
        due_on: Option<String>,
        /// The instrument above this one that is not usable, when that is why.
        parent: Option<String>,
        on_day: String,
    },
    #[serde(rename_all = "camelCase")]
    NotConfigured { on_day: String },
}

impl Lock {
    /// Whether a measurement may be taken with the instrument. True for
    /// `Allowed` alone: not configured is not permission.
    pub fn permits(&self) -> bool {
        matches!(self, Lock::Allowed { .. })
    }

    fn denied(code: &str, due_on: Option<String>, on_day: &str) -> Self {
        Lock::Denied {
            code: code.to_string(),
            due_on,
            parent: None,
            on_day: on_day.to_string(),
        }
    }
}

/// The lock's answer as the one word a list shows, read out of the
/// dictionary under `calibration.status.` (spec 038: the laboratory's
/// performance shows each instrument by it too).
pub fn word(lock: &Lock) -> String {
    match lock {
        Lock::Allowed { .. } => "in_date".into(),
        Lock::NotConfigured { .. } => "missing".into(),
        Lock::Denied { code, .. } => match code.as_str() {
            "calibration.instrument_archived" => "archived".into(),
            other => other.trim_start_matches("calibration.").to_string(),
        },
    }
}

/// The day an instrument is due, when its answer has one.
pub fn due_on(lock: &Lock) -> Option<String> {
    match lock {
        Lock::Allowed { due_on, .. } => Some(due_on.clone()),
        Lock::Denied { due_on, .. } => due_on.clone(),
        Lock::NotConfigured { .. } => None,
    }
}

/// Every code the lock denies with. Each has words in both languages
/// (`every_denial_the_lock_can_give_has_words`).
pub const DENIALS: [&str; 8] = [
    "calibration.no_such_equipment",
    "calibration.instrument_archived",
    "calibration.retired",
    "calibration.missing",
    "calibration.failed",
    "calibration.not_yet_valid",
    "calibration.overdue",
    "calibration.parent_not_usable",
];

/// One programme of an instrument, with its reading in force.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub struct Programme {
    pub id: String,
    pub state: String,
    pub record: Option<String>,
    pub revision: Option<i64>,
    pub outcome: Option<String>,
    pub calibrated_on: Option<String>,
    pub due_on: Option<String>,
}

/// What the lock needs to know about one instrument: whether it is in the
/// register and in use, and its programmes.
#[derive(Debug, Clone)]
pub struct Instrument {
    pub archived: bool,
    pub programmes: Vec<Programme>,
}

/// The judgement, on what was read. Pure, so the list and the lock and phase
/// 3's own event are held to one table of cases (`lock_cases`).
pub fn judge(instrument: Option<&Instrument>, on_day: &str) -> Lock {
    let Some(instrument) = instrument else {
        return Lock::denied("calibration.no_such_equipment", None, on_day);
    };
    if instrument.archived {
        return Lock::denied("calibration.instrument_archived", None, on_day);
    }
    if instrument.programmes.is_empty() {
        return Lock::NotConfigured {
            on_day: on_day.to_string(),
        };
    }
    let Some(active) = instrument.programmes.iter().find(|p| p.state == "active") else {
        return Lock::denied("calibration.retired", None, on_day);
    };
    let (Some(record), Some(outcome), Some(calibrated_on), Some(due_on)) = (
        active.record.clone(),
        active.outcome.as_deref(),
        active.calibrated_on.clone(),
        active.due_on.clone(),
    ) else {
        return Lock::denied("calibration.missing", None, on_day);
    };
    if outcome != "pass" {
        return Lock::denied("calibration.failed", Some(due_on), on_day);
    }
    // Days are `YYYY-MM-DD`, so text compares as days do. The due day itself
    // is still in date: 812 says "has not passed".
    if on_day < calibrated_on.as_str() {
        return Lock::denied("calibration.not_yet_valid", Some(due_on), on_day);
    }
    if due_on.as_str() < on_day {
        return Lock::denied("calibration.overdue", Some(due_on), on_day);
    }
    Lock::Allowed {
        calibration: active.id.clone(),
        record,
        revision: active.revision.unwrap_or(0),
        calibrated_on,
        due_on,
        on_day: on_day.to_string(),
    }
}

async fn instrument(
    handle: &Handle,
    equipment_id: &str,
) -> Result<Option<(Instrument, Option<String>, String)>> {
    let Some(found) = xlarge_module_equipment::published::by_id(handle, equipment_id).await? else {
        return Ok(None);
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state,
                    IF current = NONE THEN NONE ELSE record::id(current) END AS record,
                    current.revision AS revision, current.outcome AS outcome,
                    current.calibrated_on AS calibrated_on, current.due_on AS due_on
             FROM calibration
             WHERE equipment = type::record('equipment', $id) AND {THROUGH_INSTRUMENT}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", equipment_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let programmes: Vec<Programme> = response.take(0).map_err(AppError::from)?;
    Ok(Some((
        Instrument {
            archived: found.archived,
            programmes,
        },
        found.parent,
        found.code,
    )))
}

/// The gate, for one instrument (by id) on one day (the workspace's).
///
/// Walks up the parts tree: an instrument is usable only while every enrolled
/// instrument above it is. An ancestor nobody enrolled does not stop it; an
/// ancestor that is overdue, failed or retired does. Bounded, like the tree's
/// own rule, at sixty-four levels.
pub async fn lock_status(handle: &Handle, equipment_id: &str, on_day: &str) -> Result<Lock> {
    let Some((this, mut parent, _)) = instrument(handle, equipment_id).await? else {
        return Ok(judge(None, on_day));
    };
    let own = judge(Some(&this), on_day);
    if matches!(own, Lock::Denied { .. }) {
        return Ok(own);
    }
    for _ in 0..64 {
        let Some(above) = parent else { break };
        let Some((instrument_above, next, code)) = instrument(handle, &above).await? else {
            break;
        };
        let theirs = judge(Some(&instrument_above), on_day);
        if matches!(theirs, Lock::Denied { .. }) {
            return Ok(Lock::Denied {
                code: "calibration.parent_not_usable".into(),
                due_on: None,
                parent: Some(code),
                on_day: on_day.to_string(),
            });
        }
        parent = next;
    }
    Ok(own)
}

/// How many instruments in use are out of calibration on a day (spec 126:
/// the crisis centre): an active programme on an instrument not put away
/// whose current record is not a pass valid that day.
pub async fn out_of_calibration(handle: &Handle, on_day: &str) -> Result<i64> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT count() AS n FROM calibration
                 WHERE state = 'active' AND equipment.archived = false
                   AND NOT (current.outcome = 'pass' AND current.calibrated_on <= $today
                            AND current.due_on >= $today)
                   AND {THROUGH_INSTRUMENT}
                 GROUP ALL"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("today", on_day.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows.first().and_then(|row| row["n"].as_i64()).unwrap_or(0))
}
