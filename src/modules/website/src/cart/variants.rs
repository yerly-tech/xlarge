//! The variant a line names, and the move that writes the default onto old
//! lines.

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_products::published::{self as products, VariantRef};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// Write the default variant onto cart and order lines that still name none.
///
/// A product that no longer exists is left alone: the read path still treats
/// none as the default. Called from migrate, so it must be safe to run twice.
pub(crate) async fn fill_default_variants(handle: &Handle) -> Result<()> {
    fill_cart_variants(handle).await?;
    fill_order_variants(handle).await
}

async fn fill_cart_variants(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(cart) AS cart, record::id(listing.product) AS product
             FROM shop_cart_line WHERE variant = NONE AND cart.payment = NONE AND cart.order_id = NONE",
        )
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        cart: String,
        product: Option<String>,
    }
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    for row in rows {
        let Some(product) = row.product.filter(|id| !id.is_empty()) else {
            continue;
        };
        let Some(variant) = products::default_variant(handle, &product).await? else {
            continue;
        };
        handle.guarded(
            "LET $changed = (UPDATE type::record('shop_cart', $cart) SET version += 1
                WHERE payment = NONE AND order_id = NONE RETURN VALUE id);
             IF array::len($changed) > 0 {
                 UPDATE type::record('shop_cart_line', $id) SET variant = type::record('product_variant', $variant)
                 WHERE cart = type::record('shop_cart', $cart) AND variant = NONE;
             }")
            .bind("cart", row.cart)
            .bind("id", row.id)
            .bind("variant", variant.id)
            .run().await?;
    }
    Ok(())
}

async fn fill_order_variants(handle: &Handle) -> Result<()> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, listing
             FROM shop_order_line WHERE variant = NONE",
        )
        .await
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Row {
        id: String,
        listing: String,
    }
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    for row in rows {
        let product = match product_of(handle, &row.listing).await {
            Ok(product) => product,
            Err(err) if err.code == "website.cart.no_variant" => continue,
            Err(err) => return Err(err),
        };
        let Some(variant) = products::default_variant(handle, &product).await? else {
            continue;
        };
        handle
            .conn()
            .query(
                "UPDATE type::record('shop_order_line', $id) SET
                     variant = type::record('product_variant', $variant)",
            )
            .bind(("id", row.id))
            .bind(("variant", variant.id))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
}
async fn product_of(handle: &Handle, listing: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(product) FROM ONLY type::record('shop_listing', $id)")
        .bind(("id", listing.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found
        .filter(|id| !id.is_empty())
        .ok_or_else(|| AppError::new("website.cart.no_variant").on_field("variant"))
}

pub(super) async fn resolve_variant(
    handle: &Handle,
    listing: &str,
    variant: Option<&str>,
) -> Result<VariantRef> {
    let product = product_of(handle, listing).await?;
    let found = products::variant_for(handle, &product, variant).await?;
    found
        .filter(|row| !row.archived)
        .ok_or_else(|| AppError::new("website.cart.no_variant").on_field("variant"))
}
