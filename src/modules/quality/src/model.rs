//! Check points and checks, nonconformities and incidents, complaints and
//! checklists as they cross the wire (spec 022).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct At {
    pub id: String,
    pub version: i64,
}

/// A list narrowed by state: `open` (the default), one state, or `all`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateFilter {
    #[serde(default)]
    pub state: Option<String>,
}

// ─────────────────────────── check points and checks ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PointRow {
    pub id: String,
    pub name: String,
    pub unit: Option<String>,
    pub min_value: Option<Decimal>,
    pub max_value: Option<Decimal>,
    pub note: Option<String>,
    /// An accreditation scope item's id, when this point is bound to one.
    #[serde(default)]
    pub scope: Option<String>,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: String,
    pub point: String,
    pub point_name: String,
    pub value: Decimal,
    pub min_value: Option<Decimal>,
    pub max_value: Option<Decimal>,
    pub passed: bool,
    pub made_on: Option<String>,
    pub note: Option<String>,
    pub checked_by: String,
    pub checked_at: String,
    /// The nonconformity a failing check opened, by number.
    pub nonconformity: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    #[serde(flatten)]
    pub row: PointRow,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPoint {
    pub name: String,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub min_value: Option<Decimal>,
    #[serde(default)]
    pub max_value: Option<Decimal>,
    #[serde(default)]
    pub note: Option<String>,
    /// An accreditation scope item's id. Empty means the point is not bound.
    #[serde(default)]
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PointChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub unit: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub min_value: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub max_value: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    /// Set, including to none, only when the request named it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub scope: Option<Option<String>>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCheck {
    /// The check point's id.
    pub id: String,
    pub value: Decimal,
    #[serde(default)]
    pub made_on: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

// ─────────────────────────── nonconformities and incidents ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct NonconformityRow {
    pub id: String,
    /// The company it is of, whose people may own it.
    pub company: String,
    /// `UYG-2026-0001`.
    pub number: String,
    pub title: String,
    pub description: Option<String>,
    /// `manual`, `check`, `result` or `incident`.
    pub source: String,
    /// `minor`, `major` or `critical`.
    pub severity: String,
    /// `open`, `investigating`, `closed` or `cancelled`.
    pub state: String,
    pub owner: Option<String>,
    pub from_check: Option<String>,
    pub from_result: Option<String>,
    pub from_incident: Option<String>,
    pub from_incident_number: Option<String>,
    pub capa_opened: bool,
    pub closing_note: Option<String>,
    pub closed_at: Option<String>,
    pub created_at: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Nonconformity {
    #[serde(flatten)]
    pub row: NonconformityRow,
    pub open: bool,
    pub investigating: bool,
    pub done: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewNonconformity {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub severity: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NonconformityChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub severity: Option<String>,
    /// By the address they sign in with; an empty one clears it.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub owner: Option<Option<String>>,
}

/// Closed or cancelled, with what was done or why.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Closing {
    pub id: String,
    pub version: i64,
    /// For a nonconformity: `closed` (the default) or `cancelled`.
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub closing_note: Option<String>,
}

/// Somebody who may sign in, for a picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub email: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct IncidentRow {
    pub id: String,
    /// `OLY-2026-0001`.
    pub number: String,
    pub title: String,
    pub description: Option<String>,
    pub severity: String,
    /// `open`, `closed` or `escalated`.
    pub state: String,
    pub happened_on: String,
    pub closing_note: Option<String>,
    /// The nonconformity it was escalated to, by id and number.
    pub nonconformity: Option<String>,
    pub nonconformity_number: Option<String>,
    pub created_at: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Incident {
    #[serde(flatten)]
    pub row: IncidentRow,
    pub open: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewIncident {
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub severity: Option<String>,
    #[serde(default)]
    pub happened_on: Option<String>,
}

// ─────────────────────────── complaints ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ComplaintRow {
    pub id: String,
    /// `SK-2026-0001`.
    pub number: String,
    pub partner: Option<String>,
    pub customer_name: String,
    pub title: String,
    pub description: Option<String>,
    pub about: Option<String>,
    pub received_on: String,
    /// `new`, `in_review`, `investigating`, `action`, `resolved`, `closed` or
    /// `rejected`.
    pub state: String,
    pub answer: Option<String>,
    pub reject_reason: Option<String>,
    pub closed_at: Option<String>,
    pub capa_opened: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    pub id: String,
    pub complaint: String,
    pub happened_on: String,
    /// `from_customer` or `to_customer`.
    pub direction: String,
    /// `phone`, `email`, `letter`, `meeting` or `other`.
    pub channel: String,
    pub text: String,
    pub recorded_by: String,
    pub recorded_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Complaint {
    #[serde(flatten)]
    pub row: ComplaintRow,
    pub messages: Vec<Message>,
    /// Not closed or rejected: it may move, change and be written to.
    pub open: bool,
    /// The step after this one, if there is one.
    pub next_state: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewComplaint {
    #[serde(default)]
    pub partner: Option<String>,
    /// The customer's name; the partner's when left out.
    #[serde(default)]
    pub customer_name: Option<String>,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub about: Option<String>,
    #[serde(default)]
    pub received_on: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComplaintChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub about: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub answer: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rejecting {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub reject_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewMessage {
    /// The complaint's id.
    pub id: String,
    #[serde(default)]
    pub happened_on: Option<String>,
    pub direction: String,
    pub channel: String,
    pub text: String,
}

// ─────────────────────────── checklists ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TemplateRow {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub position: i64,
    pub text: String,
    pub required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub id: String,
    pub template_name: String,
    pub state: String,
    pub started_by: String,
    pub started_at: String,
    pub completed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    #[serde(flatten)]
    pub row: TemplateRow,
    pub items: Vec<Item>,
    pub runs: Vec<RunSummary>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTemplate {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TemplateChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<Option<String>>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewItem {
    /// The template's id.
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub required: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RunItem {
    pub id: String,
    pub position: i64,
    pub text: String,
    pub required: bool,
    pub ticked: bool,
    pub note: Option<String>,
    pub ticked_by: Option<String>,
    pub ticked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    #[serde(flatten)]
    pub row: RunSummary,
    pub template: String,
    pub note: Option<String>,
    pub completed_by: Option<String>,
    pub version: i64,
    pub items: Vec<RunItem>,
    pub open: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ticking {
    /// The run's id.
    pub id: String,
    /// The item's number on the run.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
    #[serde(default)]
    pub note: Option<String>,
}
