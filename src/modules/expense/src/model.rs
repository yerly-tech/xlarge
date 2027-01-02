//! Expense claims as they cross the wire (spec 113). People who sign in are
//! named by their e-mail address.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: String,
    /// A name the owner typed, or a dictionary code for one of the six sown.
    pub name: String,
    pub account: String,
    pub position: i64,
    pub archived: bool,
    /// The sales product a re-invoiced expense of this category is written as,
    /// by SKU (spec 178, A40). Empty means the category is not re-invoiced.
    #[serde(default)]
    pub reinvoice_product: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCategory {
    pub name: String,
    #[serde(default)]
    pub account: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CategoryChange {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    /// The re-invoice product, by SKU or id. Empty clears it. Absent leaves it.
    #[serde(default)]
    pub reinvoice_product: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ClaimRow {
    pub id: String,
    pub code: String,
    /// The company this claim belongs to (spec 189). Approving and paying
    /// post into its books.
    pub company: String,
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub title: String,
    pub period: String,
    pub currency: String,
    pub state: String,
    pub asked: Option<Decimal>,
    pub submitted_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub refused_by: Option<String>,
    pub refused_at: Option<DateTime<Utc>>,
    pub approved_by: Option<String>,
    pub approved_at: Option<DateTime<Utc>>,
    pub approved_on: Option<String>,
    pub posted_on: Option<String>,
    pub paid_by: Option<String>,
    pub paid_at: Option<DateTime<Utc>>,
    pub paid_on: Option<String>,
    pub paid_from: Option<String>,
    /// The company card that paid it (spec 178), and where it settles.
    pub card: Option<String>,
    pub card_account: Option<String>,
    /// Re-invoiced to a customer (spec 178, A40): their name, the project, and
    /// the record whose lines sit on a sales order or a draft invoice.
    pub bill_to: Option<String>,
    pub project: Option<String>,
    pub reinvoice: Option<String>,
    pub reinvoiced_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub version: i64,
    /// Read from its lines, never kept.
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub lines: i64,
}

/// A claim as a list shows it: its row, and the word it stands at (a draft
/// sent back reads as refused until it is submitted again).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    #[serde(flatten)]
    pub row: ClaimRow,
    pub standing: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LineRow {
    pub id: String,
    pub claim: String,
    /// The claim's own currency, every line's amounts in it.
    pub currency: String,
    pub day: String,
    pub category: String,
    pub category_name: String,
    pub account: String,
    pub gross: Decimal,
    pub vat_code: Option<String>,
    pub vat_rate: Decimal,
    pub vat: Decimal,
    pub net: Decimal,
    pub note: Option<String>,
    pub file: Option<String>,
    pub file_name: Option<String>,
    pub read: bool,
}

/// One category's part of a claim: what approving it posts.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ByCategory {
    pub category: String,
    pub category_name: String,
    pub account: String,
    /// The claim's own currency.
    pub currency: String,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
}

/// One claim open: its row, its lines, its totals by category, and what may
/// be done with it now by whoever is reading it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Claim {
    #[serde(flatten)]
    pub listed: Listed,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub lines: Vec<LineRow>,
    pub by_category: Vec<ByCategory>,
    pub draft: bool,
    pub mine: bool,
    pub may_submit: bool,
    pub may_decide: bool,
    pub may_pay: bool,
    pub may_reinvoice: bool,
    /// The workspace has a model to read a receipt with (spec 033); no
    /// model, no button.
    pub may_read: bool,
    pub sent_back: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewClaim {
    pub title: String,
    /// `2026-10`; this month where none.
    #[serde(default)]
    pub period: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimChange {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub period: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimFilter {
    #[serde(default)]
    pub state: Option<String>,
    /// `mine` (the default for whoever may not see everybody's) or `all`.
    #[serde(default)]
    pub whose: Option<String>,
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
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Refusing {
    pub id: String,
    pub version: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Paying {
    pub id: String,
    pub version: i64,
    /// The account it was paid from, by its code: 100 the cash, 102 a bank.
    #[serde(default)]
    pub account: Option<String>,
    /// The workspace's day it was paid on; today where none.
    #[serde(default)]
    pub day: Option<String>,
}

/// A company card the workspace pays with (spec 178).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,
    pub name: String,
    pub account: String,
    pub last_four: Option<String>,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCard {
    pub name: String,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub last_four: Option<String>,
}

/// Put a claim on a company card, or take it off one.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CardOnClaim {
    pub id: String,
    pub version: i64,
    /// The card, by its id or its name; empty takes it off.
    #[serde(default)]
    pub card: Option<String>,
}

/// Re-invoice an approved or paid claim to a customer (spec 178).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReInvoicing {
    pub id: String,
    /// The customer, by partner code or id.
    pub customer: String,
    #[serde(default)]
    pub project: Option<String>,
    /// An open sales order of this customer, by its number or its id. Absent
    /// uses the only open order, or writes a new draft when there is none.
    #[serde(default)]
    pub order: Option<String>,
}

/// One advance as a screen lists it (spec 178).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Advance {
    pub id: String,
    pub code: String,
    /// The company that gave the money, `company:the` before the field.
    pub company: String,
    pub person: String,
    pub email: String,
    pub name: Option<String>,
    pub currency: String,
    pub amount: Decimal,
    pub remaining: Decimal,
    pub given_on: String,
    pub from_account: String,
    pub state: String,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAdvance {
    /// The person, by address or id.
    pub person: String,
    pub amount: Decimal,
    /// The workspace's day it was given; today where none.
    #[serde(default)]
    pub day: Option<String>,
    /// The account it came from: 100 the cash, 102 a bank.
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// Settle an approved claim against an open advance (spec 178).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Settling {
    pub advance: String,
    pub claim: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvanceFilter {
    #[serde(default)]
    pub person: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLine {
    /// The claim.
    pub id: String,
    pub day: String,
    /// The category, by its id or its name.
    pub category: String,
    pub gross: Decimal,
    /// A purchase VAT code of the workspace's (`KDV20`); none for no VAT.
    #[serde(default)]
    pub vat_code: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// The receipt, as the attachment's id the upload answered with.
    #[serde(default)]
    pub file: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LineChange {
    pub id: String,
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub gross: Option<Decimal>,
    /// Empty for no VAT.
    #[serde(default)]
    pub vat_code: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
}

/// One line open: its row, its claim, and whether it may be changed.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    #[serde(flatten)]
    pub row: LineRow,
    pub claim_code: String,
    pub claim_ref: Vec<serde_json::Value>,
    pub draft: bool,
    pub has_file: bool,
}

/// A receipt to read into a new line of a claim (decision 5).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reading {
    /// The claim.
    pub id: String,
    /// The receipt's picture, as the attachment's id the upload answered with.
    pub file: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}
