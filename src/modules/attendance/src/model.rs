//! Leave, shifts and the clock as they cross the wire (spec 112).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LeaveRow {
    pub id: String,
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub kind: String,
    /// The configured type's key, when the request was asked with one
    /// (spec 178). An old request has none and reads by `kind`.
    pub leave_type: Option<String>,
    pub unit: String,
    pub from_time: Option<String>,
    pub to_time: Option<String>,
    pub hours: Option<Decimal>,
    pub steps: i64,
    pub first_by: Option<String>,
    pub first_at: Option<DateTime<Utc>>,
    pub from_day: String,
    pub to_day: String,
    pub half_first: bool,
    pub half_last: bool,
    pub days: Decimal,
    pub note: Option<String>,
    /// The person named to decide approvals while this leave runs (spec 167),
    /// by their address, and the delegation row the approval wrote.
    pub delegate: Option<String>,
    /// The stored link, which survives the person: an approval reads it to
    /// name the delegate, and finds nobody when they are gone.
    #[serde(skip_serializing)]
    pub delegate_id: Option<String>,
    pub delegation: Option<String>,
    pub state: String,
    pub reason: Option<String>,
    pub decided_by: Option<String>,
    pub decided_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub version: i64,
}

/// One request open: its row, and what may be done with it now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Leave {
    #[serde(flatten)]
    pub row: LeaveRow,
    pub missing_holiday_years: Option<String>,
    pub asked: bool,
    /// Waiting for one of its approvals, its first or its last (spec 178).
    pub awaiting: bool,
    pub withdrawable: bool,
    /// The leave was approved with a delegate who is no longer here, so no
    /// delegation was written (spec 167). The approval says so plainly.
    pub delegate_gone: bool,
    /// The person it names decides its person's approvals while it runs, once
    /// it is approved.
    pub lends: bool,
    /// It names somebody and lends them nothing: they are gone, what was lent
    /// has ended, or the leave was asked for before the platform kept in whose
    /// session. Said to whoever approves, before and after.
    pub lends_nothing: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asking {
    /// The leave type's key; the four old words are still kinds.
    pub kind: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    /// `day` for a whole day, `hour` for a part of one (spec 178).
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub from_time: Option<String>,
    #[serde(default)]
    pub to_time: Option<String>,
    #[serde(default)]
    pub half_first: Option<bool>,
    #[serde(default)]
    pub half_last: Option<bool>,
    #[serde(default)]
    pub note: Option<String>,
    /// The person whose approvals this leave lends (spec 167), by address.
    #[serde(default)]
    pub delegate: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Refusing {
    pub id: String,
    pub version: i64,
    pub reason: String,
}

/// A shorter last day for an approved leave (spec 167).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Shortening {
    pub id: String,
    pub version: i64,
    /// The new last day.
    pub to: String,
}

/// A person's annual leave for a year: granted, taken (approved annual days
/// of that year) and what is left.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Balance {
    pub carried: Decimal,
    pub check_carry: bool,
    pub year: i32,
    pub granted: Decimal,
    pub taken: Decimal,
    pub left: Decimal,
}

/// One person's leave: their requests, newest first, and this year's balance.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mine {
    pub missing_holiday_years: Option<String>,
    /// Not `rows`: an answer with rows is read as a list, and its balance
    /// would be lost.
    #[serde(rename = "items")]
    pub rows: Vec<LeaveRow>,
    pub balance: Balance,
    /// Whether this person may name a delegate on a leave (spec 167): the
    /// form shows the picker only to somebody who may lend by hand.
    pub may_delegate: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Granting {
    pub person: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub year: i64,
    pub days: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub working_days: Vec<u32>,
    pub holidays: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsChange {
    /// Days of the week by number, Monday 1: `1,2,3,4,5` or a list.
    #[serde(default)]
    pub working_days: Option<serde_json::Value>,
    /// Days, one a line or by commas.
    #[serde(default)]
    pub holidays: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Shift {
    pub id: String,
    pub name: String,
    pub starts: String,
    pub ends: String,
    /// Ending at or before it starts, the next day.
    pub overnight: bool,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewShift {
    pub name: String,
    pub starts: String,
    pub ends: String,
}

/// One person on one shift on one day; on leave that day when they are.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RosterRow {
    pub id: String,
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub day: String,
    pub shift: String,
    pub shift_name: String,
    pub starts: String,
    pub ends: String,
    pub on_leave: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Putting {
    pub person: String,
    pub day: String,
    /// The shift, by its id or its name.
    pub shift: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TakingOff {
    pub person: String,
    pub day: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Week {
    /// Any day of the week; this week where none.
    #[serde(default)]
    pub day: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Handover {
    pub id: String,
    pub shift: String,
    pub shift_name: String,
    pub day: String,
    pub note: String,
    pub by: Option<String>,
    pub at: DateTime<Utc>,
    pub acknowledged_by: Option<String>,
    pub acknowledged_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandingOver {
    /// The shift handing over, by its id or its name.
    pub shift: String,
    pub note: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub id: String,
    pub person: String,
    pub email: String,
    pub kind: String,
    pub at: DateTime<Utc>,
    pub day: String,
    pub by: Option<String>,
    pub corrects: Option<String>,
    pub reason: Option<String>,
    /// Put right by a later line, and so not counted.
    pub corrected: bool,
}

/// A clock-in, with where the person is when the screen asks (spec 178).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Stamp {
    #[serde(default)]
    pub location: Option<String>,
}

/// A check-in at a shared device (spec 178): a badge barcode, or the person
/// and their PIN, and where they are.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KioskStamp {
    #[serde(default)]
    pub badge: Option<String>,
    /// The person, by address or account id, when they type a PIN instead.
    #[serde(default)]
    pub person: Option<String>,
    #[serde(default)]
    pub pin: Option<String>,
    /// Where they are: a site, an office, a customer's address.
    #[serde(default)]
    pub location: Option<String>,
}

/// What a manager writes to let a person use the kiosk (spec 178).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBadge {
    pub person: String,
    /// The badge barcode, when they carry one.
    #[serde(default)]
    pub badge: Option<String>,
    /// A PIN of four to twelve digits; empty leaves the old one.
    #[serde(default)]
    pub pin: Option<String>,
    /// Whether the badge and PIN work at the kiosk now.
    #[serde(default)]
    pub active: Option<bool>,
}

/// One line of today at the kiosk (spec 178).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct KioskLine {
    pub id: String,
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub kind: String,
    pub at: DateTime<Utc>,
    pub location: Option<String>,
}

/// One person's clock: where they are now, today's lines, and the minutes
/// worked today and this week against the roster's.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clock {
    /// `out`, `in` or `on_break`.
    pub now: String,
    pub may_clock_in: bool,
    pub may_break: bool,
    pub may_come_back: bool,
    pub may_clock_out: bool,
    #[serde(rename = "items")]
    pub lines: Vec<Line>,
    pub today_minutes: i64,
    pub week_minutes: i64,
    pub week_planned: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Correcting {
    /// The person, by address.
    pub person: String,
    pub kind: String,
    /// A day and a time where the workspace is.
    pub at: String,
    pub reason: String,
    /// The line it puts right, where it replaces one.
    #[serde(default)]
    pub corrects: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineFilter {
    #[serde(default)]
    pub person: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
}

/// A person who signs in, as a picker shows them.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickable {
    pub email: String,
    pub name: String,
}

/// A leave type the workspace offers (spec 178).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LeaveType {
    pub key: String,
    pub name: String,
    pub paid: bool,
    pub requires_document: bool,
    pub steps: i64,
    pub mandatory_days: i64,
    pub annual_days: Decimal,
    pub active: bool,
    pub position: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLeaveType {
    pub key: String,
    /// A dictionary code, or the owner's own words.
    pub name: String,
    #[serde(default)]
    pub paid: Option<bool>,
    #[serde(default)]
    pub requires_document: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub steps: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub mandatory_days: Option<i64>,
    #[serde(default)]
    pub annual_days: Option<Decimal>,
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub position: Option<i64>,
}

/// What a person is granted of one type in a year, with its document.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Allocation {
    pub carried: Option<Decimal>,
    pub id: String,
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub leave_type: String,
    pub type_name: Option<String>,
    pub year: i64,
    pub days: Decimal,
    pub hours: Decimal,
    pub document: Option<String>,
    pub document_name: Option<String>,
    pub note: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAllocation {
    /// The person, by address or id.
    pub person: String,
    pub leave_type: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub year: i64,
    #[serde(default)]
    pub days: Option<Decimal>,
    #[serde(default)]
    pub hours: Option<Decimal>,
    /// The document that says why: an attachment's id.
    #[serde(default)]
    pub document: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// Where a person works on one day (spec 178), and where that answer came
/// from: the day's own row or the weekday's rule.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct WorkLocationRow {
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub day: String,
    /// `office`, `home`, `other` or `off`.
    pub location: String,
    /// `day`, `rule` or `none`.
    pub source: String,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LocationRule {
    pub id: String,
    pub person: String,
    pub email: String,
    pub weekday: i64,
    pub location: String,
    pub note: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewWorkLocation {
    pub person: String,
    /// A day; today where none.
    #[serde(default)]
    pub day: Option<String>,
    /// `office`, `home`, `other` or `off`.
    pub location: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLocationRule {
    pub person: String,
    /// Monday 1 to Sunday 7.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub weekday: i64,
    pub location: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// One person's presence today (spec 178).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PresenceRow {
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    /// Where they said they are today, or `none`.
    pub location: String,
    /// `day`, `rule` or `none`.
    pub source: String,
    /// `out`, `in` or `on_break`.
    pub now: String,
    pub on_leave: bool,
    /// At work a working day, not on leave, and no clock line today.
    pub absent_without_notice: bool,
}
