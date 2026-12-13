//! Sales orders (spec 015): what a customer asked to be delivered.
//!
//! An order has the lines a quote has, kept the same way — what each was
//! priced with and nothing worked out from it — so its totals are worked out by
//! the same arithmetic (`totals::work_out`). It is written by hand or from an
//! accepted quote, once per quote, numbered from its own gapless yearly series,
//! and moves from draft to confirmed, or is cancelled, by the database's own
//! state machine. What is reserved and shipped against it is stock's.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::{event, ids, series};

use crate::actions::{
    a_discount, a_price, a_quantity, base_of, currency_named, customer_named, item_named, moved,
    out, places_of, tidy, vat_named,
};
use crate::model::{At, ById, Filter, Line, LineChange, LineRow, NewLine, QuoteRef, VatShare};

/// The order number series: SIP-2026-0001, counted again each year.
pub const SERIES: &str = "sales.order";

const ORDER_FIELDS: &str = "record::id(id) AS id, code, \
     record::id(partner) AS partner, partner.name AS partner_name, currency, \
     IF quote = NONE THEN NONE ELSE record::id(quote) END AS quote, \
     IF quote = NONE THEN NONE ELSE quote.code END AS quote_code, \
     note, loyalty_discount ?? 0 AS loyalty_discount, prepayment_percent, prepayment_state, state, confirmed_on, cancelled_on, \
     IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson, \
     IF subscription = NONE THEN NONE ELSE record::id(subscription) END AS subscription, \
     IF subscription = NONE THEN NONE ELSE subscription.code END AS subscription_code, \
     period_on, version";

/// A quote line's projection, with the order where the quote was: the same
/// `LineRow`, so an order's lines are worked out by the quote's arithmetic.
const LINE_FIELDS: &str = "record::id(id) AS id, record::id(sales_order) AS quote, position, \
     IF panel != NONE THEN 'panel' ELSE IF product != NONE THEN 'product' ELSE 'text' END \
         AS kind, \
     IF panel != NONE THEN panel.code ELSE IF product != NONE THEN product.sku ELSE NONE END \
         AS item, \
     IF panel != NONE THEN panel.code ELSE NONE END AS panel, \
     IF product != NONE THEN product.sku ELSE NONE END AS product, \
     IF product != NONE THEN record::id(product) ELSE NONE END AS product_id, \
     IF variant != NONE THEN record::id(variant) ELSE NONE END AS variant, \
     description, qty, unit, unit_price, discount, vat_code, vat_rate, version, \
     dropship ?? false AS dropship, \
     false AS optional, true AS included, \
     IF product = NONE THEN 'ordered' ELSE product.invoice_policy ?? 'ordered' END \
         AS invoice_policy";

/// An order as it is stored.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderRow {
    pub id: String,
    /// `SIP-2026-0001`.
    pub code: String,
    pub partner: String,
    pub partner_name: String,
    pub currency: String,
    /// The accepted quote it was written from, if it was.
    pub quote: Option<String>,
    pub quote_code: Option<String>,
    pub note: Option<String>,
    /// What a loyalty code took off, in whole minor units (spec 178, A54; spec 200).
    pub loyalty_discount: i64,
    /// Copied from the quote. A hand-written order has none (spec 191).
    #[serde(default)]
    pub prepayment_percent: Option<i64>,
    /// `due` until the prepayment is paid, then `paid`. None when no percent.
    #[serde(default)]
    pub prepayment_state: Option<String>,
    /// `draft`, `confirmed` or `cancelled`.
    pub state: String,
    pub confirmed_on: Option<String>,
    pub cancelled_on: Option<String>,
    /// Who sold it, by e-mail (spec 018).
    pub salesperson: Option<String>,
    /// The subscription that wrote it, and the period it is for.
    pub subscription: Option<String>,
    pub subscription_code: Option<String>,
    pub period_on: Option<String>,
    pub version: i64,
}

/// An order, its lines and what they come to.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[serde(flatten)]
    pub row: OrderRow,
    pub lines: Vec<Line>,
    pub net: Decimal,
    pub vat: Decimal,
    pub gross: Decimal,
    pub vat_by_rate: Vec<VatShare>,
    pub places: i64,
    pub draft: bool,
    pub confirmed: bool,
    pub cancelled: bool,
    /// Whether the quote it came from can be opened from it: a list, so a
    /// screen draws a link for each and nothing for none.
    pub from_quote: Vec<QuoteRef>,
}

/// One row of the orders list.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderSummary {
    pub id: String,
    pub code: String,
    pub partner_name: String,
    pub state: String,
    pub currency: String,
    pub lines: usize,
    pub gross: Decimal,
    pub version: i64,
}

/// One line of an order, what it comes to, and the order it is on.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderLineView {
    #[serde(flatten)]
    pub line: Line,
    pub order_code: String,
    pub order_ref: Vec<QuoteRef>,
    pub draft: bool,
    /// Confirmed, and not yet the end of the order: a new line and its VAT
    /// can still change (spec 178, A40).
    pub confirmed: bool,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewOrder {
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
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub partner: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    /// Who sold it, by e-mail (spec 018).
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub salesperson: Option<String>,
}

async fn row(handle: &Handle, id: &str) -> Result<OrderRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {ORDER_FIELDS} FROM type::record('sales_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<OrderRow> = response.take(0).map_err(AppError::from)?;
    let mut found = found.ok_or_else(|| AppError::not_found("sales.order_not_found"))?;
    if let Some(person) = found.salesperson.clone() {
        found.salesperson = Some(crate::wall::address(handle, &person).await);
    }
    Ok(found)
}

pub(crate) async fn lines_of(handle: &Handle, ids: &[String]) -> Result<Vec<LineRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM sales_order_line
             WHERE sales_order IN $orders.map(|$id| type::record('sales_order', $id))
             ORDER BY sales_order, position"
        ))
        .bind(("orders", ids.to_vec()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<LineRow> = response.take(0).map_err(AppError::from)?;
    crate::actions::named_variants(handle, found).await
}

/// An order, its lines and what they come to.
pub async fn get(handle: &Handle, id: &str) -> Result<Order> {
    let row = row(handle, id).await?;
    let places = places_of(handle, &row.currency).await?;
    let worked = crate::totals::work_out_with_discount(
        lines_of(handle, std::slice::from_ref(&row.id)).await?,
        places,
        row.loyalty_discount,
    )?;
    let from_quote = match (&row.quote, &row.quote_code) {
        (Some(id), Some(code)) => vec![QuoteRef {
            id: id.clone(),
            label: code.clone(),
        }],
        _ => Vec::new(),
    };
    let mut lines = worked.lines;
    crate::billing::apply(handle, &mut lines).await?;
    Ok(Order {
        draft: row.state == "draft",
        confirmed: row.state == "confirmed",
        cancelled: row.state == "cancelled",
        row,
        lines,
        net: worked.net,
        vat: worked.vat,
        gross: worked.gross,
        vat_by_rate: worked.vat_by_rate,
        places: i64::from(places),
        from_quote,
    })
}

/// A page of orders, newest first, each with what it comes to.
pub async fn list(handle: &Handle, page: Page, filter: Filter) -> Result<Listing<OrderSummary>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(state) = filter
        .state
        .filter(|state| !state.trim().is_empty() && state != "all")
    {
        conditions.push("state = $state");
        binds.push(("state", serde_json::Value::String(state)));
    }
    if let Some(partner) = filter.partner.filter(|partner| !partner.trim().is_empty()) {
        conditions.push("partner = type::record('partner', $partner)");
        binds.push(("partner", serde_json::Value::String(partner)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query))",
        );
    }
    company::extend_binds(handle, &mut binds);
    conditions.push(READ_IN);
    let listing = xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "sales_order",
            fields: ORDER_FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &OrderRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let ids: Vec<String> = listing.rows.iter().map(|row| row.id.clone()).collect();
    let lines = lines_of(handle, &ids).await?;
    let mut rows = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        let places = places_of(handle, &row.currency).await?;
        let own: Vec<LineRow> = lines
            .iter()
            .filter(|line| line.quote == row.id)
            .cloned()
            .collect();
        let count = own.len();
        let worked = crate::totals::work_out_with_discount(own, places, row.loyalty_discount)?;
        rows.push(OrderSummary {
            id: row.id,
            code: row.code,
            partner_name: row.partner_name,
            state: row.state,
            currency: row.currency,
            lines: count,
            gross: worked.gross,
            version: row.version,
        });
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

/// The series, made the first time an order is written: a workspace sown
/// before orders existed has the quotes' series and not this one.
/// The series this company numbers orders from. The first company keeps the
/// key already printed. Another company counts from one, on its own key.
pub(crate) async fn the_series(handle: &Handle, company: &str) -> Result<String> {
    let key = company::series_key(SERIES, company);
    series::ensure(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: "SIP-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    Ok(key)
}

/// A new draft order for a customer, numbered in the transaction that writes
/// it, so a refused one takes its number back.
pub async fn create(ctx: &Ctx, input: NewOrder) -> Result<Order> {
    create_with_id(ctx, input, ids::new_id()).await
}

pub(crate) async fn create_with_id(ctx: &Ctx, input: NewOrder, id: String) -> Result<Order> {
    let handle = ctx.handle();
    let partner = customer_named(handle, &input.partner).await?;
    let base = base_of(ctx).await?;
    let currency = currency_named(handle, input.currency.as_deref(), &base).await?;
    let company = company::write_company(handle, None)?;
    let key = the_series(handle, &company).await?;
    let period = series::period_now(handle, &key, ctx.timezone()).await?;
    let take = series::taking(&key, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('sales_order', $id) SET
                 company = type::record('company', $company),
                 code = $code,
                 partner = type::record('partner', $partner),
                 currency = $currency, note = $note ?? NONE,
                 salesperson = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);"
        ))
        .bind("id", id.clone())
        .bind("company", company)
        .bind("partner", partner)
        .bind("currency", currency)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get(handle, &id).await
}

/// An order written from an accepted quote: its customer, currency, note and
/// lines, once per quote. A second order from the same quote is refused, in
/// the transaction that would write it, so two people pressing at once make
/// one.
pub async fn from_quote(ctx: &Ctx, quote: ById) -> Result<Order> {
    write_from_quote(ctx, &quote.id, &ctx.principal().user).await
}

/// An order written from an accepted quote, sold by `by`.
pub(crate) async fn write_from_quote(ctx: &Ctx, quote_id: &str, by: &str) -> Result<Order> {
    let handle = ctx.handle();
    let accepted = crate::actions::get(handle, quote_id).await?;
    if accepted.row.state != "accepted" {
        return Err(AppError::new("sales.quote_not_accepted")
            .with("state", format!("sales.quote_state.{}", accepted.row.state))
            .on_field("state"));
    }
    let company = crate::wall::quote_company(handle, quote_id).await?;
    let company = company::write_company(handle, Some(&company))?;
    let key = the_series(handle, &company).await?;
    let period = series::period_now(handle, &key, ctx.timezone()).await?;
    let take = series::taking(&key, &period, "code")?;
    let _one_at_a_time = series::hold(handle).await;
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $quote = type::record('quote', $from);
             IF count(SELECT id FROM sales_order WHERE quote = $quote AND {READ_IN}) > 0 {{
                 THROW '{{\"code\":\"sales.quote_has_an_order\"}}'
             }};
             {take}
             CREATE type::record('sales_order', $id) SET
                 company = type::record('company', $company),
                 code = $code, quote = $quote, partner = $quote.partner,
                 currency = $quote.currency, note = $quote.note,
                 prepayment_percent = $quote.prepayment_percent,
                 prepayment_state = IF $quote.prepayment_percent = NONE THEN NONE ELSE 'due' END,
                 salesperson = type::record('app_user', $by),
                 created_by = type::record('app_user', $by);
             LET $placed = (SELECT VALUE team FROM sales_team_on WHERE kind = 'quote' AND document = $from);
             IF array::len($placed) > 0 {{
                 UPSERT type::record('sales_team_on', ['order', $id]) SET
                     kind = 'order', document = $id, team = $placed[0];
             }};
             LET $added = SELECT VALUE record::id(line) FROM quote_line_choice WHERE quote = $quote;
             FOR $line IN (
                 SELECT * FROM quote_line
                 WHERE quote = $quote
                   AND ((optional ?? false) = false OR record::id(id) IN $added)
                 ORDER BY position
             ) {{
                 CREATE sales_order_line SET
                     sales_order = type::record('sales_order', $id), position = $line.position,
                     panel = $line.panel, product = $line.product, variant = $line.variant,
                     description = $line.description, qty = $line.qty, unit = $line.unit,
                     unit_price = $line.unit_price, discount = $line.discount,
                     vat_code = $line.vat_code, vat_rate = $line.vat_rate;
             }};
             IF count(SELECT id FROM sales_order_line WHERE sales_order = type::record('sales_order', $id)) = 0 {{
                 THROW '{{\"code\":\"sales.nothing_to_order\"}}'
             }};"
        ))
        .bind("company", company)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("from", quote_id.to_string())
        .bind("id", id.clone())
        .bind("by", by.to_string())
        .run()
        .await?;
    xlarge_platform::utm::copy(handle, "quote", quote_id, "order", &id).await?;
    get(handle, &id).await
}

/// The orders written from one quote, for its screen: none or one.
pub async fn of_quote(handle: &Handle, quote: &str) -> Result<Vec<QuoteRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, code AS label FROM sales_order
             WHERE quote = type::record('quote', $quote) AND {READ_IN}"
        ))
        .bind(("quote", quote.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(found
        .into_iter()
        .map(|row| QuoteRef {
            id: row["id"].as_str().unwrap_or_default().to_string(),
            label: row["label"].as_str().unwrap_or_default().to_string(),
        })
        .collect())
}

/// Refused unless the order is a draft, in words, before the database says
/// the same thing in its own.
fn a_draft(row: &OrderRow) -> Result<()> {
    if row.state == "draft" {
        Ok(())
    } else {
        Err(AppError::new("sales.order_not_draft")
            .with("state", format!("sales.order_state.{}", row.state))
            .on_field("state"))
    }
}

/// Change what was mentioned on a draft order, at the version read.
pub async fn update(ctx: &Ctx, change: OrderChange) -> Result<Order> {
    let handle = ctx.handle();
    let before = row(handle, &change.id).await?;
    a_draft(&before)?;
    let partner = match &change.partner {
        Some(partner) => Some(customer_named(handle, partner).await?),
        None => None,
    };
    let currency = match &change.currency {
        Some(currency) => Some(currency_named(handle, Some(currency), &base_of(ctx).await?).await?),
        None => None,
    };
    // A person who may sign in to this workspace, by the address they sign in
    // with.
    let salesperson = match change.salesperson.as_deref().map(str::trim) {
        Some(email) if !email.is_empty() => Some(
            xlarge_platform::identity::get_user(handle, email)
                .await
                .map_err(|_| {
                    AppError::not_found("sales.no_such_person")
                        .with("email", email)
                        .on_field("salesperson")
                })?
                .id,
        ),
        _ => None,
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "UPDATE type::record('sales_order', $id) SET
                 partner = IF $partner = NONE THEN partner ELSE type::record('partner', $partner) END,
                 currency = $currency ?? currency,
                 note = IF $set_note THEN $note ELSE note END,
                 salesperson = IF ($salesperson ?? NONE) = NONE THEN salesperson
                               ELSE type::record('app_user', $salesperson) END,
                 version = version + 1
             WHERE version = $version AND {READ_IN}
             RETURN VALUE record::id(id)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("salesperson", salesperson))
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("partner", partner))
        .bind(("currency", currency))
        .bind(("set_note", change.note.is_some()))
        .bind(("note", tidy(change.note.flatten())))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    get(handle, &change.id).await
}

/// A draft takes a line, and so does a confirmed order (spec 178, A40: a
/// re-invoiced expense). A cancelled order does not.
fn takes_a_line(row: &OrderRow) -> Result<()> {
    if row.state == "draft" || row.state == "confirmed" {
        Ok(())
    } else {
        Err(AppError::new("sales.order_not_draft")
            .with("state", format!("sales.order_state.{}", row.state))
            .on_field("state"))
    }
}

/// A line added to a draft or a confirmed order, filled in the way a quote's is.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<OrderLineView> {
    let handle = ctx.handle();
    let line_id = ids::new_id();
    let order = row(handle, &input.id).await?;
    takes_a_line(&order)?;
    let item = item_named(
        ctx,
        input.panel.as_deref(),
        input.product.as_deref(),
        input.variant.as_deref(),
    )
    .await?;
    a_quantity(input.qty, item.as_ref().is_some_and(|item| item.panel))?;
    let description = tidy(input.description)
        .or_else(|| {
            item.as_ref()
                .map(|item| format!("{} {}", item.code, item.name))
        })
        .ok_or_else(|| AppError::new("field.required").on_field("description"))?;
    let base = base_of(ctx).await?;
    let unit_price = crate::prices::unit_price(
        ctx,
        input.unit_price,
        &order.currency,
        &base,
        item.as_ref(),
        &order.partner,
        input.qty,
    )
    .await?;
    a_price(unit_price)?;
    let discount = input.discount.unwrap_or(Decimal::ZERO);
    a_discount(discount)?;
    let vat_code = tidy(input.vat_code)
        .or_else(|| item.as_ref().and_then(|item| item.vat.clone()))
        .ok_or_else(|| AppError::new("sales.vat_required").on_field("vat"))?;
    let vat = vat_named(handle, &vat_code).await?;
    let unit = tidy(input.unit).or_else(|| item.as_ref().and_then(|item| item.unit.clone()));
    let (panel, product, variant) = match &item {
        Some(item) if item.panel => (Some(item.id.clone()), None, None),
        Some(item) => (None, Some(item.id.clone()), item.variant.clone()),
        None => (None, None, None),
    };
    handle
        .conn()
        .query(
            // `math::max` of nothing is -Infinity, not NONE (measured on
            // surrealdb 3.3.0), so an empty order is asked about first.
            "LET $taken = SELECT VALUE position FROM sales_order_line
                 WHERE sales_order = type::record('sales_order', $order);
             LET $next = IF array::len($taken) = 0 THEN 1 ELSE math::max($taken) + 1 END;
             CREATE type::record('sales_order_line', $id) SET
                 sales_order = type::record('sales_order', $order), position = $next,
                 panel = IF $panel = NONE THEN NONE ELSE type::record('test_panel', $panel) END,
                 product = IF $product = NONE THEN NONE ELSE type::record('product', $product) END,
                 variant = IF $variant = NONE THEN NONE
                           ELSE type::record('product_variant', $variant) END,
                 description = $description, qty = $qty, unit = $unit,
                 unit_price = $unit_price, discount = $discount,
                 vat_code = $vat_code, vat_rate = $vat_rate;",
        )
        .bind(("id", line_id.clone()))
        .bind(("order", order.id.clone()))
        .bind(("panel", panel))
        .bind(("product", product))
        .bind(("variant", variant))
        .bind(("description", description))
        .bind(("qty", input.qty))
        .bind(("unit", unit))
        .bind(("unit_price", unit_price))
        .bind(("discount", discount))
        .bind(("vat_code", vat.code))
        .bind(("vat_rate", vat.rate))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    // A carrier's rule follows the goods, while the order is still a draft
    // (spec 178, A35). Unwired, the line keeps the price it was given.
    if order.state == "draft" {
        reprice_delivery(handle, &order.id).await?;
    }
    line(handle, &line_id).await
}

async fn line_row(handle: &Handle, id: &str) -> Result<LineRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM type::record('sales_order_line', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LineRow> = response.take(0).map_err(AppError::from)?;
    let found = found.ok_or_else(|| AppError::not_found("sales.line_not_found"))?;
    let mut lines = crate::actions::named_variants(handle, vec![found]).await?;
    Ok(lines.remove(0))
}

/// One line, what it comes to, and the order it is on.
pub async fn line(handle: &Handle, id: &str) -> Result<OrderLineView> {
    let row = line_row(handle, id).await?;
    let order = get(handle, &row.quote).await?;
    let line = order
        .lines
        .into_iter()
        .find(|line| line.row.id == row.id)
        .ok_or_else(|| AppError::not_found("sales.line_not_found"))?;
    Ok(OrderLineView {
        line,
        order_ref: vec![QuoteRef {
            id: order.row.id,
            label: order.row.code.clone(),
        }],
        order_code: order.row.code,
        draft: order.draft,
        confirmed: order.confirmed,
        cancelled: order.cancelled,
    })
}

/// An order as a screen reads it: each line's margin filled from the cost port.
async fn shown(ctx: &Ctx, mut order: Order) -> Result<Order> {
    crate::cost::fill(ctx, &order.row.currency, &mut order.lines).await?;
    Ok(order)
}

/// One line as its screen reads it. The cost is in the order's currency.
/// The line's `quote` field is the order's id: the projection aliases it so.
async fn shown_line(ctx: &Ctx, mut view: OrderLineView) -> Result<OrderLineView> {
    let currency = row(ctx.handle(), &view.line.row.quote).await?.currency;
    crate::cost::fill(ctx, &currency, std::slice::from_mut(&mut view.line)).await?;
    Ok(view)
}

/// An answer that leads the client to an order's own screen next.
fn leading_to(order: &Order) -> Result<serde_json::Value> {
    let mut answer = out(order)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:sales.order",
        "about": { "id": order.row.id },
    });
    Ok(answer)
}

/// Change what was mentioned on a line. A draft changes freely. A confirmed
/// order changes only the line's VAT (spec 178, A40). Anything else, and a
/// cancelled order, is refused.
pub async fn update_line(handle: &Handle, change: LineChange) -> Result<Order> {
    let before = line_row(handle, &change.id).await?;
    let order = row(handle, &before.quote).await?;
    let vat_only = change.vat_code.is_some()
        && change.description.is_none()
        && change.qty.is_none()
        && change.unit.is_none()
        && change.unit_price.is_none()
        && change.discount.is_none()
        && change.dropship.is_none();
    if !(order.state == "confirmed" && vat_only) {
        a_draft(&order)?;
    }
    if let Some(qty) = change.qty {
        a_quantity(qty, before.kind == "panel")?;
    }
    if let Some(price) = change.unit_price {
        a_price(price)?;
    }
    if let Some(discount) = change.discount {
        a_discount(discount)?;
    }
    let vat = match &change.vat_code {
        Some(code) => Some(vat_named(handle, code).await?),
        None => None,
    };
    let description = match change.description {
        Some(text) if text.trim().is_empty() => {
            return Err(AppError::new("field.required").on_field("description"));
        }
        other => other.map(|text| text.trim().to_string()),
    };
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('sales_order_line', $id) SET
                 description = $description ?? description,
                 qty = $qty ?? qty,
                 unit = IF $set_unit THEN $unit ELSE unit END,
                 unit_price = $unit_price ?? unit_price,
                 discount = $discount ?? discount,
                 vat_code = $vat_code ?? vat_code,
                 vat_rate = $vat_rate ?? vat_rate,
                 dropship = IF $set_dropship THEN $dropship ELSE dropship END,
                 version = version + 1
             WHERE version = $version
             RETURN VALUE record::id(id)",
        )
        .bind(("id", change.id.clone()))
        .bind(("version", change.version))
        .bind(("description", description))
        .bind(("qty", change.qty))
        .bind(("set_unit", change.unit.is_some()))
        .bind(("unit", tidy(change.unit.flatten())))
        .bind(("unit_price", change.unit_price))
        .bind(("discount", change.discount))
        .bind(("vat_code", vat.as_ref().map(|rate| rate.code.clone())))
        .bind(("vat_rate", vat.as_ref().map(|rate| rate.rate)))
        .bind(("set_dropship", change.dropship.is_some()))
        .bind(("dropship", change.dropship.unwrap_or(false)))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    if order.state == "draft" {
        reprice_delivery(handle, &before.quote).await?;
    }
    get(handle, &before.quote).await
}

/// Take a line off a draft order.
pub async fn remove_line(handle: &Handle, id: &str) -> Result<Order> {
    let before = line_row(handle, id).await?;
    a_draft(&row(handle, &before.quote).await?)?;
    handle
        .conn()
        .query("DELETE type::record('sales_order_line', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    reprice_delivery(handle, &before.quote).await?;
    get(handle, &before.quote).await
}

/// Move the delivery line to the carrier's rule, once, on the line already
/// there. A confirmed order is left alone: what was confirmed is what is
/// delivered. No wired rule, and no shipping line, writes nothing.
async fn reprice_delivery(handle: &Handle, order: &str) -> Result<()> {
    let Some(priced) = crate::delivery_fee::ask(handle, order).await? else {
        return Ok(());
    };
    let current = match line_row(handle, &priced.line).await {
        Ok(row) => row,
        Err(err) if err.code == "sales.line_not_found" => return Ok(()),
        Err(err) => return Err(err),
    };
    // Half up: a price a person reads, the same rule `kurus_of` uses. Equal
    // at the order's places means the line already says what the rule says,
    // so its version stays.
    let places = crate::actions::places_of(handle, &row(handle, order).await?.currency).await?;
    let current_price = xlarge_platform::money::Rounding::HalfUp.apply(current.unit_price, places);
    let next_price = xlarge_platform::money::Rounding::HalfUp.apply(priced.unit_price, places);
    if current_price == next_price {
        return Ok(());
    }
    handle
        .conn()
        .query(
            "UPDATE type::record('sales_order_line', $id) SET
                 unit_price = $price, version = version + 1",
        )
        .bind(("id", priced.line))
        .bind(("price", priced.unit_price))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Confirm a draft order that has lines: what it says is then what is
/// delivered, and stock reserves for it (stock's after-hook on this action).
/// An order whose prepayment is still due stays a draft.
pub async fn confirm(ctx: &Ctx, at: At) -> Result<Order> {
    confirm_inner(ctx, at, false).await
}

/// The payment engine settled the prepayment. Confirms the order and marks
/// the prepayment paid, without asking for the money again.
pub async fn settle_prepayment(ctx: &Ctx, id: &str) -> Result<Order> {
    let order = get(ctx.handle(), id).await?;
    if order.row.state == "confirmed" {
        return Ok(order);
    }
    confirm_inner(
        ctx,
        At {
            id: order.row.id,
            version: order.row.version,
        },
        true,
    )
    .await
}

async fn confirm_inner(ctx: &Ctx, at: At, settling: bool) -> Result<Order> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    a_draft(&before)?;
    if lines_of(handle, std::slice::from_ref(&before.id))
        .await?
        .is_empty()
    {
        return Err(AppError::new("sales.order_has_no_lines"));
    }
    if !settling && before.prepayment_state.as_deref() == Some("due") {
        if before.version != at.version {
            return Err(AppError::conflict("sales.stale").on_field("version"));
        }
        let order = get(handle, &at.id).await?;
        crate::prepay::ask(ctx, &order).await?;
        let again = get(handle, &at.id).await?;
        if again.row.state == "confirmed" {
            return Ok(again);
        }
        return Err(AppError::new("sales.prepayment_due").on_field("state"));
    }
    // What the customer's card earns is read before the order moves, in the
    // same shape the confirmed order will show, and published with the write
    // so loyalty learns of it after the fact (spec 178, A54).
    let before = get(handle, &at.id).await?;
    let payload = serde_json::json!({
        "order": before.row.id,
        "code": before.row.code,
        "partner": before.row.partner,
        "gross": before.gross.to_string(),
        "day": ctx.today().to_string(),
    });
    let outbox = event::statement();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('sales_order', $id)
                 SET state = 'confirmed', confirmed_on = $today,
                     prepayment_state = IF $paid THEN 'paid' ELSE prepayment_state END,
                     version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE record::id(id));
             IF array::len($moved) = 1 {{ {outbox} }};
             RETURN $moved;"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .bind("today", ctx.today().to_string())
        .bind("paid", settling)
        .bind("event_name", "sales.order_confirmed")
        .bind("event_payload", payload)
        .bind("script_depth", i64::from(event::script_depth()))
        .run()
        .await?;
    let changed: Vec<String> = response.answer()?;
    moved(&changed)?;
    get(handle, &at.id).await
}

/// Cancel a draft or confirmed order. Stock refuses it once anything has been
/// shipped (its guard on this action) and releases what it reserved after.
pub async fn cancel(ctx: &Ctx, at: At) -> Result<Order> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    if before.state == "cancelled" {
        return Err(AppError::new("sales.order_cannot_move")
            .with("from", "sales.order_state.cancelled")
            .with("to", "sales.order_state.cancelled")
            .on_field("state"));
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "UPDATE type::record('sales_order', $id)
             SET state = 'cancelled', cancelled_on = $today, version = version + 1
             WHERE version = $version AND {READ_IN}
             RETURN VALUE record::id(id)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", at.id.clone()))
        .bind(("version", at.version))
        .bind(("today", ctx.today().to_string()))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    get(handle, &at.id).await
}

/// The partner a YerlyBot open bound, and confirmed when the open did not
/// name another state. A posted partner id is not read: no token, no filter
/// (spec 150). The menu's list is about nothing and keeps the state it sent.
fn opened_orders(ctx: &Ctx, input: &serde_json::Value, mut filter: Filter) -> Filter {
    filter.partner = input
        .get("open")
        .and_then(serde_json::Value::as_str)
        .and_then(|token| {
            xlarge_platform::agents::open::bound(token, ctx.actor(), "sales.orders", "partner")
                .map(|(id, _)| id)
        });
    if filter.partner.is_some() {
        let state = filter.state.as_deref().map(str::trim).unwrap_or("");
        if state.is_empty() || state == "all" {
            filter.state = Some("confirmed".to_string());
        }
    }
    filter
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "sales.orders",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of sales orders, newest first, each with what it comes to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = xlarge_platform::wire::read(input.clone())?;
                    let filter: Filter = xlarge_platform::wire::read(input.clone())?;
                    out(list(ctx.handle(), page, opened_orders(&ctx, &input, filter)).await?)
                })
            },
        },
        ActionDef {
            name: "sales.order",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One sales order, its lines and its totals",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, get(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.order_line",
            permission: "sales.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One line of a sales order, what it comes to, and its order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    out(shown_line(&ctx, line(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.create_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Start a sales order for a customer, numbered from the workspace's series",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewOrder = xlarge_platform::wire::read(input)?;
                    leading_to(&shown(&ctx, create(&ctx, input).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.order_from_quote",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write the sales order for an accepted quote, its lines copied, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let quote: ById = xlarge_platform::wire::read(input)?;
                    leading_to(&shown(&ctx, from_quote(&ctx, quote).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a draft sales order's customer, currency or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: OrderChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&row(ctx.handle(), &change.id).await?);
                    out(shown(&ctx, update(&ctx, change).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.add_order_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a draft sales order: a test panel, a product or words",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLine = xlarge_platform::wire::read(input)?;
                    out(shown_line(&ctx, add_line(&ctx, input).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.update_order_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a line of a draft sales order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: LineChange = xlarge_platform::wire::read(input)?;
                    ctx.remember(&line_row(ctx.handle(), &change.id).await?);
                    out(shown(&ctx, update_line(ctx.handle(), change).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.remove_order_line",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a line off a draft sales order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = xlarge_platform::wire::read(input)?;
                    ctx.remember(&line_row(ctx.handle(), &at.id).await?);
                    leading_to(&shown(&ctx, remove_line(ctx.handle(), &at.id).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.confirm_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Confirm a draft sales order; stock reserves what its shelves have for it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, confirm(&ctx, at).await?).await?)
                })
            },
        },
        ActionDef {
            name: "sales.cancel_order",
            permission: "sales.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a sales order that has shipped nothing; its reservations go back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = xlarge_platform::wire::read(input)?;
                    out(shown(&ctx, cancel(&ctx, at).await?).await?)
                })
            },
        },
    ]
}
