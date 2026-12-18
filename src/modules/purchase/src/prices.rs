//! A supplier's price for a product (spec 178): one row per break, the
//! greatest minimum quantity the order still reaches, valid on the day.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, page};

use crate::model::{NewSupplierPrice, SupplierPrice, SupplierPriceFilter};
use crate::orders::{self, tidy};

const FIELDS: &str = "record::id(id) AS id, product.sku AS product, \
     product.name AS product_name, record::id(partner) AS partner, \
     partner.name AS partner_name, currency, min_qty, unit_price, lead_days, \
     supplier_code, valid_from, valid_to, version";

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Offer {
    min_qty: Decimal,
    unit_price: Decimal,
    valid_from: Option<String>,
}

#[derive(Debug, Clone, Deserialize, SurrealValue)]
struct Existing {
    id: String,
    version: i64,
}

/// The price a purchase line takes, when a row covers it. None leaves the
/// price the line was given: a quote, a last purchase, or a figure typed in.
pub async fn for_line(
    handle: &Handle,
    product: &str,
    partner: &str,
    currency: &str,
    qty: Decimal,
    on: &str,
) -> Result<Option<Decimal>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT min_qty, unit_price, valid_from FROM supplier_price
             WHERE product = type::record('product', $product)
               AND partner = type::record('partner', $partner)
               AND currency = $currency
               AND min_qty <= type::decimal($qty)
               AND (valid_from = NONE OR valid_from <= $on)
               AND (valid_to = NONE OR valid_to >= $on)",
        )
        .bind(("product", product.to_string()))
        .bind(("partner", partner.to_string()))
        .bind(("currency", currency.to_string()))
        .bind(("qty", qty.to_string()))
        .bind(("on", on.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Offer> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .max_by(|left, right| {
            left.min_qty
                .cmp(&right.min_qty)
                .then_with(|| left.valid_from.cmp(&right.valid_from))
        })
        .map(|offer| offer.unit_price))
}

/// A page of supplier prices, newest first, narrowed by product or supplier.
pub async fn list(
    handle: &Handle,
    page: Page,
    filter: SupplierPriceFilter,
) -> Result<Listing<SupplierPrice>> {
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if let Some(product) = tidy(filter.product) {
        conditions.push("product.sku = $product");
        binds.push(("product", serde_json::json!(product)));
    }
    if let Some(partner) = tidy(filter.partner) {
        conditions.push("record::id(partner) = $partner");
        binds.push(("partner", serde_json::json!(partner)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(product.sku) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(product.name) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(partner.name) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(supplier_code ?? '') CONTAINS fn::fold_key($query))",
        );
    }
    page::read(
        handle,
        page::Source {
            table: "supplier_price",
            fields: FIELDS,
            order_by: "id",
            sort_key: page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &SupplierPrice| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// Record a break, or correct the one with the same product, supplier,
/// currency, minimum and first day. A price is never removed.
pub async fn set(ctx: &Ctx, input: NewSupplierPrice) -> Result<SupplierPrice> {
    let handle = ctx.handle();
    if input.min_qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("minQty"));
    }
    if input.unit_price < Decimal::ZERO {
        return Err(AppError::new("purchase.price_below_zero").on_field("unitPrice"));
    }
    let product = xlarge_module_products::published::by_sku(handle, input.product.trim())
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    let partner = orders::supplier_named(handle, &input.partner).await?;
    let base = orders::base_of(ctx).await?;
    let currency = orders::currency_named(handle, input.currency.as_deref(), &base).await?;
    let places = orders::places_of(handle, &currency).await?;
    let unit_price = input.unit_price.normalize();
    if unit_price.scale() > places {
        return Err(AppError::new("purchase.amount_places")
            .with("places", places.to_string())
            .on_field("unitPrice"));
    }
    let lead_days = match input.lead_days {
        Some(days) if days < 0 => {
            return Err(AppError::new("purchase.days_below_zero").on_field("leadDays"));
        }
        days => days,
    };
    let supplier_code = tidy(input.supplier_code);
    if supplier_code
        .as_ref()
        .is_some_and(|code| code.chars().count() > 40)
    {
        return Err(AppError::new("purchase.supplier_code_long").on_field("supplierCode"));
    }
    let valid_from = orders::day_named(input.valid_from, "validFrom")?;
    let valid_to = orders::day_named(input.valid_to, "validTo")?;
    if let (Some(from), Some(to)) = (&valid_from, &valid_to)
        && to < from
    {
        return Err(AppError::new("purchase.price_window").on_field("validTo"));
    }
    let existing = find(
        handle,
        &product.id,
        &partner,
        &currency,
        input.min_qty,
        &valid_from,
    )
    .await?;
    let id = existing
        .as_ref()
        .map(|row| row.id.clone())
        .unwrap_or_else(ids::new_id);
    let version = existing.as_ref().map(|row| row.version);
    handle
        .guarded(
            "LET $product = type::record('product', $product);
             LET $partner = type::record('partner', $partner);
             IF ($version ?? NONE) = NONE {
                 CREATE type::record('supplier_price', $id) SET
                     product = $product, partner = $partner, currency = $currency,
                     min_qty = type::decimal($min_qty), unit_price = type::decimal($unit_price),
                     lead_days = $lead_days ?? NONE, supplier_code = $supplier_code ?? NONE,
                     valid_from = $valid_from ?? NONE, valid_to = $valid_to ?? NONE;
             } ELSE {
                 LET $changed = (UPDATE type::record('supplier_price', $id) SET
                     unit_price = type::decimal($unit_price),
                     lead_days = $lead_days ?? NONE, supplier_code = $supplier_code ?? NONE,
                     valid_to = $valid_to ?? NONE, version = version + 1
                     WHERE version = $version RETURN VALUE id);
                 IF array::len($changed) = 0 {
                     THROW '{\"code\":\"purchase.stale\",\"field\":\"version\"}'
                 };
             };",
        )
        .bind("id", id.clone())
        .bind("version", version)
        .bind("product", product.id)
        .bind("partner", partner)
        .bind("currency", currency)
        .bind("min_qty", input.min_qty.to_string())
        .bind("unit_price", unit_price.to_string())
        .bind("lead_days", lead_days)
        .bind("supplier_code", supplier_code)
        .bind("valid_from", valid_from)
        .bind("valid_to", valid_to)
        .run()
        .await?;
    get(handle, &id).await
}

async fn find(
    handle: &Handle,
    product: &str,
    partner: &str,
    currency: &str,
    min_qty: Decimal,
    valid_from: &Option<String>,
) -> Result<Option<Existing>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, version FROM supplier_price
             WHERE product = type::record('product', $product)
               AND partner = type::record('partner', $partner)
               AND currency = $currency
               AND min_qty = type::decimal($min_qty)
               AND (($from = NONE AND valid_from = NONE) OR valid_from = $from)
             ORDER BY id LIMIT 1",
        )
        .bind(("product", product.to_string()))
        .bind(("partner", partner.to_string()))
        .bind(("currency", currency.to_string()))
        .bind(("min_qty", min_qty.to_string()))
        .bind(("from", valid_from.clone()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Existing> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

async fn get(handle: &Handle, id: &str) -> Result<SupplierPrice> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('supplier_price', $id)"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<SupplierPrice> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_supplier_price").on_field("id"))
}
