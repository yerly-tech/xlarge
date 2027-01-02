//! Tills and the sales made over them (spec 088).
//!
//! Completing a sale is two writes, each whole. The first is its number and its
//! money (the workspace's gapless series, in the transaction that moves the
//! sale out of its draft). The second is every line off the till's shelf,
//! through stock's own moves, which refuse a shelf going below zero and tell
//! the books what the goods cost (`delivery.cost`), with the sale completed and
//! the books told its revenue, its VAT and its money (`counter.cash`,
//! `counter.card`). A shortage rolls back the whole handover. An ordinary
//! sale keeps its number as failed, and a paid link keeps it for another
//! attempt once the shelf is filled (docs/invariants.md 243, 256). A sale of
//! the offline queue is recorded all the same: its goods have left the shop,
//! and the shelf goes below zero until the goods are entered.
//!
//! Reversing a sale is one write, whole: the sale marked, its goods back and
//! the books told, or none of it.

use rust_decimal::{Decimal, RoundingStrategy};
use xlarge_platform::company::{self, READ_AND, READ_IN};

/// A row reached through its till is this company's when the till is.
/// The predicate is [`READ_IN`] (spec 189). A const cannot format another
/// const, so the words are copied. Callers bind `$xl_open` and `$xl_companies`.
pub(crate) const THROUGH_TILL: &str = "till IN (SELECT VALUE id FROM pos_till \
     WHERE ($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies))";

/// A kitchen ticket is this company's when its sale is.
/// The predicate is [`READ_IN`], copied for the same reason as [`THROUGH_TILL`].
pub(crate) const THROUGH_SALE: &str = "sale IN (SELECT VALUE id FROM pos_sale \
     WHERE ($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies))";
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{SaleRow, SessionRow};

/// The write that adds a loyalty discount to a draft sale. Loyalty runs it in
/// the same transaction that spends the code (spec 178, A54). `$document` is
/// the sale id and `$amount` the whole minor units. The text lives here, not
/// on the published door: a published door reads.
pub(crate) fn loyalty_discount_statement() -> &'static str {
    "UPDATE type::record('pos_sale', $document) SET \
         loyalty_discount = loyalty_discount + $amount, version = version + 1 \
     WHERE state = 'draft' RETURN VALUE record::id(id)"
}

/// The series a counter sale is numbered from: SAT-2026-0001.
pub const SERIES: &str = "pos.sale";

const TILL_FIELDS: &str = "record::id(id) AS id, name, shelf, active, discount_limit, \
     discount_percent, \
     IF discount_product = NONE THEN NONE ELSE record::id(discount_product) END AS discount_product, \
     sms_template, version";

const SALE_FIELDS: &str = "record::id(id) AS id, code, local_code, record::id(till) AS till, \
     till.name AS till_name, till.shelf AS shelf, \
     IF till_session = NONE THEN NONE ELSE record::id(till_session) END AS session, \
     IF cashier = NONE THEN NONE ELSE record::id(cashier) END AS cashier, \
     IF cashier = NONE THEN NONE ELSE cashier.name END AS cashier_name, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     state, atomic_handover, sold.map(|$line| { \
         product: $line.product, sku: $line.sku, name: $line.name, \
         qty: $line.qty, list_price: $line.list_price, price: $line.price, \
         vat: $line.vat, rate: $line.rate, discount: $line.discount, \
         course: $line.course, variant: $line.variant, \
         guest: $line.guest ?? false, confirmed: $line.confirmed ?? true \
     }) AS lines, cash, card, transfer, change, discount, loyalty_discount, tip, \
     discount_product, discount_product_name, \
     (till.discount_percent ?? 0dec) AS default_discount, \
     IF table = NONE THEN NONE ELSE record::id(table) END AS table, \
     IF table = NONE THEN NONE ELSE table.name END AS table_name, \
     reason, created_at, after_count, added_later, booked_at, booked_on, till_at, \
     date_reason, completed_at, completed_on, reversed_at, \
     reversal_finish.at AS reversal_finished_at, \
     reversal_finish.by.name ?? fn::named(reversal_finish.by) AS stock_skipped_by, \
     reversal_finish.skipped AS stock_skipped, \
     reversal_finish.goods_already_back AS goods_already_back, version, \
     record::id(company ?? type::record('company', 'the')) AS company";

fn stale(id: &str) -> AppError {
    AppError::new("pos.stale")
        .with("id", id)
        .on_field("version")
}

/// An amount rounded to a currency's places and written with all of them.
pub fn at_places(amount: Decimal, places: u32) -> Decimal {
    let mut rounded = amount.round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero);
    rounded.rescale(places);
    rounded
}

pub(crate) async fn currency(ctx: &Ctx) -> Result<(String, u32)> {
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let places = xlarge_module_currency::published::by_code(ctx.handle(), &base)
        .await?
        .map_or(2, |currency| u32::try_from(currency.places).unwrap_or(2));
    Ok((base, places))
}

/// The company a till belongs to. A missing row is the same answer as a till
/// this person cannot see.
pub(crate) async fn till_company(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut response = reading
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
             FROM type::record('pos_till', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("pos.no_such_till"))
}

/// The company on a sale or a session. The books event names this company,
/// not the one the request happens to be working in (spec 189).
pub(crate) async fn document_company(
    handle: &Handle,
    table: &'static str,
    id: &str,
    missing: &'static str,
) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    // The table is one of the two this function is called with. A hole in
    // `type::record` would name a table this module does not own.
    let mut response = match table {
        "pos_session" => reading.conn().query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
             FROM type::record('pos_session', $id) WHERE {READ_IN}"
        )),
        "pos_sale" => reading.conn().query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
             FROM type::record('pos_sale', $id) WHERE {READ_IN}"
        )),
        _ => return Err(AppError::not_found(missing)),
    }
    .bind(("id", id.to_string()))
    .bind(("xl_open", open))
    .bind(("xl_companies", companies))
    .await
    .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found(missing))
}

fn fill_sms(template: &str, code: &str, amount: &str, currency: &str, till: &str) -> String {
    template
        .replace("{code}", code)
        .replace("{amount}", amount)
        .replace("{currency}", currency)
        .replace("{till}", till)
}

const SESSION_FIELDS: &str = "record::id(id) AS id, record::id(till) AS till, \
     till.name AS till_name, till.shelf AS shelf, state, opening_cash, opened_at, \
     record::id(opened_by) AS opened_by, opened_by.name AS opened_by_name, \
     IF cashier = NONE THEN NONE ELSE record::id(cashier) END AS cashier, \
     IF cashier = NONE THEN NONE ELSE cashier.name END AS cashier_name, \
     IF closed_by = NONE THEN NONE ELSE record::id(closed_by) END AS closed_by, \
     IF closed_by = NONE THEN NONE ELSE closed_by.name END AS closed_by_name, \
     closed_at, counted_at, refunded_cash, counted_cash, expected_cash, difference, receipts, first_code, last_code, version";

async fn open_session_of(handle: &Handle, till: &str) -> Result<Option<SessionRow>> {
    let _wall = handle.company_read();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {SESSION_FIELDS} FROM pos_session
             WHERE till = type::record('pos_till', $till) AND state = 'open'{READ_AND} ORDER BY id LIMIT 1"
        ))
        .bind(("till", till.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<SessionRow> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn row(handle: &Handle, id: &str) -> Result<SaleRow> {
    let _wall = handle.company_read();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {SALE_FIELDS} FROM type::record('pos_sale', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<SaleRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("pos.no_such_sale"))
}

// ─────────────────────────────── the parts ───────────────────────────────

mod completion;
mod drafts;
mod quick;
mod receipts;
mod sessions;
mod till_setup;

pub(crate) use completion::{can_reverse, reverse_with_stock_choice};
pub use completion::{complete, reversal_unfinished, reverse};
pub(crate) use completion::{complete_paid, finish_sale};
pub(crate) use drafts::{Queued, open_queued};
pub use drafts::{
    add_line, discount, invoice, open, remove_line, remove_sale, sale, totals, totals_of,
    totals_with, variant_choices,
};
pub use quick::{add_quick_key, quick_keys, remove_quick_key};
pub(crate) use receipts::communication;
pub use receipts::{day, receipt, sales, sms_receipt};
pub use sessions::{
    cashiers, close_session, current_session, enroll_cashier, open_session, session, session_row,
    sign_in, verify_pin, z_report,
};
pub(crate) use till_setup::{Purpose, tills_for};
pub use till_setup::{add_till, change_till, till, tills};
