//! Purchase orders and what arrives for them (spec 019).
//!
//! A draft gathers lines; sent, it is approved at once when no tier of the
//! workspace's covers its net, or waits for the yes the tier asks for (the
//! platform's approval engine, subject `purchase.order`). An approved order
//! whose price, quantity, currency or supplier changes waits again, its tier
//! chosen anew (2026-10-02). Approved, it is received
//! line by line onto a shelf, through stock's own door: each receipt is one
//! move out of the supplier's place carrying what was paid without VAT, in the
//! workspace's currency at the rate of the receipt's own day, which the move
//! names.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::approval::{self, Asking};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::model::{Order, OrderFilter, OrderLine, OrderRow, OrderSummary};

fn has_lines(lines: &[OrderLine]) -> Result<()> {
    if lines.is_empty() {
        return Err(AppError::new("purchase.empty_order").on_field("lines"));
    }
    Ok(())
}

fn not_cancelled(state: &str) -> Result<()> {
    if state == "cancelled" {
        return Err(AppError::new("purchase.order_not_open").on_field("state"));
    }
    Ok(())
}

mod changes;
mod lines;
mod receiving;
mod report;

pub(crate) use changes::{OrderDraft, create_in, prepare_order, write_order};
pub use changes::{
    cancel, create, lock, note_despatch, prepare_service, set_billing, submit, unlock, update,
    withdraw,
};
pub use lines::{add_line, line, remove_line, update_line};
pub(crate) use receiving::receive_on;
pub use receiving::{late, receive};
pub use report::analysis;
pub(crate) use report::last_price;

/// The purchase order series: SAS-2026-0001, counted again each year.
pub const SERIES: &str = "purchase.order";

/// What the approval engine weighs an order under.
pub const SUBJECT: &str = "purchase.order";

const ORDER_FIELDS: &str = "record::id(id) AS id, code, record::id(partner) AS partner, \
     partner.name AS partner_name, currency, note, state, request, \
     IF approved_by = NONE THEN NONE ELSE approved_by.email END AS approved_by, \
     approved_at, cancelled_on, billing ?? 'received' AS billing, locked ?? false AS locked, \
     dropship ?? false AS dropship, service ?? false AS service, origin, \
     supplier_despatch, version";

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct LineRow {
    id: String,
    order: String,
    position: i64,
    product: String,
    variant: Option<String>,
    description: String,
    qty: Decimal,
    unit: Option<String>,
    list_price_used: Option<bool>,
    unit_price: Decimal,
    discount: Decimal,
    expected_on: Option<String>,
    vat_code: String,
    vat_rate: Decimal,
    version: i64,
}

const LINE_FIELDS: &str = "record::id(id) AS id, record::id(purchase_order) AS order, position, \
     product.sku AS product, \
     IF variant != NONE THEN record::id(variant) ELSE NONE END AS variant, \
     description, qty, unit, list_price_used, unit_price, discount, expected_on, \
     vat_code, vat_rate, version";

pub(crate) fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// The variant a line names, or the product's default. A named variant of
/// another product, or an archived one, is refused.
pub(crate) async fn variant_of(
    handle: &Handle,
    product: &str,
    asked: Option<&str>,
) -> Result<xlarge_module_products::published::VariantRef> {
    match asked.map(str::trim).filter(|id| !id.is_empty()) {
        None => xlarge_module_products::published::default_variant(handle, product)
            .await?
            .ok_or_else(|| AppError::not_found("purchase.no_such_variant").on_field("variant")),
        Some(id) => {
            let named = xlarge_module_products::published::variant_named(handle, id)
                .await?
                .ok_or_else(|| {
                    AppError::not_found("purchase.no_such_variant")
                        .with("variant", id)
                        .on_field("variant")
                })?;
            if named.product != product {
                return Err(AppError::new("purchase.variant_not_of_product")
                    .with("variant", id)
                    .on_field("variant"));
            }
            if named.archived {
                return Err(AppError::new("purchase.variant_archived")
                    .with("variant", id)
                    .on_field("variant"));
            }
            Ok(named)
        }
    }
}

/// Existing product lines with no variant stored read as the product's default
/// (spec 187).
async fn named_variants(handle: &Handle, mut rows: Vec<LineRow>) -> Result<Vec<LineRow>> {
    for row in &mut rows {
        if row.variant.is_some() {
            continue;
        }
        if let Some(found) = xlarge_module_products::published::by_sku(handle, &row.product).await?
            && let Some(variant) =
                xlarge_module_products::published::default_variant(handle, &found.id).await?
        {
            row.variant = Some(variant.id);
        }
    }
    Ok(rows)
}

pub(crate) async fn base_of(ctx: &Ctx) -> Result<String> {
    Ok(xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency)
}

pub(crate) async fn places_of(handle: &Handle, currency: &str) -> Result<u32> {
    Ok(xlarge_module_currency::published::by_code(handle, currency)
        .await?
        .and_then(|found| u32::try_from(found.places).ok())
        .unwrap_or(2))
}

pub(crate) fn money(amount: Decimal, places: u32) -> Decimal {
    let mut rounded = Rounding::HalfUp.apply(amount, places);
    rounded.rescale(places);
    rounded
}

/// What a line comes to after its discount: the price times the percent that
/// remains, half up at the currency's places (spec 178). A discount of nought
/// is the price itself.
pub(crate) fn discounted(qty: Decimal, price: Decimal, discount: Decimal, places: u32) -> Decimal {
    money(
        qty * price * (Decimal::ONE_HUNDRED - discount) / Decimal::ONE_HUNDRED,
        places,
    )
}

/// A discount is a percent from 0 to 100. None is nought.
pub(crate) fn discount_named(given: Option<Decimal>) -> Result<Decimal> {
    let discount = given.unwrap_or(Decimal::ZERO);
    if discount < Decimal::ZERO || discount > Decimal::ONE_HUNDRED {
        return Err(AppError::new("purchase.discount_out_of_range").on_field("discount"));
    }
    Ok(discount)
}

/// A day written `2026-11-11`, or none.
pub(crate) fn day_named(given: Option<String>, field: &str) -> Result<Option<String>> {
    let Some(text) = tidy(given) else {
        return Ok(None);
    };
    chrono::NaiveDate::parse_from_str(&text, "%Y-%m-%d")
        .map(|day| Some(day.to_string()))
        .map_err(|_| AppError::new("purchase.bad_day").on_field(field))
}

/// A partner an order may be placed with: a supplier.
pub(crate) async fn supplier_named(handle: &Handle, id: &str) -> Result<String> {
    match xlarge_module_partners::published::kind_of(handle, id)
        .await?
        .as_deref()
    {
        Some(k)
            if xlarge_module_partners::published::Party::Supplier
                .kinds()
                .contains(&k) =>
        {
            Ok(id.trim().to_string())
        }
        Some(_) => Err(AppError::new("purchase.not_a_supplier").on_field("partner")),
        None => Err(AppError::not_found("purchase.no_such_partner").on_field("partner")),
    }
}

pub(crate) async fn currency_named(
    handle: &Handle,
    given: Option<&str>,
    base: &str,
) -> Result<String> {
    let code = given
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .unwrap_or(base)
        .to_ascii_uppercase();
    if !xlarge_module_currency::published::offered(handle, &code, base).await? {
        return Err(AppError::new("purchase.currency_not_offered")
            .with("currency", &code)
            .on_field("currency"));
    }
    Ok(code)
}

pub(crate) async fn row(handle: &Handle, id: &str) -> Result<OrderRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ORDER_FIELDS} FROM type::record('purchase_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<OrderRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_order").on_field("id"))
}

/// The lines of an order with what each comes to and how much of it arrived.
async fn lines_of(handle: &Handle, order: &str, places: u32) -> Result<Vec<OrderLine>> {
    #[derive(Deserialize, SurrealValue)]
    struct Arrived {
        line: String,
        qty: Decimal,
    }
    let mut response = handle
        .conn()
        .query(format!(
            "LET $order = type::record('purchase_order', $id);
             SELECT {LINE_FIELDS} FROM purchase_order_line
                 WHERE purchase_order = $order ORDER BY position;
             SELECT record::id(order_line) AS line, <decimal> math::sum(qty) AS qty
                 FROM purchase_receipt WHERE order_line.purchase_order = $order
                 GROUP BY line;"
        ))
        .bind(("id", order.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<LineRow> = response.take(1).map_err(AppError::from)?;
    let arrived: Vec<Arrived> = response.take(2).map_err(AppError::from)?;
    let arrived: BTreeMap<String, Decimal> =
        arrived.into_iter().map(|row| (row.line, row.qty)).collect();
    let rows = named_variants(handle, rows).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let received = arrived.get(&row.id).copied().unwrap_or_default();
            OrderLine {
                net: discounted(row.qty, row.unit_price, row.discount, places),
                left: (row.qty - received).max(Decimal::ZERO),
                received,
                id: row.id,
                position: row.position,
                product: row.product,
                variant: row.variant,
                description: row.description,
                qty: row.qty,
                unit: row.unit,
                list_price_used: row.list_price_used,
                unit_price: row.unit_price,
                discount: row.discount,
                expected_on: row.expected_on,
                vat_code: row.vat_code,
                vat_rate: row.vat_rate,
                version: row.version,
            }
        })
        .collect())
}

/// One order, its lines and its net.
pub async fn get(handle: &Handle, id: &str) -> Result<Order> {
    let row = row(handle, id).await?;
    let places = places_of(handle, &row.currency).await?;
    let lines = lines_of(handle, &row.id, places).await?;
    let net = money(lines.iter().map(|line| line.net).sum(), places);
    let (invoices, billable) = crate::supplier_invoices::of_order(handle, &row.id).await?;
    let state = row.state.as_str();
    let ordered: Decimal = lines.iter().map(|line| line.qty).sum();
    let arrived: Decimal = lines.iter().map(|line| line.received).sum();
    // A dropship, and a subcontracting service, never arrive on a shelf, so
    // the bill covers what was ordered.
    let off_the_shelf = row.dropship || row.service;
    let billable_qty = if off_the_shelf || row.billing == "ordered" {
        ordered
    } else {
        arrived
    };
    let draft = state == "draft";
    let active = not_cancelled(state).is_ok();
    Ok(Order {
        invoiced: !invoices.is_empty(),
        invoices,
        billable,
        billable_qty,
        qty_warns: !off_the_shelf
            && row.billing == "ordered"
            && arrived > Decimal::ZERO
            && arrived != ordered,
        unlocked: !row.locked && active,
        unlockable: row.locked && active,
        submittable: draft && has_lines(&lines).is_ok(),
        sendable: matches!(state, "approved" | "partly_received" | "received"),
        draft,
        waiting: state == "waiting",
        needs_role: match row.request.as_deref() {
            Some(id) if state == "waiting" => approval::current_role(handle, id).await?,
            _ => None,
        },
        open: !row.locked && (state == "draft" || state == "approved"),
        receivable: !off_the_shelf && (state == "approved" || state == "partly_received"),
        cancellable: matches!(state, "draft" | "waiting" | "approved"),
        lines,
        net,
        row,
    })
}

/// A page of orders, newest first, found by number or supplier, and by state.
pub async fn list(
    handle: &Handle,
    page: Page,
    filter: OrderFilter,
) -> Result<Listing<OrderSummary>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = filter
        .state
        .filter(|state| !state.trim().is_empty() && state != "all")
    {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    company::extend_binds(handle, &mut binds);
    conditions.push(READ_IN);
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "purchase_order",
            fields: "record::id(id) AS id, code, partner.name AS partner_name, currency, state",
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &OrderSummary| Cursor::by_id(row.id.clone()),
    )
    .await
}

fn refused_while_locked(order: &OrderRow) -> Result<()> {
    if order.locked {
        return Err(AppError::new("purchase.locked").on_field("state"));
    }
    Ok(())
}

fn stale(found: &OrderRow, version: i64) -> Result<()> {
    if found.version != version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    Ok(())
}

/// A buying VAT rate a line may take: in use, and for buying.
pub(crate) async fn vat_named(
    handle: &Handle,
    code: &str,
) -> Result<xlarge_module_tax::published::RateRef> {
    let rate = xlarge_module_tax::published::by_code(handle, code.trim())
        .await?
        .ok_or_else(|| {
            AppError::not_found("purchase.no_such_vat")
                .with("vat", code.trim())
                .on_field("vatCode")
        })?;
    if rate.side != "purchase" || rate.archived {
        return Err(AppError::new("purchase.vat_not_for_buying")
            .with("vat", &rate.code)
            .on_field("vatCode"));
    }
    Ok(rate)
}

/// What an order comes to in the workspace's currency, at today's rate for
/// another: what its approval is weighed on.
async fn net_in_base(ctx: &Ctx, order: &Order) -> Result<Decimal> {
    let base = base_of(ctx).await?;
    if order.row.currency == base {
        return Ok(order.net);
    }
    let rate = xlarge_module_currency::published::rate_on(
        ctx.handle(),
        &order.row.currency,
        &ctx.today().to_string(),
    )
    .await?
    .ok_or_else(|| {
        AppError::new("purchase.no_rate")
            .with("currency", &order.row.currency)
            .on_field("currency")
    })?;
    Ok(money(
        order.net * rate.rate,
        places_of(ctx.handle(), &base).await?,
    ))
}

/// Ask for the approval an order's net needs, or approve it at once when no
/// tier covers it (docs/invariants.md 162, 326, 335).
async fn ask_for_approval(ctx: &Ctx, order: &Order) -> Result<()> {
    let handle = ctx.handle();
    has_lines(&order.lines)?;
    let amount = net_in_base(ctx, order).await?;
    let (open, companies) = company::bound(handle);
    if !approval::applies(handle, SUBJECT, None, amount).await? {
        return handle
            .guarded(format!(
                "UPDATE type::record('purchase_order', $id) SET state = 'approved',
                     submitted_at = time::now(), approved_at = time::now(),
                     approved_by = NONE, request = NONE, version = version + 1
                 WHERE {READ_IN};"
            ))
            .bind("xl_open", open)
            .bind("xl_companies", companies.clone())
            .bind("id", order.row.id.clone())
            .run()
            .await
            .map(|_| ());
    }
    let request = approval::ask(
        ctx,
        Asking {
            subject: "purchase.order",
            transition: None,
            about: Some(&order.row.id),
            amount: Some(amount),
            action: "purchase.approve",
            input: serde_json::json!({
                "order": order.row.id,
                "code": order.row.code,
                "net": amount.to_string(),
            }),
        },
    )
    .await?;
    handle
        .guarded(format!(
            "UPDATE type::record('purchase_order', $id) SET state = 'waiting',
                 submitted_at = time::now(), approved_at = NONE, approved_by = NONE,
                 request = $request, version = version + 1
             WHERE {READ_IN};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", order.row.id.clone())
        .bind("request", request)
        .run()
        .await
        .map(|_| ())
}

/// An approved order whose cost moved is approved again at its new tier.
async fn approve_again(ctx: &Ctx, id: &str) -> Result<()> {
    let order = get(ctx.handle(), id).await?;
    if order.row.state != "approved" {
        return Ok(());
    }
    ask_for_approval(ctx, &order).await
}
