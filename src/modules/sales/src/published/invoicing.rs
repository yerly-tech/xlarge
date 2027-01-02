//! Order invoicing and prepayment views exposed through sales' published door.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::OrderPrepay;

/// An order as an invoice drafts it (spec 020): whose, in what currency, and
/// its lines with their prices.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderToInvoice {
    pub id: String,
    pub code: String,
    pub state: String,
    pub partner: String,
    pub currency: String,
    pub note: Option<String>,
    /// Whose sale it is: the person named on it, or whoever wrote it — an
    /// account's id (spec 026).
    pub salesperson: String,
    /// The company the order belongs to. The invoice takes this, not the
    /// company the session is working in (spec 189).
    pub company: String,
    pub lines: Vec<LineToInvoice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LineToInvoice {
    pub id: String,
    pub position: i64,
    /// The product's id; none for a test panel or words.
    pub product: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub unit_price: Decimal,
    pub discount: Decimal,
    pub vat_code: String,
    pub vat_rate: Decimal,
    /// The part of the order's loyalty discount taken off this line, in the
    /// currency's whole minor units (spec 200).
    #[serde(default)]
    pub loyalty_discount: i64,
}

/// Spread a loyalty discount in whole minor units across lines that are already
/// priced, in proportion to what each comes to, the last line taking the
/// remainder (spec 200). The per-line shares sum exactly to the total.
fn allocate_loyalty(lines: &mut [LineToInvoice], places: u32, total_minor: i64) -> Result<()> {
    let mut grosses = Vec::with_capacity(lines.len());
    for line in lines.iter() {
        let (net, vat) = crate::totals::line_amounts(
            line.qty,
            line.unit_price,
            line.discount,
            line.vat_rate,
            places,
        )?;
        grosses.push(crate::prepay::minor_of(net + vat, places)?);
    }
    let shares = crate::totals::loyalty_shares(&grosses, total_minor)?;
    for (line, share) in lines.iter_mut().zip(shares) {
        line.loyalty_discount = share;
    }
    Ok(())
}

pub async fn order_to_invoice(ctx: &Ctx, id: &str) -> Result<Option<OrderToInvoice>> {
    let handle = ctx.handle();
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        code: String,
        state: String,
        partner: String,
        currency: String,
        note: Option<String>,
        salesperson: String,
        company: String,
        loyalty_discount: i64,
    }
    #[derive(Deserialize, SurrealValue)]
    struct RawLine {
        id: String,
        position: i64,
        product: Option<String>,
        invoice_policy: String,
        description: String,
        qty: Decimal,
        unit: Option<String>,
        unit_price: Decimal,
        discount: Decimal,
        vat_code: String,
        vat_rate: Decimal,
    }
    let (open, companies) = company::bound(handle);
    let id = id.trim().to_string();
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, state, record::id(partner) AS partner, currency,
                    note, record::id(salesperson ?? created_by) AS salesperson,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    loyalty_discount ?? 0 AS loyalty_discount
                 FROM type::record('sales_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let Some(head) = head else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, position,
                    IF product = NONE THEN NONE ELSE record::id(product) END AS product,
                    IF product = NONE THEN 'ordered'
                       ELSE product.invoice_policy ?? 'ordered' END AS invoice_policy,
                    description, qty, unit, unit_price, discount, vat_code, vat_rate
                 FROM sales_order_line
                 WHERE sales_order = type::record('sales_order', $id)
                 ORDER BY position",
        )
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    let raw: Vec<RawLine> = response.take(0).map_err(AppError::from)?;
    let places = crate::actions::places_of(handle, &head.currency).await?;
    let mut lines = Vec::new();
    for line in raw {
        let delivered = if line.invoice_policy == "delivered" {
            crate::billing::ask(ctx, &line.id).await?
        } else {
            Decimal::ZERO
        };
        let qty = crate::billing::due_qty(&line.invoice_policy, line.qty, delivered);
        if qty <= Decimal::ZERO {
            continue;
        }
        lines.push(LineToInvoice {
            id: line.id,
            position: line.position,
            product: line.product,
            description: line.description,
            qty,
            unit: line.unit,
            unit_price: line.unit_price,
            discount: line.discount,
            vat_code: line.vat_code,
            vat_rate: line.vat_rate,
            loyalty_discount: 0,
        });
    }
    allocate_loyalty(&mut lines, places, head.loyalty_discount)?;
    Ok(Some(OrderToInvoice {
        id: head.id,
        code: head.code,
        state: head.state,
        partner: head.partner,
        currency: head.currency,
        note: head.note,
        salesperson: head.salesperson,
        company: head.company,
        lines,
    }))
}

/// The order a down-payment invoice is written from (spec 191).
pub async fn order_prepay(handle: &Handle, id: &str) -> Result<OrderPrepay> {
    crate::prepay::head(handle, id).await
}

/// Of these orders, the ones that are drafts still waiting for their prepayment.
pub async fn prepayments_due(handle: &Handle, ids: Vec<String>) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read().conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM array::map($ids, |$id| type::record('sales_order', $id))
             WHERE state = 'draft' AND prepayment_state = 'due' AND {READ_IN}",
        )).bind(("xl_open",open)).bind(("xl_companies",companies))
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Review uses the header even when a draft has no lines to price.
#[derive(Deserialize, SurrealValue)]
pub struct AdvanceReview {
    pub company: String,
    pub currency: String,
    pub id: String,
    pub code: String,
    pub cancelled: bool,
    pub confirmed: bool,
}

/// The state index finds open and cancelled orders. Only a payment that
/// needs an answer or a second currency can reopen review on a paid order.
pub async fn advances_for_review(
    handle: &Handle,
    ids: Vec<String>,
    exceptions: Vec<String>,
) -> Result<Vec<AdvanceReview>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let (open, companies) = company::bound(handle);
    let mut reply = handle.company_read().conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, currency, record::id(company ?? company:the) AS company,
                    state='cancelled' AS cancelled, false AS confirmed
             FROM sales_order WHERE (state='cancelled' OR (state='draft' AND prepayment_state IN ['due','paid']))
                 AND record::id(id) IN $ids AND {READ_IN};
             SELECT record::id(id) AS id, code, currency, record::id(company ?? company:the) AS company,
                    false AS cancelled, true AS confirmed
             FROM array::map($exceptions, |$id| type::record('sales_order',$id))
             WHERE state='confirmed' AND prepayment_state='paid' AND {READ_IN}"
        ))
        .bind(("ids", ids))
        .bind(("exceptions", exceptions))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?.check()?;
    let mut orders: Vec<AdvanceReview> = reply.take(0)?;
    orders.extend(reply.take::<Vec<AdvanceReview>>(1)?);
    Ok(orders)
}

/// Confirmation permanently records receipt of the prepayment, even if
/// the order was later cancelled. An unconfirmed draft cannot clear a mark.
pub async fn prepayments_received(handle: &Handle, ids: Vec<String>) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read().conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM array::map($ids, |$id| type::record('sales_order', $id))
             WHERE state != 'draft' AND prepayment_state = 'paid' AND {READ_IN}",
        )).bind(("xl_open",open)).bind(("xl_companies",companies))
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The prepayment was paid. Confirms the order.
pub async fn settle_prepayment(ctx: &Ctx, id: &str) -> Result<crate::orders::Order> {
    crate::orders::settle_prepayment(ctx, id).await
}
