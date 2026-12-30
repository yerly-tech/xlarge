//! Reading orders: one, a page of them, and the orders of a quote.

use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};

use crate::actions::places_of;
use crate::model::{Filter, LineRow, QuoteRef};

use super::model::{LINE_FIELDS, ORDER_FIELDS, Order, OrderRow, OrderSummary};

pub(super) async fn row(handle: &Handle, id: &str) -> Result<OrderRow> {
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
            "LET $records = $orders.map(|$id| type::record('sales_order', $id));
             SELECT {LINE_FIELDS} FROM sales_order_line
             WHERE sales_order IN $records
             ORDER BY sales_order, position"
        ))
        .bind(("orders", ids.to_vec()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let found: Vec<LineRow> = response.take(1).map_err(AppError::from)?;
    crate::actions::named_variants(handle, found).await
}

/// An order, its lines and what they come to.
pub async fn get(ctx: &Ctx, id: &str) -> Result<Order> {
    let mut order = priced(ctx.handle(), id).await?;
    crate::billing::apply(ctx, &mut order.lines).await?;
    Ok(order)
}

/// Price and identity lookups do not ask how much can be invoiced.
pub(crate) async fn priced(handle: &Handle, id: &str) -> Result<Order> {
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
    let lines = worked.lines;
    Ok(Order {
        draft: row.state == "draft",
        confirmable: super::write::a_draft(&row).is_ok() && super::state::has_lines(&lines).is_ok(),
        cancellable: super::state::may_cancel(&row).is_ok(),
        instructions: None,
        awaiting_payment: row.state == "draft" && row.prepayment_state.as_deref() == Some("due"),
        cancelled_awaiting_payment: row.state == "cancelled"
            && row.prepayment_state.as_deref() == Some("due"),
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
