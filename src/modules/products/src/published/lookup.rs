use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// A product, as much of it as another module needs to name it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct ProductRef {
    pub id: String,
    pub sku: String,
    pub name: String,
    /// The id of the unit it is counted in, so a caller that turns a quantity
    /// into this product's unit can check, in its own write, that the unit is
    /// still the one it counted in.
    pub unit: String,
    /// Set when a scan named this variant's own code or barcode. Absent when
    /// the code is the product's SKU or barcode, and on a lookup that did
    /// not scan. A caller that only needed the product leaves it unread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[surreal(default)]
    pub variant: Option<String>,
}

pub(super) const REF_FIELDS: &str =
    "record::id(id) AS id, sku, name, IF unit = NONE THEN '' ELSE record::id(unit) END AS unit";

/// Every product a counter may sell, in SKU order: the catalogue a public menu
/// is drawn from (spec 178, A52). A service is left out; only goods are
/// ordered. A caller prices each through the module that owns prices.
pub async fn catalogue(handle: &Handle) -> Result<Vec<ProductRef>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM product
             WHERE archived = false AND kind != 'service'
             ORDER BY sku"
        ))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The product a SKU names.
pub async fn by_sku(handle: &Handle, sku: &str) -> Result<Option<ProductRef>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM product WHERE sku_key = fn::fold_key($sku) LIMIT 1"
        ))
        .bind(("sku", sku.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<ProductRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Stock's tracking flags on a product. Both are absent without stock.
#[derive(Debug, Deserialize, SurrealValue)]
pub struct Tracking {
    pub batches: bool,
    pub serials: bool,
    pub service: bool,
}

pub async fn tracking_of(handle: &Handle, product: &str) -> Result<Option<Tracking>> {
    handle
        .conn()
        .query(
            "SELECT stock_lot_tracked ?? false AS batches, stock_serial_tracked ?? false AS serials,
                    kind = 'service' AS service FROM type::record('product', $id)",
        )
        .bind(("id", product.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// Only SKUs with a batch or a non-default variant need another box.
/// The picker can search beyond its first page, so the flags cover those too.
pub async fn tracking_fields(handle: &Handle) -> Result<serde_json::Value> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE sku FROM product WHERE stock_lot_tracked = true OR stock_serial_tracked = true;
             SELECT VALUE product.sku FROM product_variant WHERE combination_key != '' AND archived = false",
        )
        .await
        .map_err(AppError::from)?;
    let batches: Vec<String> = response.take(0).map_err(AppError::from)?;
    let variants: Vec<String> = response.take(1).map_err(AppError::from)?;
    let mut fields = serde_json::json!({});
    for sku in batches {
        fields[sku]["lot"] = true.into();
    }
    for sku in variants {
        fields[sku]["variant"] = true.into();
    }
    Ok(fields)
}

/// The code of the unit a product is counted in, as a document writes it
/// beside a quantity: a quote's line (spec 013).
pub async fn unit_code(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE unit.code FROM type::record('product', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// What kind of thing a product is (spec 015): `stocked`, `consumable` or
/// `service`; a product written before kinds existed is stocked.
pub async fn kind_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE kind ?? 'stocked' FROM type::record('product', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// The category a product sits in, by id. None when it has none, and none
/// when there is no such product. Stock's putaway reads this rather than
/// the product table (spec 181).
pub async fn category_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        category: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT IF category = NONE THEN NONE ELSE record::id(category) END AS category
             FROM type::record('product', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().and_then(|row| row.category))
}

/// Whether this category id is one the workspace has. Stock's putaway names a
/// category and must not read the product tables itself (spec 181).
pub async fn category_exists(handle: &Handle, id: &str) -> Result<bool> {
    let id = id.trim().trim_start_matches("product_category:");
    if id.is_empty() {
        return Ok(false);
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM type::record('product_category', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}

/// A product by its id; none when there is no such product.
pub async fn by_id(handle: &Handle, id: &str) -> Result<Option<ProductRef>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {REF_FIELDS} FROM type::record('product', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ProductRef> = response.take(0).map_err(AppError::from)?;
    Ok(found)
}

/// A product brought from a load that has already checked the row (spec 164).
/// Answers its id. The SKU is the internal reference, and it is not changed
/// again.
pub struct Brought {
    pub sku: String,
    pub name: String,
    pub barcode: Option<String>,
    pub customs_code: Option<String>,
    pub kind: String,
    pub unit: String,
}

pub async fn bring(handle: &Handle, brought: Brought) -> Result<String> {
    let made = crate::actions::create(
        handle,
        crate::model::NewRecord {
            sku: brought.sku,
            name: brought.name,
            barcode: brought.barcode,
            customs_code: brought.customs_code,
            kind: Some(brought.kind),
            unit: brought.unit,
        },
    )
    .await?;
    Ok(made.id)
}

/// A product's customs tariff code (GTIP), which an export invoice's line
/// carries (spec 020).
pub async fn customs_code_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE customs_code FROM type::record('product', $id)")
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Option<String>> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().flatten().next())
}

/// The accounts and the tax in force for a product: its own where it has one,
/// otherwise its category's (spec 178).
///
/// Absent is `None`, never a refusal, when there is no such product. A product
/// that is there and has neither its own nor a category's answers with empty
/// fields inside `Some`. Codes only: this does not read the chart or the tax
/// table, and posting a sale does not call it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accounts {
    pub category: Option<String>,
    pub income_account: Option<String>,
    pub expense_account: Option<String>,
    pub tax: Option<String>,
}

pub async fn accounts_of(handle: &Handle, id: &str) -> Result<Option<Accounts>> {
    match crate::actions::get(handle, id).await {
        Ok(product) => Ok(Some(Accounts {
            category: product.category,
            income_account: product.income_account,
            expense_account: product.expense_account,
            tax: product.tax,
        })),
        Err(err) if err.code == "products.not_found" => Ok(None),
        Err(err) => Err(err),
    }
}
