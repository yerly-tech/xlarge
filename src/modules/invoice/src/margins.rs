//! What each product earned over a period (spec 178, A29).
//!
//! Sold is the net of issued sales, returns and price notes, in the
//! workspace's currency, the same lines the books are posted from. Cost is
//! the unit cost sales asks for, times the quantity, in whole minor units of that
//! currency. No cost
//! is unknown, never zero. A price note moves what was sold and not the
//! quantity. What was bought is the same question asked of purchase through
//! the port invoice owns: quantity, total and average purchase price, also
//! in those units. No purchase port is unknown, never zero.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::{Deserialize, Serialize};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::registry::{ActionDef, ActionKind};

use crate::posting::Sold;

/// One product over the period. `sold`, `cost`, `margin`, `purchase_total`
/// and `average_purchase` are whole minor units. `cost` and `margin` are absent
/// when the unit cost is not known. The purchase figures are absent when
/// nobody answered what was bought; a wired answer with no receipt is zero,
/// and the average is absent when the bought quantity is zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProductMargin {
    pub product: String,
    pub sold: i64,
    pub cost: Option<i64>,
    pub margin: Option<i64>,
    pub bought_qty: Option<Decimal>,
    pub purchase_total: Option<i64>,
    pub average_purchase: Option<i64>,
}

/// The days, both counted, written `YYYY-MM-DD`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MarginQuery {
    pub start: String,
    pub end: String,
}

struct Acc {
    sold: i64,
    qty: Decimal,
    bought_qty: Decimal,
    purchase: Decimal,
}

fn day(text: &str, field: &str) -> Result<String> {
    let text = text.trim();
    chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .map(|_| text.to_string())
        .map_err(|_| AppError::new("invoice.not_a_day").on_field(field))
}

fn add(sum: i64, more: i64) -> Result<i64> {
    sum.checked_add(more)
        .ok_or_else(|| AppError::new("invoice.margin_overflow"))
}

/// Sold, cost and margin by product, between the two days.
pub async fn product_margins(ctx: &Ctx, query: MarginQuery) -> Result<Vec<ProductMargin>> {
    let start = day(&query.start, "start")?;
    let end = day(&query.end, "end")?;
    if start > end {
        return Err(AppError::new("invoice.margin_range").on_field("end"));
    }
    let lines = crate::posting::sold(ctx.handle(), &start, &end).await?;
    fold(ctx, &lines, &start, &end).await
}

/// The average purchase price in whole minor units, half up. Absent when nothing
/// was bought: a zero quantity has no price, and zero is not that answer.
fn average_purchase(total_kurus: i64, qty: Decimal) -> Result<Option<i64>> {
    if qty == Decimal::ZERO {
        return Ok(None);
    }
    let rounded = Rounding::HalfUp.apply(Decimal::from(total_kurus) / qty, 0);
    rounded
        .to_i64()
        .map(Some)
        .ok_or_else(|| AppError::new("invoice.margin_overflow"))
}

async fn fold(ctx: &Ctx, lines: &[Sold], start: &str, end: &str) -> Result<Vec<ProductMargin>> {
    let places = xlarge_platform::money::base_places(ctx, crate::invoices::places_of).await?;
    let mut sums: BTreeMap<String, Acc> = BTreeMap::new();
    for line in lines {
        let Some(sku) = line
            .product
            .as_deref()
            .map(str::trim)
            .filter(|sku| !sku.is_empty())
        else {
            continue;
        };
        let sold = xlarge_module_sales::published::kurus_of(line.net, places)?;
        let acc = sums.entry(sku.to_string()).or_insert(Acc {
            sold: 0,
            qty: Decimal::ZERO,
            bought_qty: Decimal::ZERO,
            purchase: Decimal::ZERO,
        });
        acc.sold = add(acc.sold, sold)?;
        acc.qty += line.qty;
    }
    let known = match crate::purchases::ask(ctx.handle(), start, end).await? {
        None => false,
        Some(rows) => {
            for row in rows {
                let sku = row.product.trim();
                if sku.is_empty() {
                    continue;
                }
                let acc = sums.entry(sku.to_string()).or_insert(Acc {
                    sold: 0,
                    qty: Decimal::ZERO,
                    bought_qty: Decimal::ZERO,
                    purchase: Decimal::ZERO,
                });
                acc.bought_qty += row.qty;
                acc.purchase += row.total;
            }
            true
        }
    };
    let handle = ctx.handle();
    let mut rows = Vec::with_capacity(sums.len());
    for (sku, acc) in sums {
        let unit = match xlarge_module_products::published::by_sku(handle, &sku).await? {
            Some(product) => {
                xlarge_module_sales::published::ask(handle, &product.id, places).await?
            }
            None => None,
        };
        let cost = match unit {
            Some(unit) => Some(xlarge_module_sales::published::cost_of_qty(unit, acc.qty)?),
            None => None,
        };
        let margin = match cost {
            Some(cost) => Some(
                acc.sold
                    .checked_sub(cost)
                    .ok_or_else(|| AppError::new("invoice.margin_overflow"))?,
            ),
            None => None,
        };
        let (bought_qty, purchase_total, average_purchase) = if known {
            let total = xlarge_module_sales::published::kurus_of(acc.purchase, places)?;
            (
                Some(acc.bought_qty),
                Some(total),
                average_purchase(total, acc.bought_qty)?,
            )
        } else {
            (None, None, None)
        };
        rows.push(ProductMargin {
            product: sku,
            sold: acc.sold,
            cost,
            margin,
            bought_qty,
            purchase_total,
            average_purchase,
        });
    }
    Ok(rows)
}

pub fn definitions() -> Vec<ActionDef> {
    vec![ActionDef {
        name: "invoice.product_margins",
        permission: "invoice.read",
        kind: ActionKind::Read,
        confirm: false,
        script_safe: true,
        summary: "Sold, cost, margin and what was bought, by product over a period, in whole minor units",
        personal: &[],
        handler: |ctx, input| {
            Box::pin(async move {
                // A screen opens with an empty ask, and a filter may leave a
                // day blank. Both days then mean today. Extra keys from the
                // door (a page, the screen) are ignored.
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Asked {
                    #[serde(default)]
                    start: Option<String>,
                    #[serde(default)]
                    end: Option<String>,
                }
                let asked: Asked = xlarge_platform::wire::read(input)?;
                let today = ctx.today().to_string();
                let picked = |given: Option<String>| {
                    given
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| today.clone())
                };
                let query = MarginQuery {
                    start: picked(asked.start),
                    end: picked(asked.end),
                };
                let rows = product_margins(&ctx, query).await?;
                serde_json::to_value(rows).map_err(|_| AppError::internal("action.bad_output"))
            })
        },
    }]
}
