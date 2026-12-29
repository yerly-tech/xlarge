//! Subcontracting as it crosses the wire (spec 117).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Subcontractor {
    pub id: String,
    pub partner: String,
    pub partner_name: String,
    pub specialty: Option<String>,
    /// The place they hold for the company the reader works in, by code. None
    /// where another company than the first has not sent to them yet.
    pub place: Option<String>,
    pub note: Option<String>,
    pub archived: bool,
    pub version: i64,
    /// Archived, then the partner's name: where this row sits in the list.
    /// The same string the page compares. Not part of the answer.
    #[serde(default, skip_serializing)]
    pub list_key: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSubcontractor {
    /// The supplier, by its code or id.
    pub partner: String,
    #[serde(default)]
    pub specialty: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// A subcontractor revised at the version read: specialty and note when they
/// were sent (an emptied box clears them), archived when it was sent.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SubcontractorChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub specialty: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    #[serde(default)]
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SentPart {
    pub sku: String,
    pub lot: Option<String>,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderRow {
    pub id: String,
    pub code: String,
    pub subcontractor: String,
    pub partner: String,
    pub partner_name: String,
    /// The place of stock's the components stand at, by code. None where
    /// another company than the first has not sent this order yet.
    pub place: Option<String>,
    pub bill: String,
    pub sku: String,
    pub qty: Decimal,
    pub fee: Decimal,
    pub shelf: String,
    pub note: Option<String>,
    pub state: String,
    pub parts: Vec<SentPart>,
    pub materials: Option<Decimal>,
    pub worth: Option<Decimal>,
    /// Exposed through feeTotal, which also covers open and legacy orders.
    #[serde(skip_serializing)]
    pub(crate) posted_fee: Option<Decimal>,
    pub lot: Option<String>,
    pub sent_on: Option<String>,
    pub received_on: Option<String>,
    /// The purchase order raised for the fee when this was sent (spec 178,
    /// C27). None on a draft.
    #[serde(default)]
    pub purchase_order: Option<String>,
    pub created_at: DateTime<Utc>,
    pub version: i64,
}

/// One order open: its row, the components it takes, and what may be done
/// with it now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[serde(flatten)]
    pub row: OrderRow,
    /// Not `rows`: an answer with rows is read as a list. What the bill
    /// takes for this quantity, before it is sent; what was sent after.
    #[serde(rename = "items")]
    pub components: Vec<SentPart>,
    pub fee_total: Decimal,
    pub draft: bool,
    pub sent: bool,
    pub received: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewOrder {
    /// The subcontractor, by its id.
    pub subcontractor: String,
    /// The bill, by its id.
    pub bill: String,
    pub qty: Decimal,
    /// The fee a unit, in the workspace's currency.
    pub fee: Decimal,
    /// The internal place of stock's, by code; the first one where none.
    #[serde(default)]
    pub shelf: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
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

/// A link the workshop gives a subcontractor (spec 178, C27): the secret is
/// shown once and the row keeps only its digest.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssuedLink {
    pub subcontractor: String,
    pub link: String,
    pub secret_link: String,
    pub secret: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForSubcontractor {
    /// The subcontractor, by its partner id.
    pub subcontractor: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Opening {
    /// The secret in the link, with or without its path.
    pub link: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub session: serde_json::Value,
    pub link: String,
    pub subcontractor: String,
}

/// What the subcontractor says came back.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Returned {
    pub order: String,
    pub qty: Decimal,
    pub lot: Option<String>,
    pub note: Option<String>,
    pub returned_on: String,
    pub recorded_by: String,
    pub recorded_at: DateTime<Utc>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordingReturn {
    /// The order's id.
    pub id: String,
    pub qty: Decimal,
    #[serde(default)]
    pub lot: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// One order as the subcontractor's portal shows it, with what they said came
/// back when they have said it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalOrder {
    #[serde(flatten)]
    pub row: OrderRow,
    pub returned: Option<Returned>,
}
