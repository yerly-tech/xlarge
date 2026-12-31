//! Draft order creation, cancellation, and priced-line helpers exposed through
//! sales' published door.

use rust_decimal::Decimal;
use xlarge_platform::error::{AppError, Result};

/// A line at a price the caller already holds. This does not choose the price.
///
/// A carrier's shipping line names the `order` and a product SKU, and leaves
/// the words for the product to fill in. The order is a draft, or a confirmed
/// order that can still take a line (spec 178, A40). A line on a quote another
/// module is sending (spec 178) leaves `order` empty: `product` is a SKU, or
/// none for a line that is only words, and `description` is those words. An
/// empty VAT code takes the product's own.
#[derive(Debug, Clone)]
pub struct PricedLine {
    /// The order this line is added to. A draft or a confirmed order. None
    /// when the line goes on a quote `send_quote` writes first.
    pub order: Option<String>,
    /// The product's SKU, or none for a line that is only words.
    pub product: Option<String>,
    /// Words on the line. None lets the product name itself.
    pub description: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    /// A sales VAT rate's code, or none for the product's own.
    pub vat_code: Option<String>,
}

/// The new line's id, and the unit price that was stored.
/// The line names a draft or a confirmed order, and a product.
pub async fn add_priced_line(
    ctx: &xlarge_platform::context::Ctx,
    line: PricedLine,
) -> Result<(String, Decimal)> {
    let written = crate::orders::add_line(ctx, order_line(line)?).await?;
    Ok((written.line.row.id, written.line.row.unit_price))
}

/// Prepare a carrier charge or a claim's lines for the document's transaction.
pub async fn priced_lines<'a>(
    ctx: &'a xlarge_platform::context::Ctx,
    lines: Vec<PricedLine>,
    state: &str,
) -> Result<(xlarge_platform::db::Guarded<'a>, Vec<(String, Decimal)>)> {
    let mut prepared = Vec::with_capacity(lines.len());
    let mut prices = Vec::with_capacity(lines.len());
    for line in lines {
        let values = crate::orders::prepare_line(ctx, order_line(line)?).await?;
        if values.state != state {
            return Err(AppError::conflict("sales.stale").on_field("version"));
        }
        prices.push((values.id.clone(), values.unit_price));
        prepared.push(values);
    }
    Ok((crate::orders::add_lines(ctx.handle(), &prepared), prices))
}

/// What an order does once a transaction of [`priced_lines`] added to it: a
/// draft's delivery fee and the advance it already asked for follow its lines.
pub async fn lines_added(ctx: &xlarge_platform::context::Ctx, order: &str) -> Result<()> {
    crate::orders::lines_added(ctx, order).await
}

fn order_line(line: PricedLine) -> Result<crate::model::NewLine> {
    let order = line
        .order
        .ok_or_else(|| AppError::new("field.required").on_field("order"))?;
    let product = line
        .product
        .ok_or_else(|| AppError::new("field.required").on_field("product"))?;
    Ok(crate::model::NewLine {
        id: order,
        version: None,
        panel: None,
        product: Some(product),
        variant: None,
        description: line.description,
        qty: line.qty,
        unit: None,
        unit_price: Some(line.unit_price),
        discount: None,
        vat_code: line.vat_code,
    })
}

/// A line of a draft order another module writes (spec 089): a product by its
/// SKU, or words alone, at a price before VAT, and a VAT rate's code or, with
/// none, the product's own.
#[derive(Debug, Clone)]
pub struct DraftLine {
    pub product: Option<String>,
    pub description: String,
    pub qty: rust_decimal::Decimal,
    pub unit_price: rust_decimal::Decimal,
    pub vat_code: Option<String>,
}

/// A draft sales order another module writes for a customer (spec 089):
/// projects bill their hours with one.
#[derive(Debug, Clone)]
pub struct DraftOrder {
    pub partner: String,
    pub note: Option<String>,
    pub lines: Vec<DraftLine>,
}

/// Write a draft order and its lines, as a person would through the
/// screens, and answer its id. A line refused leaves the draft cancelled, so
/// nothing half-written is left on the list.
pub async fn draft_order(ctx: &xlarge_platform::context::Ctx, draft: DraftOrder) -> Result<String> {
    write_draft_order(ctx, xlarge_platform::ids::new_id(), draft, false, None).await
}

/// Resume a draft with a caller-chosen id, of the company of the record it is
/// written from. Existing lines are kept and only lines not yet written are
/// added, so a caller can recover after a crash.
pub async fn draft_order_with_id(
    ctx: &xlarge_platform::context::Ctx,
    id: &str,
    draft: DraftOrder,
    company: &str,
) -> Result<String> {
    write_draft_order(ctx, id.to_string(), draft, true, Some(company)).await
}

async fn write_draft_order(
    ctx: &xlarge_platform::context::Ctx,
    id: String,
    draft: DraftOrder,
    resumable: bool,
    company: Option<&str>,
) -> Result<String> {
    let expected = draft.lines.len();
    let order = match crate::orders::get(ctx, &id).await {
        Ok(order) => order,
        Err(err) if err.code == "sales.order_not_found" => match crate::orders::create_with_id(
            ctx,
            crate::orders::NewOrder {
                partner: draft.partner,
                currency: None,
                note: draft.note,
            },
            id.clone(),
            company,
        )
        .await
        {
            Ok(order) => order,
            Err(err) => match crate::orders::get(ctx, &id).await {
                Ok(order) => order,
                Err(_) => return Err(err),
            },
        },
        Err(err) => return Err(err),
    };
    if order.row.state != "draft" || order.lines.len() > expected {
        return Err(AppError::internal("action.bad_output"));
    }
    for line in draft.lines.into_iter().skip(order.lines.len()) {
        let written = crate::orders::add_line(
            ctx,
            crate::model::NewLine {
                id: order.row.id.clone(),
                version: None,
                panel: None,
                product: line.product,
                variant: None,
                description: Some(line.description),
                qty: line.qty,
                unit: None,
                unit_price: Some(line.unit_price),
                discount: None,
                vat_code: line.vat_code,
            },
        )
        .await;
        if let Err(err) = written {
            if !resumable {
                let now = crate::orders::get(ctx, &order.row.id).await?;
                if let Err(cancelled) = crate::orders::cancel(
                    ctx,
                    crate::model::At {
                        id: now.row.id.clone(),
                        version: now.row.version,
                    },
                )
                .await
                {
                    tracing::warn!(kind = %cancelled.code, "a draft order with a refused line was left");
                }
            }
            return Err(err);
        }
    }
    Ok(order.row.id)
}

/// Cancel a draft another module wrote and could not use (spec 089): a bill
/// whose hours were billed meanwhile leaves no order behind.
pub async fn cancel_draft(ctx: &xlarge_platform::context::Ctx, id: &str) -> Result<()> {
    let now = crate::orders::get(ctx, id).await?;
    if now.row.state != "draft" {
        return Ok(());
    }
    crate::orders::cancel(
        ctx,
        crate::model::At {
            id: now.row.id.clone(),
            version: now.row.version,
        },
    )
    .await?;
    Ok(())
}
