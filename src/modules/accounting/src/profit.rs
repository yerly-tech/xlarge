//! What the business earned (spec 079).
//!
//! For a period: revenue (600 and 601, net of 610), the cost of what was sold
//! (621) and the gross margin, as money and as a share, read from the ledger
//! and set against the period of the same length before. Beside them, the
//! same by product and by customer, from the invoiced lines' own price
//! (invoice's `sold`) and the delivered lines' own cost (what stock told the
//! books, kept in `posting_intake`). Each side is rounded the way the ledger
//! posts it, so once the night's run has posted the period the rows add up to
//! the ledger's figures to the cent.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Serialize;
use xlarge_platform::clock::Period;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::intake;
use crate::ledger;
use crate::model::LedgerKind;

/// One product's or one customer's part.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Earned {
    /// A product's SKU or a customer's id; empty for what names neither.
    pub key: String,
    pub name: String,
    pub revenue: Decimal,
    pub cost: Decimal,
    pub margin: Decimal,
    /// The margin's share of the revenue, in percent; none with no revenue.
    pub share: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profitability {
    pub period: Period,
    /// The one ledger the totals were read in (spec 204).
    pub ledger: LedgerKind,
    pub revenue: Decimal,
    pub cost: Decimal,
    pub margin: Decimal,
    pub share: Option<Decimal>,
    pub revenue_before: Decimal,
    pub margin_before: Decimal,
    pub revenue_change: Option<Decimal>,
    pub cost_change: Option<Decimal>,
    pub margin_change: Option<Decimal>,
    pub by_product: Vec<Earned>,
    pub by_customer: Vec<Earned>,
}

/// An account under a code of the chart: the code itself or one of its own.
fn under(code: &str, root: &str) -> bool {
    code == root
        || code
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// Revenue and the cost of what was sold, from one ledger, between two days.
pub(crate) async fn books(
    handle: &Handle,
    from: &str,
    to: &str,
    ledger: LedgerKind,
) -> Result<(Decimal, Decimal)> {
    let (mut revenue, mut cost) = (Decimal::ZERO, Decimal::ZERO);
    for entry in ledger::entries_in_ledger(handle, Some(from), to, ledger).await? {
        for line in &entry.lines {
            let code = line.account.as_str();
            if under(code, "600") || under(code, "601") {
                revenue += line.credit - line.debit;
            } else if under(code, "610") {
                revenue -= line.debit - line.credit;
            } else if under(code, "621") {
                cost += line.debit - line.credit;
            }
        }
    }
    Ok((revenue, cost))
}

fn share(margin: Decimal, revenue: Decimal) -> Option<Decimal> {
    (!revenue.is_zero()).then(|| {
        xlarge_platform::money::Rounding::HalfUp.apply(margin * Decimal::from(100) / revenue, 1)
    })
}

#[derive(Default)]
struct Sum {
    name: String,
    revenue: Decimal,
    cost: Decimal,
}

fn rows(sums: BTreeMap<String, Sum>) -> Vec<Earned> {
    let mut out: Vec<Earned> = sums
        .into_iter()
        .map(|(key, sum)| {
            let margin = sum.revenue - sum.cost;
            Earned {
                key,
                name: sum.name,
                revenue: sum.revenue,
                cost: sum.cost,
                share: share(margin, sum.revenue),
                margin,
            }
        })
        .collect();
    out.sort_by(|a, b| b.revenue.cmp(&a.revenue).then_with(|| a.key.cmp(&b.key)));
    out
}

/// The period's profitability in VUK, the default ledger (spec 204).
pub async fn profitability(ctx: &Ctx, period: Period) -> Result<Profitability> {
    profitability_in(ctx, period, LedgerKind::VUK).await
}

/// The period's profitability in one ledger.
pub async fn profitability_in(
    ctx: &Ctx,
    period: Period,
    ledger: LedgerKind,
) -> Result<Profitability> {
    let handle = ctx.handle();
    let day = |date: chrono::NaiveDate| date.format("%Y-%m-%d").to_string();
    let (from, to) = (day(period.from), day(period.to));
    let (revenue, cost) = books(handle, &from, &to, ledger).await?;
    let (revenue_before, cost_before) = books(
        handle,
        &day(period.before_from),
        &day(period.before_to),
        ledger,
    )
    .await?;
    let margin = revenue - cost;
    let margin_before = revenue_before - cost_before;

    let mut by_product: BTreeMap<String, Sum> = BTreeMap::new();
    let mut by_customer: BTreeMap<String, Sum> = BTreeMap::new();
    let sold = xlarge_module_invoice::published::sold_with_bookings(
        handle,
        &from,
        &to,
        |document| async move {
            Ok(crate::posting::standing(handle, &document)
                .await?
                .map(|entry| entry.gross))
        },
    )
    .await?;
    for line in sold {
        let key = line.product.clone().unwrap_or_default();
        let product = by_product.entry(key).or_default();
        if product.name.is_empty() {
            product.name = line.description.clone();
        }
        product.revenue += line.net;
        let customer = by_customer.entry(line.partner.clone()).or_default();
        if customer.name.is_empty() {
            customer.name = line.partner_name.clone();
        }
        customer.revenue += line.net;
    }
    let places = intake::places(ctx).await?;
    for kept in intake::kept_between(ctx, &from, &to).await? {
        let sign = match kept.profile.as_str() {
            "delivery.cost" => Decimal::ONE,
            "return.cost" => Decimal::NEGATIVE_ONE,
            _ => continue,
        };
        for line in &kept.lines {
            let cost = sign * intake::rounded(line.cost, places);
            let product = by_product.entry(line.sku.clone()).or_default();
            // The product's own name, where the goods said it.
            product.name = line.name.clone();
            product.cost += cost;
            let customer = by_customer
                .entry(kept.partner.clone().unwrap_or_default())
                .or_default();
            if customer.name.is_empty() {
                customer.name = kept.partner_name.clone().unwrap_or_default();
            }
            customer.cost += cost;
        }
    }
    Ok(Profitability {
        revenue_change: Period::change_of(revenue, revenue_before),
        cost_change: Period::change_of(cost, cost_before),
        margin_change: Period::change_of(margin, margin_before),
        share: share(margin, revenue),
        by_product: rows(by_product),
        by_customer: rows(by_customer),
        period,
        ledger,
        revenue,
        cost,
        margin,
        revenue_before,
        margin_before,
    })
}

/// What customers owed at the end of a day: the balance of 120.
async fn owed_on(handle: &Handle, day: &str) -> Result<Decimal> {
    let mut owed = Decimal::ZERO;
    for entry in ledger::entries_in(handle, None, day).await? {
        for line in &entry.lines {
            if under(&line.account, "120") {
                owed += line.debit - line.credit;
            }
        }
    }
    Ok(owed)
}

/// The ledger on the management overview (spec 079): the period's revenue and
/// gross margin, what customers owe at its end, each against the period
/// before; and the workspace's own figures for the month the period ends in,
/// against their targets.
pub async fn overview(ctx: &Ctx, period: &Period) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let day = |date: chrono::NaiveDate| date.format("%Y-%m-%d").to_string();
    let (revenue, cost) =
        books(handle, &day(period.from), &day(period.to), LedgerKind::VUK).await?;
    let (revenue_before, cost_before) = books(
        handle,
        &day(period.before_from),
        &day(period.before_to),
        LedgerKind::VUK,
    )
    .await?;
    let owed = owed_on(handle, &day(period.to)).await?;
    let owed_before = owed_on(handle, &day(period.before_to)).await?;
    let month = period.to.format("%Y-%m").to_string();
    let kpis = crate::kpi::of_month(handle, &month).await?;
    Ok(serde_json::json!({
        "revenue": revenue,
        "revenueChange": Period::change_of(revenue, revenue_before),
        "margin": revenue - cost,
        "marginChange": Period::change_of(revenue - cost, revenue_before - cost_before),
        "owed": owed,
        "owedChange": Period::change_of(owed, owed_before),
        "month": month,
        "kpis": kpis,
        "hasKpis": !kpis.is_empty(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_is_under_its_own_code_and_its_sub_accounts_only() {
        assert!(under("600", "600"));
        assert!(under("600.01", "600"));
        assert!(!under("6001", "600"));
        assert!(!under("601", "600"));
    }
}
