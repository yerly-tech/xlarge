//! A service job as it crosses the wire (spec 090). People are named by
//! their e-mail address, as a nonconformity's owner is (spec 022).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// One line of a job: a part off its shelf, or hours of labour.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Used {
    pub kind: String,
    pub product: Option<String>,
    pub sku: Option<String>,
    pub name: String,
    pub qty: Decimal,
    pub price: Decimal,
    pub vat: String,
    pub rate: Decimal,
    pub chargeable: bool,
}

/// A job's row.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct JobRow {
    pub id: String,
    pub code: String,
    pub partner: String,
    pub partner_name: Option<String>,
    pub site: Option<String>,
    pub technician: Option<String>,
    /// The account given the job, which is who may start and complete it.
    pub technician_id: Option<String>,
    pub planned_at: chrono::DateTime<chrono::Utc>,
    pub planned_on: String,
    pub shelf: String,
    pub description: String,
    pub state: String,
    pub used: Vec<Used>,
    pub note: Option<String>,
    pub reason: Option<String>,
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
    pub done_at: Option<chrono::DateTime<chrono::Utc>>,
    pub invoice: Option<String>,
    /// Whose job it is: its people, its invoice, its shelf. Not said to a
    /// caller, who reads only the jobs of their own companies.
    #[serde(skip_serializing, default)]
    pub company: String,
    pub version: i64,
}

/// A line as a screen shows it, with what it comes to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedView {
    pub position: usize,
    #[serde(flatten)]
    pub line: Used,
    pub net: Decimal,
    pub tax: Decimal,
    pub gross: Decimal,
}

/// A job, its lines and their totals, and what may be done with it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    #[serde(flatten)]
    pub row: JobRow,
    #[serde(rename = "items")]
    pub views: Vec<UsedView>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    /// What the customer is charged: the chargeable lines'.
    pub charged: Decimal,
    pub open: bool,
    pub planned: bool,
    pub in_progress: bool,
    pub done: bool,
    pub invoiceable: bool,
    pub can_work: bool,
    pub can_start: bool,
    pub can_complete: bool,
    pub can_reassign: bool,
    pub time_only: bool,
}

/// A job planned for a customer.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewJob {
    pub partner: String,
    /// A day and a time where the workspace is, `2026-10-14T10:00`.
    pub planned_at: String,
    pub description: String,
    /// The partner's address when none.
    #[serde(default)]
    pub site: Option<String>,
    #[serde(default)]
    pub technician: Option<String>,
    /// An internal place of stock's, by code; the first one when none.
    #[serde(default)]
    pub shelf: Option<String>,
}

/// A job planned again, given to another, or both.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rescheduling {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub planned_at: Option<String>,
    /// Local time on the existing day, from the technician's form.
    #[serde(default)]
    pub planned_time: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub technician: Option<Option<String>>,
}

/// What a job's card changes: its words.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct JobChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub site: Option<Option<String>>,
    #[serde(default)]
    pub shelf: Option<String>,
}

/// A part off the job's shelf.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPart {
    pub id: String,
    pub version: i64,
    /// The product's SKU or barcode.
    pub product: String,
    pub qty: Decimal,
    /// Its list price when none.
    #[serde(default)]
    pub price: Option<Decimal>,
    /// Its list price's VAT rate when none.
    #[serde(default)]
    pub vat: Option<String>,
    #[serde(default)]
    pub chargeable: Option<bool>,
}

/// Hours of labour.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLabour {
    pub id: String,
    pub version: i64,
    pub description: String,
    pub hours: Decimal,
    pub rate: Decimal,
    pub vat: String,
    #[serde(default)]
    pub chargeable: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LineGone {
    pub id: String,
    pub version: i64,
    /// Counted from one; a screen's number box sends it as text.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Completing {
    pub id: String,
    pub version: i64,
    pub note: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cancelling {
    pub id: String,
    pub version: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

/// Which jobs a list shows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobFilter {
    #[serde(default)]
    pub state: Option<String>,
    /// By e-mail.
    #[serde(default)]
    pub technician: Option<String>,
    #[serde(default)]
    pub day: Option<String>,
}

/// One technician's day.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TechnicianDay {
    pub day: String,
    pub technician: String,
    pub jobs: usize,
    /// The jobs' numbers, in their order.
    pub codes: String,
}

/// Somebody who may sign in, for a picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub email: String,
    pub name: String,
}

/// What an invoice made.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invoiced {
    pub invoice: String,
    pub lines: usize,
}
