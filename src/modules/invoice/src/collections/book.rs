use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Listing, Page};

use crate::model::{AgingRow, Credit, Receivable, ReceivableFilter};

use super::{Owed, THROUGH_INVOICE, gross_of, part_of};

/// The receivables' searched rows: the issued ones, found by the state index
/// before the word is checked, so a palette ask does not read every draft
/// (spec 165).
pub const RECEIVABLES_SEARCH: &str = "state = 'issued' \
     AND (number @@ $query OR customer_name @@ $query)";

/// The book narrowed by the same full-text index the invoices list uses
/// (spec 165), and no more heads than the page asked for: reading every issued
/// invoice and filtering in Rust is the scan this spec removes.
pub(super) async fn read_book_searched(
    ctx: &Ctx,
    text: &str,
    limit: Option<u32>,
) -> Result<(
    Vec<BookHead>,
    Vec<BookCharge>,
    Vec<BookPaid>,
    Vec<BookBack>,
    Vec<BookCredit>,
)> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, record::id(partner) AS partner, customer_name,
                    currency, places, rounding ?? 0dec AS rounding, issued_on, due_on
                 FROM invoice WITH INDEX invoice_state
                 WHERE {RECEIVABLES_SEARCH}{READ_AND} LIMIT $limit;
             SELECT record::id(invoice) AS invoice, qty, unit_price, discount, vat_rate,
                    withholding_fraction, line_kind ?? 'product' AS line_kind, signed_gross, position,
                    loyalty_discount ?? 0 AS loyalty_discount, issued_net, issued_vat, issued_withheld
                 FROM invoice_line WHERE invoice.state = 'issued' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, amount
                 FROM invoice_payment WHERE voided_at = NONE AND invoice.state = 'issued' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.withholding_fraction AS withholding_fraction,
                    line.issued_net AS issued_net, line.issued_vat AS issued_vat,
                    line.issued_withheld AS issued_withheld
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, net, line.vat_rate AS vat_rate,
                    line.vat_formula AS vat_formula, line.issued_net AS issued_net,
                    line.issued_vat AS issued_vat, document.direction AS direction
                 FROM invoice_note_line
                 WHERE document.direction IN ['credit', 'debit'] AND invoice.state = 'issued' AND {THROUGH_INVOICE};"
        ))
        .bind(("query", text.to_string()))
        .bind(("limit", limit.unwrap_or(u32::MAX)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<BookHead> = response.take(0).map_err(AppError::from)?;
    let charged: Vec<BookCharge> = response.take(1).map_err(AppError::from)?;
    let paid: Vec<BookPaid> = response.take(2).map_err(AppError::from)?;
    let back: Vec<BookBack> = response.take(3).map_err(AppError::from)?;
    let credits: Vec<BookCredit> = response.take(4).map_err(AppError::from)?;
    Ok((heads, charged, paid, back, credits))
}

/// The whole book, newest first: what the receivables, credits and aging show
/// when nobody has typed a search.
pub(super) async fn read_book_all(
    ctx: &Ctx,
) -> Result<(
    Vec<BookHead>,
    Vec<BookCharge>,
    Vec<BookPaid>,
    Vec<BookBack>,
    Vec<BookCredit>,
)> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, record::id(partner) AS partner, customer_name,
                    currency, places, rounding ?? 0dec AS rounding, issued_on, due_on
                 FROM invoice WHERE state = 'issued'{READ_AND} ORDER BY id DESC;
             SELECT record::id(invoice) AS invoice, qty, unit_price, discount, vat_rate,
                    withholding_fraction, line_kind ?? 'product' AS line_kind, signed_gross, position,
                    loyalty_discount ?? 0 AS loyalty_discount, issued_net, issued_vat, issued_withheld
                 FROM invoice_line WHERE invoice.state = 'issued' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, amount
                 FROM invoice_payment WHERE voided_at = NONE AND invoice.state = 'issued' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.withholding_fraction AS withholding_fraction,
                    line.issued_net AS issued_net, line.issued_vat AS issued_vat,
                    line.issued_withheld AS issued_withheld
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, net, line.vat_rate AS vat_rate,
                    line.vat_formula AS vat_formula, line.issued_net AS issued_net,
                    line.issued_vat AS issued_vat, document.direction AS direction
                 FROM invoice_note_line
                 WHERE document.direction IN ['credit', 'debit'] AND invoice.state = 'issued' AND {THROUGH_INVOICE};",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<BookHead> = response.take(0).map_err(AppError::from)?;
    let charged: Vec<BookCharge> = response.take(1).map_err(AppError::from)?;
    let paid: Vec<BookPaid> = response.take(2).map_err(AppError::from)?;
    let back: Vec<BookBack> = response.take(3).map_err(AppError::from)?;
    let credits: Vec<BookCredit> = response.take(4).map_err(AppError::from)?;
    Ok((heads, charged, paid, back, credits))
}

/// A row of the book's head query, its lines, and its payments.
#[derive(Deserialize, SurrealValue)]
pub(super) struct BookHead {
    pub(super) id: String,
    number: Option<String>,
    partner: String,
    customer_name: String,
    currency: String,
    places: i64,
    rounding: Decimal,
    issued_on: Option<String>,
    due_on: String,
}
#[derive(Deserialize, SurrealValue)]
pub(super) struct BookCharge {
    pub(super) invoice: String,
    qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
    withholding_fraction: Option<Decimal>,
    line_kind: String,
    signed_gross: Option<Decimal>,
    position: i64,
    loyalty_discount: i64,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    issued_withheld: Option<Decimal>,
}
impl BookCharge {
    /// What the line kept when its invoice was issued: net, VAT, withholding.
    fn kept(&self) -> Option<(Decimal, Decimal, Decimal)> {
        Some((self.issued_net?, self.issued_vat?, self.issued_withheld?))
    }
}
/// A returned quantity, with the line it came back from.
#[derive(Deserialize, SurrealValue)]
pub(super) struct BookBack {
    pub(super) invoice: String,
    qty: Decimal,
    line_qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
    withholding_fraction: Option<Decimal>,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    issued_withheld: Option<Decimal>,
}
#[derive(Deserialize, SurrealValue)]
pub(super) struct BookPaid {
    pub(super) invoice: String,
    amount: Decimal,
}
#[derive(Deserialize, SurrealValue)]
pub(super) struct BookCredit {
    pub(super) invoice: String,
    net: Decimal,
    vat_rate: Decimal,
    vat_formula: Option<String>,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    direction: String,
}

/// The lines' gross and the VAT withheld, when the workspace's tax policy is
/// not today's. A down-payment line keeps the signed gross it was paid at.
/// The other lines go through the same engine the invoice screen uses, so a
/// price that already includes the tax, and a document rounded once, are one
/// amount here and there (spec 178).
fn policy_document(
    lines: &[&BookCharge],
    policy: &crate::tax_engine::Policy,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    use crate::tax_engine::{Charge, TaxLine};
    let mut ordered: Vec<&BookCharge> = lines.to_vec();
    ordered.sort_by_key(|line| line.position);
    let mut gross = Decimal::ZERO;
    let mut inputs = Vec::new();
    for line in ordered {
        if line.line_kind == "down_payment" {
            gross += line.signed_gross.unwrap_or(Decimal::ZERO);
            continue;
        }
        let mut charges = vec![Charge {
            code: "kdv".into(),
            group: "kdv".into(),
            percent: line.vat_rate,
            per_unit: Decimal::ZERO,
            sequence: 10,
            on_taxes: false,
            slices: Vec::new(),
            formula: None,
        }];
        if let Some(fraction) = line
            .withholding_fraction
            .filter(|fraction| !fraction.is_zero())
        {
            charges.push(Charge {
                code: "withholding".into(),
                group: "withholding".into(),
                percent: xlarge_platform::formula::multiply(fraction, Decimal::ONE_HUNDRED)?,
                per_unit: Decimal::ZERO,
                sequence: 20,
                on_taxes: true,
                slices: Vec::new(),
                formula: None,
            });
        }
        inputs.push(TaxLine {
            qty: line.qty,
            unit_price: line.unit_price,
            discount: line.discount,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges,
        });
    }
    let mut withheld = Decimal::ZERO;
    if !inputs.is_empty() {
        for worked in crate::tax_engine::compute(&inputs, policy, places)? {
            gross += worked.gross;
            withheld += worked.of_group("withholding");
        }
    }
    gross.rescale(places);
    withheld.rescale(places);
    Ok((gross, withheld))
}

/// Every issued invoice with what was paid and returned against it: the one
/// read the receivables, the credits and the aging are drawn from. Drafts and
/// cancelled invoices are not owed anything (376).
async fn book(ctx: &Ctx, search: Option<(&str, Option<u32>)>) -> Result<Vec<Receivable>> {
    let (heads, charged, paid, back, credits) = match search {
        Some((text, limit)) => read_book_searched(ctx, text, limit).await?,
        None => read_book_all(ctx).await?,
    };
    let places: BTreeMap<&str, u32> = heads
        .iter()
        .map(|head| (head.id.as_str(), u32::try_from(head.places).unwrap_or(2)))
        .collect();
    let policy = crate::tax_engine::policy(ctx.handle()).await?;
    #[derive(Clone, Copy, Default)]
    struct Sums {
        gross: Decimal,
        paid: Decimal,
        returned: Decimal,
        withheld: Decimal,
        returned_withheld: Decimal,
        credited: Decimal,
        debited: Decimal,
    }
    let mut sums: BTreeMap<&str, Sums> = BTreeMap::new();
    // A return is the part of the line it reverses, as the invoice screen
    // prices it, even when the document itself was rounded once.
    for line in &back {
        let Some(at) = places.get(line.invoice.as_str()) else {
            continue;
        };
        let (net, vat, held) = match (line.issued_net, line.issued_vat, line.issued_withheld) {
            (Some(net), Some(vat), Some(held)) => (
                part_of(net, line.qty, line.line_qty, *at)?,
                part_of(vat, line.qty, line.line_qty, *at)?,
                part_of(held, line.qty, line.line_qty, *at)?,
            ),
            _ => {
                let (net, vat) =
                    gross_of(line.qty, line.unit_price, line.discount, line.vat_rate, *at)?;
                let held = crate::invoices::withheld_of(vat, line.withholding_fraction, *at)?;
                (net, vat, held)
            }
        };
        let sum = sums.entry(line.invoice.as_str()).or_default();
        sum.returned += net + vat;
        sum.returned_withheld += held;
    }
    // An issued invoice reads what its lines kept when it was issued: the
    // screen's arithmetic, with the tax policy, a formula tax and a loyalty
    // discount in it. One whose lines kept nothing (an older build's, before
    // its backfill) is worked out again below.
    let mut kept: BTreeMap<&str, Option<(Decimal, Decimal)>> = BTreeMap::new();
    for line in &charged {
        if !places.contains_key(line.invoice.as_str()) {
            continue;
        }
        let entry = kept
            .entry(line.invoice.as_str())
            .or_insert(Some((Decimal::ZERO, Decimal::ZERO)));
        *entry = match (*entry, line.kept()) {
            (Some((gross, withheld)), Some((net, vat, held))) => {
                Some((gross + net + vat, withheld + held))
            }
            _ => None,
        };
    }
    let mut unkept: Vec<&BookCharge> = Vec::new();
    for line in &charged {
        match kept.get(line.invoice.as_str()) {
            Some(Some(_)) | None => {}
            Some(None) => unkept.push(line),
        }
    }
    for (id, figures) in &kept {
        if let Some((gross, withheld)) = figures {
            let sum = sums.entry(id).or_default();
            sum.gross += *gross;
            sum.withheld += *withheld;
        }
    }
    for line in &unkept {
        if line.line_kind == "down_payment" || line.loyalty_discount <= 0 {
            continue;
        }
        let at = places[line.invoice.as_str()];
        sums.entry(line.invoice.as_str()).or_default().gross -=
            xlarge_module_sales::published::money_of(line.loyalty_discount, at);
    }
    if policy.is_today() {
        for line in &unkept {
            let at = places[line.invoice.as_str()];
            let sum = sums.entry(line.invoice.as_str()).or_default();
            if line.line_kind == "down_payment" {
                sum.gross += line.signed_gross.unwrap_or(Decimal::ZERO);
                continue;
            }
            let (net, vat) = gross_of(line.qty, line.unit_price, line.discount, line.vat_rate, at)?;
            let held = crate::invoices::withheld_of(vat, line.withholding_fraction, at)?;
            sum.gross += net + vat;
            sum.withheld += held;
        }
    } else {
        let mut grouped: BTreeMap<&str, Vec<&BookCharge>> = BTreeMap::new();
        for line in &unkept {
            grouped.entry(line.invoice.as_str()).or_default().push(line);
        }
        for (id, lines) in grouped {
            let at = places[id];
            let (gross, withheld) = policy_document(&lines, &policy, at)?;
            let sum = sums.entry(id).or_default();
            sum.gross += gross;
            sum.withheld += withheld;
        }
    }
    for payment in &paid {
        sums.entry(payment.invoice.as_str()).or_default().paid += payment.amount;
    }
    for line in &credits {
        let Some(at) = places.get(line.invoice.as_str()) else {
            continue;
        };
        let kept = line.issued_net.zip(line.issued_vat);
        let (net, vat) = crate::notes::priced(
            line.net,
            line.vat_rate,
            line.vat_formula.as_deref(),
            kept,
            *at,
        )?;
        let sum = sums.entry(line.invoice.as_str()).or_default();
        if line.direction == "debit" {
            sum.debited += net + vat;
        } else {
            sum.credited += net + vat;
        }
    }
    let today = ctx.today().to_string();
    let today = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d")
        .map_err(|_| AppError::internal("invoice.bad_day"))?;
    let mut rows = Vec::with_capacity(heads.len());
    for head in &heads {
        let at = places.get(head.id.as_str()).copied().unwrap_or(2);
        let mut sums = sums.get(head.id.as_str()).copied().unwrap_or_default();
        sums.gross += head.rounding;
        sums.gross.rescale(at);
        sums.withheld.rescale(at);
        sums.credited.rescale(at);
        sums.debited.rescale(at);
        // Collected at the till (spec 088): nothing stays open to chase.
        // What was collected is the gross less any withholding.
        if crate::invoices::paid_by_counter_sale(ctx.handle(), &head.id).await? {
            sums.paid += sums.gross - sums.withheld;
        }
        let owed = Owed::of(
            sums.gross - sums.withheld - sums.credited + sums.debited,
            sums.paid,
            sums.returned - sums.returned_withheld,
            at,
        );
        let gross = sums.gross;
        let withheld = sums.withheld;
        let days_overdue = chrono::NaiveDate::parse_from_str(&head.due_on, "%Y-%m-%d")
            .map(|due| (today - due).num_days().max(0))
            .unwrap_or(0);
        rows.push(Receivable {
            id: head.id.clone(),
            number: head.number.clone(),
            partner: head.partner.clone(),
            customer_name: head.customer_name.clone(),
            currency: head.currency.clone(),
            issued_on: head.issued_on.clone(),
            due_on: head.due_on.clone(),
            days_overdue,
            gross,
            withheld,
            paid: owed.paid,
            returned: owed.returned,
            open: owed.open,
            credit: owed.credit,
            payment_state: owed.state.to_string(),
        });
    }
    Ok(rows)
}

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
/// and their credit in a column of its own (373, 376, 377).
pub async fn aging(ctx: &Ctx) -> Result<Listing<AgingRow>> {
    let mut rows: BTreeMap<(String, String), AgingRow> = BTreeMap::new();
    for row in book(ctx, None).await? {
        if row.open.is_zero() && row.credit.is_zero() {
            continue;
        }
        let aged = rows
            .entry((row.customer_name.clone(), row.currency.clone()))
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
    Ok(Listing {
        rows: rows.into_values().collect(),
        next_cursor: None,
    })
}
