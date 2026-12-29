//! The customer's quote, the parts taken off, and the product's trip in and
//! back out (spec 178, C36).
//!
//! None of this is a column of the repair order. A repaired or cancelled
//! order is frozen, and a quote, a removed part, or a receive would have to
//! punch a hole in that freeze to live on it. Each is its own row. The quote
//! itself belongs to sales; this module keeps which one, and whether the
//! customer accepted it. Money stays the line's decimal price. Each is
//! reached through its order, which `order_row` read in the reader's
//! companies first.

use rust_decimal::Decimal;
use serde::Serialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::{At, CustomerQuote, Goods, RemovePart, Removed, Used};
use crate::orders::{company_of, order_row};

const QUOTE_FIELDS: &str = "record::id(id) AS id, order, quote, accepted, version";
const GOODS_FIELDS: &str = "record::id(id) AS id, order, received, returned, version";
const REMOVED_FIELDS: &str = "record::id(id) AS id, order, sku, name, qty, lot, \
     destination, shelf, posted, version";

#[derive(Debug, Clone, Serialize, SurrealValue)]
struct QuoteKept {
    id: String,
    order: String,
    quote: String,
    accepted: bool,
    version: i64,
}

#[derive(Debug, Clone, Serialize, SurrealValue)]
struct GoodsKept {
    id: String,
    order: String,
    received: bool,
    returned: bool,
    version: i64,
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("repair.stale")
        .with("id", id)
        .on_field("version")
}

fn not_cancelled(state: &str) -> Result<()> {
    if state == "cancelled" {
        Err(AppError::new("repair.cancelled").on_field("state"))
    } else {
        Ok(())
    }
}

async fn kept_quote(handle: &Handle, order: &str) -> Result<Option<QuoteKept>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {QUOTE_FIELDS} FROM type::record('repair_quote', $id)"
        ))
        .bind(("id", order.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<QuoteKept> = response.take(0).map_err(AppError::from)?;
    Ok(row)
}

async fn kept_goods(handle: &Handle, order: &str) -> Result<Option<GoodsKept>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {GOODS_FIELDS} FROM type::record('repair_goods', $id)"
        ))
        .bind(("id", order.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<GoodsKept> = response.take(0).map_err(AppError::from)?;
    Ok(row)
}

async fn shown(handle: &Handle, kept: QuoteKept) -> Result<CustomerQuote> {
    let quote = xlarge_module_sales::published::quote_sent(handle, &kept.quote).await?;
    Ok(CustomerQuote {
        id: kept.id,
        order: kept.order,
        quote: kept.quote,
        state: quote.state,
        accepted: kept.accepted,
        lines: quote.lines,
        gross: quote.gross,
        version: kept.version,
    })
}

fn goods_of(kept: GoodsKept) -> Goods {
    Goods {
        id: kept.id,
        order: kept.order,
        received: kept.received,
        returned: kept.returned,
        version: kept.version,
    }
}

fn offered(line: &Used) -> bool {
    line.chargeable && (line.kind != "part" || line.sku.is_some())
}

/// A quote of the order's own company for the chargeable lines, sent once. A
/// second call returns the same quote and writes nothing more.
pub async fn quote(ctx: &Ctx, at: At) -> Result<CustomerQuote> {
    let handle = ctx.handle();
    let order = order_row(ctx, &at.id).await?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    not_cancelled(&order.state)?;
    if let Some(kept) = kept_quote(handle, &order.id).await? {
        return shown(handle, kept).await;
    }
    let partner = order
        .partner
        .clone()
        .filter(|partner| !partner.is_empty())
        .ok_or_else(|| AppError::new("repair.needs_customer").on_field("partner"))?;
    if !ctx.workspace_has("sales") {
        return Err(AppError::new("repair.no_sales"));
    }
    let lines: Vec<&Used> = order.used.iter().filter(|line| offered(line)).collect();
    if lines.is_empty() {
        return Err(AppError::new("repair.nothing_to_quote"));
    }
    let company = company_of(handle, &order.id).await?;
    let sent = xlarge_module_sales::published::send_quote(
        ctx,
        &partner,
        Some(format!("{}: {}", order.code, order.description)),
        lines
            .iter()
            .map(|line| xlarge_module_sales::published::PricedLine {
                order: None,
                product: line.sku.clone(),
                description: Some(line.name.clone()),
                qty: line.qty,
                unit_price: line.price,
                vat_code: Some(line.vat.clone()),
            })
            .collect(),
        &company,
    )
    .await?;
    handle
        .conn()
        .query(
            "CREATE type::record('repair_quote', $order) SET
                 order = $order, quote = $quote, accepted = false;",
        )
        .bind(("order", order.id.clone()))
        .bind(("quote", sent.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let kept = kept_quote(handle, &order.id)
        .await?
        .ok_or_else(|| AppError::not_found("repair.no_quote"))?;
    shown(handle, kept).await
}

/// The customer said yes. Recorded once; a second call changes nothing.
pub async fn accept_quote(ctx: &Ctx, at: At) -> Result<CustomerQuote> {
    let handle = ctx.handle();
    let order = order_row(ctx, &at.id).await?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    let kept = kept_quote(handle, &order.id)
        .await?
        .ok_or_else(|| AppError::not_found("repair.no_quote"))?;
    if kept.accepted {
        return shown(handle, kept).await;
    }
    not_cancelled(&order.state)?;
    let quote = xlarge_module_sales::published::quote_sent(handle, &kept.quote).await?;
    if quote.state == "sent" {
        xlarge_module_sales::published::accept_sent(ctx, &kept.quote).await?;
    } else if quote.state != "accepted" {
        return Err(AppError::new("repair.not_now").on_field("state"));
    }
    ctx.remember(&kept);
    handle
        .conn()
        .query(
            "UPDATE type::record('repair_quote', $id) SET accepted = true, version = version + 1
             WHERE accepted = false;",
        )
        .bind(("id", kept.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let kept = kept_quote(handle, &order.id)
        .await?
        .ok_or_else(|| AppError::not_found("repair.no_quote"))?;
    shown(handle, kept).await
}

/// A shelf of the order's own company.
async fn shelf_named(handle: &Handle, code: &str, company: &str) -> Result<String> {
    xlarge_module_stock::published::shelf_in_company(handle, code, company)
        .await?
        .ok_or_else(|| AppError::not_found("repair.no_such_shelf").on_field("shelf"))
}

/// A part taken off the product: back onto a shelf, or thrown away.
pub async fn remove_part(ctx: &Ctx, input: RemovePart) -> Result<Removed> {
    let handle = ctx.handle();
    let order = order_row(ctx, &input.id).await?;
    if order.version != input.version {
        return Err(stale(&input.id));
    }
    not_cancelled(&order.state)?;
    let destination = input.destination.trim();
    if destination != "stock" && destination != "scrap" {
        return Err(AppError::new("repair.bad_destination").on_field("destination"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("repair.bad_qty").on_field("qty"));
    }
    let product = tidy(Some(input.product))
        .ok_or_else(|| AppError::new("field.required").on_field("product"))?;
    let product = xlarge_module_products::published::by_sku_or_barcode(handle, &product)
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("repair.no_such_product").on_field("product"))?;
    let company = company_of(handle, &order.id).await?;
    let handle = &handle.working_in(&company)?;
    let shelf = match tidy(input.shelf) {
        Some(code) => shelf_named(handle, &code, &company).await?,
        None => shelf_named(handle, &order.shelf, &company).await?,
    };
    let lot = tidy(input.lot);
    let by = ctx.principal().user.clone();
    let day = today(ctx);
    let reference = order.code.clone();
    if destination == "stock" {
        xlarge_module_stock::published::unsell(
            handle,
            &by,
            xlarge_module_stock::published::Selling {
                sku: product.sku.clone(),
                lot: lot.clone(),
                shelf: shelf.clone(),
                qty: input.qty,
                reference: reference.clone(),
            },
            &day,
        )
        .await?;
    } else {
        xlarge_module_stock::published::scrap(
            handle,
            &by,
            xlarge_module_stock::published::Selling {
                sku: product.sku.clone(),
                lot: lot.clone(),
                shelf: shelf.clone(),
                qty: input.qty,
                reference,
            },
            "SCRAP",
            &day,
        )
        .await?;
    }
    let id = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('repair_removed', $id) SET
                 order = $order, sku = $sku, name = $name, qty = <decimal>$qty,
                 lot = IF $set_lot THEN $lot ELSE NONE END,
                 destination = $destination, shelf = $shelf, posted = true;",
        )
        .bind(("id", id.clone()))
        .bind(("order", order.id))
        .bind(("sku", product.sku))
        .bind(("name", product.name))
        .bind(("qty", input.qty.to_string()))
        .bind(("set_lot", lot.is_some()))
        .bind(("lot", lot.unwrap_or_default()))
        .bind(("destination", destination.to_string()))
        .bind(("shelf", shelf))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REMOVED_FIELDS} FROM type::record('repair_removed', $id)"
        ))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let row: Option<Removed> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("repair.no_such_order"))
}

fn selling_of(
    order: &crate::model::OrderRow,
    qty: Decimal,
) -> xlarge_module_stock::published::Selling {
    xlarge_module_stock::published::Selling {
        sku: order.sku.clone(),
        lot: order.lot.clone(),
        shelf: order.shelf.clone(),
        qty,
        reference: order.code.clone(),
    }
}

/// The product onto the order's shelf, once. A second call moves nothing.
pub async fn receive(ctx: &Ctx, at: At) -> Result<Goods> {
    let handle = ctx.handle();
    let order = order_row(ctx, &at.id).await?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    if let Some(kept) = kept_goods(handle, &order.id).await?
        && kept.received
    {
        return Ok(goods_of(kept));
    }
    not_cancelled(&order.state)?;
    let handle = &handle.working_in(&company_of(handle, &order.id).await?)?;
    xlarge_module_stock::published::unsell(
        handle,
        &ctx.principal().user,
        selling_of(&order, Decimal::ONE),
        &today(ctx),
    )
    .await?;
    match kept_goods(handle, &order.id).await? {
        Some(kept) => {
            ctx.remember(&kept);
            handle
                .conn()
                .query(
                    "UPDATE type::record('repair_goods', $id) SET
                         received = true, version = version + 1
                     WHERE received = false;",
                )
                .bind(("id", kept.id))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
        }
        None => {
            handle
                .conn()
                .query(
                    "CREATE type::record('repair_goods', $order) SET
                         order = $order, received = true, returned = false;",
                )
                .bind(("order", order.id.clone()))
                .await
                .map_err(AppError::from)?
                .check()
                .map_err(AppError::from)?;
        }
    }
    let kept = kept_goods(handle, &order.id)
        .await?
        .ok_or_else(|| AppError::not_found("repair.not_received"))?;
    Ok(goods_of(kept))
}

/// The product back to the customer, once, and only after it was received.
pub async fn return_product(ctx: &Ctx, at: At) -> Result<Goods> {
    let handle = ctx.handle();
    let order = order_row(ctx, &at.id).await?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    let kept = kept_goods(handle, &order.id)
        .await?
        .filter(|kept| kept.received)
        .ok_or_else(|| AppError::new("repair.not_received").on_field("state"))?;
    if kept.returned {
        return Ok(goods_of(kept));
    }
    not_cancelled(&order.state)?;
    let handle = &handle.working_in(&company_of(handle, &order.id).await?)?;
    xlarge_module_stock::published::sell(
        handle,
        &ctx.principal().user,
        selling_of(&order, Decimal::ONE),
        &today(ctx),
    )
    .await?;
    ctx.remember(&kept);
    handle
        .conn()
        .query(
            "UPDATE type::record('repair_goods', $id) SET
                 returned = true, version = version + 1
             WHERE returned = false;",
        )
        .bind(("id", kept.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let kept = kept_goods(handle, &order.id)
        .await?
        .ok_or_else(|| AppError::new("repair.not_received"))?;
    Ok(goods_of(kept))
}
