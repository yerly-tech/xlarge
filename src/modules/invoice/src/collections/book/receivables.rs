use std::collections::BTreeMap;

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::page::{Listing, Page};

use crate::model::{AgingRow, Credit, Receivable, ReceivableFilter};

use super::book;

/// The issued invoices still open, newest first — every one when asked
/// (374) — searched by number or customer.
pub async fn receivables(
    ctx: &Ctx,
    filter: ReceivableFilter,
    query: Option<&str>,
) -> Result<Listing<Receivable>> {
    receivables_with(ctx, filter, query, None).await
}

/// The same list, as a screen or the palette asks it: a searched page takes
/// what the index found and no more than the page asked for (spec 165).
pub async fn receivables_page(
    ctx: &Ctx,
    filter: ReceivableFilter,
    page: Page,
) -> Result<Listing<Receivable>> {
    let limit = page.searched().map(|_| page.limit());
    receivables_with(ctx, filter, page.searched(), limit).await
}

async fn receivables_with(
    ctx: &Ctx,
    filter: ReceivableFilter,
    query: Option<&str>,
    limit: Option<u32>,
) -> Result<Listing<Receivable>> {
    let every = filter.show.as_deref() == Some("all");
    let wanted = query.map(xlarge_platform::import::fold);
    Ok(Listing {
        rows: book(ctx, query.map(|query| (query, limit)))
            .await?
            .into_iter()
            .filter(|row| every || row.open > Decimal::ZERO)
            .filter(|row| {
                wanted.as_deref().is_none_or(|wanted| {
                    xlarge_platform::import::fold(row.number.as_deref().unwrap_or(""))
                        .contains(wanted)
                        || xlarge_platform::import::fold(&row.customer_name).contains(wanted)
                })
            })
            .collect(),
        next_cursor: None,
    })
}

/// What the workspace owes its customers: returns past what was open, one row
/// per customer and currency.
pub async fn credits(ctx: &Ctx) -> Result<Listing<Credit>> {
    let mut rows: BTreeMap<(String, String), Credit> = BTreeMap::new();
    for row in book(ctx, None).await? {
        if row.credit.is_zero() {
            continue;
        }
        let credit = rows
            .entry((row.partner.clone(), row.currency.clone()))
            .or_insert_with(|| Credit {
                id: row.partner.clone(),
                customer_name: row.customer_name.clone(),
                currency: row.currency.clone(),
                credit: Decimal::ZERO,
                invoices: String::new(),
            });
        credit.credit += row.credit;
        if !credit.invoices.is_empty() {
            credit.invoices.push_str(", ");
        }
        credit
            .invoices
            .push_str(row.number.as_deref().unwrap_or(""));
    }
    Ok(Listing {
        rows: rows.into_values().collect(),
        next_cursor: None,
    })
}

/// Each customer's open amount in each currency by how long past due — not
/// yet due, 1–30, 31–60, 61–90 and over 90 days — the total the sum of those,
/// and their credit in a column of its own (373, 376, 377). A customer is one
/// row however often their name changed, under the name of their newest open
/// invoice; two customers of one name are two.
pub async fn aging(ctx: &Ctx) -> Result<Listing<AgingRow>> {
    let mut rows: BTreeMap<(String, String), AgingRow> = BTreeMap::new();
    for row in book(ctx, None).await? {
        if row.open.is_zero() && row.credit.is_zero() {
            continue;
        }
        let aged = rows
            .entry((row.partner.clone(), row.currency.clone()))
            .or_insert_with(|| AgingRow {
                id: row.partner.clone(),
                customer_name: row.customer_name.clone(),
                currency: row.currency.clone(),
                not_due: Decimal::ZERO,
                days_1_30: Decimal::ZERO,
                days_31_60: Decimal::ZERO,
                days_61_90: Decimal::ZERO,
                over_90: Decimal::ZERO,
                total: Decimal::ZERO,
                credit: Decimal::ZERO,
            });
        let bucket = match row.days_overdue {
            0 => &mut aged.not_due,
            1..=30 => &mut aged.days_1_30,
            31..=60 => &mut aged.days_31_60,
            61..=90 => &mut aged.days_61_90,
            _ => &mut aged.over_90,
        };
        *bucket += row.open;
        aged.total += row.open;
        aged.credit += row.credit;
    }
    let mut rows: Vec<AgingRow> = rows.into_values().collect();
    rows.sort_by(|a, b| (&a.customer_name, &a.currency).cmp(&(&b.customer_name, &b.currency)));
    Ok(Listing {
        rows,
        next_cursor: None,
    })
}
