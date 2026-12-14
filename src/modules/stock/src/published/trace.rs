use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// A batch as another module names it: its product's code and its own
/// (spec 093).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LotRef {
    pub sku: String,
    pub code: String,
}

/// A batch by its id, where it is one.
pub async fn lot_named(handle: &Handle, id: &str) -> Result<Option<LotRef>> {
    let mut response = handle
        .conn()
        .query("SELECT product.sku AS sku, code FROM type::record('stock_lot', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<LotRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// The batches used into production under one reference, a manufacturing
/// order's number: what a batch made by it was made from (spec 093).
pub async fn used_under(handle: &Handle, reference: &str) -> Result<Vec<LotRef>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT product.sku AS sku, lot.code AS code FROM stock_move
             WHERE reference = $reference AND location.kind = 'production' AND qty > 0dec
                 AND lot != NONE {READ_AND}
             ORDER BY sku, code",
        ))
        .bind(("reference", reference.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut found: Vec<LotRef> = response.take(0).map_err(AppError::from)?;
    found.dedup();
    Ok(found)
}

/// The references a batch was used into production under: the orders it
/// went into (spec 093).
pub async fn used_into(handle: &Handle, lot: &LotRef) -> Result<Vec<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE reference FROM stock_move
             WHERE product.sku = $sku AND lot.code = $code
                 AND location.kind = 'production' AND qty > 0dec AND reference != NONE {READ_AND}
             ORDER BY reference",
        ))
        .bind(("sku", lot.sku.clone()))
        .bind(("code", lot.code.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut found: Vec<String> = response.take(0).map_err(AppError::from)?;
    found.dedup();
    Ok(found)
}

/// The latest day a batch or serial of a product was delivered to a
/// customer, by delivery note (spec 094): where a repair's warranty runs
/// from.
pub async fn delivered_on(
    handle: &Handle,
    sku: &str,
    lot: &str,
    partner: &str,
) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE delivery.shipped_on FROM stock_delivery_line
             WHERE product.sku = $sku AND lot.code = $lot
                 AND record::id(delivery.sales_order.partner) = $partner
             ORDER BY delivery.shipped_on DESC LIMIT 1",
        )
        .bind(("sku", sku.to_string()))
        .bind(("lot", lot.to_string()))
        .bind(("partner", partner.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// What one of a product is worth on the shelves now, at the moving
/// average (spec 079), for an expected cost (spec 094).
pub async fn moving_average(handle: &Handle, sku: &str) -> Result<Option<Decimal>> {
    Ok(crate::actions::cost(handle, sku).await?.moving)
}

/// The products a batch or serial code is a batch of (spec 094): a repair
/// names a unit of one product only.
pub async fn products_of_lot(handle: &Handle, code: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE product.sku FROM stock_lot WHERE code_key = fn::fold_key($code)")
        .bind(("code", code.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One ledger line of a lot or a serial, and the document and customer it
/// belongs to (spec 178). A serial is a lot code: both live on `stock_lot`.
///
/// `direction` is `in` when the quantity entered the place and `out` when it
/// left. A move is two lines, so the report shows both the place it left and
/// the place it entered. The document is the move's reference. The customer
/// and the order are filled when that reference is a delivery note.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TraceLine {
    pub sku: String,
    pub code: String,
    pub direction: String,
    pub qty: Decimal,
    pub reason: String,
    pub location: String,
    pub kind: String,
    pub document: Option<String>,
    pub moved_on: Option<String>,
    pub customer: Option<String>,
    pub order: Option<String>,
}

/// The code a trace is asked for. A lot code or a serial, in any case.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TraceAsked {
    pub code: String,
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct TraceRow {
    sku: String,
    code: String,
    qty: Decimal,
    reason: String,
    location: String,
    kind: String,
    document: Option<String>,
    moved_on: Option<String>,
}

#[derive(Debug, Clone, serde::Deserialize, SurrealValue)]
struct DeliveryName {
    code: String,
    partner_name: String,
    order: String,
}

/// Every move of a lot or serial, with its document and, where the document
/// is a delivery, the customer (spec 178).
pub async fn trace(handle: &Handle, code: &str) -> Result<Vec<TraceLine>> {
    let code = code.trim();
    if code.is_empty() {
        return Err(AppError::new("stock.nothing_scanned").on_field("code"));
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT product.sku AS sku, lot.code AS code, qty, reason,
                    location.code AS location, location.kind AS kind,
                    reference AS document, moved_on
             FROM stock_move
             WHERE lot != NONE AND lot.code_key = fn::fold_key($code){READ_AND}
             ORDER BY at, location.code",
        ))
        .bind(("code", code.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TraceRow> = response.take(0).map_err(AppError::from)?;
    let documents: Vec<String> = rows.iter().filter_map(|row| row.document.clone()).collect();
    let mut customers = std::collections::BTreeMap::new();
    if !documents.is_empty() {
        let mut response = handle
            .conn()
            .query(
                "SELECT code, partner_name, record::id(sales_order) AS order
                 FROM stock_delivery
                 WHERE code IN $codes",
            )
            .bind(("codes", documents))
            .await
            .map_err(AppError::from)?;
        let found: Vec<DeliveryName> = response.take(0).map_err(AppError::from)?;
        for name in found {
            customers.insert(name.code, (name.partner_name, name.order));
        }
    }
    Ok(rows
        .into_iter()
        .map(|row| {
            let named = row.document.as_ref().and_then(|code| customers.get(code));
            TraceLine {
                direction: if row.qty > Decimal::ZERO {
                    "in".into()
                } else {
                    "out".into()
                },
                sku: row.sku,
                code: row.code,
                qty: row.qty,
                reason: row.reason,
                location: row.location,
                kind: row.kind,
                document: row.document,
                moved_on: row.moved_on,
                customer: named.map(|(customer, _)| customer.clone()),
                order: named.map(|(_, order)| order.clone()),
            }
        })
        .collect())
}
