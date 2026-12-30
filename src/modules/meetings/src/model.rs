//! Meetings and their action items as they cross the wire (spec 124).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct MeetingRow {
    pub id: String,
    pub code: String,
    pub title: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub day: String,
    pub place: Option<String>,
    pub agenda: Option<String>,
    pub minutes: Option<String>,
    pub organiser: String,
    pub organiser_email: Option<String>,
    /// The deal it was planned from, when it was (spec 196); a plain record
    /// id, so this module names no other module's table.
    pub deal: Option<String>,
    pub state: String,
    pub reason: Option<String>,
    /// Its action items still open, counted from them each time (901).
    pub open_actions: i64,
    pub version: i64,
}

/// One who attends.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Attendee {
    pub person: String,
    pub email: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ActionRow {
    pub id: String,
    pub meeting: String,
    pub meeting_code: Option<String>,
    pub meeting_title: Option<String>,
    pub person: String,
    pub email: Option<String>,
    pub due_on: String,
    pub text: String,
    pub state: String,
    pub closed_on: Option<String>,
    pub version: i64,
}

/// An action item with where it stands today: `overdue`, `open` or
/// `closed`, read, never kept.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionItem {
    #[serde(flatten)]
    pub row: ActionRow,
    pub standing: String,
    /// For the screen: what may be done with it now.
    pub open: bool,
    pub closed: bool,
}

/// One meeting open: its row, who attends, its action items, when it is,
/// and what may be done with it now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Meeting {
    #[serde(flatten)]
    pub row: MeetingRow,
    /// "2026-10-20 09:30 – 11:00", for the card.
    pub when: String,
    pub attendees: Vec<Attendee>,
    pub removable: Vec<Attendee>,
    pub may_plan: bool,
    pub may_uninvite: bool,
    pub may_add_action: bool,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub actions: Vec<ActionItem>,
    pub planned: bool,
    /// Planned or held: action items may still be decided.
    pub open: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewMeeting {
    pub title: String,
    /// The workspace's local time, `2026-10-20T09:30`.
    pub starts_at: String,
    #[serde(default)]
    pub ends_at: Option<String>,
    #[serde(default)]
    pub place: Option<String>,
    #[serde(default)]
    pub agenda: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MeetingChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub place: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub agenda: Option<Option<String>>,
    #[serde(default)]
    pub minutes: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Holding {
    pub id: String,
    pub version: i64,
    pub minutes: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cancelling {
    pub id: String,
    pub version: i64,
    pub reason: String,
}

/// One more who attends, or one less: the meeting and a person by e-mail.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Inviting {
    pub id: String,
    pub person: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAction {
    /// The meeting, as its screen sends it.
    pub id: String,
    /// The person, by e-mail.
    pub person: String,
    pub due_on: String,
    pub text: String,
}

/// An action item at the version read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActionAt {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionFilter {
    /// `open` (the default), `overdue`, `closed` or `all`.
    #[serde(default)]
    pub standing: Option<String>,
    /// `mine` (the default) or `everybody`.
    #[serde(default)]
    pub whose: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// Somebody to invite or give an action item to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickable {
    pub email: String,
    pub name: String,
}
