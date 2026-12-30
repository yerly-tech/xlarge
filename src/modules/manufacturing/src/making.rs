//! Work centres, bills and the orders that make goods by them (spec 092).
//!
//! Confirming an order copies its bill, scaled to the quantity: each
//! component's quantity and each operation's minutes times the quantity over
//! what one run yields (281, 293), with the work centre's name and rate as
//! they were (292). Completing is three writes, each whole: the order out of
//! progress at the version read; the components off its shelf through
//! stock's `consume`, which refuses a shelf going below nought and answers
//! what each cost at the moving average of its moment, and the goods made
//! onto the shelf through stock's `produce`, carrying the components' cost
//! plus what the operations added, less what the by-products take; and the
//! order done, the books told what the operations added
//! (`production.conversion`, 153 against 373). The
//! components' cost leaves 153 and comes back on the goods, so it needs no
//! entry (277, 279, 282, 283). A component short, or goods that cannot go on
//! the shelf, put back what was taken and the order back in progress.

use rust_decimal::{Decimal, RoundingStrategy};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::Byproduct;

/// The series an order is numbered from: URT-2026-0001.
pub const SERIES: &str = "manufacturing.order";

const CENTRE_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, code, name, rate, minutes_a_day, active, version";

const BILL_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(product) AS product, product.sku AS sku, \
     product.name AS product_name, name, yields, active, kind ?? 'normal' AS kind, \
     array::map(parts, |$p| { product: record::id($p.product), sku: $p.sku, name: $p.name, qty: $p.qty, scrap_pct: $p.scrap_pct ?? 0dec }) AS parts, \
     array::map(byproducts ?? [], |$p| { sku: $p.sku, name: $p.name, qty: $p.qty, share: $p.share }) AS byproducts, \
     array::map(steps, |$s| { name: $s.name, centre: record::id($s.centre), centre_name: '', \
         minutes: $s.minutes, instruction: $s.instruction ?? NONE, \
         depends_on: $s.depends_on ?? NONE, \
         alternative: $s.alternative ?? NONE }) AS steps, version";

const ORDER_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, code, record::id(bill) AS bill, bill.name AS bill_name, \
     sku, product.name AS product_name, qty, planned_on, shelf, note, state, \
     IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent, \
     array::map(copied_parts ?? [], |$p| { product: $p.product ?? '', sku: $p.sku, name: $p.name, qty: $p.qty, scrap_pct: $p.scrap_pct ?? 0dec }) AS copied_parts, \
     array::map(copied_byproducts ?? [], |$p| { sku: $p.sku, name: $p.name, qty: $p.qty, share: $p.share }) AS copied_byproducts, \
     array::map(copied_steps, |$s| { name: $s.name, centre: $s.centre, centre_name: $s.centre_name, \
         rate: $s.rate, minutes: $s.minutes, instruction: $s.instruction ?? NONE, \
         depends_on: $s.depends_on ?? NONE, alternative: $s.alternative ?? NONE, \
         state: $s.state ?? 'planned', taken: $s.taken, \
         by: fn::who($s.by) }) AS copied_steps, scrap, produced, IF operator = NONE THEN NONE ELSE operator.email END AS operator, \
     team, lot, materials, conversion, places, done_at, runs_good ?? 0dec AS runs_good, \
     runs_scrap ?? 0dec AS runs_scrap, version";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("manufacturing.stale")
        .with("id", id)
        .on_field("version")
}

fn not_now() -> AppError {
    AppError::new("manufacturing.not_now").on_field("state")
}

/// Stock's moving average can be finer than a currency's smallest unit.
fn pad_places(mut amount: Decimal, places: u32) -> Decimal {
    if amount.scale() < places {
        amount.rescale(places);
    }
    amount
}

/// What each by-product takes of an order's cost, and what the finished
/// goods keep. A share is a percentage of the cost. Each line is cut down
/// to a whole currency unit at the given precision. The finished goods
/// keep the exact remainder, including fractional material costs (spec 178).
pub fn cost_shares(total: Decimal, lines: &[Byproduct], places: u32) -> (Vec<Decimal>, Decimal) {
    let mut taken = Decimal::ZERO;
    let values = lines
        .iter()
        .map(|line| {
            let mut value = (total * line.share / Decimal::from(100))
                .round_dp_with_strategy(places, RoundingStrategy::ToZero);
            value.rescale(places);
            taken += value;
            value
        })
        .collect();
    (values, pad_places(total - taken, places))
}

/// A line's quantity once its scrap percentage is allowed for.
pub fn with_scrap(qty: Decimal, scrap_pct: Decimal) -> Decimal {
    (qty * (Decimal::ONE + scrap_pct / Decimal::from(100))).normalize()
}

fn percent_ok(value: Decimal, field: &str, code: &str) -> Result<Decimal> {
    let value = value.normalize();
    if value < Decimal::ZERO || value > Decimal::from(100) || value.scale() > 2 {
        return Err(AppError::new(code).on_field(field));
    }
    Ok(value)
}

fn share_ok(share: Decimal) -> Result<Decimal> {
    percent_ok(share, "share", "manufacturing.bad_share")
}

/// A PDF or a picture already kept, or nothing.
async fn instruction_file(handle: &Handle, id: Option<String>) -> Result<Option<String>> {
    let Some(id) = tidy(id) else {
        return Ok(None);
    };
    let file = xlarge_platform::files::get(handle, &id).await?;
    if file.removed_at.is_some() {
        return Err(AppError::not_found("files.not_found").on_field("instruction"));
    }
    let picture = file.content_type.starts_with("image/");
    if file.content_type != "application/pdf" && !picture {
        return Err(AppError::new("manufacturing.instruction_file").on_field("instruction"));
    }
    Ok(Some(file.id))
}

fn a_day(text: Option<String>, field: &str) -> Result<Option<String>> {
    match tidy(text) {
        None => Ok(None),
        Some(day) => chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map(|date| Some(date.format("%Y-%m-%d").to_string()))
            .map_err(|_| AppError::new("manufacturing.bad_day").on_field(field)),
    }
}

async fn product_by_sku(
    handle: &Handle,
    sku: &str,
    field: &str,
) -> Result<xlarge_module_products::published::ProductRef> {
    xlarge_module_products::published::by_sku(handle, sku.trim())
        .await?
        .ok_or_else(|| {
            AppError::not_found("manufacturing.no_such_product")
                .with("sku", sku)
                .on_field(field)
        })
}

mod boms;
mod completing;
mod confirming;
mod drafts;
mod genealogy;
mod ordering;
mod unbuilding;
mod work_centres;

pub use boms::{
    add_bill, add_byproduct, add_part, add_step, bill, bill_row, bills, of_product, remove_line,
    update_bill,
};
pub use completing::{complete, scrap_to_complete, step};
pub use confirming::confirm;
pub use drafts::{availability, merge, split};
pub use genealogy::{DEEPEST, lot_tree, made_from, went_into};
pub(crate) use ordering::{Scope, can_make, order_screen, orders_for};
pub use ordering::{load, make, on_step, operations_cost, order, order_row, orders};
pub use unbuilding::unbuild;
pub use work_centres::{add_centre, centre, centres, update_centre};
