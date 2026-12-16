//! A CAPA and its parts, as they cross the wire (spec 100).

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// The six cause categories. One row per category used.
pub const CATEGORIES: [&str; 6] = [
    "man",
    "machine",
    "method",
    "material",
    "measurement",
    "milieu",
];

pub const ACTION_KINDS: [&str; 2] = ["corrective", "preventive"];

/// Where a CAPA may be opened from. `audit_finding` is spec 101's table.
pub const SOURCE_KINDS: [&str; 4] = ["nonconformity", "incident", "complaint", "audit_finding"];

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CapaRow {
    pub id: String,
    /// `CAPA-2026-0001`.
    pub number: String,
    pub title: String,
    pub source_kind: String,
    pub source_id: String,
    /// `open`, `in_progress` or `closed`.
    pub state: String,
    /// The opener's email address, or `system` for the machine.
    pub opened_by: String,
    pub opened_at: String,
    pub closed_at: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ActionRow {
    pub id: String,
    pub capa: String,
    /// `corrective` or `preventive`.
    pub kind: String,
    pub what: String,
    /// The address of the person it is assigned to.
    pub assignee: String,
    pub due_on: String,
    pub done: bool,
    pub done_at: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CauseRow {
    pub id: String,
    pub capa: String,
    pub category: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct EffectivenessRow {
    pub id: String,
    pub capa: String,
    pub effective: bool,
    pub note: Option<String>,
    pub checked_by: String,
    pub checked_on: String,
}

/// A CAPA with its actions, causes and effectiveness.
///
/// `open` and `ready` are read, never stored. Ready means in progress, at
/// least one action, every action done, and an effectiveness row.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capa {
    #[serde(flatten)]
    pub row: CapaRow,
    pub actions: Vec<ActionRow>,
    pub causes: Vec<CauseRow>,
    pub effectiveness: Option<EffectivenessRow>,
    /// Not closed.
    pub open: bool,
    /// In progress, with every action done and effectiveness recorded.
    pub ready: bool,
    /// Still open, so it can be started.
    pub can_start: bool,
}

/// What opening answered. `already` is true when this source already had one,
/// and then this is that first CAPA, not a second.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub id: String,
    pub number: String,
    pub already: bool,
    pub capa: Capa,
}

/// Whether a source already has a CAPA. Read, never created.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bridge {
    pub absent: bool,
    pub present: bool,
    pub id: Option<String>,
    pub number: Option<String>,
    pub state: Option<String>,
}

impl Bridge {
    pub fn absent() -> Self {
        Self {
            absent: true,
            present: false,
            id: None,
            number: None,
            state: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenCapa {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SourceAt {
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAction {
    pub id: String,
    pub version: i64,
    pub kind: String,
    pub what: String,
    /// By the address they sign in with.
    pub assignee: String,
    pub due_on: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCause {
    pub id: String,
    pub version: i64,
    pub category: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewEffectiveness {
    pub id: String,
    pub version: i64,
    pub effective: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub checked_on: Option<String>,
}

/// How many days an overdue action waits before the manager is told.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EscalationDays {
    pub days: i64,
}

/// The days in force. Read, and what setting them answers.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Escalation {
    pub days: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub query: Option<String>,
    /// `open`, `in_progress`, `closed`, or `all`. Absent means not closed.
    #[serde(default)]
    pub state: Option<String>,
}
