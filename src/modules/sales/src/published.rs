//! What another module may read of a sales order, without reading its table
//! (contract rule 10): stock reserves and ships against an order's lines
//! (spec 015). An inspection body asks whether a person sold an item
//! (spec 158). The cost port lives here too (ADR 0050): sales owns the
//! question, and the crate that holds the cost implements it. So does the
//! delivery price a carrier's rule puts on a draft order (spec 178, A35).

mod drafts;
mod invoicing;
mod quotes;

pub use crate::actions::places_of;
pub use crate::cost::{UnitCost, ask, cost_of_qty, kurus_of};
pub use crate::delivery_fee::{DeliveryFee, DeliveryPrice};
pub use crate::levels::{LevelGroup, NamedPartner, groups_html, partner_groups};
pub use crate::orders::{settle_prepayment_checked, settle_priced_prepayment};
pub use crate::prepay::{
    Head as OrderPrepay, checked, minor_of, money_of, prepaid_minor, quote_instructions,
    refresh_advance, split_gross,
};
/// What a company set for a person and a month, and that month weighed
/// against it.
pub use crate::targets::{Against, CompanyTarget, against};
/// What a line comes to, as sales works it out, for a module that charges the
/// same lines (spec 020): net and VAT, each rounded half up to `places`.
pub use crate::totals::line_amounts;
/// What a line's net and VAT are after a loyalty discount is taken off its
/// gross, in proportion to the line's own net and VAT (spec 200).
pub use crate::totals::loyalty_reduction;

pub use drafts::{
    DraftLine, DraftOrder, PricedLine, add_priced_line, cancel_draft, draft_order,
    draft_order_with_id, lines_added, priced_lines,
};
pub use invoicing::{
    LineToInvoice, OrderToInvoice, advances_for_review, order_prepay, order_to_invoice,
    prepayments_due, prepayments_received, settle_prepayment,
};
pub use quotes::{
    QuoteForCustomer, QuoteToPay, SentQuote, accept_sent, company_of_quote, decide_for_customer,
    draft_quote, draft_quote_as, draft_quote_by_key, include_for_customer, quote_for_customer,
    quote_id, quote_sent, quote_to_pay, quote_words, quotes_for_customer, send_quote,
};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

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

/// The read that says, inside a caller's own transaction, whether the order
/// `$order` is still confirmed: `$order_confirmed`, true or false. A module
/// that writes for an order puts it first, so an order cancelled since it was
/// read by [`order_to_deliver`] is seen in the write itself. The caller binds
/// `xl_open` and `xl_companies`, as for that read.
pub fn order_confirmed_statement() -> String {
    format!(
        "LET $order_confirmed = array::len(
             SELECT VALUE id FROM type::record('sales_order', $order)
             WHERE state = 'confirmed' AND {READ_IN}
         ) = 1;"
    )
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

/// The targets set for a month (`YYYY-MM`) in the companies this request
/// reads, one per person and company, by the address they sign in with: what invoice weighs a salesperson's invoiced month
/// against (spec 026).
pub async fn targets_of_month(handle: &Handle, month: &str) -> Result<Vec<CompanyTarget>> {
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

/// What a product sells for over a counter (spec 088): its list price before
/// VAT in the workspace's own currency and the VAT rate's code, each where one
/// is set.
pub async fn list_price(
    handle: &Handle,
    product: &str,
) -> Result<(Option<rust_decimal::Decimal>, Option<String>)> {
    crate::actions::listed_price(handle, product).await
}

/// Products with the VAT code an order line needs, and whether they
/// also have a list price. A carrier rule can supply the price instead.
pub async fn shipping_products(
    handle: &Handle,
    products: Vec<String>,
) -> Result<std::collections::BTreeMap<String, bool>> {
    #[derive(SurrealValue)]
    struct Entry {
        product: String,
        price: Option<Decimal>,
        vat: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "LET $records = $keys.map(|$key| type::record('list_price', $key));
             SELECT record::id(product) AS product, price, vat FROM list_price
             WHERE id IN $records",
        )
        .bind((
            "keys",
            products
                .iter()
                .map(|id| crate::actions::price_key(false, id))
                .collect::<Vec<_>>(),
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let entries: Vec<Entry> = response.take(1).map_err(AppError::from)?;
    Ok(entries
        .into_iter()
        .filter_map(|entry| {
            crate::orders::required_vat(entry.vat)
                .ok()
                .map(|_| (entry.product, entry.price.is_some()))
        })
        .collect())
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

/// What a ready text may say of a sales order (spec 122): its number and its
/// customer.
pub async fn order_words(
    handle: &Handle,
    id: &str,
) -> Result<Option<std::collections::BTreeMap<String, String>>> {
    let Ok(order) = crate::orders::priced(handle, id).await else {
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
             ORDER BY id LIMIT 1"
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
    Ok(crate::orders::priced(handle, id)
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
        "order" => Ok(crate::orders::priced(handle, id)
            .await
            .ok()
            .map(|o| o.gross)),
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
            let order = crate::orders::priced(handle, id).await?;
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

pub use crate::prepay::{require_active_order, require_waiting_order};
