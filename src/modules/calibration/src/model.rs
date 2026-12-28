//! What crosses the wire for a calibration programme and its readings.
//!
//! Every type a caller writes with refuses a key it does not know (contract
//! rule 19): a state sent to the general update, or a creator named by the
//! caller, is refused rather than ignored (docs/invariants.md 791, 796).

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A programme as the list shows it: the instrument, the reading in force and
/// what the lock would say today.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Programme {
    pub id: String,
    /// The instrument's code and name, as equipment publishes them.
    pub equipment: String,
    pub equipment_name: String,
    pub interval_days: i64,
    /// `active` or `retired`.
    pub state: String,
    pub note: Option<String>,
    /// The reading in force, if there is one.
    pub record: Option<String>,
    pub outcome: Option<String>,
    pub calibrated_on: Option<String>,
    pub due_on: Option<String>,
    /// What the lock says on the workspace's day: `in_date`, `overdue`,
    /// `missing`, `failed`, `not_yet_valid`, `retired` or `archived`. Worked
    /// out when asked, by the lock's own judgement, never stored.
    #[serde(default)]
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
}

/// One issued reading.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub id: String,
    pub calibration: String,
    pub calibrated_on: String,
    pub due_on: String,
    pub outcome: String,
    pub certificate_no: Option<String>,
    pub note: Option<String>,
    pub recorded_on: String,
    pub revision: i64,
    pub revises: Option<String>,
    pub reason: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Put an instrument under calibration control.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewProgramme {
    /// The instrument's code.
    pub equipment: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub interval_days: i64,
    #[serde(default)]
    pub note: Option<String>,
}

/// What may change on a programme. Never its state, its instrument or the
/// reading in force: each of those is its own act.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Change {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    pub interval_days: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
}

/// A reading, as a certificate gives it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReading {
    /// The key a form marked `once` sends beside its fields. The door's own
    /// header keeps a repeat from writing twice; this one is not read here.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// The instrument's code.
    pub equipment: String,
    pub calibrated_on: String,
    /// Left out, it is the calibration day plus the programme's interval
    /// (docs/invariants.md 792).
    #[serde(default)]
    pub due_on: Option<String>,
    /// `pass` or `fail`.
    pub outcome: String,
    #[serde(default)]
    pub certificate_no: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// A corrected certificate: a new revision of one reading, with the reason.
/// What is not given is carried over from the reading it revises.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reissue {
    pub record: String,
    #[serde(default)]
    pub calibrated_on: Option<String>,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
    #[serde(default)]
    pub certificate_no: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    pub reason: String,
}

/// The gate, asked about one instrument. The day defaults to the workspace's.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LockAsked {
    pub equipment: String,
    #[serde(default)]
    pub on_day: Option<String>,
}

/// A programme's readings.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadingsOf {
    pub calibration: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub include_retired: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

/// An instrument that may be used for a measurement today, as a picker offers
/// it: the instrument's own id, which is what a result records.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Usable {
    pub id: String,
    pub code: String,
    pub name: String,
    pub due_on: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
}
