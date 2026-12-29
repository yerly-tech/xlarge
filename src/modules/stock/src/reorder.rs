//! Min and max reorder rules (gap list C, task 11).
//!
//! A rule names the least a product should have on hand and on order, and
//! the most to bring it back to. Below the minimum, a proposal is topped up
//! so it reaches the maximum. With no rule, the proposal is left as it was.
//!
//! A rule is one company's (spec 189): it is set in the company the person
//! works in and measured against that company's shelves.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::DEFAULT_COMPANY;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

/// What to order. Below `min`, at least enough to reach `max`, and never
/// less than the proposal planning already made. At or above `min`, the
/// proposal stands.
pub fn top_up(
    planning: Decimal,
    on_hand: Decimal,
    on_order: Decimal,
    min: Decimal,
    max: Decimal,
) -> Decimal {
    let covered = on_hand + on_order;
    if covered >= min {
        return planning;
    }
    let up_to_max = (max - covered).max(Decimal::ZERO);
    planning.max(up_to_max)
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub product: String,
    pub sku: String,
    pub min_qty: Decimal,
    pub max_qty: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRule {
    pub sku: String,
    pub min_qty: Decimal,
    pub max_qty: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub sku: String,
    pub on_hand: Decimal,
    pub min_qty: Decimal,
    pub max_qty: Decimal,
    pub suggested: Decimal,
}

/// The id of a company's rule for a product: the product's for the first
/// company, as it was when the workspace had one rule for each, and with the
/// company behind it for another.
fn rule_id(product: &str, company: &str) -> String {
    if company == DEFAULT_COMPANY {
        product.to_string()
    } else {
        format!("{product}:{company}")
    }
}

/// The rule of the company worked in for this product, if one was set.
/// `product` is its id.
pub async fn rule_of(handle: &Handle, product: &str) -> Result<Option<(Decimal, Decimal)>> {
    #[derive(Deserialize, SurrealValue)]
    struct Kept {
        min_qty: Decimal,
        max_qty: Decimal,
    }
    let company = company::write_company(handle, None)?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT min_qty, max_qty FROM type::record('stock_reorder_rule', $id)
             WHERE {READ_IN}"
        ))
        .bind(("id", rule_id(product, &company)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Kept> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .next()
        .map(|row| (row.min_qty, row.max_qty)))
}

/// Planning's proposal, topped up to the product's maximum when the rule
/// says the shelves and what is already on order are below the minimum.
/// No rule leaves the proposal as it was.
pub async fn top_up_proposal(
    handle: &Handle,
    product: &str,
    planning: Decimal,
    on_hand: Decimal,
    on_order: Decimal,
) -> Result<Decimal> {
    Ok(match rule_of(handle, product).await? {
        Some((min, max)) => top_up(planning, on_hand, on_order, min, max),
        None => planning,
    })
}

pub async fn set_rule(handle: &Handle, input: NewRule) -> Result<Rule> {
    if input.min_qty < Decimal::ZERO || input.max_qty < Decimal::ZERO {
        return Err(AppError::new("stock.reorder_qty").on_field("minQty"));
    }
    if input.max_qty < input.min_qty {
        return Err(AppError::new("stock.reorder_max").on_field("maxQty"));
    }
    let product = xlarge_module_products::published::by_sku(handle, &input.sku)
        .await?
        .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("sku"))?;
    let company = company::write_company(handle, None)?;
    handle
        .guarded(
            "UPSERT type::record('stock_reorder_rule', $id) SET
                 company = type::record('company', $company),
                 product = type::record('product', $product),
                 min_qty = <decimal>$min, max_qty = <decimal>$max,
                 version = (version ?? 0) + 1;",
        )
        .bind("id", rule_id(&product.id, &company))
        .bind("company", &company)
        .bind("product", &product.id)
        .bind("min", input.min_qty.to_string())
        .bind("max", input.max_qty.to_string())
        .run()
        .await?;
    Ok(Rule {
        product: product.id,
        sku: product.sku,
        min_qty: input.min_qty,
        max_qty: input.max_qty,
    })
}

/// What one company's shelves hold of a product.
async fn on_hand(handle: &Handle, product: &str, company: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "RETURN <decimal> math::sum(
                 SELECT VALUE qty FROM stock_on_hand
                 WHERE product = type::record('product', $product)
                   AND location.kind = 'internal' AND owner = NONE
                   AND (location.warehouse.company ?? type::record('company', 'the'))
                       = type::record('company', $company)
             )",
        )
        .bind(("product", product.to_string()))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or_default())
}

/// Every rule of the company worked in whose shelves are below its minimum,
/// and how much reaches the maximum.
pub async fn report(handle: &Handle) -> Result<Vec<Row>> {
    let company = company::write_company(handle, None)?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(product) AS product, product.sku AS sku, min_qty, max_qty
             FROM stock_reorder_rule
             WHERE (company ?? type::record('company', 'the'))
                 = type::record('company', $company){READ_AND} ORDER BY sku"
        ))
        .bind(("company", company.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rules: Vec<Rule> = response.take(0).map_err(AppError::from)?;
    let mut rows = Vec::new();
    for rule in rules {
        let held = on_hand(handle, &rule.product, &company).await?;
        let suggested = top_up(
            Decimal::ZERO,
            held,
            Decimal::ZERO,
            rule.min_qty,
            rule.max_qty,
        );
        if suggested <= Decimal::ZERO {
            continue;
        }
        rows.push(Row {
            sku: rule.sku,
            on_hand: held,
            min_qty: rule.min_qty,
            max_qty: rule.max_qty,
            suggested,
        });
    }
    Ok(rows)
}

/// The rules from before they were a company's, given once. Until then one rule
/// was measured against every company's shelves, so each company with a
/// warehouse keeps the numbers as its own.
pub(crate) async fn give_old_rules_a_company(handle: &Handle) -> Result<()> {
    handle
        .guarded(
            "LET $others = array::distinct(SELECT VALUE company FROM stock_warehouse
                 WHERE company != NONE AND company != type::record('company', 'the'));
             FOR $rule IN (SELECT * FROM stock_reorder_rule WHERE company = NONE) {
                 FOR $other IN $others {
                     CREATE type::record('stock_reorder_rule', string::concat(
                             record::id($rule.product), ':', record::id($other))) SET
                         company = $other, product = $rule.product,
                         min_qty = $rule.min_qty, max_qty = $rule.max_qty;
                 };
             };
             UPDATE stock_reorder_rule SET company = type::record('company', 'the'),
                 version = (version ?? 0) + 1 WHERE company = NONE;",
        )
        .run()
        .await?;
    Ok(())
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stock.set_reorder_rule",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set the minimum and maximum a product is replenished between, in the company worked in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRule = read(input)?;
                    out(&set_rule(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "stock.replenishment",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What to order so each product below its minimum reaches its maximum",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&report(ctx.handle()).await?) }),
        },
    ]
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    #[test]
    fn below_the_minimum_the_proposal_is_topped_up_to_the_maximum() {
        assert_eq!(top_up(d("4"), d("1"), d("0"), d("5"), d("10")), d("9"));
        assert_eq!(top_up(d("12"), d("1"), d("0"), d("5"), d("10")), d("12"));
        assert_eq!(top_up(d("4"), d("3"), d("2"), d("5"), d("10")), d("4"));
    }
}
