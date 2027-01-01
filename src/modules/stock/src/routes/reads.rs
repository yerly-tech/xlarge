//! The pickings and procurements as they are stored, and reading them.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::WAREHOUSE_AND;

/// A transfer a route opened, or the backorder of one.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Picking {
    pub id: String,
    pub code: String,
    pub origin: String,
    pub sequence: i64,
    pub operation: String,
    pub source: String,
    pub destination: String,
    pub state: String,
    pub backorder_of: Option<String>,
    pub warehouse: Option<String>,
}

/// One line of a picking.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PickingLine {
    pub id: String,
    pub product: String,
    pub qty: Decimal,
    pub done: Decimal,
    #[serde(skip)]
    pub(super) unit: Option<String>,
    #[serde(skip)]
    pub(super) category: Option<String>,
}

/// A purchase, a manufacturing order, or a move, asked for and not yet done.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Procurement {
    pub id: String,
    pub product: String,
    pub sku: String,
    pub product_name: String,
    pub qty: Decimal,
    pub kind: String,
    pub origin: String,
    #[serde(default)]
    pub origin_code: String,
    pub state: String,
    pub open: bool,
}

const PICKING_FIELDS: &str = "record::id(id) AS id, code, origin, sequence, operation, source, \
     destination, state, \
     IF backorder_of = NONE THEN NONE ELSE record::id(backorder_of) END AS backorder_of, \
     IF warehouse = NONE THEN NONE ELSE record::id(warehouse) END AS warehouse";

const LINE_FIELDS: &str = "record::id(id) AS id, record::id(product) AS product, qty, done, \
    IF product.unit = NONE THEN NONE ELSE record::id(product.unit) END AS unit, \
    IF product.category = NONE THEN NONE ELSE record::id(product.category) END AS category";

const PROCUREMENT_FIELDS: &str = "record::id(id) AS id, record::id(product) AS product, \
     product.sku AS sku, product.name AS product_name, qty, kind, origin, \
     '' AS origin_code, state, (state = 'open') AS open";

/// The pickings opened for one origin, in the order of their chain.
pub async fn pickings_of(handle: &Handle, origin: &str) -> Result<Vec<Picking>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PICKING_FIELDS} FROM stock_picking
             WHERE origin = $origin{READ_AND} ORDER BY sequence, code"
        ))
        .bind(("origin", origin.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The lines of one picking.
pub async fn lines_of(handle: &Handle, picking: &str) -> Result<Vec<PickingLine>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM stock_picking_line
             WHERE picking IN (SELECT VALUE id FROM type::record('stock_picking', $id) WHERE {READ_IN})
             ORDER BY id"
        ))
        .bind(("id", picking.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The requests a demand opened. A request belongs to its warehouse's company
/// (spec 189), here and in the two reads below.
pub async fn procurements_of(handle: &Handle, origin: &str) -> Result<Vec<Procurement>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROCUREMENT_FIELDS} FROM stock_procurement
             WHERE origin = $origin{WAREHOUSE_AND} ORDER BY kind"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("origin", origin.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Every procurement, newest first, or only those in one state.
pub async fn procurements(handle: &Handle, state: Option<&str>) -> Result<Vec<Procurement>> {
    let state = state.map(str::trim).filter(|state| !state.is_empty());
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROCUREMENT_FIELDS} FROM stock_procurement
             WHERE (($state ?? NONE) = NONE OR state = $state){WAREHOUSE_AND} ORDER BY state, id DESC"
        ))
        .bind(("state", state.map(str::to_string)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<Procurement> = response.take(0).map_err(AppError::from)?;
    for row in &mut rows {
        row.origin_code = origin_code(handle, &row.origin).await?;
    }
    Ok(rows)
}

/// The code of the order a request came from, when it is one of sales'.
async fn origin_code(handle: &Handle, origin: &str) -> Result<String> {
    let origin = origin.trim();
    if origin.is_empty() {
        return Ok(String::new());
    }
    Ok(
        xlarge_module_sales::published::order_to_deliver(handle, origin)
            .await?
            .map(|order| order.code)
            .unwrap_or_default(),
    )
}

/// One procurement, by its id.
pub async fn procurement_of(handle: &Handle, id: &str) -> Result<Procurement> {
    let id = id.trim();
    if id.is_empty() {
        return Err(AppError::not_found("stock.no_such_procurement"));
    }
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {PROCUREMENT_FIELDS} FROM type::record('stock_procurement', $id)
             WHERE true{WAREHOUSE_AND}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<Procurement> = found.take(0).map_err(AppError::from)?;
    let mut one = one.ok_or_else(|| AppError::not_found("stock.no_such_procurement"))?;
    one.origin_code = origin_code(handle, &one.origin).await?;
    Ok(one)
}

pub(super) async fn picking_by_id(handle: &Handle, id: &str) -> Result<Picking> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PICKING_FIELDS} FROM type::record('stock_picking', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Picking> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("stock.no_such_picking").on_field("id"))
}

pub(super) async fn picking_by_code(handle: &Handle, code: &str) -> Result<Picking> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {PICKING_FIELDS} FROM stock_picking WHERE code = $code{READ_AND} LIMIT 1"
        ))
        .bind(("code", code.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Picking> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("stock.no_such_picking").on_field("id"))
}
