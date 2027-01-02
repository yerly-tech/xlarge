use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::SHELF_AND;
use crate::model::Selling;

/// A product's level as planning reads it (spec 117): on hand on the
/// internal places, a subcontractor's included, and its reorder point.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlanLevel {
    /// The product, by id.
    pub product: String,
    pub sku: String,
    pub name: String,
    pub on_hand: Decimal,
    pub reorder_point: Option<Decimal>,
}

/// What is on the internal shelves for one product, in its own unit (gap B19).
/// Goods held for an order or past their day are in it, so a customer is told
/// [`super::for_sale`] and not this.
/// A product with no row is nought: it is not in stock.
pub async fn on_hand(handle: &Handle, product: &str) -> Result<Decimal> {
    Ok(crate::levels::shelf_levels(handle, Some(product))
        .await?
        .into_iter()
        .next()
        .map_or(Decimal::ZERO, |level| level.on_hand))
}

/// On hand of one variant, on internal places the company owns (spec 187). A
/// customer is told [`super::for_sale`] and not this.
///
/// The default variant also counts rows that name no variant: those were
/// written before variants existed and they are the product itself. A named
/// variant counts only its own rows. Nought when nothing is there.
pub async fn on_hand_of(
    handle: &Handle,
    product: &str,
    variant: &str,
    is_default: bool,
) -> Result<Decimal> {
    let product = product.trim().trim_start_matches("product:");
    let variant = variant.trim().trim_start_matches("product_variant:");
    if product.is_empty() || variant.is_empty() {
        return Ok(Decimal::ZERO);
    }
    if is_default {
        on_hand_default(handle, product, variant).await
    } else {
        on_hand_named(handle, product, variant).await
    }
}

async fn on_hand_default(handle: &Handle, product: &str, variant: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN <decimal>((
                SELECT math::sum(qty) AS q FROM stock_on_hand
                WHERE product = type::record('product', $product)
                  AND owner = NONE
                  AND location.kind = 'internal'
                  AND (
                      variant = NONE
                      OR variant = type::record('product_variant', $variant)
                  ){SHELF_AND}
                GROUP ALL
            )[0].q ?? 0dec);",
        ))
        .bind(("product", product.to_string()))
        .bind(("variant", variant.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

async fn on_hand_named(handle: &Handle, product: &str, variant: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN <decimal>((
                SELECT math::sum(qty) AS q FROM stock_on_hand
                WHERE product = type::record('product', $product)
                  AND owner = NONE
                  AND location.kind = 'internal'
                  AND variant = type::record('product_variant', $variant){SHELF_AND}
                GROUP ALL
            )[0].q ?? 0dec);",
        ))
        .bind(("product", product.to_string()))
        .bind(("variant", variant.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

/// Every product with a reorder point, or one product's.
pub async fn plan_levels(handle: &Handle, product: Option<&str>) -> Result<Vec<PlanLevel>> {
    // A single product can exist here solely because it is in transit.
    let levels = if product.is_some() {
        crate::levels::on_hand_levels(handle, product).await?
    } else {
        crate::levels::shelf_levels(handle, None).await?
    };
    Ok(levels
        .into_iter()
        .filter(|level| product.is_some() || level.reorder_point.is_some())
        .map(|level| PlanLevel {
            product: level.id,
            sku: level.sku,
            name: level.name,
            on_hand: level.on_hand,
            reorder_point: level.reorder_point,
        })
        .collect())
}

/// The internal place a subcontractor holds for one company (spec 117), made
/// the first time it is asked for: its code.
pub async fn subcontractor_place(
    handle: &Handle,
    partner: &str,
    name: &str,
    company: &str,
) -> Result<String> {
    crate::actions::held_place(handle, partner, name, company).await
}

/// The place each of these subcontractors holds for one company, by partner.
/// One that company has not sent to is not in the answer.
pub async fn subcontractor_places(
    handle: &Handle,
    partners: &[String],
    company: &str,
) -> Result<std::collections::BTreeMap<String, String>> {
    crate::actions::held_by(handle, partners, company).await
}

/// Move a whole consignment in its sending document's transaction.
pub async fn transfer_moves(
    handle: &Handle,
    by: &str,
    parts: Vec<Selling>,
    to: &str,
    day: &str,
    company: &str,
) -> Result<super::SaleMoves> {
    let handle = &handle.only_in(company)?;
    let mut moves = super::receiving::outward_moves(handle, by, "transfer", parts, to, day).await?;
    moves.binds.push(("only_company", company.into()));
    Ok(moves)
}

/// Goods moved from one internal place to another (spec 117: components
/// sent to a subcontractor), refused as any move is when the shelf has not
/// got them; nothing is due to the books, the goods being ours still.
pub async fn send_to(
    handle: &Handle,
    by: &str,
    moving: Selling,
    to: &str,
    on_day: &str,
) -> Result<()> {
    crate::actions::move_stock(
        handle,
        by,
        "transfer",
        crate::model::Moving {
            sku: moving.sku,
            lot: moving.lot,
            from: moving.shelf,
            to: to.to_string(),
            qty: moving.qty,
            unit: None,
            value: None,
            reference: Some(moving.reference),
        },
        on_day,
    )
    .await
    .map(|_| ())
}

/// How many products are at or below their reorder point (spec 126: the
/// crisis centre).
pub async fn below_reorder_point(handle: &Handle) -> Result<i64> {
    let low = crate::levels::shelf_levels(handle, None)
        .await?
        .into_iter()
        .filter(|level| level.low)
        .count();
    Ok(i64::try_from(low).unwrap_or(i64::MAX))
}

/// Planning's proposal, topped up to a product's maximum when a min/max rule
/// says the shelves and what is on order are below the minimum (gap list C).
/// No rule leaves the proposal as it was.
/// How this product is supplied: `stock`, `purchase` or `manufacture`.
/// Nothing set is stock.
pub async fn supply_of(handle: &Handle, product: &str) -> Result<String> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Row {
        supply: Option<String>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT supply FROM stock_item
             WHERE product = type::record('product', $id) ORDER BY id LIMIT 1",
        )
        .bind(("id", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Row> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .next()
        .and_then(|row| row.supply)
        .filter(|word| word == "purchase" || word == "manufacture")
        .unwrap_or_else(|| "stock".to_string()))
}

pub use crate::kits::KitPart;

/// Replace a product's kit components. Manufacturing calls this for a phantom bill.
pub async fn set_kit(handle: &Handle, product: &str, parts: &[KitPart]) -> Result<()> {
    crate::kits::set_kit(handle, product, parts).await
}

/// The components one kit ships, a kit of kits already flattened.
pub async fn kit_components(handle: &Handle, product: &str) -> Result<Vec<crate::kits::KitPart>> {
    crate::kits::components(handle, product).await
}

pub async fn top_up_proposal(
    handle: &Handle,
    product: &str,
    planning: Decimal,
    on_hand: Decimal,
    on_order: Decimal,
) -> Result<Decimal> {
    crate::reorder::top_up_proposal(handle, product, planning, on_hand, on_order).await
}

pub use crate::delivery::Shipment;

/// Whether an order's goods have left, and the tracking codes on its notes.
/// A missing order is `none` and no codes. The portal shows this and nothing
/// of the warehouse (spec 178, B14).
pub async fn shipment_of(handle: &Handle, order: &str) -> Result<Shipment> {
    crate::delivery::shipment_of(handle, order).await
}
