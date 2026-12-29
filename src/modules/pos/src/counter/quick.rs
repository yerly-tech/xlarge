use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use super::{THROUGH_TILL, till};
use crate::model::{NewQuickKey, QuickKey, QuickKeyFilter, QuickKeyGone};

// ─────────────────────────── quick keys (A47) ───────────────────────────

const QUICK_FIELDS: &str = "record::id(id) AS id, record::id(till) AS till, \
     record::id(product) AS product, product.sku AS sku, product.name AS name, position";

/// A till's favourite products, in their order. Another company's till has
/// none to show.
pub async fn quick_keys(handle: &Handle, filter: QuickKeyFilter) -> Result<Vec<QuickKey>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {QUICK_FIELDS} FROM pos_quick_key
             WHERE till = type::record('pos_till', $till) AND {THROUGH_TILL}
             ORDER BY position, id"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("till", filter.till))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn quick_key(handle: &Handle, id: &str) -> Result<QuickKey> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {QUICK_FIELDS} FROM type::record('pos_quick_key', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<QuickKey> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("pos.no_such_quick_key"))
}

/// Put a product on a till's quick keys.
pub async fn add_quick_key(handle: &Handle, input: NewQuickKey) -> Result<QuickKey> {
    let till = till(handle, &input.till).await?;
    let mut product = handle
        .conn()
        .query("RETURN record::exists(type::record('product', $id))")
        .bind(("id", input.product.clone()))
        .await
        .map_err(AppError::from)?;
    let exists: Option<bool> = product.take(0).map_err(AppError::from)?;
    if exists != Some(true) {
        return Err(AppError::not_found("pos.no_such_product").on_field("product"));
    }
    let id = ids::new_id();
    let created = handle
        .guarded(
            "CREATE type::record('pos_quick_key', $id) SET
                 till = type::record('pos_till', $till),
                 product = type::record('product', $product),
                 position = $position;",
        )
        .bind("id", &id)
        .bind("till", &till.id)
        .bind("product", input.product)
        .bind("position", input.position.unwrap_or(0))
        .run()
        .await;
    if let Err(err) = created {
        if err.code == "db.duplicate" {
            return Err(AppError::new("pos.quick_key_taken").on_field("product"));
        }
        return Err(err);
    }
    quick_key(handle, &id).await
}

/// Take a product off a till's quick keys.
pub async fn remove_quick_key(handle: &Handle, gone: QuickKeyGone) -> Result<()> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "DELETE type::record('pos_quick_key', $id) WHERE {THROUGH_TILL} RETURN BEFORE"
        ))
        .bind(("id", gone.id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let removed: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if removed.is_empty() {
        return Err(AppError::not_found("pos.no_such_quick_key"));
    }
    Ok(())
}
