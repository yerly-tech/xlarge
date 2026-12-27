use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// A sales VAT rate a line may take: in use, and for selling.
pub(crate) async fn vat_named(
    handle: &Handle,
    code: &str,
) -> Result<xlarge_module_tax::published::RateRef> {
    let rate = xlarge_module_tax::published::by_code(handle, code)
        .await?
        .ok_or_else(|| {
            AppError::not_found("sales.no_such_vat")
                .with("vat", code)
                .on_field("vatCode")
        })?;
    if rate.side != "sale" {
        return Err(AppError::new("sales.vat_not_for_sale")
            .with("vat", &rate.code)
            .on_field("vatCode"));
    }
    if rate.archived {
        return Err(AppError::new("sales.vat_put_away")
            .with("vat", &rate.code)
            .on_field("vatCode"));
    }
    Ok(rate)
}

/// What a line offers, and what it sells for when nobody says otherwise.
pub(crate) struct Item {
    pub(crate) panel: bool,
    pub(crate) id: String,
    pub(crate) code: String,
    pub(crate) name: String,
    pub(crate) unit: Option<String>,
    pub(crate) price: Option<Decimal>,
    pub(crate) vat: Option<String>,
    /// The variant this product line sells; none for a panel or words.
    pub(crate) variant: Option<String>,
    /// That variant's code, as a person reads it.
    pub(crate) variant_code: Option<String>,
    /// Added to the list price, in whole kurus.
    pub(crate) price_extra: i64,
}

/// Existing product lines with no variant stored read as the product's default
/// (spec 187). Nothing else on the line moves.
pub(crate) async fn named_variants(
    handle: &Handle,
    mut lines: Vec<crate::model::LineRow>,
) -> Result<Vec<crate::model::LineRow>> {
    for line in &mut lines {
        if line.variant.is_some() {
            continue;
        }
        let Some(product) = line.product_id.as_deref() else {
            continue;
        };
        if let Some(found) =
            xlarge_module_products::published::default_variant(handle, product).await?
        {
            line.variant = Some(found.id);
        }
    }
    Ok(lines)
}

/// A list price entry's own id: the item's kind and id.
pub(crate) fn price_key(panel: bool, id: &str) -> String {
    [if panel { "test_panel_" } else { "product_" }, id].concat()
}

/// A product's list price and VAT code, for `published::list_price`.
pub(crate) async fn listed_price(
    handle: &Handle,
    product: &str,
) -> Result<(Option<Decimal>, Option<String>)> {
    listed(handle, &price_key(false, product)).await
}

pub(crate) async fn listed(
    handle: &Handle,
    key: &str,
) -> Result<(Option<Decimal>, Option<String>)> {
    let mut response = handle
        .conn()
        .query("SELECT price, vat FROM type::record('list_price', $key)")
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let Some(found) = found else {
        return Ok((None, None));
    };
    let price = match &found["price"] {
        serde_json::Value::Null => None,
        value => Some(
            serde_json::from_value::<Decimal>(value.clone())
                .map_err(|_| AppError::internal("sales.price_unreadable"))?,
        ),
    };
    Ok((price, found["vat"].as_str().map(str::to_string)))
}

/// A test panel is offered only where the workspace has the laboratory's
/// methods (spec 081): `lab_methods` is a module sales uses, not one it
/// depends on, so a shop has sales and no panels. Its rows stay when it is
/// switched off, and a quote does not reach them then.
pub(crate) fn panels_here(ctx: &Ctx) -> Result<()> {
    if ctx.workspace_has("lab_methods") {
        return Ok(());
    }
    Err(AppError::forbidden("sales.no_panels_here").on_field("panel"))
}

/// A test panel as a quote's line names it: what `lab_methods.panel_by_code`
/// answers, read without naming the laboratory's crate (spec 207 step 1.4).
#[derive(serde::Deserialize)]
struct Panel {
    id: String,
    code: String,
    name: String,
}

pub(crate) async fn item_named(
    ctx: &Ctx,
    panel: Option<&str>,
    product: Option<&str>,
    variant: Option<&str>,
) -> Result<Option<Item>> {
    let handle = ctx.handle();
    let panel = panel.map(str::trim).filter(|code| !code.is_empty());
    let product = product.map(str::trim).filter(|code| !code.is_empty());
    let variant = variant.map(str::trim).filter(|id| !id.is_empty());
    if variant.is_some() && product.is_none() {
        return Err(AppError::new("sales.variant_needs_product").on_field("variant"));
    }
    let item = match (panel, product) {
        (Some(_), Some(_)) => {
            return Err(AppError::new("sales.line_offers_two_things").on_field("product"));
        }
        (None, None) => return Ok(None),
        (Some(code), None) => {
            panels_here(ctx)?;
            // The laboratory's panel, asked by name (spec 207 step 1.4).
            let found = xlarge_platform::lookup::ask::<Option<Panel>>(
                handle,
                "lab_methods.panel_by_code",
                serde_json::json!({ "code": code }),
            )
            .await?
            .flatten()
            .ok_or_else(|| {
                AppError::not_found("sales.no_such_panel")
                    .with("panel", code)
                    .on_field("panel")
            })?;
            Item {
                panel: true,
                id: found.id,
                code: found.code,
                name: found.name,
                unit: None,
                price: None,
                vat: None,
                variant: None,
                variant_code: None,
                price_extra: 0,
            }
        }
        (None, Some(code)) => {
            // Its SKU, as a person types it; or its id, as an agent hands it
            // back from a list it read without seeing a value (spec 033).
            let by_sku = xlarge_module_products::published::by_sku(handle, code).await?;
            let found = match by_sku {
                Some(found) => Some(found),
                None => xlarge_module_products::published::by_id(handle, code).await?,
            };
            let found = found.ok_or_else(|| {
                AppError::not_found("sales.no_such_product")
                    .with("product", code)
                    .on_field("product")
            })?;
            let picked = match variant {
                None => xlarge_module_products::published::default_variant(handle, &found.id)
                    .await?
                    .ok_or_else(|| {
                        AppError::not_found("sales.no_such_variant").on_field("variant")
                    })?,
                Some(id) => {
                    let named = xlarge_module_products::published::variant_named(handle, id)
                        .await?
                        .ok_or_else(|| {
                            AppError::not_found("sales.no_such_variant")
                                .with("variant", id)
                                .on_field("variant")
                        })?;
                    if named.product != found.id {
                        return Err(AppError::new("sales.variant_not_of_product")
                            .with("variant", id)
                            .on_field("variant"));
                    }
                    if named.archived {
                        return Err(AppError::new("sales.variant_archived")
                            .with("variant", id)
                            .on_field("variant"));
                    }
                    named
                }
            };
            Item {
                panel: false,
                unit: xlarge_module_products::published::unit_code(handle, &found.id).await?,
                id: found.id,
                code: found.sku,
                name: found.name,
                price: None,
                vat: None,
                variant: Some(picked.id),
                variant_code: Some(picked.code),
                price_extra: picked.price_extra,
            }
        }
    };
    let (price, vat) = listed(handle, &price_key(item.panel, &item.id)).await?;
    Ok(Some(Item { price, vat, ..item }))
}

pub(crate) fn a_quantity(qty: Decimal, whole: bool) -> Result<()> {
    if qty <= Decimal::ZERO || qty > Decimal::from(1_000_000_000_i64) {
        return Err(AppError::new("sales.qty_out_of_range").on_field("qty"));
    }
    if whole && !qty.fract().is_zero() {
        return Err(AppError::new("sales.panel_qty_whole").on_field("qty"));
    }
    Ok(())
}

pub(crate) fn a_discount(discount: Decimal) -> Result<()> {
    if discount < Decimal::ZERO || discount > Decimal::ONE_HUNDRED {
        return Err(AppError::new("sales.discount_out_of_range").on_field("discount"));
    }
    Ok(())
}

pub(crate) fn a_price(price: Decimal) -> Result<()> {
    if price < Decimal::ZERO || price > Decimal::from(1_000_000_000_000_i64) {
        return Err(AppError::new("sales.price_out_of_range").on_field("unitPrice"));
    }
    Ok(())
}
