//! What the ledger posts of this module (spec 027): every invoice that was
//! issued, every payment and every customer's return, each with its amounts in
//! the workspace's own currency at the rate its invoice carries, and whether
//! it still stands or was undone — cancelled or voided — and on which day.
//! Our return to a supplier in another currency also carries what its goods
//! took off the stock, so the ledger takes the same off 153 and posts the
//! difference between the two rates to the realised gain or loss.
//! A payment in another currency also carries the difference between that
//! rate and the rate of the day it was paid, for the ledger to post once
//! to the realised gain or loss (spec 178, A8).
//! An invoice written from a counter sale is left out, and so is a payment
//! against it: the sale already posted the revenue, the VAT and the money
//! (spec 088).
//!
//! The ledger asks; this module never writes to it.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

/// One document, as the ledger posts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToPost {
    /// `invoice:<id>`, `payment:<id>`, `fx:<id>`, `return:<id>`, `note:<id>`
    /// or `rounding:<id>`.
    pub document: String,
    /// Which posting profile: `sale.home`, `sale.abroad`, `return.supplier`,
    /// `payment.<method>`, `return.invoice`, `return.slip`, `credit.price`,
    /// `credit.price.abroad`, `debit.note` or `debit.note.abroad`.
    pub profile: String,
    /// The workspace's day it is posted on.
    pub day: String,
    pub partner: String,
    /// What a person reads it as: an invoice's number, a payment's.
    pub reference: String,
    /// It still stands: issued and not cancelled, recorded and not voided.
    pub live: bool,
    /// The day it was undone, when it was.
    pub undone_on: Option<String>,
    /// In the workspace's currency, rounded to its places; gross is net and
    /// VAT added, so an entry built from them balances.
    /// For payments, net is signed and gross is its magnitude.
    pub net: Decimal,
    pub vat: Decimal,
    /// A part inside the net, where a document has one (spec 130: a
    /// payroll's social security), posted by a profile line naming `other`;
    /// `remainder` is the rest of the net. Of our return to a supplier it is
    /// what the goods took off the stock, which may be more than the net: the
    /// net less it is the `gain`, and what it has beyond the net the `loss`.
    /// Nought for an invoice's other documents.
    pub other: Decimal,
    pub gross: Decimal,
    /// The VAT a customer withholds, in the workspace's currency. Nought when
    /// the document withholds nothing. The gross stays the full gross, so a
    /// journal's debits still equal it; what is owed is the gross less this
    /// (spec 163).
    pub withheld: Decimal,
    /// The document's own account, which a profile line naming `*` posts to
    /// (spec 113: an expense's category); none for an invoice's documents.
    pub account: Option<String>,
    /// Its other own account, which a profile line naming `**` posts to
    /// (spec 114: an asset's accumulated depreciation).
    pub contra: Option<String>,
    /// The company whose books this document belongs in. None asks the
    /// request for the company it is working in (spec 189).
    pub company: Option<String>,
}

/// A child row is kept with its invoice. The child has no company of its own.
const THROUGH_INVOICE: &str = "($xl_open = true OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)";

/// The account a payment's money sits in, the same one its profile names.
fn cash_account(method: &str) -> &'static str {
    match method {
        "transfer" | "card" => "102",
        "cheque" => "101",
        _ => "100",
    }
}

fn in_base(amount: Decimal, rate: Option<Decimal>, places: u32) -> Decimal {
    let mut base = Rounding::HalfUp.apply(amount * rate.unwrap_or(Decimal::ONE), places);
    base.rescale(places);
    base
}

fn day_of(instant: &str, timezone: &str) -> Option<String> {
    chrono::DateTime::parse_from_rfc3339(instant)
        .ok()
        .map(|at| {
            xlarge_platform::clock::LocalDay::of(at.with_timezone(&chrono::Utc), timezone)
                .to_string()
        })
}

#[derive(Deserialize, SurrealValue)]
struct Paid {
    id: String,
    partner: String,
    paid_on: String,
    amount: Decimal,
    version: i64,
    method: String,
    reference: Option<String>,
    invoice_number: Option<String>,
    invoice: String,
    voided_at: Option<String>,
    rate: Option<Decimal>,
    currency: String,
    base_currency: String,
    company: String,
}

#[derive(Deserialize, SurrealValue)]
struct Of {
    id: String,
    partner: String,
    rate: Option<Decimal>,
    base_currency: String,
    company: String,
}

/// Only converted documents need a lookup for historical rounding.
async fn foreign_booking<F: Future<Output = Result<Option<Decimal>>>>(
    document: &str,
    rate: Option<Decimal>,
    booked: &impl Fn(String) -> F,
) -> Result<Option<Decimal>> {
    if rate.is_some() {
        booked(document.to_owned()).await
    } else {
        Ok(None)
    }
}

/// A standing invoice can still carry the old sum of separately converted
/// net and VAT. A supplier return can also have a separate loss in its debit.
async fn base_totals<F: Future<Output = Result<Option<Decimal>>>>(
    document: &str,
    net: Decimal,
    vat: Decimal,
    rate: Option<Decimal>,
    places: u32,
    booked: &impl Fn(String) -> F,
) -> Result<(Decimal, Decimal)> {
    let gross = in_base(net + vat, rate, places);
    let vat = in_base(vat, rate, places);
    if let Some(previous) = foreign_booking(document, rate, booked).await?
        && previous == in_base(net, rate, places) + vat
    {
        return Ok((previous, vat));
    }
    Ok((gross, vat))
}

struct Receivable {
    remaining: Decimal,
    base: Decimal,
    closing_adjustment: Option<usize>,
}

/// Every document the ledger posts, in the workspace's currency; days that
/// are instants are read in `timezone`.
pub async fn to_post(handle: &Handle, timezone: &str) -> Result<Vec<ToPost>> {
    to_post_with_bookings(handle, timezone, |_| async { Ok(None) }).await
}

/// The ledger supplies the gross of any standing entry so rounding changes
/// apply only to new postings.
pub async fn to_post_with_bookings<F: Future<Output = Result<Option<Decimal>>>>(
    handle: &Handle,
    timezone: &str,
    booked: impl Fn(String) -> F,
) -> Result<Vec<ToPost>> {
    let mut receivables = std::collections::HashMap::new();
    let mut out = Vec::new();
    let mut places: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let mut places_of = async |currency: &str| -> Result<u32> {
        if let Some(found) = places.get(currency) {
            return Ok(*found);
        }
        let found = crate::invoices::places_of(handle, currency).await?;
        places.insert(currency.to_string(), found);
        Ok(found)
    };

    let (open, companies) = company::bound(handle);
    // Invoices that were issued: those standing, and those cancelled since.
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice
             WHERE number != NONE AND brought != true {READ_AND} ORDER BY number"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let issued: Vec<String> = response.take(0).map_err(AppError::from)?;
    // What the goods of our returns took off the stock, asked of purchase
    // once, at the first return that needs it.
    let mut sent_back: Option<std::collections::HashMap<String, Decimal>> = None;
    for id in issued {
        // A counter sale already posted the revenue, the VAT and the money
        // (spec 088). Issuing the draft must not post them again.
        if crate::invoices::paid_by_counter_sale(handle, &id).await? {
            continue;
        }
        let invoice = crate::invoices::get(handle, &id).await?;
        let company = crate::invoices::company_of(handle, &id).await?;
        let row = &invoice.row;
        let places = places_of(&row.base_currency).await?;
        let document = format!("invoice:{id}");
        let (gross, vat) = base_totals(
            &document,
            invoice.net,
            invoice.vat,
            row.rate,
            places,
            &booked,
        )
        .await?;
        let net = gross - vat;
        let withheld = in_base(invoice.withheld, row.rate, places);
        // Our return's goods left the shelf at the rate they came in at; its
        // net is at the rate of its own day. In the workspace's own currency
        // there is no rate to differ by, and the net is what is posted.
        let other = if row.kind != "return" {
            Decimal::ZERO
        } else if row.currency.eq_ignore_ascii_case(&row.base_currency) {
            net
        } else {
            let values = match &mut sent_back {
                Some(values) => values,
                none => none.insert(crate::purchases::sent_back(handle).await?),
            };
            values
                .get(&id)
                .map_or(net, |value| in_base(*value, None, places))
        };
        out.push(ToPost {
            document,
            profile: if row.kind == "return" {
                "return.supplier".into()
            } else if row.profile.as_deref() == Some("export") {
                "sale.abroad".into()
            } else {
                "sale.home".into()
            },
            day: row
                .issued_on
                .clone()
                .unwrap_or_else(|| row.written_on.clone()),
            partner: row.partner.clone(),
            reference: row.number.clone().unwrap_or_default(),
            live: row.state == "issued",
            undone_on: row.cancelled_on.clone(),
            net,
            vat,
            other,
            gross,
            withheld,
            account: None,
            contra: None,
            company: Some(company.clone()),
        });
        // The cash-rounding plug, posted apart so 600 and 391 stay the
        // lines' own amounts (spec 178). A counter sale was skipped above:
        // the till already posted the money.
        let rounding = in_base(row.rounding, row.rate, places);
        if row.rate.is_some() && row.kind != "return" {
            receivables.insert(
                id.clone(),
                Receivable {
                    remaining: invoice.open + invoice.paid - invoice.credit,
                    base: gross - withheld + rounding,
                    closing_adjustment: None,
                },
            );
        }
        if row.kind == "sale" && !row.rounding.is_zero() {
            let amount = rounding.abs();
            if !amount.is_zero() {
                out.push(ToPost {
                    document: format!("rounding:{id}"),
                    profile: if row.rounding.is_sign_positive() {
                        "sale.rounding.up".into()
                    } else {
                        "sale.rounding.down".into()
                    },
                    day: row
                        .issued_on
                        .clone()
                        .unwrap_or_else(|| row.written_on.clone()),
                    partner: row.partner.clone(),
                    reference: row.number.clone().unwrap_or_default(),
                    live: row.state == "issued",
                    undone_on: row.cancelled_on.clone(),
                    net: amount,
                    vat: Decimal::ZERO,
                    other: Decimal::ZERO,
                    gross: amount,
                    withheld: Decimal::ZERO,
                    account: row.rounding_account.clone(),
                    contra: None,
                    company: Some(company.clone()),
                });
            }
        }
    }

    // Count returns and notes before settling payments, but keep their
    // journal entries after payments for same-day partner statements.
    let mut adjustments = Vec::new();
    // A customer's returns, at their invoice's rate.
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(invoice.partner) AS partner,
                    invoice.rate AS rate, invoice.base_currency AS base_currency,
                    record::id(invoice.company ?? type::record('company', 'the')) AS company
             FROM invoice_return WHERE invoice.brought != true AND {THROUGH_INVOICE} ORDER BY id",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let returns: Vec<Of> = response.take(0).map_err(AppError::from)?;
    for of in returns {
        let back = crate::collections::get_return(handle, &of.id).await?;
        let places = places_of(&of.base_currency).await?;
        let document = format!("return:{}", of.id);
        let previous = foreign_booking(&document, of.rate, &booked).await?;
        let vat = in_base(back.vat, of.rate, places);
        let mut gross = in_base(back.gross, of.rate, places);
        // A return can grow by another line. Keep an unchanged entry,
        // including one that took a closing cent or used the old net rule.
        if let Some(amount) = previous
            && (back.lines.len() == 1 || amount == in_base(back.net, of.rate, places) + vat)
        {
            gross = amount;
        }
        let net = gross - vat;
        // What came back withholds its part of the returned line's
        // withholding, as the book counts it.
        let held = back.lines.iter().map(|line| line.withheld).sum();
        let withheld = in_base(held, of.rate, places);
        if back.row.live
            && let Some(owed) = receivables.get_mut(&back.row.invoice)
        {
            owed.base -= gross - withheld;
            if previous != Some(gross) && gross > withheld {
                owed.closing_adjustment = Some(adjustments.len());
            }
        }
        adjustments.push(ToPost {
            document,
            profile: if back.row.document_kind == "return_invoice" {
                "return.invoice".into()
            } else {
                "return.slip".into()
            },
            day: back.row.document_on.clone(),
            partner: of.partner,
            reference: back.row.document_number.clone(),
            live: back.row.live,
            undone_on: back
                .row
                .voided_at
                .as_deref()
                .and_then(|at| day_of(at, timezone)),
            net,
            vat,
            other: Decimal::ZERO,
            gross,
            withheld,
            account: None,
            contra: None,
            company: Some(of.company.clone()),
        });
    }

    // A price note (spec 178). Amounts, not quantities. A credit reverses
    // the revenue the sale posted (600, or 601 when the original was an
    // export) and the output VAT. A debit adds the same revenue and VAT.
    // Neither is a goods return, so neither is `return.cost` or
    // `delivery.cost`, and stock does not move.
    for id in crate::notes::all_ids(handle).await? {
        let note = crate::notes::get(handle, &id).await?;
        let company = match crate::invoices::company_of(handle, &note.invoice).await {
            Ok(company) => company,
            Err(err) if err.code == "invoice.no_such_invoice" => continue,
            Err(err) => return Err(err),
        };
        let places = places_of(&note.base_currency).await?;
        let document = format!("note:{id}");
        let previous = foreign_booking(&document, note.rate, &booked).await?;
        let gross = previous.unwrap_or_else(|| in_base(note.gross, note.rate, places));
        let vat = in_base(note.vat, note.rate, places);
        let net = gross - vat;
        if let Some(owed) = receivables.get_mut(&note.invoice) {
            if note.direction == "debit" {
                owed.base += gross;
            } else {
                owed.base -= gross;
                if previous.is_none() {
                    owed.closing_adjustment = Some(adjustments.len());
                }
            }
        }
        let abroad = note.profile == "export";
        let profile = match (note.direction.as_str(), abroad) {
            ("debit", true) => "debit.note.abroad",
            ("debit", false) => "debit.note",
            (_, true) => "credit.price.abroad",
            (_, false) => "credit.price",
        };
        adjustments.push(ToPost {
            document,
            profile: profile.into(),
            day: note.issued_on.clone(),
            partner: note.partner.clone(),
            reference: note.number.clone(),
            live: true,
            undone_on: None,
            net,
            vat,
            other: Decimal::ZERO,
            gross,
            withheld: Decimal::ZERO,
            account: None,
            contra: None,
            company: Some(company),
        });
    }

    // Payments, at their invoice's rate.
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(invoice.partner) AS partner, paid_on,
                    amount, version, created_at, method, reference, invoice.number AS invoice_number,
                    record::id(invoice) AS invoice,
                    IF voided_at = NONE THEN NONE ELSE <string> voided_at END AS voided_at,
                    invoice.rate AS rate, invoice.currency AS currency,
                    invoice.base_currency AS base_currency,
                    record::id(invoice.company ?? type::record('company', 'the')) AS company
             FROM invoice_payment WHERE invoice.brought != true AND {THROUGH_INVOICE}
             ORDER BY created_at, id",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let paid: Vec<Paid> = response.take(0).map_err(AppError::from)?;
    let mut payments = Vec::with_capacity(paid.len());
    for payment in paid {
        if crate::invoices::paid_by_counter_sale(handle, &payment.invoice).await? {
            continue;
        }
        let places = places_of(&payment.base_currency).await?;
        let document = format!("payment:{}", payment.id);
        let mut invoice_base = in_base(payment.amount, payment.rate, places);
        // Apply live payments in recording order, even when backdated. An
        // unchanged payment keeps its booked amount. A refund changes it.
        if payment.voided_at.is_none()
            && let Some(owed) = receivables.get_mut(&payment.invoice)
        {
            owed.remaining -= payment.amount;
            if payment.version == 1
                && let Some(previous) = booked(document.clone()).await?
            {
                invoice_base = previous;
            } else if owed.remaining.is_zero() {
                invoice_base = owed.base;
            }
            owed.base -= invoice_base;
        }
        payments.push((payment, document, invoice_base, places));
    }
    // If the payments were already booked, a new return or credit can
    // close the invoice instead. Only its net and receivable absorb the gap.
    for owed in receivables.values() {
        if owed.remaining.is_zero()
            && let Some(index) = owed.closing_adjustment
        {
            adjustments[index].gross += owed.base;
            adjustments[index].net += owed.base;
        }
    }
    payments.sort_by(|(a, ..), (b, ..)| (&a.paid_on, &a.id).cmp(&(&b.paid_on, &b.id)));
    for (payment, document, invoice_base, places) in payments {
        let reference = payment
            .reference
            .clone()
            .or(payment.invoice_number.clone())
            .unwrap_or_default();
        let undone = payment
            .voided_at
            .as_deref()
            .and_then(|at| day_of(at, timezone));
        out.push(ToPost {
            document,
            profile: format!("payment.{}", payment.method),
            day: payment.paid_on.clone(),
            partner: payment.partner.clone(),
            reference: reference.clone(),
            live: payment.voided_at.is_none(),
            undone_on: undone.clone(),
            net: invoice_base,
            vat: Decimal::ZERO,
            other: Decimal::ZERO,
            gross: invoice_base.abs(),
            withheld: Decimal::ZERO,
            account: None,
            contra: None,
            company: Some(payment.company.clone()),
        });
        // The money arrived at the rate of the payment day. The payment
        // above clears the receivable at the invoice's rate. What is left
        // is the realised difference, posted once as its own document.
        let paid_rate = if payment
            .currency
            .eq_ignore_ascii_case(&payment.base_currency)
        {
            payment.rate
        } else {
            match xlarge_module_currency::published::rate_on(
                handle,
                &payment.currency,
                &payment.paid_on,
            )
            .await?
            {
                Some(found) => Some(found.rate),
                None => payment.rate,
            }
        };
        let cash = in_base(payment.amount, paid_rate, places);
        let difference = cash - invoice_base;
        // A void must also retire an earlier rounding gain or loss, even
        // when converting the voided amount on its own gives no difference.
        if difference.is_zero() && payment.voided_at.is_none() {
            continue;
        }
        let gain = difference > Decimal::ZERO;
        let mut gross = difference.abs();
        gross.rescale(places);
        out.push(ToPost {
            document: format!("fx:{}", payment.id),
            profile: if gain { "fx.gain" } else { "fx.loss" }.into(),
            day: payment.paid_on.clone(),
            partner: payment.partner.clone(),
            reference,
            live: payment.voided_at.is_none(),
            undone_on: undone,
            net: Decimal::ZERO,
            vat: Decimal::ZERO,
            other: Decimal::ZERO,
            gross,
            withheld: Decimal::ZERO,
            account: Some(cash_account(&payment.method).into()),
            contra: None,
            company: Some(payment.company.clone()),
        });
    }

    out.extend(adjustments);
    Ok(out)
}

/// One line of what was sold, as a profit is read from it (spec 079).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sold {
    /// The product's SKU, when the line names one.
    pub product: Option<String>,
    /// What the line says it was.
    pub description: String,
    /// The customer, by id, and their name as the invoice carries it.
    pub partner: String,
    pub partner_name: String,
    /// Without VAT, in the workspace's currency; below nought for what a
    /// customer returned.
    pub net: Decimal,
    /// How many. Below nought for what a customer returned. A price note
    /// moves the net and not the quantity: it is a price, not goods.
    pub qty: Decimal,
}

/// Lines turned into the workspace's currency, the rounding put on the
/// largest, so they add up to what the whole document posts.
fn in_base_lines(
    nets: &[Decimal],
    vat: Decimal,
    rate: Option<Decimal>,
    places: u32,
    booked: Option<Decimal>,
) -> Vec<Decimal> {
    let gross = booked
        .unwrap_or_else(|| in_base(nets.iter().copied().sum::<Decimal>() + vat, rate, places));
    let whole = gross - in_base(vat, rate, places);
    let mut out: Vec<Decimal> = nets.iter().map(|net| in_base(*net, rate, places)).collect();
    let gap = whole - out.iter().copied().sum::<Decimal>();
    if let Some(largest) = (0..out.len()).max_by_key(|at| out[*at].abs()) {
        out[largest] += gap;
    }
    out
}

/// What was sold between two days, both counted, line by line: the lines of
/// every sale invoice issued and standing, and, below nought, of every
/// customer's return standing — each document's lines adding up to what the
/// ledger posts for it, so a profit by product or customer meets the books.
pub async fn sold(handle: &Handle, from: &str, to: &str) -> Result<Vec<Sold>> {
    sold_with_bookings(handle, from, to, |_| async { Ok(None) }).await
}

/// Allocate the standing gross less converted VAT, including legacy amounts
/// and closing adjustments, across the same lines as the original sale.
pub async fn sold_with_bookings<F: Future<Output = Result<Option<Decimal>>>>(
    handle: &Handle,
    from: &str,
    to: &str,
    booked: impl Fn(String) -> F,
) -> Result<Vec<Sold>> {
    let mut out = Vec::new();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice
             WHERE number != NONE AND state = 'issued' AND kind = 'sale'
               AND issued_on >= $from AND issued_on <= $to{READ_AND}
             ORDER BY number;
             SELECT VALUE record::id(id) FROM invoice_return
             WHERE document_on >= $from AND document_on <= $to AND {THROUGH_INVOICE}
             ORDER BY id;",
        ))
        .bind(("from", from.to_string()))
        .bind(("to", to.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let issued: Vec<String> = response.take(0).map_err(AppError::from)?;
    let returned: Vec<String> = response.take(1).map_err(AppError::from)?;
    let noted = crate::notes::issued_between(handle, from, to).await?;
    for id in issued {
        let invoice = crate::invoices::get(handle, &id).await?;
        let row = &invoice.row;
        let places = crate::invoices::places_of(handle, &row.base_currency).await?;
        let gross = foreign_booking(&format!("invoice:{id}"), row.rate, &booked).await?;
        let nets: Vec<Decimal> = invoice.lines.iter().map(|line| line.net).collect();
        for (line, net) in
            invoice
                .lines
                .iter()
                .zip(in_base_lines(&nets, invoice.vat, row.rate, places, gross))
        {
            out.push(Sold {
                product: line.row.product.clone(),
                description: line.row.description.clone(),
                partner: row.partner.clone(),
                partner_name: row.customer_name.clone(),
                net,
                qty: line.row.qty,
            });
        }
    }
    for id in returned {
        let back = crate::collections::get_return(handle, &id).await?;
        if !back.row.live {
            continue;
        }
        let invoice = crate::invoices::get(handle, &back.row.invoice).await?;
        let row = &invoice.row;
        let places = crate::invoices::places_of(handle, &row.base_currency).await?;
        let gross = foreign_booking(&format!("return:{id}"), row.rate, &booked).await?;
        let nets: Vec<Decimal> = back.lines.iter().map(|line| line.net).collect();
        for (line, net) in back
            .lines
            .iter()
            .zip(in_base_lines(&nets, back.vat, row.rate, places, gross))
        {
            let of = invoice
                .lines
                .iter()
                .find(|sold| sold.row.position == line.row.position);
            out.push(Sold {
                product: of.and_then(|sold| sold.row.product.clone()),
                description: line.row.description.clone(),
                partner: row.partner.clone(),
                partner_name: row.customer_name.clone(),
                net: -net,
                qty: -line.row.qty,
            });
        }
    }
    // A price credit reduces what the product earned, by the note's net.
    // A price debit adds it, so a profit by product meets the books.
    for id in noted {
        let note = crate::notes::get(handle, &id).await?;
        if crate::invoices::company_of(handle, &note.invoice)
            .await
            .is_err()
        {
            continue;
        }
        let places = crate::invoices::places_of(handle, &note.base_currency).await?;
        let gross = foreign_booking(&format!("note:{id}"), note.rate, &booked).await?;
        let nets: Vec<Decimal> = note.lines.iter().map(|line| line.net).collect();
        let sign = if note.direction == "debit" {
            Decimal::ONE
        } else {
            -Decimal::ONE
        };
        for (line, net) in note
            .lines
            .iter()
            .zip(in_base_lines(&nets, note.vat, note.rate, places, gross))
        {
            out.push(Sold {
                product: line.product.clone(),
                description: line.description.clone(),
                partner: note.partner.clone(),
                partner_name: note.customer_name.clone(),
                net: sign * net,
                qty: Decimal::ZERO,
            });
        }
    }
    Ok(out)
}
