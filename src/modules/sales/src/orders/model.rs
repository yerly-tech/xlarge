//! What an order is, as it is stored and as screens read it.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::model::{Line, QuoteRef, VatShare};

pub(super) const ORDER_FIELDS: &str = "record::id(id) AS id, code, \
     record::id(partner) AS partner, partner.name AS partner_name, currency, \
     IF quote = NONE THEN NONE ELSE record::id(quote) END AS quote, \
     IF quote = NONE THEN NONE ELSE quote.code END AS quote_code, \
     note, loyalty_discount ?? 0 AS loyalty_discount, prepayment_percent, prepayment_state, state, confirmed_on, cancelled_on, \
     IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson, \
     IF subscription = NONE THEN NONE ELSE record::id(subscription) END AS subscription, \
     IF subscription = NONE THEN NONE ELSE subscription.code END AS subscription_code, \
     period_on, version";

/// A quote line's projection, with the order where the quote was: the same
/// `LineRow`, so an order's lines are worked out by the quote's arithmetic.
pub(super) const LINE_FIELDS: &str = "record::id(id) AS id, record::id(sales_order) AS quote, position, \
     IF panel != NONE THEN 'panel' ELSE IF product != NONE THEN 'product' ELSE 'text' END \
         AS kind, \
     IF panel != NONE THEN panel.code ELSE IF product != NONE THEN product.sku ELSE NONE END \
         AS item, \
     IF panel != NONE THEN panel.code ELSE NONE END AS panel, \
     IF product != NONE THEN product.sku ELSE NONE END AS product, \
     IF product != NONE THEN record::id(product) ELSE NONE END AS product_id, \
     IF variant != NONE THEN record::id(variant) ELSE NONE END AS variant, \
     description, qty, unit, unit_price, discount, vat_code, vat_rate, version, \
     dropship ?? false AS dropship, \
     false AS optional, true AS included, \
     IF product = NONE THEN 'ordered' ELSE product.invoice_policy ?? 'ordered' END \
         AS invoice_policy";

/// An order as it is stored.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderRow {
    pub id: String,
    /// `SIP-2026-0001`.
    pub code: String,
    pub partner: String,
    pub partner_name: String,
    pub currency: String,
    /// The accepted quote it was written from, if it was.
    pub quote: Option<String>,
    pub quote_code: Option<String>,
    pub note: Option<String>,
    /// What a loyalty code took off, in whole minor units (spec 178, A54; spec 200).
    pub loyalty_discount: i64,
    /// Copied from the quote. A hand-written order has none (spec 191).
    #[serde(default)]
    pub prepayment_percent: Option<i64>,
    /// `due` until the prepayment is paid, then `paid`. None when no percent.
    #[serde(default)]
    pub prepayment_state: Option<String>,
    /// `draft`, `confirmed` or `cancelled`.
    pub state: String,
    pub confirmed_on: Option<String>,
    pub cancelled_on: Option<String>,
    /// Who sold it, by e-mail (spec 018).
    pub salesperson: Option<String>,
    /// The subscription that wrote it, and the period it is for.
    pub subscription: Option<String>,
    pub subscription_code: Option<String>,
    pub period_on: Option<String>,
    pub version: i64,
}

/// An order, its lines and what they come to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[serde(flatten)]
    pub row: OrderRow,
    pub lines: Vec<Line>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub vat_by_rate: Vec<VatShare>,
    pub places: i64,
    pub draft: bool,
    pub confirmable: bool,
    pub cancellable: bool,
    pub awaiting_payment: bool,
    pub cancelled_awaiting_payment: bool,
    pub instructions: Option<String>,
    pub confirmed: bool,
    pub cancelled: bool,
    /// Whether the quote it came from can be opened from it: a list, so a
    /// screen draws a link for each and nothing for none.
    pub from_quote: Vec<QuoteRef>,
}

/// One row of the orders list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderSummary {
    pub id: String,
    pub code: String,
    pub partner_name: String,
    pub state: String,
    pub currency: String,
    pub lines: usize,
    pub gross: Decimal,
    pub version: i64,
}

/// One line of an order, what it comes to, and the order it is on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderLineView {
    #[serde(flatten)]
    pub line: Line,
    pub order_code: String,
    pub order_ref: Vec<QuoteRef>,
    pub vat_editable: bool,
    pub read_only: bool,
    pub draft: bool,
    /// Confirmed, and not yet the end of the order: a new line and its VAT
    /// can still change (spec 178, A40).
    pub confirmed: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewOrder {
    pub partner: String,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OrderChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub partner: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    /// Who sold it, by e-mail (spec 018).
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub salesperson: Option<String>,
}
