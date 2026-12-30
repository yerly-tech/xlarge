//! A job as it crosses the wire (spec 110).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A person a job is given to.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    pub email: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct JobRow {
    pub id: String,
    pub company: String,
    pub code: String,
    pub title: String,
    pub kind: String,
    pub priority: String,
    pub due_on: Option<String>,
    pub description: Option<String>,
    pub people: Vec<Person>,
    pub instrument: Option<String>,
    pub state: String,
    pub asked_by: Option<String>,
    pub asked_note: Option<String>,
    pub closed_by: Option<String>,
    pub reason: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub asked_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub cancelled_at: Option<DateTime<Utc>>,
    pub created_by: Option<String>,
    pub created_at: DateTime<Utc>,
    pub version: i64,
}

/// A job as a list shows it: its row, whether it is overdue, the word its
/// state chip shows (`overdue` before its state when it is), and who.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    #[serde(flatten)]
    pub row: JobRow,
    pub overdue: bool,
    pub standing: String,
    pub who: String,
}

/// What names a job: a quality record, by kind, id and code.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Named {
    pub kind: String,
    pub id: String,
    pub code: String,
    pub title: String,
}

/// One job open: its row, what it is shown as, what may be done with it now,
/// its instrument's code and what names it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    #[serde(flatten)]
    pub listed: Listed,
    pub instrument_code: Option<String>,
    #[serde(rename = "items")]
    pub named: Vec<Named>,
    pub open: bool,
    pub in_progress: bool,
    pub waiting: bool,
    pub can_approve: bool,
    pub live: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewJob {
    pub title: String,
    pub kind: String,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    /// One person, as the screen's picker sends them: an address or an id.
    #[serde(default)]
    pub person: Option<String>,
    /// Several, as the API sends them.
    #[serde(default)]
    pub people: Vec<String>,
    /// An instrument, by its code or its id.
    #[serde(default)]
    pub instrument: Option<String>,
}

/// A job's fields changed at the version read: never its state or its people
/// (763).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub due_on: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    /// Absent keeps the instrument, null clears it, a code or an id sets it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub instrument: Option<Option<String>>,
}

/// One person given a job, or taken off it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Giving {
    pub id: String,
    pub version: i64,
    pub person: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

/// A move that says why: the close asked for, with what was done; a job sent
/// back or cancelled, with the reason.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Saying {
    pub id: String,
    pub version: i64,
    #[serde(alias = "note", alias = "askedNote")]
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    /// A person, by their address.
    #[serde(default)]
    pub person: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// The first screen's count: jobs not closed or cancelled, and how many of
/// them are overdue.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Figures {
    pub live: usize,
    pub overdue: usize,
}

/// A person a job may be given to, as its picker shows them.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickable {
    pub email: String,
    pub name: String,
}

/// A quality record named as answered by a job: one of the three, by id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Linking {
    pub id: String,
    #[serde(default)]
    pub nonconformity: Option<String>,
    #[serde(default)]
    pub incident: Option<String>,
    #[serde(default)]
    pub complaint: Option<String>,
}
