//! An incoming e-document draft as it crosses the wire (spec 184).
//!
//! Header and line amounts share the draft’s scale. The file itself is not kept: the draft is the
//! supplier, the number, the day, the lines and the tax.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// One draft. `SurrealValue` reads the row; serde names it for the wire.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub supplier_name: String,
    pub supplier_tax: Option<String>,
    pub number: String,
    pub day: String,
    pub currency: String,
    /// Two for drafts received before the scale was recorded and for Peppol.
    pub places: u32,
    pub net_kurus: i64,
    pub vat_kurus: i64,
    pub uuid: String,
    pub order_id: Option<String>,
    pub confirmed: bool,
    pub purchase_invoice: Option<String>,
    pub archived: bool,
    pub version: i64,
}

/// One line of a draft.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DraftLine {
    pub id: String,
    pub position: i64,
    pub name: String,
    pub qty: Decimal,
    pub net_kurus: i64,
    pub vat_kurus: i64,
}

/// The file a caller hands in. The module reads it; it does not keep the bytes.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileIn {
    pub file: String,
}

/// Confirm a draft onto a named purchase order.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmIn {
    pub id: String,
    pub version: i64,
    /// The order's id. Absent, the draft stays a draft.
    #[serde(default)]
    pub order_id: Option<String>,
}

/// What a list may be widened to, alongside the page.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub include_archived: bool,
}

/// One row by id.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

/// One row, at the version the caller read it at.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct At {
    pub id: String,
    pub version: i64,
}
