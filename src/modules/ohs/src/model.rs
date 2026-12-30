//! Occupational health and safety as it crosses the wire (spec 115). People
//! who sign in are named by their e-mail address.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// An incident as kept, health details included: never sent as it is.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub struct IncidentRow {
    pub id: String,
    pub code: String,
    pub kind: String,
    pub occurred_at: DateTime<Utc>,
    pub department: Option<String>,
    pub place: Option<String>,
    pub what: String,
    pub hurt_employee: Option<String>,
    pub hurt_other: Option<String>,
    pub injury: Option<String>,
    pub photo: Option<String>,
    pub state: String,
    pub investigator: Option<String>,
    pub causes: Option<String>,
    pub jobs: Vec<String>,
    pub reason: Option<String>,
    pub reported_by: String,
    pub reporter: String,
    pub created_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub version: i64,
}

/// An incident as somebody is shown it: the health details only to a health
/// reader, and to nobody else even in part.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    pub code: String,
    pub kind: String,
    pub occurred_at: DateTime<Utc>,
    /// The day and time where the workspace is.
    pub when: String,
    pub department: Option<String>,
    pub department_name: Option<String>,
    pub place: Option<String>,
    pub what: String,
    pub state: String,
    pub investigator: Option<String>,
    pub causes: Option<String>,
    pub reason: Option<String>,
    pub reporter: String,
    pub created_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub version: i64,
    pub has_photo: bool,
    /// Health details: present only for a health reader.
    pub hurt_employee: Option<String>,
    /// Who was hurt, as a reader reads them: the card's name, or the words
    /// written for somebody without one.
    pub hurt_other: Option<String>,
    pub injury: Option<String>,
}

/// A job an incident's action is, where it stands.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    pub id: String,
    pub code: String,
    pub title: String,
    pub state: String,
    pub done: bool,
}

/// One incident open, with what may be done with it now by whoever reads it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Incident {
    #[serde(flatten)]
    pub listed: Listed,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub actions: Vec<Action>,
    pub reported: bool,
    pub investigating: bool,
    pub in_actions: bool,
    pub closed: bool,
    pub may_investigate: bool,
    pub may_work: bool,
    pub may_write_causes: bool,
    pub may_add_action: bool,
    pub may_close: bool,
    pub may_reopen: bool,
    /// This reader reads the health details.
    pub health_reader: bool,
    /// Nobody is named to read them: they may be written, and are read by
    /// nobody.
    pub no_health_readers: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reporting {
    pub kind: String,
    /// A day and a time where the workspace is: `2026-10-14T10:30`.
    pub occurred_at: String,
    /// A department, by its code or id.
    #[serde(default)]
    pub department: Option<String>,
    #[serde(default)]
    pub place: Option<String>,
    pub what: String,
    /// The staff card of whoever was hurt.
    #[serde(default)]
    pub hurt_employee: Option<String>,
    /// Somebody hurt who has no card: words.
    #[serde(default)]
    pub hurt_other: Option<String>,
    #[serde(default)]
    pub injury: Option<String>,
    /// A photo, as the attachment's id the upload answered with.
    #[serde(default)]
    pub photo: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HealthChange {
    pub id: String,
    /// The version the reader loaded. A later save at that version is refused.
    pub version: i64,
    #[serde(default)]
    pub hurt_employee: Option<String>,
    #[serde(default)]
    pub hurt_other: Option<String>,
    #[serde(default)]
    pub injury: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Investigating {
    pub id: String,
    pub version: i64,
    /// Who investigates, by the address they sign in with.
    pub investigator: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Causing {
    pub id: String,
    pub version: i64,
    pub causes: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAction {
    /// The incident.
    pub id: String,
    pub title: String,
    /// `general` or `inspection`; general where none.
    #[serde(default)]
    pub kind: Option<String>,
    /// Whom the job is given to, by address.
    #[serde(default)]
    pub person: Option<String>,
    #[serde(default)]
    pub due_on: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reopening {
    pub id: String,
    pub version: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// How many incidents, by kind and month: never a name.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Figures {
    pub year: i32,
    pub injury: usize,
    pub near_miss: usize,
    pub damage: usize,
    pub open: usize,
    #[serde(rename = "items")]
    pub months: Vec<MonthCount>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthCount {
    pub month: String,
    pub injury: usize,
    pub near_miss: usize,
    pub damage: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reader {
    pub id: String,
    pub email: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Naming {
    /// The person, by the address they sign in with.
    pub person: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RiskRow {
    pub id: String,
    pub code: String,
    pub hazard: String,
    pub place: String,
    pub likelihood_before: i64,
    pub severity_before: i64,
    pub likelihood_after: i64,
    pub severity_after: i64,
    pub controls: Option<String>,
    pub owner: String,
    pub cycle_months: i64,
    pub next_review: String,
    pub archived: bool,
    pub version: i64,
}

/// A risk as a list shows it: its scores and bands, read, and whether its
/// review is due.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskListed {
    #[serde(flatten)]
    pub row: RiskRow,
    pub score_before: i64,
    pub score_after: i64,
    pub band_before: String,
    pub band_after: String,
    /// `overdue`, `due` within a week, or `fine`.
    pub review: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Review {
    pub id: String,
    pub day: String,
    pub note: Option<String>,
    pub by: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Risk {
    pub may_review: bool,
    #[serde(flatten)]
    pub listed: RiskListed,
    #[serde(rename = "items")]
    pub reviews: Vec<Review>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRisk {
    pub hazard: String,
    pub place: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub likelihood_before: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub severity_before: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub likelihood_after: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub severity_after: i64,
    #[serde(default)]
    pub controls: Option<String>,
    /// Its owner, by address; whoever writes it where none.
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub cycle_months: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RiskChange {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub hazard: Option<String>,
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub likelihood_before: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub severity_before: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub likelihood_after: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub severity_after: Option<i64>,
    #[serde(default)]
    pub controls: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub cycle_months: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reviewing {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskFilter {
    #[serde(default)]
    pub review: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// A person who signs in, as a picker shows them.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickable {
    pub email: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}
