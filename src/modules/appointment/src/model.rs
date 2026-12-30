//! Appointments as they cross the wire (spec 125).

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TypeRow {
    pub id: String,
    pub name: String,
    pub minutes: i64,
    pub capacity: i64,
    pub bookable: bool,
    pub days: Vec<i64>,
    pub opens: String,
    pub closes: String,
    pub archived: bool,
    pub version: i64,
}

/// A type as its screens show it: its days as words a person reads.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Kind {
    #[serde(flatten)]
    pub row: TypeRow,
    /// "1-5", "1,3,5": the days as they are typed back.
    pub weekdays: String,
    pub hours: String,
    pub in_use: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AppointmentRow {
    pub id: String,
    pub kind: String,
    pub type_name: Option<String>,
    pub partner: String,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub day: String,
    pub taker: Option<String>,
    pub taker_email: Option<String>,
    pub note: Option<String>,
    pub state: String,
    pub cancelled_by: Option<String>,
    pub reason: Option<String>,
    pub from_portal: bool,
    pub version: i64,
}

/// An appointment as its screens show it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Appointment {
    #[serde(flatten)]
    pub row: AppointmentRow,
    pub partner_name: Option<String>,
    /// "2026-10-20 09:30 – 10:00", where the workspace is.
    pub when: String,
    /// For the screen: whether it may still be moved.
    pub booked: bool,
    pub can_cancel: bool,
}

/// One place on a type's grid, read, never kept: its id the type and the
/// local start, `<type>@2026-10-20T09:30`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Slot {
    pub id: String,
    pub kind: String,
    pub type_name: String,
    pub day: String,
    pub time: String,
    pub starts_at: DateTime<Utc>,
    pub capacity: i64,
    pub free: i64,
    pub full: bool,
    pub open: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewType {
    pub name: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub minutes: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub capacity: Option<i64>,
    #[serde(default)]
    pub bookable: Option<bool>,
    /// "1-5", "1,2,3"; the workspace's working days when none.
    #[serde(default)]
    pub weekdays: Option<String>,
    pub opens: String,
    pub closes: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TypeChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub capacity: Option<i64>,
    #[serde(default)]
    pub bookable: Option<bool>,
    #[serde(default)]
    pub weekdays: Option<String>,
    #[serde(default)]
    pub opens: Option<String>,
    #[serde(default)]
    pub closes: Option<String>,
    #[serde(default)]
    pub archived: Option<bool>,
}

/// A booking by the staff: a type, a partner, a start on the type's grid,
/// and who takes it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Booking {
    /// The appointment type.
    pub kind: String,
    pub partner: String,
    /// The workspace's local time, `2026-10-20T09:30`.
    pub starts_at: String,
    /// Who takes it, by e-mail.
    #[serde(default)]
    pub taker: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// An appointment at the version read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cancelling {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Who takes an appointment, named or changed; none clears it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Assigning {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub taker: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    /// One day, `2026-10-20`; from today on when none.
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

/// The slots of a type on a day.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlotFilter {
    /// The appointment type.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeFilter {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub portal_on: bool,
    pub cancel_hours: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub portal_on: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub cancel_hours: Option<i64>,
}

/// Somebody who may take an appointment.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickable {
    pub email: String,
    pub name: String,
}
