//! What another module may read of a sales order, without reading its table
//! (contract rule 10): stock reserves and ships against an order's lines
//! (spec 015). An inspection body asks whether a person sold an item
//! (spec 158). The cost port lives here too (ADR 0050): sales owns the
//! question, and the crate that holds the cost implements it. So does the
//! delivery price a carrier's rule puts on a draft order (spec 178, A35).

pub use crate::actions::places_of;
pub use crate::cost::{UnitCost, ask, cost_of_qty, kurus_of};
pub use crate::delivery_fee::{DeliveryFee, DeliveryPrice};
pub use crate::levels::{LevelGroup, NamedPartner, groups_html, partner_groups};
pub use crate::prepay::{
    Head as OrderPrepay, checked, minor_of, money_of, prepaid_minor, split_gross,
};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// How many places the workspace's own currency has: what the unit cost, a
/// price rule and a variant's extra are counted in.
pub async fn base_places(ctx: &Ctx) -> Result<u32> {
    let base = crate::actions::base_of(ctx).await?;
    crate::actions::places_of(ctx.handle(), &base).await
}

/// The company an accepted quote belongs to, for the laboratory request it opens.
pub async fn company_of_quote(handle: &Handle, id: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the')) FROM type::record('quote', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// An order as stock needs it: whose it is, where it stands, and its lines.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderToDeliver {
    pub id: String,
    pub code: String,
    /// `draft`, `confirmed` or `cancelled`.
    pub state: String,
    /// The customer, by id.
    pub partner: String,
    pub partner_name: String,
    /// Who opened the order. A dropship move is written as this person.
    pub created_by: String,
    /// The company the order belongs to (spec 189). Stock promises that
    /// company's shelves, not the company the session happens to be working in.
    pub company: String,
    pub lines: Vec<LineToDeliver>,
}

/// One line of it: the product it asks for, if any, and how much.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LineToDeliver {
    pub id: String,
    pub position: i64,
    /// The product's id; none for a test panel or words.
    pub product: Option<String>,
    pub sku: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    /// The supplier ships this line to the customer (spec 178, C18).
    #[serde(default)]
    pub dropship: bool,
    /// The size the line asked for (spec 187). None is the product's default,
    /// which is how a receipt of that default is stored.
    #[serde(default)]
    pub variant: Option<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Head {
    id: String,
    code: String,
    state: String,
    partner: String,
    partner_name: String,
    created_by: String,
    company: String,
}

/// One order and its lines, in their order; none when there is no such order.
pub async fn order_to_deliver(handle: &Handle, id: &str) -> Result<Option<OrderToDeliver>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, state, record::id(partner) AS partner,
                    partner.name AS partner_name, record::id(created_by) AS created_by,
                    record::id(company ?? type::record('company', 'the')) AS company
                 FROM type::record('sales_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let head: Option<Head> = response.take(0).map_err(AppError::from)?;
    let Some(head) = head else {
        return Ok(None);
    };
    // Lines are not company-tagged. The order was already refused above.
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, position,
                    IF product = NONE THEN NONE ELSE record::id(product) END AS product,
                    IF product = NONE THEN NONE ELSE product.sku END AS sku,
                    description, qty, unit, dropship ?? false AS dropship,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant
                 FROM sales_order_line
                 WHERE sales_order = type::record('sales_order', $id)
                 ORDER BY position",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<LineToDeliver> = response.take(0).map_err(AppError::from)?;
    Ok(Some(OrderToDeliver {
        id: head.id,
        code: head.code,
        state: head.state,
        partner: head.partner,
        partner_name: head.partner_name,
        created_by: head.created_by,
        company: head.company,
        lines,
    }))
}

/// The confirmed orders, oldest first: what is waiting to be shipped.
pub async fn confirmed_orders(handle: &Handle) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM sales_order
             WHERE state = 'confirmed' AND {READ_IN} ORDER BY id"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A confirmed order as a picker names it: its number and its customer.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmedOrder {
    pub id: String,
    pub code: String,
    pub partner_name: String,
}

/// A confirmed order for one customer: its id, its number and the partner.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CustomerOrder {
    pub id: String,
    pub code: String,
    pub partner: String,
}

/// The confirmed orders of one customer, by number. Another module filters
/// out the ones that already have an invoice; sales does not know that.
pub async fn confirmed_for_partner(handle: &Handle, partner: &str) -> Result<Vec<CustomerOrder>> {
    let partner = partner.trim().trim_start_matches("partner:").to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, record::id(partner) AS partner FROM sales_order
             WHERE state = 'confirmed' AND partner = type::record('partner', $partner)
               AND {READ_IN}
             ORDER BY code"
        ))
        .bind(("partner", partner))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// An order a customer may see: not a draft. Its number, where it stands,
/// and the day it was confirmed when it was.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CustomerOrderRow {
    pub id: String,
    pub code: String,
    pub state: String,
    pub confirmed_on: Option<String>,
}

/// One customer's orders that have left draft, by number. A draft is the
/// seller's, not the customer's (spec 178, B14).
pub async fn orders_for_customer(handle: &Handle, partner: &str) -> Result<Vec<CustomerOrderRow>> {
    let partner = partner.trim().trim_start_matches("partner:").to_string();
    if partner.is_empty() {
        return Ok(Vec::new());
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, state, confirmed_on FROM sales_order
             WHERE state != 'draft' AND partner = type::record('partner', $partner)
               AND {READ_IN}
             ORDER BY code"
        ))
        .bind(("partner", partner))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The confirmed orders, newest first, named (spec 020: what may be invoiced).
pub async fn confirmed_orders_named(handle: &Handle) -> Result<Vec<ConfirmedOrder>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code, partner.name AS partner_name FROM sales_order
             WHERE state = 'confirmed' AND {READ_IN} ORDER BY id DESC LIMIT 500"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub use crate::targets::Target;

/// The targets set for a month (`YYYY-MM`), one per person, by the address
/// they sign in with: what invoice weighs a salesperson's invoiced month
/// against (spec 026).
pub async fn targets_of_month(handle: &Handle, month: &str) -> Result<Vec<Target>> {
    crate::targets::targets_of(handle, month).await
}

/// What a project bills an hour at, read from the sales line that opened it
/// (spec 178, A38): the product's SKU, the price before VAT and the VAT code.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LinePrice {
    pub id: String,
    pub sku: Option<String>,
    pub description: String,
    pub unit_price: Decimal,
    pub vat_code: String,
}

/// A line is reached through its order (spec 189). The line table is not
/// tagged; the order is. A row with no company yet is `company:the`.
const THROUGH_ORDER: &str = "($xl_open = true OR \
     record::id(sales_order.company ?? type::record('company', 'the')) IN $xl_companies)";

/// The price of one sales line, by its id. None when there is no such line,
/// and none when its order is not this request's company.
pub async fn line_price(handle: &Handle, line: &str) -> Result<Option<LinePrice>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id,
                    IF product = NONE THEN NONE ELSE product.sku END AS sku,
                    description, unit_price, vat_code
             FROM type::record('sales_order_line', $line)
             WHERE {THROUGH_ORDER}"
        ))
        .bind(("line", line.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The order a line is on, by the line's id. None when there is no such line,
/// and none when that order is not this request's company.
pub async fn order_of_line(handle: &Handle, line: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(sales_order) FROM type::record('sales_order_line', $line)
             WHERE {THROUGH_ORDER}"
        ))
        .bind(("line", line.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A quote as its customer sees it in the portal (spec 018): never a draft
/// (docs/invariants.md 858), and only that customer's.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteForCustomer {
    pub id: String,
    /// `TKF-2026-0001`, or `TKF-2026-0001 R1` for a revision.
    pub label: String,
    /// `sent`, `accepted`, `rejected` or `superseded`.
    pub state: String,
    pub currency: String,
    pub sent_on: Option<String>,
    pub valid_until: Option<String>,
    pub decided_on: Option<String>,
    pub note: Option<String>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub lines: Vec<crate::model::Line>,
    /// Sent, and still valid today: the customer may decide it.
    pub open: bool,
    pub version: i64,
}

fn for_customer(quote: crate::model::Quote, today: &str) -> QuoteForCustomer {
    let open = quote.row.state == "sent"
        && quote
            .row
            .valid_until
            .as_deref()
            .is_none_or(|until| until >= today);
    QuoteForCustomer {
        id: quote.row.id,
        label: quote.label,
        state: quote.row.state,
        currency: quote.row.currency,
        sent_on: quote.row.sent_on,
        valid_until: quote.row.valid_until,
        decided_on: quote.row.decided_on,
        note: quote.row.note,
        net: quote.net,
        vat: quote.vat,
        gross: quote.gross,
        lines: quote.lines,
        open,
        version: quote.row.version,
    }
}

/// A customer's quotes, newest first: every one that left draft.
pub async fn quotes_for_customer(
    handle: &Handle,
    partner: &str,
    today: &str,
) -> Result<Vec<QuoteForCustomer>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM quote
             WHERE partner = type::record('partner', $partner) AND state != 'draft'
               AND {READ_IN}
             ORDER BY created_at DESC LIMIT 200"
        ))
        .bind(("partner", partner.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(for_customer(crate::actions::get(handle, &id).await?, today));
    }
    Ok(out)
}

/// One of a customer's quotes; another customer's, or a draft, is not found.
pub async fn quote_for_customer(
    handle: &Handle,
    partner: &str,
    id: &str,
    today: &str,
) -> Result<QuoteForCustomer> {
    let quote = crate::actions::get(handle, id.trim())
        .await
        .map_err(|_| AppError::not_found("sales.no_such_quote").on_field("quote"))?;
    if quote.row.partner != partner || quote.row.state == "draft" {
        return Err(AppError::not_found("sales.no_such_quote").on_field("quote"));
    }
    Ok(for_customer(quote, today))
}

/// A customer's decision on one of their sent, valid quotes, recorded as
/// `who` — the address their code went to. The machine opens the
/// laboratory's request for an accepted one, as it does for a quote accepted
/// in the laboratory (spec 018).
pub async fn decide_for_customer(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    id: &str,
    accept: bool,
    who: &str,
) -> Result<QuoteForCustomer> {
    let today = ctx.today().to_string();
    let found = quote_for_customer(ctx.handle(), partner, id, &today).await?;
    let at = crate::model::At {
        id: found.id.clone(),
        version: found.version,
    };
    let decided = if accept {
        crate::actions::accepting(ctx, at, who, "system").await?
    } else {
        crate::actions::rejecting(ctx, at, who).await?
    };
    Ok(for_customer(decided, &today))
}

/// The customer adds an optional line on a quote of theirs that is still
/// sent. A draft is not theirs to see, and a line that is not optional is
/// already in the total. Adding it twice changes nothing.
pub async fn include_for_customer(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    line_id: &str,
) -> Result<QuoteForCustomer> {
    let today = ctx.today().to_string();
    let hidden = || AppError::not_found("sales.no_such_quote").on_field("line");
    let line = crate::actions::line_row(ctx.handle(), line_id.trim())
        .await
        .map_err(|_| hidden())?;
    let quote = crate::actions::row(ctx.handle(), &line.quote)
        .await
        .map_err(|_| hidden())?;
    if quote.partner != partner || quote.state == "draft" {
        return Err(hidden());
    }
    if quote.state != "sent" {
        return Err(AppError::new("sales.quote_not_open")
            .with("state", format!("sales.quote_state.{}", quote.state))
            .on_field("state"));
    }
    if !line.optional {
        return Err(AppError::new("sales.line_not_optional").on_field("line"));
    }
    crate::actions::choose_line(ctx.handle(), &line.id, &quote.id, partner).await?;
    Ok(for_customer(
        crate::actions::get(ctx.handle(), &quote.id).await?,
        &today,
    ))
}

/// What a line comes to, as sales works it out, for a module that charges the
/// same lines (spec 020): net and VAT, each rounded half up to `places`.
pub use crate::totals::line_amounts;

/// What a line's net and VAT are after a loyalty discount is taken off its
/// gross, in proportion to the line's own net and VAT (spec 200).
pub use crate::totals::loyalty_reduction;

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

pub async fn order_to_invoice(handle: &Handle, id: &str) -> Result<Option<OrderToInvoice>> {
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
            crate::billing::ask(handle, &line.id).await?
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

/// The prepayment was paid. Confirms the order.
pub async fn settle_prepayment(ctx: &Ctx, id: &str) -> Result<crate::orders::Order> {
    crate::orders::settle_prepayment(ctx, id).await
}

/// What a product sells for over a counter (spec 088): its list price before
/// VAT in the workspace's own currency and the VAT rate's code, each where one
/// is set.
pub async fn list_price(
    handle: &Handle,
    product: &str,
) -> Result<(Option<rust_decimal::Decimal>, Option<String>)> {
    crate::actions::listed_price(handle, product).await
}

/// The price a rule gives this sale, in the workspace's currency, or nothing
/// when no rule matches. Quotes, orders and the till fall back to [`list_price`].
/// `partner` is none for a walk-in. `list` is the catalog price, when there is one.
pub async fn ruled_price(
    ctx: &Ctx,
    product: &str,
    partner: Option<&str>,
    qty: Decimal,
    list: Option<Decimal>,
) -> Result<Option<Decimal>> {
    crate::prices::for_sale(ctx, product, partner, qty, list).await
}

/// The currency an order is written in. None when there is no such order.
/// A list price is in the workspace's own currency, so a caller that would
/// copy one onto the order can see they are the same currency first.
pub async fn order_currency(handle: &Handle, id: &str) -> Result<Option<String>> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        currency: String,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT currency FROM type::record('sales_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Row> = response.take(0).map_err(AppError::from)?;
    Ok(row.map(|row| row.currency))
}

/// One line as a delivery rule prices it: the product, how many, and what the
/// line was priced with. The net is not stored. Empty when the order has no
/// lines. The product is its id, so a weight can be read without a second name.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderLineMeasure {
    pub id: String,
    pub product: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub discount: Decimal,
    pub vat_rate: Decimal,
}

pub async fn line_prices(handle: &Handle, order: &str) -> Result<Vec<OrderLineMeasure>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id,
                    IF product = NONE THEN NONE ELSE record::id(product) END AS product,
                    qty, unit_price, discount, vat_rate
                 FROM sales_order_line
                 WHERE sales_order = type::record('sales_order', $id)
                   AND {THROUGH_ORDER}
                 ORDER BY position"
        ))
        .bind(("id", order.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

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
    let order = line
        .order
        .ok_or_else(|| AppError::new("field.required").on_field("order"))?;
    let product = line
        .product
        .ok_or_else(|| AppError::new("field.required").on_field("product"))?;
    let written = crate::orders::add_line(
        ctx,
        crate::model::NewLine {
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
        },
    )
    .await?;
    Ok((written.line.row.id, written.line.row.unit_price))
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
    write_draft_order(ctx, xlarge_platform::ids::new_id(), draft, false).await
}

/// Resume a draft with a caller-chosen id. Existing lines are kept and only
/// lines not yet written are added, so a caller can recover after a crash.
pub async fn draft_order_with_id(
    ctx: &xlarge_platform::context::Ctx,
    id: &str,
    draft: DraftOrder,
) -> Result<String> {
    write_draft_order(ctx, id.to_string(), draft, true).await
}

async fn write_draft_order(
    ctx: &xlarge_platform::context::Ctx,
    id: String,
    draft: DraftOrder,
    resumable: bool,
) -> Result<String> {
    let expected = draft.lines.len();
    let order = match crate::orders::get(ctx.handle(), &id).await {
        Ok(order) => order,
        Err(err) if err.code == "sales.order_not_found" => match crate::orders::create_with_id(
            ctx,
            crate::orders::NewOrder {
                partner: draft.partner,
                currency: None,
                note: draft.note,
            },
            id.clone(),
        )
        .await
        {
            Ok(order) => order,
            Err(err) => match crate::orders::get(ctx.handle(), &id).await {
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
                let now = crate::orders::get(ctx.handle(), &order.row.id).await?;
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
    let now = crate::orders::get(ctx.handle(), id).await?;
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

/// A quote draft for a customer another module names (spec 091): a won
/// lead's quote. Answers its id.
pub async fn draft_quote(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
) -> Result<String> {
    draft_quote_as(ctx, partner, note, &ctx.principal().user).await
}

/// The same draft, written as `by` (an account id), for a caller that is not
/// that person. The stage robot is one (spec 174).
pub async fn draft_quote_as(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
    by: &str,
) -> Result<String> {
    let quote = crate::actions::create_as(
        ctx,
        crate::model::NewQuote {
            partner: partner.to_string(),
            currency: None,
            valid_until: None,
            note,
            prepayment_percent: None,
        },
        by,
    )
    .await?;
    Ok(quote.row.id)
}

/// The id of the draft `key` names, when it has already been written.
pub async fn quote_id(handle: &Handle, key: &str) -> Result<Option<String>> {
    crate::actions::id_if_any(handle, key).await
}

/// A draft the caller can find again by `key`. The same key is the same
/// draft: a second call writes nothing (design rule 8). The stage robot's
/// key is the deal and the day it entered the stage.
pub async fn draft_quote_by_key(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
    by: &str,
    key: &str,
    company: &str,
) -> Result<String> {
    let quote = crate::actions::create_keyed(
        ctx,
        crate::model::NewQuote {
            partner: partner.to_string(),
            currency: None,
            valid_until: None,
            note,
            prepayment_percent: None,
        },
        by,
        key,
        company,
    )
    .await?;
    Ok(quote.row.id)
}

/// A quote another module sent, as much of it as that module needs to keep.
#[derive(Debug, Clone)]
pub struct SentQuote {
    pub id: String,
    pub state: String,
    pub lines: i64,
    pub gross: Decimal,
}

fn sent_of(quote: crate::model::Quote) -> SentQuote {
    SentQuote {
        id: quote.row.id,
        state: quote.row.state,
        lines: i64::try_from(quote.lines.len()).unwrap_or(0),
        gross: quote.gross,
    }
}

/// Draft a quote, put these lines on it, and send it. The lines are the
/// caller's, at the prices the caller names.
pub async fn send_quote(
    ctx: &xlarge_platform::context::Ctx,
    partner: &str,
    note: Option<String>,
    lines: Vec<PricedLine>,
) -> Result<SentQuote> {
    let id = draft_quote(ctx, partner, note).await?;
    for line in lines {
        let description = line
            .description
            .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
        let vat_code = line
            .vat_code
            .ok_or_else(|| AppError::new("field.required").on_field("vat"))?;
        crate::actions::add_line(
            ctx,
            crate::model::NewLine {
                id: id.clone(),
                version: None,
                panel: None,
                product: line.product,
                variant: None,
                description: Some(description),
                qty: line.qty,
                unit: None,
                unit_price: Some(line.unit_price),
                discount: None,
                vat_code: Some(vat_code),
            },
        )
        .await?;
    }
    let drafted = crate::actions::get(ctx.handle(), &id).await?;
    let sent = crate::actions::send(
        ctx,
        crate::model::At {
            id,
            version: drafted.row.version,
        },
    )
    .await?;
    Ok(sent_of(sent))
}

/// The quote as it stands now.
pub async fn quote_sent(handle: &Handle, id: &str) -> Result<SentQuote> {
    Ok(sent_of(crate::actions::get(handle, id).await?))
}

/// What a payment needs of a quote (spec 185): its currency, how many places
/// that currency writes, and the gross a pay link would ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteToPay {
    pub id: String,
    pub currency: String,
    pub places: i64,
    pub gross: Decimal,
}

/// The quote a pay link would collect.
pub async fn quote_to_pay(handle: &Handle, id: &str) -> Result<QuoteToPay> {
    let quote = crate::actions::get(handle, id).await?;
    Ok(QuoteToPay {
        id: quote.row.id,
        currency: quote.row.currency,
        places: quote.places,
        gross: quote.gross,
    })
}

/// The customer said yes. A quote already accepted is returned as it is,
/// except that a pending down payment is resumed with the same intent.
pub async fn accept_sent(ctx: &xlarge_platform::context::Ctx, id: &str) -> Result<SentQuote> {
    let quote = crate::actions::get(ctx.handle(), id).await?;
    if quote.row.state == "accepted" && !quote.payment_pending {
        return Ok(sent_of(quote));
    }
    let accepted = crate::actions::accept(
        ctx,
        crate::model::At {
            id: quote.row.id,
            version: quote.row.version,
        },
    )
    .await?;
    Ok(sent_of(accepted))
}

/// What a ready text may say of a quote (spec 122): its number, its customer
/// and the day it is good until, each by its placeholder's name.
pub async fn quote_words(
    handle: &Handle,
    id: &str,
) -> Result<Option<std::collections::BTreeMap<String, String>>> {
    let Ok(quote) = crate::actions::get(handle, id).await else {
        return Ok(None);
    };
    let mut words = std::collections::BTreeMap::new();
    words.insert("quote.code".to_string(), quote.row.code.clone());
    words.insert("quote.partner".to_string(), quote.row.partner_name.clone());
    if let Some(until) = quote.row.valid_until {
        words.insert("quote.valid_until".to_string(), until);
    }
    Ok(Some(words))
}

/// What a ready text may say of a sales order (spec 122): its number and its
/// customer.
pub async fn order_words(
    handle: &Handle,
    id: &str,
) -> Result<Option<std::collections::BTreeMap<String, String>>> {
    let Ok(order) = crate::orders::get(handle, id).await else {
        return Ok(None);
    };
    let mut words = std::collections::BTreeMap::new();
    words.insert("order.code".to_string(), order.row.code.clone());
    words.insert("order.partner".to_string(), order.row.partner_name.clone());
    Ok(Some(words))
}

/// Whether `user` sold `item` on an order that is not cancelled. Sold means
/// the salesperson, or the person who wrote the order where none is named.
/// The item is a line's words, or that line's product code or name. A quote
/// is not a sale. An empty item matches nothing.
pub async fn named_on_item(handle: &Handle, user: &str, item: &str) -> Result<bool> {
    let item = item.trim();
    let user = user.trim();
    if item.is_empty() || user.is_empty() {
        return Ok(false);
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM sales_order_line
             WHERE sales_order.state != 'cancelled'
               AND {THROUGH_ORDER}
               AND (
                 sales_order.salesperson = type::record('app_user', $user)
                 OR (
                   sales_order.salesperson = NONE
                   AND sales_order.created_by = type::record('app_user', $user)
                 )
               )
               AND (
                 fn::fold_key(description) = fn::fold_key($item)
                 OR (
                   product != NONE
                   AND (
                     fn::fold_key(product.sku) = fn::fold_key($item)
                     OR fn::fold_key(product.name) = fn::fold_key($item)
                   )
                 )
               )
             LIMIT 1"
        ))
        .bind(("user", user.to_string()))
        .bind(("item", item.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// What a sales order is worth before tax (spec 123: a campaign's return).
pub async fn order_net(handle: &Handle, id: &str) -> Result<Option<Decimal>> {
    Ok(crate::orders::get(handle, id)
        .await
        .ok()
        .map(|order| order.net))
}

/// What a quote or an order comes to, for a loyalty code presented on it
/// (spec 178, A54). `None` when the document does not exist or the kind is
/// not ours.
pub async fn document_gross(handle: &Handle, kind: &str, id: &str) -> Result<Option<Decimal>> {
    match kind {
        "quote" => Ok(crate::actions::get(handle, id).await.ok().map(|q| q.gross)),
        "order" => Ok(crate::orders::get(handle, id).await.ok().map(|o| o.gross)),
        _ => Ok(None),
    }
}

/// How many minor units a quote's or an order's currency declares: the places
/// a loyalty amount is converted at before points or a discount are computed
/// (spec 200). `None` when the document does not exist or the kind is not ours.
pub async fn document_places(handle: &Handle, kind: &str, id: &str) -> Result<Option<u32>> {
    match kind {
        "quote" => {
            let quote = crate::actions::get(handle, id).await?;
            Ok(Some(u32::try_from(quote.places).unwrap_or(2)))
        }
        "order" => {
            let order = crate::orders::get(handle, id).await?;
            Ok(Some(u32::try_from(order.places).unwrap_or(2)))
        }
        _ => Ok(None),
    }
}

/// The company whose loyalty balance may be used on this document (spec 199).
pub async fn document_company(handle: &Handle, kind: &str, id: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = match kind {
        "quote" => {
            handle
                .company_read()
                .conn()
                .query(format!(
                    "SELECT VALUE record::id(company ?? type::record('company', 'the'))
                     FROM type::record('quote', $id) WHERE {READ_IN}"
                ))
                .bind(("id", id.to_string()))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies))
                .await
        }
        "order" => {
            handle
                .company_read()
                .conn()
                .query(format!(
                    "SELECT VALUE record::id(company ?? type::record('company', 'the'))
                     FROM type::record('sales_order', $id) WHERE {READ_IN}"
                ))
                .bind(("id", id.to_string()))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies))
                .await
        }
        _ => return Ok(None),
    }
    .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The write that adds a loyalty discount to a draft quote or order, for the
/// caller to run in the same transaction that spends the code (spec 178, A54).
/// `$document` is the id and `$amount` the minor currency units. `None` when the kind is not
/// a quote or an order.
pub fn loyalty_discount_statement(kind: &str) -> Option<&'static str> {
    crate::actions::loyalty_discount_statement(kind)
}
