//! What another module may ask of a repair, without reading its table.
//!
//! The question is whether an account opened a repair that is not cancelled,
//! of the same product. The item is the product's code or its name, not the
//! fault. Absent is `false`.

use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// Whether `user` opened a repair that is not cancelled of `item`. An empty
/// item matches nothing. An order written before the opener was kept names
/// nobody.
pub async fn named_on_item(handle: &Handle, user: &str, item: &str) -> Result<bool> {
    let item = item.trim();
    let user = user.trim();
    if item.is_empty() || user.is_empty() {
        return Ok(false);
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM repair_order
             WHERE state != 'cancelled'
               AND opened_by = type::record('app_user', $user)
               AND (
                 fn::fold_key(sku) = fn::fold_key($item)
                 OR fn::fold_key(product.name) = fn::fold_key($item)
               ){READ_AND}
             ORDER BY id LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("user", user.to_string()))
        .bind(("item", item.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!rows.is_empty())
}
