//! Purchase orders, receipts and material requests as they cross the wire
//! (spec 019).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A purchase order's own fields, as the database keeps them.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderRow {
    pub id: String,
    /// `SAS-2026-0001`.
    pub code: String,
    pub partner: String,
    pub partner_name: String,
    pub currency: String,
    pub note: Option<String>,
    /// `draft`, `waiting`, `approved`, `partly_received`, `received` or
    /// `cancelled`.
    pub state: String,
    pub request: Option<String>,
    pub approved_by: Option<String>,
    pub approved_at: Option<chrono::DateTime<chrono::Utc>>,
    pub cancelled_on: Option<String>,
    /// `ordered` or `received`: the quantity a bill may cover (spec 178).
    #[serde(default = "billing_received")]
    pub billing: String,
    /// Its terms and lines stay put. Receiving and cancelling still move.
    #[serde(default)]
    pub locked: bool,
    /// The supplier ships this order to the customer (spec 178, C18). It is
    /// not received onto a shelf.
    #[serde(default)]
    pub dropship: bool,
    /// The sales order this was raised for, by id. None on an order a person
    /// wrote. Text, because purchase does not depend on sales.
    #[serde(default)]
    pub origin: Option<String>,
    /// The supplier's e-despatch number. We store it; we do not issue it.
    #[serde(default)]
    pub supplier_despatch: Option<String>,
    /// A subcontracting fee (spec 178, C27). A service, not received onto a
    /// shelf. The supplier's invoice carries the VAT.
    #[serde(default)]
    pub service: bool,
    pub version: i64,
}

fn billing_received() -> String {
    "received".into()
}

/// One line, what it comes to, and how much of it arrived.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderLine {
    pub id: String,
    pub position: i64,
    /// Only on a line raised from an award. True when the offer left its price blank.
    #[serde(default)]
    pub list_price_used: Option<bool>,
    /// The product's SKU.
    pub product: String,
    /// The variant this line buys, as an id. The product's default when none
    /// is named.
    #[serde(default)]
    pub variant: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub unit_price: Decimal,
    /// A percent taken off the line, from 0 to 100.
    pub discount: Decimal,
    /// The day this line was expected to arrive.
    pub expected_on: Option<String>,
    pub vat_code: String,
    pub vat_rate: Decimal,
    pub net: Decimal,
    pub received: Decimal,
    pub left: Decimal,
    pub version: i64,
}

/// An order, its lines, its net, and what a screen may do with it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[serde(flatten)]
    pub row: OrderRow,
    pub lines: Vec<OrderLine>,
    pub net: Decimal,
    pub draft: bool,
    pub waiting: bool,
    pub needs_role: Option<String>,
    /// Its lines may change: a draft, or approved with nothing received yet.
    pub open: bool,
    /// Something may still arrive for it.
    pub receivable: bool,
    pub cancellable: bool,
    /// The supplier's invoices entered on it (spec 079).
    pub invoices: Vec<SupplierInvoice>,
    /// Something that arrived for it is not billed yet.
    pub billable: bool,
    /// The quantity a bill may cover: the lines' quantity, or what arrived.
    pub billable_qty: Decimal,
    /// What arrived differs from the quantity the billing rule covers.
    pub qty_warns: bool,
    /// Its terms can still be changed.
    pub unlocked: bool,
    pub unlockable: bool,
    pub submittable: bool,
    /// It may be e-mailed to its supplier: approved, and not cancelled.
    pub sendable: bool,
    /// A supplier's invoice was entered on it.
    pub invoiced: bool,
}

/// A supplier's invoice, as the order it was entered on lists it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SupplierInvoice {
    pub id: String,
    /// The supplier's own number.
    pub number: String,
    pub day: String,
    /// As its paper says, in the order's currency.
    pub currency: String,
    pub net: Decimal,
    pub vat: Decimal,
    /// The same in the workspace's currency, at the rate of its day.
    pub net_base: Decimal,
    pub vat_base: Decimal,
    /// What the receipts it billed were worth when they arrived.
    pub received: Decimal,
    /// What it asks beyond them; below nought, what it asks below them.
    pub difference: Decimal,
    /// What is still open on it, worked out and never stored (spec 142).
    pub open: Decimal,
    /// What a return leaves over: what the supplier owes the workspace.
    pub credit: Decimal,
}

/// A supplier's invoice entered on an order: it bills every receipt of the
/// order not billed yet.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSupplierInvoice {
    /// The order's id.
    pub id: String,
    pub number: String,
    pub day: String,
    /// What the paper says the goods came to without VAT, in the order's
    /// currency; the receipts at the order's prices when left out.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_decimal")]
    pub net: Option<Option<Decimal>>,
    /// The VAT on the paper; the receipts at the lines' VAT rates when left
    /// out.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_decimal")]
    pub vat: Option<Option<Decimal>>,
}

/// A line still open past the day it was expected (spec 178).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LateLine {
    pub order: String,
    pub code: String,
    pub partner_name: String,
    pub line: String,
    pub product: String,
    pub expected_on: String,
    pub qty: Decimal,
    pub left: Decimal,
}

/// A row of the list.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderSummary {
    pub id: String,
    pub code: String,
    pub partner_name: String,
    pub currency: String,
    pub state: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewOrder {
    /// The supplier, by id.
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
    #[serde(default)]
    pub partner: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    /// The supplier's e-despatch number (spec 178, C18). Absent leaves it.
    /// Only a dropship order keeps one.
    #[serde(default)]
    pub supplier_despatch: Option<String>,
}

/// The supplier's e-despatch number, stored on a dropship order (spec 178, C18).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DespatchNote {
    pub id: String,
    pub number: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLine {
    /// The order's id.
    pub id: String,
    /// The product's SKU.
    pub product: String,
    /// A variant's id. The product's default when left out.
    #[serde(default)]
    pub variant: Option<String>,
    pub qty: Decimal,
    /// The unit it is ordered in, by its code; the product's own when left out.
    #[serde(default)]
    pub unit: Option<String>,
    pub unit_price: Decimal,
    /// A percent taken off the line, from 0 to 100. None is no discount.
    #[serde(default)]
    pub discount: Option<Decimal>,
    /// The day the line is expected to arrive, `2026-11-11`.
    #[serde(default)]
    pub expected_on: Option<String>,
    pub vat_code: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LineChange {
    /// The line's id.
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub qty: Option<Decimal>,
    #[serde(default)]
    pub unit_price: Option<Decimal>,
    /// A percent taken off the line, from 0 to 100.
    #[serde(default)]
    pub discount: Option<Decimal>,
    /// The day the line is expected to arrive.
    #[serde(default)]
    pub expected_on: Option<String>,
}

/// One line as its own screen shows it, with its order.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineView {
    pub can_receive: bool,
    #[serde(flatten)]
    pub line: OrderLine,
    pub order: String,
    pub order_code: String,
    pub open: bool,
    pub receivable: bool,
}

/// Goods arriving for one line.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receiving {
    /// The line's id.
    pub id: String,
    pub qty: Decimal,
    /// The shelf's code.
    pub place: String,
    #[serde(default)]
    pub lot: Option<String>,
    #[serde(default)]
    pub produced_on: Option<String>,
    #[serde(default)]
    pub expires_on: Option<String>,
}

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

/// Which quantity a bill may cover, at the order's version.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBilling {
    pub id: String,
    pub version: i64,
    /// `ordered` or `received`.
    pub billing: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderFilter {
    #[serde(default)]
    pub state: Option<String>,
}

/// A material request.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub id: String,
    /// `TAL-2026-0001`.
    pub code: String,
    /// Who asked, by e-mail.
    pub requester: String,
    #[serde(default, skip_serializing)]
    pub(crate) requester_id: String,
    /// The product's SKU.
    pub product: String,
    pub product_name: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub note: Option<String>,
    pub needed_by: Option<String>,
    /// `pending`, `approved`, `rejected`, `preparing`, `ready` or `delivered`.
    pub state: String,
    pub decided_by: Option<String>,
    pub decided_at: Option<chrono::DateTime<chrono::Utc>>,
    pub preparing_at: Option<chrono::DateTime<chrono::Utc>>,
    pub ready_at: Option<chrono::DateTime<chrono::Utc>>,
    pub delivered_at: Option<chrono::DateTime<chrono::Utc>>,
    pub purchase_order: Option<String>,
    pub purchase_order_code: Option<String>,
    pub version: i64,
}

/// A request and what a screen may do with it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestView {
    #[serde(flatten)]
    pub request: Request,
    pub pending: bool,
    /// The store's next step: preparing, ready or delivered.
    pub advanceable: bool,
    /// Approved, and no order written from it yet.
    pub orderable: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRequest {
    /// The product's SKU.
    pub product: String,
    pub qty: Decimal,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    /// The day it is needed by, past which its asker is told (spec 117).
    #[serde(default)]
    pub needed_by: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestFilter {
    #[serde(default)]
    pub state: Option<String>,
    /// Who asked, by e-mail.
    #[serde(default)]
    pub requester: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Ordering {
    /// The request's id.
    pub id: String,
    /// The supplier, by id.
    pub partner: String,
}

/// What one receipt brought: the form's own fields as they were kept, and
/// where the line now stands.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Received {
    /// The order's id, for the chain.
    pub order: String,
    pub line: String,
    pub qty: Decimal,
    pub place: String,
    pub lot: Option<String>,
    pub expires_on: Option<String>,
    /// What it cost in the workspace's currency, without VAT.
    pub value: Decimal,
    pub received: Decimal,
    pub left: Decimal,
}

/// A request for quotation's own fields (spec 025).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RfqRow {
    pub id: String,
    /// `TT-2026-0001`.
    pub code: String,
    pub product: String,
    pub product_name: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub currency: String,
    pub needed_by: Option<String>,
    pub note: Option<String>,
    /// `draft`, `open`, `awarded` or `closed`.
    pub state: String,
    pub winner: Option<String>,
    pub winner_name: Option<String>,
    pub purchase_order: Option<String>,
    pub purchase_order_code: Option<String>,
    pub version: i64,
}

/// One supplier's offer against a request.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub id: String,
    pub rfq: String,
    pub rfq_code: String,
    pub partner: String,
    pub partner_name: String,
    pub unit_price: Option<Decimal>,
    pub discount: Decimal,
    /// A unit price for each further line, in order. Empty when the request
    /// is one product and this price is `unit_price`.
    #[serde(default)]
    pub line_prices: Vec<Option<Decimal>>,
    pub currency: String,
    pub lead_days: Option<i64>,
    pub note: Option<String>,
    pub created_at: String,
    /// The one picked.
    pub winner: bool,
    /// The cheapest of the request's offers, worked out (docs/invariants.md
    /// 319); the earlier of two at one price.
    pub cheapest: bool,
    /// May still be picked: the request is open or awarded, it is not the
    /// winner, and no order was raised.
    pub pickable: bool,
}

/// A request with its offers.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rfq {
    #[serde(flatten)]
    pub row: RfqRow,
    pub quotes: Vec<Quote>,
    /// Each line against each offer: the header product first, then the
    /// further lines. The cheapest of a line is worked out, never stored.
    pub comparison: Vec<LineQuote>,
    /// A unit price for each further product in request order.
    #[serde(default)]
    pub price_boxes: Vec<serde_json::Value>,
    /// The cheapest offer's supplier and price, worked out.
    pub cheapest_name: Option<String>,
    pub cheapest_price: Option<Decimal>,
    pub comparison_currency: String,
    pub missing_rate: bool,
    pub openable: bool,
    pub closable: bool,
    pub quotable: bool,
    pub needs_vat: bool,
    pub orderable: bool,
    /// It may be e-mailed to a supplier: open for offers.
    pub mailable: bool,
}

/// A request for quotation, and the supplier it is sent to.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToSupplier {
    /// The request's id.
    pub id: String,
    /// The supplier, by id.
    pub partner: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRfq {
    /// The product's SKU.
    pub product: String,
    pub qty: Decimal,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub currency: Option<String>,
    #[serde(default)]
    pub needed_by: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewQuote {
    /// The request's id.
    pub id: String,
    /// The supplier, by id.
    pub partner: String,
    #[serde(default)]
    pub currency: Option<String>,
    pub unit_price: Option<Decimal>,
    #[serde(default)]
    pub discount: Option<Decimal>,
    /// One price per further line, in order. Empty on a one-product request.
    #[serde(default)]
    pub line_prices: Vec<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    pub lead_days: Option<i64>,
    #[serde(default)]
    pub note: Option<String>,
}

/// One line of a request beside one offer, for the comparison.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineQuote {
    pub product: String,
    pub product_name: String,
    pub qty: Decimal,
    pub partner_name: String,
    pub unit_price: Decimal,
    pub currency: String,
    pub discount: Decimal,
    /// The lowest price given for this line. The earlier offer wins a tie.
    pub cheapest: bool,
}

/// A further line on a draft request.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRfqLine {
    /// The request's id.
    pub id: String,
    pub version: i64,
    /// The product's SKU.
    pub product: String,
    pub qty: Decimal,
    #[serde(default)]
    pub unit: Option<String>,
}

/// A supplier scored for a period (spec 025).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Evaluation {
    pub id: String,
    pub partner: String,
    pub partner_name: String,
    pub period: String,
    pub quality: i64,
    pub delivery: i64,
    pub price: i64,
    /// Percent of that period's dated receipts that arrived on or before the
    /// line's day. None when the period had no such receipt.
    #[serde(default)]
    pub on_time: Option<i64>,
    pub note: Option<String>,
    pub by: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewEvaluation {
    pub partner: String,
    pub period: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub quality: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub delivery: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub price: i64,
    #[serde(default)]
    pub note: Option<String>,
}

/// A supplier's scores, averaged from their rows (docs/invariants.md 320).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Scorecard {
    pub partner: String,
    pub partner_name: String,
    pub periods: i64,
    pub quality: Decimal,
    pub delivery: Decimal,
    pub price: Decimal,
    pub overall: Decimal,
    /// The average of the periods that had a dated receipt. None when none did.
    pub on_time: Option<Decimal>,
}

/// One month of what was bought from one supplier, of one product, in one
/// unit and currency (spec 178). Ordered and received are that unit. Value is
/// the lines' net in that currency.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseAnalysis {
    pub partner: String,
    pub partner_name: String,
    pub product: String,
    pub month: String,
    pub unit: Option<String>,
    pub currency: String,
    pub ordered: Decimal,
    pub received: Decimal,
    pub value: Decimal,
}

/// Which requests a list shows: those not closed, unless asked.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateFilter {
    #[serde(default)]
    pub state: Option<String>,
}

/// A receipt that may still go back to its supplier (spec 025).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Returnable {
    pub id: String,
    /// What a picker shows: the order, the product, the batch and the day.
    pub label: String,
    pub order_code: String,
    pub product: String,
    pub qty: Decimal,
    pub returned: Decimal,
    pub left: Decimal,
    pub unit: Option<String>,
    pub received_on: String,
}

/// Goods sent back to a supplier, with the invoice that says so.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PurchaseReturn {
    pub id: String,
    /// `TIA-2026-0001`.
    pub code: String,
    pub receipt: String,
    pub order_code: String,
    pub partner_name: String,
    pub product: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub reason: String,
    pub supplier_invoice_number: String,
    pub supplier_invoice_date: String,
    pub value: Decimal,
    pub invoice: Option<String>,
    pub returned_on: String,
    pub by: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewReturn {
    /// The receipt, by id.
    pub receipt: String,
    pub qty: Decimal,
    pub reason: String,
    /// The supplier's own invoice for the goods: its number and day.
    pub supplier_invoice_number: String,
    pub supplier_invoice_date: String,
}

// ─────────────────────────── spec 142 ───────────────────────────

/// One supplier invoice as its own screen shows it (spec 142): what the paper
/// asked, what is still open, and the payments recorded against it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupplierInvoiceView {
    pub id: String,
    pub number: String,
    pub day: String,
    pub currency: String,
    pub net: Decimal,
    pub vat: Decimal,
    pub open: Decimal,
    pub credit: Decimal,
    /// Something is still open, so a payment may be recorded.
    pub payable: bool,
    pub payments: Vec<SupplierPayment>,
    /// Installments of a payment term, from the invoice's own day. Absent
    /// when no term was applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terms: Option<xlarge_module_invoice::published::PaymentSchedule>,
}

/// Copy a payment term onto a supplier's invoice (spec 178).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyBillTerm {
    /// The supplier invoice's id.
    pub id: String,
    /// The payment term's id.
    pub term: String,
}

/// A payment against one supplier invoice.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SupplierPayment {
    pub id: String,
    pub invoice: String,
    pub invoice_number: Option<String>,
    pub currency: String,
    pub paid_on: String,
    pub amount: Decimal,
    /// `cash`, `transfer`, `card`, `cheque` or `other`.
    pub method: String,
    pub reference: Option<String>,
    pub recorded_by: String,
    pub voided_at: Option<String>,
    pub voided_by: Option<String>,
    pub void_reason: Option<String>,
    pub version: i64,
    /// Not voided: it counts.
    pub live: bool,
}

/// Money leaving against a supplier invoice, in that invoice's currency.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSupplierPayment {
    /// The supplier invoice's id.
    pub id: String,
    pub paid_on: String,
    pub amount: Decimal,
    pub method: String,
    #[serde(default)]
    pub reference: Option<String>,
}

/// Void a supplier payment: the version read, and why.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoidSupplierPayment {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub void_reason: Option<String>,
}

// ─────────────────────────── spec 178 ───────────────────────────

/// A supplier's price for a product, at one quantity break (spec 178).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SupplierPrice {
    pub id: String,
    /// The product's SKU.
    pub product: String,
    pub product_name: String,
    pub partner: String,
    pub partner_name: String,
    pub currency: String,
    pub min_qty: Decimal,
    pub unit_price: Decimal,
    pub lead_days: Option<i64>,
    pub supplier_code: Option<String>,
    pub valid_from: Option<String>,
    pub valid_to: Option<String>,
    pub version: i64,
}

/// One break, entered by hand. The same product, supplier, currency, minimum
/// and first day corrects the row already there.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewSupplierPrice {
    /// The product's SKU.
    pub product: String,
    /// The supplier, by id.
    pub partner: String,
    /// The order's currency. The workspace's own when left out.
    #[serde(default)]
    pub currency: Option<String>,
    pub min_qty: Decimal,
    pub unit_price: Decimal,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    pub lead_days: Option<i64>,
    #[serde(default)]
    pub supplier_code: Option<String>,
    #[serde(default)]
    pub valid_from: Option<String>,
    #[serde(default)]
    pub valid_to: Option<String>,
}

/// Which prices a list shows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupplierPriceFilter {
    #[serde(default)]
    pub product: Option<String>,
    #[serde(default)]
    pub partner: Option<String>,
}

/// A blanket order: a period with a supplier, and a price for each product.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Blanket {
    pub id: String,
    pub code: String,
    /// The company this commitment belongs to, `company:the` before the field.
    pub company: String,
    pub partner: String,
    pub partner_name: String,
    pub currency: String,
    pub from_on: String,
    pub to_on: String,
    pub state: String,
    pub version: i64,
    /// Lines may still be added.
    pub draft: bool,
    pub openable: bool,
    /// It can be closed: it is open, and new lines no longer draw it.
    pub closable: bool,
    pub lines: Vec<BlanketLine>,
}

/// One product on a blanket order, and how much of its quantity is still free.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BlanketLine {
    pub id: String,
    /// The product's SKU.
    pub product: String,
    pub product_name: String,
    pub unit_price: Decimal,
    pub qty: Decimal,
    pub taken: Decimal,
    pub remaining: Decimal,
    pub version: i64,
}

/// A row of the blanket-order list.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BlanketSummary {
    pub id: String,
    pub code: String,
    /// The company this commitment belongs to, `company:the` before the field.
    pub company: String,
    pub partner_name: String,
    pub currency: String,
    pub from_on: String,
    pub to_on: String,
    pub state: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBlanket {
    /// The supplier, by id.
    pub partner: String,
    /// The first day, `2020-01-01`.
    pub from_on: String,
    /// The last day, `2099-12-31`.
    pub to_on: String,
    #[serde(default)]
    pub currency: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBlanketLine {
    /// The blanket order's id.
    pub id: String,
    /// The product's SKU.
    pub product: String,
    pub qty: Decimal,
    pub unit_price: Decimal,
}
