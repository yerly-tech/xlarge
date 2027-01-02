//! What a customer may be told is there. A page, a feed or a mail that says a
//! product is in stock asks here, so it says no more than an order placed now
//! could hold.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::levels::{Lying, free_by_size};

/// What is there of the products asked about, size by size.
#[derive(Debug, Clone, Default)]
pub struct ForSale(BTreeMap<String, BTreeMap<Option<String>, Decimal>>);

impl ForSale {
    /// Of a product, all its sizes together.
    pub fn of(&self, product: &str) -> Decimal {
        self.0
            .get(product)
            .map_or(Decimal::ZERO, |sizes| sizes.values().sum())
    }

    /// Of one size. The default one is the goods that name no size too.
    pub fn of_size(&self, product: &str, variant: &str, is_default: bool) -> Decimal {
        let Some(sizes) = self.0.get(product) else {
            return Decimal::ZERO;
        };
        let named = sizes.get(&Some(variant.to_string()));
        let unnamed = sizes.get(&None).filter(|_| is_default);
        named.into_iter().chain(unnamed).sum()
    }

    fn add(&mut self, product: &str, variant: Option<&str>, qty: Decimal) {
        let sizes = self.0.entry(product.to_string()).or_default();
        *sizes.entry(variant.map(str::to_string)).or_default() += qty;
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Shelved {
    product: String,
    company: String,
    variant: Option<String>,
    // Whether an order line may name this size: the default is named by none,
    // and a size put away is refused.
    orderable: bool,
    stocked: bool,
    expires_on: Option<String>,
    removal_days: Option<i64>,
    qty: Decimal,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Held {
    product: String,
    variant: Option<String>,
    qty: Decimal,
}

/// The goods on the shelves, size by size and day by day. The shelves are
/// walled as [`crate::SHELF_AND`] walls them.
const THERE: &str = "SELECT record::id(product) AS product,
            record::id(location.warehouse.company ?? type::record('company', 'the')) AS company,
            IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
            (variant = NONE OR (variant.archived = false AND variant.combination_key != '')) AS orderable,
            (product.kind ?? 'stocked') = 'stocked' AS stocked,
            IF lot = NONE THEN NONE ELSE lot.expires_on END AS expires_on,
            type::record('stock_item', record::id(product)).removal_days AS removal_days,
            math::sum(qty) AS qty
         FROM stock_on_hand
         WHERE product IN $these AND location.kind = 'internal' AND owner = NONE
           AND ($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies)
         GROUP BY product, company, variant, orderable, stocked, expires_on, removal_days";

/// What the company's orders hold of them.
const HELD: &str = "SELECT record::id(product) AS product,
            IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
            math::sum(qty) AS qty
         FROM stock_reservation
         WHERE product IN $these
           AND (sales_order.company ?? type::record('company', 'the')) = type::record('company', $company)
         GROUP BY product, variant";

/// Which of them are kits.
const KITS: &str = "SELECT VALUE record::id(product) FROM stock_kit WHERE product IN $these";

/// What `company` has to sell of these products on `today`, the workspace's
/// own day, read in one go however many there are.
///
/// A stocked product counts what an order of that company could hold. A
/// product no order holds (a consumable, a service) and a kit, whose parts are
/// held in its place, count what is on hand under their own name.
pub async fn for_sale(
    handle: &Handle,
    company: &str,
    products: &[String],
    today: &str,
) -> Result<ForSale> {
    let mut answer = ForSale::default();
    if products.is_empty() {
        return Ok(answer);
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "LET $these = $products.map(|$id| type::record('product', $id));
             {THERE}; {HELD}; {KITS};"
        ))
        .bind(("products", products.to_vec()))
        .bind(("company", company.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let there: Vec<Shelved> = response.take(1).map_err(AppError::from)?;
    let held: Vec<Held> = response.take(2).map_err(AppError::from)?;
    let kits: Vec<String> = response.take(3).map_err(AppError::from)?;
    let kits: BTreeSet<String> = kits.into_iter().collect();
    let (by_order, on_hand): (Vec<&Shelved>, Vec<&Shelved>) = there
        .iter()
        .partition(|row| row.stocked && !kits.contains(&row.product));
    for row in on_hand {
        answer.add(&row.product, row.variant.as_deref(), row.qty);
    }
    let lying = by_order
        .into_iter()
        .filter(|row| row.orderable && row.company == company)
        .map(|row| Lying {
            size: (&row.product, company, row.variant.as_deref()),
            expires_on: row.expires_on.as_deref(),
            removal_days: row.removal_days,
            qty: row.qty,
        });
    let held = held.iter().map(|row| {
        (
            (row.product.as_str(), company, row.variant.as_deref()),
            row.qty,
        )
    });
    for ((product, _, variant), qty) in free_by_size(lying, held, today) {
        answer.add(product, variant, qty);
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xlarge_platform::db::{Db, TenantId};

    #[tokio::test]
    async fn many_products_are_read_through_their_indexes() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        crate::migrate(&handle).await?;
        let ids: Vec<String> = (0..50).map(|n| format!("p{n}")).collect();
        let mut answer = handle
            .conn()
            .query(format!(
                "LET $these = $products.map(|$id| type::record('product', $id));
                 EXPLAIN {THERE}; EXPLAIN {HELD}; EXPLAIN {KITS};"
            ))
            .bind(("products", ids))
            .bind(("company", "the"))
            .bind(("xl_open", true))
            .bind(("xl_companies", Vec::<String>::new()))
            .await?
            .check()?;
        for (at, index) in [
            (1, "stock_on_hand_product"),
            (2, "stock_reservation_product"),
            (3, "stock_kit_part"),
        ] {
            let plan: Option<String> = answer.take(at)?;
            let plan = plan.expect("a plan");
            assert!(
                plan.contains(index) && !plan.contains("TableScan"),
                "{plan}"
            );
        }
        Ok(())
    }
}
