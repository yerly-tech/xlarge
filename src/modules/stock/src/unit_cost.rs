//! Stock's answer to the cost sales asks for (ADR 0050).
//!
//! The number is the moving average ADR 0036 already keeps. This only turns
//! that decimal into whole minor currency units. No new valuation, no landed cost, no
//! exchange difference. No average is nothing, and nothing is not zero.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The moving average, as the host wires it into sales' port.
pub struct MovingAverage;

/// One process-wide answer. The host passes a reference to sales' `wire`.
pub static MOVING_AVERAGE: MovingAverage = MovingAverage;

impl xlarge_module_sales::published::UnitCost for MovingAverage {
    fn unit_cost<'a>(
        &'a self,
        handle: &'a Handle,
        product: &'a str,
        places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>> {
        let handle = handle.clone();
        let product = product.to_string();
        Box::pin(async move { moving_kurus(&handle, &product, places).await })
    }

    fn variant_cost<'a>(
        &'a self,
        handle: &'a Handle,
        product: &'a str,
        variant: Option<&'a str>,
        places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>> {
        let handle = handle.clone();
        let product = product.to_string();
        let variant = variant.map(str::to_string);
        Box::pin(
            async move { moving_kurus_of(&handle, &product, variant.as_deref(), places).await },
        )
    }
}

/// What one product's `stock_cost` row holds. Empty when nothing has moved.
#[derive(Debug, Deserialize, SurrealValue)]
struct Held {
    qty: Decimal,
    value: Decimal,
    unvalued: Decimal,
}

/// The unit cost in whole minor units of the books' currency, which has
/// `places` decimal places, or nothing when the product has no priced cost.
///
/// The same test the schema uses: while more is on hand than went in unpriced,
/// the unit cost is value divided by quantity. Otherwise it is the last average
/// the product had. A recorded zero is a real cost of nothing.
pub async fn moving_kurus(handle: &Handle, product: &str, places: u32) -> Result<Option<i64>> {
    moving_kurus_of(handle, product, None, places).await
}

/// The unit cost of a variant, or of the product when none is named.
pub async fn moving_kurus_of(
    handle: &Handle,
    product: &str,
    variant: Option<&str>,
    places: u32,
) -> Result<Option<i64>> {
    let product = product.trim();
    if product.is_empty() {
        return Ok(None);
    }
    let variant = variant
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| id.trim_start_matches("product_variant:").to_string());
    let key = variant.clone().unwrap_or_else(|| product.to_string());
    let company = handle
        .company_scope()
        .current
        .unwrap_or_else(|| "the".to_string());
    let cost_key = if company == "the" {
        key.clone()
    } else {
        format!("{key}:{company}")
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT qty, value, unvalued FROM type::record('stock_cost', $cost_key)
             WHERE {READ_IN};
             SELECT VALUE average FROM stock_move_cost
             WHERE product = type::record('product', $product)
               AND record::id(company ?? type::record('company', 'the')) = $company
               AND (variant = NONE OR variant = type::record('product_variant', $key)
                    OR record::id(variant) = $key){READ_AND}
             ORDER BY at DESC, id DESC LIMIT 1;",
        ))
        .bind(("product", product.to_string()))
        .bind(("key", key))
        .bind(("cost_key", cost_key))
        .bind(("company", company))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let held: Vec<Held> = match response.take(0) {
        Err(err) if crate::published::is_not_here(&err) => return Ok(None),
        held => held.map_err(AppError::from)?,
    };
    let last: Vec<Option<Decimal>> = response.take(1).map_err(AppError::from)?;
    let unit = match held.into_iter().next() {
        Some(row) if row.qty > row.unvalued && !row.qty.is_zero() => Some(
            row.value
                .checked_div(row.qty)
                .ok_or_else(|| AppError::new("formula.overflow"))?,
        ),
        _ => last.into_iter().next().flatten(),
    };
    unit.map(|cost| xlarge_module_sales::published::kurus_of(cost, places))
        .transpose()
}
