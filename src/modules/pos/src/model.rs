//! The counter sale as it crosses the wire (spec 088).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A till: its name and the shelf it sells from.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Till {
    pub id: String,
    pub name: String,
    pub shelf: String,
    pub active: bool,
    /// The most per cent discount a cashier may give at this till without a
    /// manager's approval (spec 178, A47).
    pub discount_limit: Decimal,
    /// The percent the discount button starts at (spec 196). Nought means the
    /// cashier types it.
    pub discount_percent: Decimal,
    /// The product a receipt discount is booked to, when the till names one.
    #[serde(default)]
    pub discount_product: Option<String>,
    /// The SMS a completed receipt sends. Absent keeps the plain receipt line.
    #[serde(default)]
    pub sms_template: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTill {
    pub name: String,
    /// The shelf's code: an internal place of stock's.
    pub shelf: String,
    /// The cashier's own discount limit in per cent; nought unless set.
    #[serde(default)]
    pub discount_limit: Option<Decimal>,
    /// The percent the discount button starts at. Nought unless set.
    #[serde(default)]
    pub discount_percent: Option<Decimal>,
    /// The product a receipt discount is booked to.
    #[serde(default)]
    pub discount_product: Option<String>,
    /// The SMS a completed receipt sends. Empty clears it.
    #[serde(default)]
    pub sms_template: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TillChange {
    pub id: String,
    /// Absent reads the till's current version and writes the next one.
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub active: Option<bool>,
    /// The cashier's own discount limit in per cent.
    #[serde(default)]
    pub discount_limit: Option<Decimal>,
    /// The percent the discount button starts at.
    #[serde(default)]
    pub discount_percent: Option<Decimal>,
    /// The product a receipt discount is booked to. An empty string clears it.
    #[serde(default)]
    pub discount_product: Option<String>,
    /// The SMS a completed receipt sends. An empty string clears it.
    #[serde(default)]
    pub sms_template: Option<String>,
}

/// One line of a sale, as it was sold.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub product: String,
    pub sku: String,
    pub name: String,
    pub qty: Decimal,
    pub list_price: Decimal,
    pub price: Decimal,
    pub vat: String,
    pub rate: Decimal,
    /// The line's own discount, in per cent (spec 178, A47). Absent on a row
    /// written before a till could give one.
    pub discount: Option<Decimal>,
    /// The course the kitchen cooks it with (spec 178, A51).
    #[serde(default)]
    pub course: Option<String>,
    /// Ordered by a guest from the QR menu, and waiting for staff to confirm
    /// (spec 178, A52).
    #[serde(default)]
    pub guest: bool,
    #[serde(default = "shown")]
    pub confirmed: bool,
    /// The variant sold (spec 187). Absent on a line written before a till
    /// could name one.
    #[serde(default)]
    pub variant: Option<String>,
}

fn shown() -> bool {
    true
}

/// A sale's row.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SaleRow {
    pub id: String,
    pub code: Option<String>,
    /// The number the till printed while it was offline, before the SAT- number.
    #[serde(default)]
    pub local_code: Option<String>,
    #[serde(skip)]
    pub(crate) atomic_handover: Option<bool>,
    pub till: String,
    pub till_name: String,
    pub shelf: String,
    pub session: Option<String>,
    /// The cashier the session carried when the sale was rung up (spec 178,
    /// A50).
    pub cashier: Option<String>,
    pub cashier_name: Option<String>,
    pub partner: Option<String>,
    pub partner_name: Option<String>,
    pub state: String,
    pub lines: Vec<Line>,
    pub cash: Option<Decimal>,
    pub card: Option<Decimal>,
    /// What was paid by bank transfer (spec 178, A47).
    pub transfer: Option<Decimal>,
    pub change: Option<Decimal>,
    /// The whole receipt's discount, in per cent (spec 178, A47).
    pub discount: Option<Decimal>,
    /// The till's default percent, what the discount button starts at (spec 196).
    #[serde(default)]
    pub default_discount: Decimal,
    /// The product a receipt discount was booked to, and its name then.
    #[serde(default)]
    pub discount_product: Option<String>,
    #[serde(default)]
    pub discount_product_name: Option<String>,
    /// What a loyalty code took off, in whole minor units (spec 178, A54; spec 200).
    pub loyalty_discount: i64,
    /// The tip line, in whole kurus (spec 178, A51).
    pub tip: Decimal,
    /// The table this sale is on, where the till is a restaurant's.
    pub table: Option<String>,
    pub table_name: Option<String>,
    pub reason: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub completed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub completed_on: Option<String>,
    #[serde(skip)]
    pub(crate) booked_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip)]
    pub(crate) booked_on: Option<String>,
    pub till_at: Option<chrono::DateTime<chrono::Utc>>,
    pub date_reason: Option<String>,
    #[serde(skip)]
    pub(crate) after_count: Option<bool>,
    #[serde(skip)]
    pub(crate) added_later: Option<bool>,
    pub reversed_at: Option<chrono::DateTime<chrono::Utc>>,
    pub reversal_finished_at: Option<chrono::DateTime<chrono::Utc>>,
    pub goods_already_back: Option<bool>,
    pub stock_skipped_by: Option<String>,
    pub stock_skipped: Option<Vec<SkippedStock>>,
    pub version: i64,
    /// The company the sale was made in: its invoice is that company's.
    #[serde(skip)]
    pub(crate) company: String,
}

/// A quantity already counted outside the reversal.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
pub struct SkippedStock {
    pub sku: String,
    pub qty: Decimal,
}

/// One line as a screen shows it, with what it comes to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LineView {
    pub position: usize,
    #[serde(flatten)]
    pub line: Line,
    pub net: Decimal,
    pub tax: Decimal,
    pub gross: Decimal,
    /// The line and the receipt discounts taken together, in per cent,
    /// before a loyalty code share (spec 088). Not a screen field.
    #[serde(skip)]
    pub discount_before_loyalty: Decimal,
    /// The part of a loyalty code discount taken off this line, in whole
    /// minor units (spec 200). Not a screen field.
    #[serde(skip)]
    pub loyalty_discount: i64,
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// A sale, its lines and its totals, and what may be done with it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sale {
    pub date_note: Option<String>,
    #[serde(flatten)]
    pub row: SaleRow,
    #[serde(rename = "items")]
    pub views: Vec<LineView>,
    pub net: Decimal,
    pub vat: Decimal,
    /// The lines' net and VAT, before the tip line.
    pub gross: Decimal,
    /// The tip, in whole kurus.
    pub tip: Decimal,
    /// What is paid: the lines and the tip.
    pub due: Decimal,
    pub currency: String,
    pub draft: bool,
    /// A numbered counter sale that needs only handover.
    pub resumable: bool,
    pub reversible: bool,
    /// A completed sale that names a customer, where invoicing is on: an
    /// e-Archive draft can be written from it (spec 088).
    pub invoiceable: bool,
    /// The till's favourite products, as quick keys (spec 178, A47).
    pub quick: Vec<QuickKey>,
    /// The payment module's pay link, while it is open (spec 178).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pay_link: String,
    /// That link drawn as an SVG QR code.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pay_qr: String,
    /// Whether the till is waiting on that link.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pay_open: bool,
    #[serde(skip)]
    pub(crate) editable: bool,
    #[serde(skip)]
    pub(crate) can_settle: bool,
    /// The attempt to check when handing over a numbered link sale.
    #[serde(skip)]
    pub(crate) paid_by: Option<String>,
}

/// The e-Archive draft written from a completed sale.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invoiced {
    pub invoice: String,
    pub sale: String,
    pub state: String,
    pub profile: String,
    pub paid: bool,
}

/// Opening a sale at a till.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSale {
    /// The till, by id.
    pub till: String,
    #[serde(default)]
    pub partner: Option<String>,
}

/// One line of a sale queued while the till was offline.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedLine {
    /// The product's SKU or barcode.
    pub product: String,
    pub qty: Decimal,
    #[serde(default)]
    pub name: Option<String>,
    /// The price before VAT the till showed, in whole kurus.
    #[serde(default)]
    pub price: Option<Decimal>,
}

/// One sale queued at the till, with the till's own number and a key so a
/// flush sent twice writes it once.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedSale {
    #[serde(default, deserialize_with = "till_time")]
    pub sold_at: Option<chrono::DateTime<chrono::Utc>>,
    pub key: String,
    pub local_code: String,
    #[serde(default)]
    pub partner: Option<String>,
    pub lines: Vec<QueuedLine>,
    #[serde(default)]
    pub cash: Option<Decimal>,
    #[serde(default)]
    pub card: Option<Decimal>,
    #[serde(default)]
    pub transfer: Option<Decimal>,
}

// Bad or absent clock data must never reject the rest of a paid sale.
fn till_time<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> std::result::Result<Option<chrono::DateTime<chrono::Utc>>, D::Error> {
    Ok(serde_json::Value::deserialize(de)?
        .as_str()
        .and_then(|s| s.parse().ok()))
}

/// The queue a till sends when the line is back.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfflineQueue {
    #[serde(default, deserialize_with = "till_time")]
    pub till_now: Option<chrono::DateTime<chrono::Utc>>,
    pub till: String,
    pub sales: Vec<QueuedSale>,
}

/// What flushing the queue wrote, each sale once even if the queue is sent twice.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Flushed {
    pub sales: Vec<FlushedSale>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlushedSale {
    #[serde(flatten)]
    pub sale: Sale,
    pub repeated: bool,
    pub local_code: String,
}

/// The customer display: the till's current draft, its lines and its total.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomerDisplay {
    pub id: String,
    pub till: String,
    pub till_name: String,
    pub sale: Option<String>,
    pub items: Vec<LineView>,
    pub gross: Decimal,
    pub currency: String,
    pub empty: bool,
    pub version: i64,
}

/// A line added to a draft.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewLine {
    pub id: String,
    pub version: i64,
    /// The product's SKU or barcode, as a scanner reads it.
    pub product: String,
    pub qty: Decimal,
    /// A price before VAT other than the list price: a manager's or the
    /// owner's.
    #[serde(default)]
    pub price: Option<Decimal>,
}

/// What the till asks when a code might be a product that varies (spec 187).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VariantAsk {
    pub code: String,
}

/// One choice in the till's picker: the code that sells it, and the words.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantOption {
    pub code: String,
    pub label: String,
}

/// Whether the code is already one variant, or a product the till must ask about.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VariantOffer {
    /// The code is one variant's own code or barcode, so the picker stays shut.
    pub direct: bool,
    pub variants: Vec<VariantOption>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineGone {
    pub id: String,
    pub version: i64,
    /// Counted from one; a screen's number box sends it as text.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
}

/// Asking the till to open or settle a pay link.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PayAsk {
    pub id: String,
    pub version: i64,
}

/// Completing a sale: what was paid by each.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paying {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub cash: Option<Decimal>,
    #[serde(default)]
    pub card: Option<Decimal>,
    /// What a bank transfer paid (spec 178, A47).
    #[serde(default)]
    pub transfer: Option<Decimal>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reversing {
    pub id: String,
    pub version: i64,
    /// Asked of a completed sale. One left half reversed has its reason.
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

/// A till receipt sent to a customer's phone (spec 192).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SmsReceipt {
    pub id: String,
    pub phone: String,
}

/// Which sales a list shows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaleFilter {
    #[serde(default)]
    pub till: Option<String>,
    /// A day, `YYYY-MM-DD`; today where the workspace is when none.
    #[serde(default)]
    pub day: Option<String>,
}

/// Giving a line or the whole receipt a discount in per cent (spec 178, A47).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discounting {
    pub id: String,
    pub version: i64,
    /// `line` or `receipt`.
    pub scope: String,
    /// The line, counted from one, when `scope` is `line`.
    #[serde(default)]
    pub position: Option<i64>,
    /// Absent uses the till's default percent (spec 196).
    #[serde(default)]
    pub percent: Option<Decimal>,
}

/// A till's favourite product, one quick key (spec 178, A47).
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct QuickKey {
    pub id: String,
    pub till: String,
    pub product: String,
    pub sku: String,
    pub name: String,
    pub position: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewQuickKey {
    pub till: String,
    pub product: String,
    #[serde(default)]
    pub position: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuickKeyGone {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickKeyFilter {
    /// The till whose quick keys are asked for.
    pub till: String,
}

/// A cashier's PIN to set, or to sign in with (spec 178, A50).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PinSet {
    /// The employee, by id; the signed-in person where absent.
    #[serde(default)]
    pub user: Option<String>,
    pub pin: String,
}

/// Signing in to a till with a PIN.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Signing {
    pub till: String,
    pub pin: String,
}

/// An enrolled cashier, without the hash.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Cashier {
    pub user: String,
    pub name: String,
    pub email: String,
    pub locked_until: Option<chrono::DateTime<chrono::Utc>>,
}

/// A till's day.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Day {
    pub late_gross: Option<Decimal>,
    pub day: String,
    pub sales: usize,
    pub gross: Decimal,
    pub cash: Decimal,
    pub card: Decimal,
    pub transfer: Decimal,
    pub currency: String,
}

// ─────────────────────────── the till's session (A46) ───────────────────────────

/// A till session: the cash it opened with, the sales made in it, and what
/// was counted when it closed.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SessionRow {
    pub id: String,
    pub till: String,
    pub till_name: String,
    pub shelf: String,
    pub state: String,
    pub opening_cash: Decimal,
    pub opened_by: String,
    pub opened_by_name: String,
    /// The cashier whose PIN signed in to the session (spec 178, A50).
    pub cashier: Option<String>,
    pub cashier_name: Option<String>,
    pub closed_by: Option<String>,
    pub closed_by_name: Option<String>,
    pub opened_at: chrono::DateTime<chrono::Utc>,
    pub closed_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip)]
    pub(crate) counted_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(skip)]
    pub(crate) refunded_cash: Option<Decimal>,
    pub counted_cash: Option<Decimal>,
    pub expected_cash: Option<Decimal>,
    /// The counted cash less the expected cash: positive is over, negative
    /// short.
    pub difference: Option<Decimal>,
    pub receipts: Option<i64>,
    pub first_code: Option<String>,
    pub last_code: Option<String>,
    pub version: i64,
}

/// A session as a screen reads it, with the money it has taken so far (or,
/// once closed, the figures its Z report kept).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub late_gross: Option<Decimal>,
    pub late_cash: Option<Decimal>,
    pub corrected_difference: Option<Decimal>,
    #[serde(flatten)]
    pub row: SessionRow,
    /// True while the session can still take a sale. A closed session is
    /// still a session, so the screen cannot key a button off the state word.
    pub open: bool,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub cash: Decimal,
    pub card: Decimal,
    pub transfer: Decimal,
    pub currency: String,
}

/// Opening a session at a till with the cash counted into it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewSession {
    pub till: String,
    #[serde(default)]
    pub opening_cash: Option<Decimal>,
    /// The cashier's PIN, where one is enrolled (spec 178, A50).
    #[serde(default)]
    pub pin: Option<String>,
}

/// Closing a session with the cash counted out of it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Closing {
    pub id: String,
    pub version: i64,
    pub counted_cash: Decimal,
    #[serde(default)]
    pub pin: Option<String>,
}

/// One payment method's total on a Z report.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ZMethod {
    pub method: String,
    pub amount: Decimal,
}

/// One VAT rate's net and tax on a Z report.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ZRate {
    pub rate: Decimal,
    pub net: Decimal,
    pub vat: Decimal,
}

/// A session's Z report, written once when it closed and never changed.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ZRow {
    pub id: String,
    pub session: String,
    pub till: String,
    pub till_name: String,
    pub closed_by: String,
    pub closed_by_name: String,
    pub closed_at: chrono::DateTime<chrono::Utc>,
    pub receipts: i64,
    pub first_code: Option<String>,
    pub last_code: Option<String>,
    pub opening_cash: Decimal,
    pub expected_cash: Decimal,
    pub counted_cash: Decimal,
    pub difference: Decimal,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub currency: String,
    pub methods: Vec<ZMethod>,
    pub rates: Vec<ZRate>,
}

/// A till, a session and its Z report in one answer.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZReport {
    pub late_gross: Option<Decimal>,
    pub late_cash: Option<Decimal>,
    pub corrected_difference: Option<Decimal>,
    pub session: SessionRow,
    pub z: ZRow,
}

// ─────────────────────────── the restaurant (A51) ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Floor {
    pub id: String,
    pub name: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewFloor {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PosTable {
    pub id: String,
    pub floor: String,
    pub floor_name: String,
    pub till: String,
    pub till_name: String,
    pub name: String,
    pub seats: i64,
    pub qr_token: String,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTable {
    pub floor: String,
    pub till: String,
    pub name: String,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    pub seats: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableFilter {
    #[serde(default)]
    pub floor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TicketLine {
    pub position: i64,
    pub name: String,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct KitchenTicket {
    pub id: String,
    pub sale: String,
    pub sale_code: Option<String>,
    pub table: Option<String>,
    pub table_name: Option<String>,
    pub course: String,
    pub lines: Vec<TicketLine>,
    /// The dishes, as one line of text. The list cannot draw the line objects.
    #[serde(default)]
    pub dishes: String,
    pub state: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TicketFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub table: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sending {
    pub id: String,
    pub version: i64,
    /// One course, or every course not yet sent when absent.
    #[serde(default)]
    pub course: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Advancing {
    pub id: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub version: i64,
    /// `preparing`, `ready`, `served` or `cancelled`.
    pub state: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingCourse {
    pub id: String,
    pub version: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
    pub course: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tipping {
    pub id: String,
    pub version: i64,
    /// The tip line, in whole kurus.
    pub tip: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Splitting {
    pub id: String,
    pub version: i64,
    /// The lines to move onto the new bill, counted from one. A form sends
    /// them as `1,2`; an API caller may send the array.
    #[serde(deserialize_with = "positions_from")]
    pub positions: Vec<i64>,
}

fn positions_from<'de, D>(deserializer: D) -> std::result::Result<Vec<i64>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    match value {
        serde_json::Value::Array(values) => values
            .into_iter()
            .map(|value| {
                value
                    .as_i64()
                    .ok_or_else(|| serde::de::Error::custom("a line number is a whole number"))
            })
            .collect(),
        serde_json::Value::String(text) => text
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(|part| {
                part.parse::<i64>()
                    .map_err(|_| serde::de::Error::custom("a line number is a whole number"))
            })
            .collect(),
        _ => Err(serde::de::Error::custom(
            "the lines are a list of numbers, counted from one",
        )),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Split {
    pub original: Sale,
    pub split: Sale,
    /// The lines that were asked for, as the form wrote them.
    pub positions: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuestLine {
    pub sku: String,
    pub qty: Decimal,
    #[serde(default)]
    pub course: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuestOrderInput {
    pub lines: Vec<GuestLine>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct GuestOrder {
    pub id: String,
    /// Empty when the order came from the counter kiosk, which has no table.
    pub table: String,
    pub table_name: String,
    /// What the board shows: the table, or the kiosk's order number.
    pub title: String,
    pub till: String,
    pub lines: Vec<GuestLineRow>,
    pub note: Option<String>,
    pub state: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
    /// The number a kiosk guest is handed. Empty on a table's QR order.
    #[serde(default)]
    pub order_number: Option<String>,
    /// `eat_in` or `take_away` on a kiosk order.
    #[serde(default)]
    pub service: Option<String>,
    /// `link` or `counter` on a kiosk order.
    #[serde(default)]
    pub pay_how: Option<String>,
    /// The pay link, when the guest chose to pay by it.
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub payment: Option<String>,
    #[serde(default)]
    pub amount_kurus: Option<i64>,
    /// Waiting for staff. A state word is always set, so the accept button
    /// keys off this.
    #[serde(default)]
    pub pending: bool,
}

/// What a guest sends from the counter kiosk: the lines, eat-in or take-away,
/// and whether they pay by the link or at the counter.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KioskAsk {
    pub lines: Vec<GuestLine>,
    #[serde(default)]
    pub note: Option<String>,
    pub service: String,
    pub pay: String,
}

/// The order the kiosk shows back: the number, and the pay-link QR when they
/// chose the link.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KioskTicket {
    pub order: GuestOrder,
    /// The pay link drawn as SVG. Empty when they pay at the counter.
    pub qr: String,
}

/// The secret code a till's kiosk screen is opened with. Not a column of the
/// till: an alert rule that reads the till cannot see it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct KioskCode {
    /// The till.
    pub id: String,
    pub code: String,
}

/// The public menu a kiosk shows. No table.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KioskMenu {
    pub till: String,
    pub till_name: String,
    pub items: Vec<MenuItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct GuestLineRow {
    pub product: String,
    pub sku: String,
    pub name: String,
    pub qty: Decimal,
    pub price: Decimal,
    pub vat: String,
    pub rate: Decimal,
    pub course: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestDecide {
    pub id: String,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub version: i64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuestOrderFilter {
    #[serde(default)]
    pub state: Option<String>,
}

/// One row of the public menu: what a guest may order and what it costs.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuItem {
    pub sku: String,
    pub name: String,
    pub price: Decimal,
    pub vat: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Menu {
    pub table: String,
    pub table_name: String,
    pub items: Vec<MenuItem>,
}
