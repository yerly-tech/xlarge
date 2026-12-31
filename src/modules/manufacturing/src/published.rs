//! What another module may ask of this one, without reading its tables
//! (contract rule 10): a bill, as much of it as subcontracting makes goods
//! by (spec 117), and whether an account is named on an order for an item
//! (spec 158).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{self, Cursor, Listing, Page, SortKey, Source};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct PartRef {
    pub sku: String,
    pub qty: Decimal,
}

/// A bill: what it makes, how many a run yields, and its components.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct BillRef {
    pub id: String,
    pub sku: String,
    pub name: String,
    pub yields: Decimal,
    pub active: bool,
    pub parts: Vec<PartRef>,
}

/// The bill with this id.
pub async fn bill(handle: &Handle, id: &str) -> Result<Option<BillRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, product.sku AS sku, product.name AS name, yields, active,
                    parts.map(|$p| {{ sku: $p.sku, qty: $p.qty }}) AS parts
                 FROM type::record('mfg_bill', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<BillRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

const BILL_FIELDS: &str = "record::id(id) AS id, product.sku AS sku, name, yields, active,
    parts.map(|$p| { sku: $p.sku, qty: $p.qty }) AS parts";

/// Search all active bills before cutting the requested page.
pub async fn active_bills_page(handle: &Handle, page: Page) -> Result<Listing<BillRef>> {
    let mut filter = vec![READ_IN, "active = true"];
    if page.searched().is_some() {
        filter.push("(fn::fold_key(name) CONTAINS fn::fold_key($query) OR fn::fold_key(product.sku) CONTAINS fn::fold_key($query))");
    }
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    // Even a one-row picker needs a cursor. The palette shortcut drops it
    // for small searches, so keep the search in the filter and binds alone.
    page::read_editor(
        handle,
        Source {
            table: "mfg_bill",
            fields: BILL_FIELDS,
            order_by: "name",
            sort_key: SortKey::Text,
            newest_first: false,
            filter: &filter,
        },
        &Page {
            query: None,
            ..page
        },
        binds,
        |bill: &BillRef| Cursor::at(bill.name.clone(), bill.id.clone()),
    )
    .await
}

/// The active bills that make one product, by the product's id, however
/// many bills the workspace holds: the index on the product finds them.
pub async fn active_bills_of(handle: &Handle, product: &str) -> Result<Vec<BillRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {BILL_FIELDS}
                 FROM mfg_bill
                 WHERE product = type::record('product', $product) AND active = true {READ_AND}
                 ORDER BY name, id"
        ))
        .bind(("product", product.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Whether `user` is named on a manufacturing order that is not cancelled
/// and that makes `item`. Named means the operator who completed it, or the
/// account that started a step. The item is the order's code or the
/// product's name, not the note. An empty item matches nothing. A draft
/// names nobody.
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
            "SELECT VALUE record::id(id) FROM mfg_order
             WHERE state != 'cancelled'
               AND (
                 operator = type::record('app_user', $user)
                 OR $user IN copied_steps.*.by
               )
               AND (
                 fn::fold_key(sku) = fn::fold_key($item)
                 OR fn::fold_key(product.name) = fn::fold_key($item)
               ) {READ_AND}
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

/// What one hour of a person's time costs on a day, in whole kurus (hundredths of a lira).
///
/// Read from the staff card's hand-entered rate. None when no rate is in
/// force. This is not the work centre's rate, and completing an order does
/// not add it to the conversion cost: that sum was not decided (spec 178).
pub async fn person_hour_cost(ctx: &Ctx, employee: &str, on: &str) -> Result<Option<i64>> {
    if !ctx.workspace_keeps_records("employees").await? {
        return Ok(None);
    }
    xlarge_module_employees::published::hour_cost(ctx.handle(), employee, on).await
}
