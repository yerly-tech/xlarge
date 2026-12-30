//! A quote and its lines, as they cross the wire.
//!
//! Every amount here is a `Decimal` and a string on the wire (contract rule
//! 6). A line's amount and a quote's totals are not columns: they are worked
//! out from what the line keeps, every time a quote is read (contract rule 3).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A quote as the database keeps it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct QuoteRow {
    pub id: String,
    pub code: String,
    pub revision: i64,
    pub partner: String,
    pub partner_name: String,
    pub currency: String,
    pub valid_until: Option<String>,
    pub note: Option<String>,
    /// What a loyalty code took off, in whole minor units (spec 178, A54; spec 200).
    pub loyalty_discount: i64,
    /// A percent from 1 to 100, or none (spec 191).
    #[serde(default)]
    pub prepayment_percent: Option<i64>,
    pub state: String,
    pub sent_on: Option<String>,
    pub decided_on: Option<String>,
    pub decided_by: Option<String>,
    pub version: i64,
}

/// A line as the database keeps it: what it was priced with.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LineRow {
    pub id: String,
    pub quote: String,
    pub position: i64,
    /// `panel`, `product` or `text`.
    pub kind: String,
    /// The panel's code or the product's SKU, for a line that offers one.
    pub item: Option<String>,
    /// The panel's code, for a panel's line.
    pub panel: Option<String>,
    /// The product's SKU, for a product's line.
    pub product: Option<String>,
    /// The product's id, so a cost can be asked for without naming stock.
    /// A text line and a panel line have none.
    pub product_id: Option<String>,
    /// The variant this line sells, as an id. The product's default when the
    /// product has none named. A text line and a panel line have none.
    #[serde(default)]
    pub variant: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub unit_price: Decimal,
    pub discount: Decimal,
    pub vat_code: String,
    pub vat_rate: Decimal,
    pub version: i64,
    /// The supplier ships this line to the customer. It never touches a shelf
    /// here (spec 178, C18). A quote line is never one: the column is the
    /// order's.
    #[serde(default)]
    pub dropship: bool,
    /// Priced, shown, and left out of the total until somebody adds it.
    #[serde(default)]
    pub optional: bool,
    /// Counts in the total: every line that is not optional, and an optional
    /// one once a choice row says it was added. An order line is always in.
    #[serde(default = "included_by_default")]
    pub included: bool,
    /// `ordered` or `delivered` (spec 191). A text line, a panel line and a
    /// product written before the field existed are ordered.
    #[serde(default = "ordered_policy")]
    pub invoice_policy: String,
}

fn ordered_policy() -> String {
    "ordered".into()
}

fn included_by_default() -> bool {
    true
}

/// A line with what it comes to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    #[serde(flatten)]
    pub row: LineRow,
    /// Quantity times price, less the discount, rounded half up.
    pub net: Decimal,
    /// The net amount's VAT, rounded half up.
    pub vat: Decimal,
    /// Net and VAT together.
    pub gross: Decimal,
    /// Net minus cost, in whole kurus. Absent when the cost is not known —
    /// never zero standing in for that.
    pub margin: Option<i64>,
    /// Whether `margin` was worked out from a cost. False means unknown.
    pub margin_known: bool,
    /// What a screen prints: the kurus as digits, or `sales.margin.unknown`.
    pub margin_text: String,
    /// What an invoice of this line may take (spec 191). On a quote this is
    /// the ordered quantity. On an order it follows the product's policy.
    pub to_invoice: Decimal,
}

/// What one VAT rate comes to on a quote, for the printed breakdown.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VatShare {
    pub code: String,
    pub rate: Decimal,
    pub base: Decimal,
    pub vat: Decimal,
}

/// A quote, its lines and its totals.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    #[serde(flatten)]
    pub row: QuoteRow,
    /// `TKF-2026-0001`, or `TKF-2026-0001 R1` for a revision.
    pub label: String,
    pub lines: Vec<Line>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub vat_by_rate: Vec<VatShare>,
    /// How many places the currency's amounts are written to.
    pub places: i64,
    /// What a screen offers: corrections and lines while a draft, a decision
    /// while sent, a revision while sent or rejected.
    pub draft: bool,
    pub sent: bool,
    pub sendable: bool,
    pub acceptable: bool,
    pub revisable: bool,
    /// Accepted and with no order written from it yet (spec 015).
    pub orderable: bool,
    /// The order written from it, as a link: none or one.
    pub orders: Vec<QuoteRef>,
    /// A committed down-payment intent whose outside call has not completed.
    pub payment_pending: bool,
    pub can_retry_payment: bool,
}

/// One line on its own screen: what it comes to, and the quote it is on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineView {
    #[serde(flatten)]
    pub line: Line,
    pub quote_label: String,
    /// The quote as a one-row list, so the line's screen leads back to it.
    pub quote_ref: Vec<QuoteRef>,
    pub draft: bool,
}

/// What a line would be written with where nobody typed it, before it is: the
/// quote's number, what is offered by its code and name, its unit, VAT rate and
/// unit price, and the currency that is in.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinePrice {
    pub quote_label: String,
    pub product_label: Option<String>,
    pub panel_label: Option<String>,
    /// The variant's code, when the line names one.
    pub variant_label: Option<String>,
    pub unit: Option<String>,
    pub vat_code: Option<String>,
    pub vat_rate: Option<Decimal>,
    pub unit_price: Option<Decimal>,
    pub currency: String,
}

/// A quote, named: where a line's screen leads back to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteRef {
    pub id: String,
    pub label: String,
}

/// A quote as a list shows it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteSummary {
    pub id: String,
    pub label: String,
    pub partner_name: String,
    pub state: String,
    pub currency: String,
    pub valid_until: Option<String>,
    pub lines: usize,
    pub gross: Decimal,
    pub version: i64,
}

/// A new quote: for a customer, in the workspace's own currency unless
/// another is chosen.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewQuote {
    pub partner: String,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub valid_until: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// A percent from 1 to 100, or none (spec 191). A number box sends the
    /// digits as text.
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub prepayment_percent: Option<i64>,
}

/// What may change on a draft quote, and which of it was mentioned.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuoteChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub partner: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub valid_until: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    /// Set when the caller mentioned it. None inside clears the percent.
    /// A number box sends the digits as text; an empty box clears it.
    #[serde(default, deserialize_with = "mentioned_percent")]
    pub prepayment_percent: Option<Option<i64>>,
}

/// Present key: a percent, or none when the box was emptied. A missing key
/// never calls this, so `None` still means "leave it".
fn mentioned_percent<'de, D>(deserializer: D) -> Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    xlarge_platform::wire::optional_whole(deserializer).map(Some)
}

/// A new line on a draft quote. `id` is the quote's, as a form on the quote's
/// own screen sends it. A panel or a product fills in its words, price and
/// VAT rate when they are left out.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLine {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    /// A test panel's code.
    #[serde(default)]
    pub panel: Option<String>,
    /// A product's SKU.
    #[serde(default)]
    pub product: Option<String>,
    /// A variant's id. The product's default when left out.
    #[serde(default)]
    pub variant: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    pub qty: Decimal,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub unit_price: Option<Decimal>,
    #[serde(default)]
    pub discount: Option<Decimal>,
    /// A sales VAT rate's code.
    #[serde(default)]
    pub vat_code: Option<String>,
}

/// What may change on a line of a draft quote.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LineChange {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub qty: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub unit: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub unit_price: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub discount: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub vat_code: Option<String>,
    /// The supplier ships this line to the customer (spec 178, C18). Absent
    /// leaves the line as it was. A quote ignores it.
    #[serde(default)]
    pub dropship: Option<bool>,
}

/// Which quotes a list shows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub state: Option<String>,
    /// A partner's id: their quotes only.
    #[serde(default)]
    pub partner: Option<String>,
}

/// What a product or a test panel sells for. `id` names the row with its
/// table, `product:…` or `test_panel:…`, as `sales.price_of` answers it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Price {
    pub id: String,
    pub price: Option<Decimal>,
    pub vat: Option<String>,
    /// The workspace's own currency, which a list price is in.
    pub currency: String,
}

/// Which product or panel a price is asked of: the screen's subject.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceOf {
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub panel: Option<String>,
}

/// A product's or a panel's list price and VAT rate, corrected in place.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingPrice {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub price: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub vat: Option<Option<String>>,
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

/// A year's quotes in figures (spec 013): how many were written, sent,
/// accepted and rejected, the share of the decided ones that were won, and
/// what the accepted ones came to before tax, per currency. Worked out from
/// the quotes themselves, never kept (docs/invariants.md 345).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Figures {
    pub year: i32,
    pub total: usize,
    pub draft: usize,
    pub sent: usize,
    pub accepted: usize,
    pub rejected: usize,
    pub superseded: usize,
    /// Accepted as a per cent of accepted and rejected, to one place; none —
    /// not nought — while nothing was decided (docs/invariants.md 344).
    pub win_rate: Option<Decimal>,
    pub accepted_value: Vec<Amount>,
    /// The same, as one line a figure can show: `12500.00 TRY · 300.00 EUR`.
    pub accepted_value_text: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Amount {
    pub currency: String,
    pub amount: Decimal,
}

/// Which year's figures: the workspace's this year when left out.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FiguresOf {
    #[serde(default)]
    pub year: Option<i32>,
}
