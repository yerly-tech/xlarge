//! What the ledger posts of this module (spec 027): every invoice that was
//! issued, every payment, every refund of one and every customer's return, each with its amounts in
//! the workspace's own currency at the rate its invoice carries, and whether
//! it still stands or was undone — cancelled or voided — and on which day.
//! Our return to a supplier in another currency also carries what its goods
//! took off the stock, so the ledger takes the same off 153 and posts the
//! difference between the two rates to the realised gain or loss.
//! A payment in another currency also carries the difference between that
//! rate and the rate of the day it was paid, for the ledger to post once
//! to the realised gain or loss (spec 178, A8).
//! A refund of a payment is a document of its own on its own day, the
//! payment's profile with amounts below nought, and carries its own
//! difference: the payment's documents never change because of it.
//! An invoice written from a counter sale is left out, and so is a payment
//! against it: the sale already posted the revenue, the VAT and the money
//! (spec 088).
//!
//! The ledger asks; this module never writes to it.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

use crate::allocation::{Closing, Receipt, Unallocated, converted, minor, plus};

/// One document, as the ledger posts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToPost {
    /// `invoice:<id>`, `payment:<id>`, `refund:<id>`, `fx:<id>` (of a payment
    /// or a refund), `return:<id>`, `note:<id>`, `rounding:<id>`, or
    /// `closing:<document>:<line>`, what the reversals of a line had left of it
    /// when that document ended it.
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
    /// Principal whose debit account this cash movement or difference follows.
    pub debit_of: Option<String>,
    /// Other debit notes that may hold the claim on a prepaid sale.
    pub other_debits: Vec<String>,
    /// This difference settles the customer balance. Cash differences follow the bank.
    pub settlement_fx: bool,
    /// Its other own account, which a profile line naming `**` posts to
    /// (spec 114: an asset's accumulated depreciation).
    pub contra: Option<String>,
    /// The company whose books this document belongs in. None asks the
    /// request for the company it is working in (spec 189).
    pub company: Option<String>,
}

/// A child row is kept with its invoice. The child has no company of its own.
const THROUGH_INVOICE: &str = "($xl_open = true OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)";

/// What a document stored, in the workspace's whole minor units, when it was
/// recorded (the receivables spec, section 2). None on a row an older build
/// wrote: it is posted at the formula it was posted with.
#[derive(Debug, Default, Deserialize, SurrealValue)]
struct Stored {
    base_net: Option<i64>,
    base_vat: Option<i64>,
    base_owed: Option<i64>,
    base_settled: Option<i64>,
    base_gross: Option<i64>,
    base_withheld: Option<i64>,
    prepaid: Option<bool>,
}

async fn stored(handle: &Handle, table: &str, id: &str) -> Result<Stored> {
    let (open, companies) = company::bound(handle);
    let mut response = match table {
        "invoice" => {
            handle
                .company_read()
                .conn()
                .query(format!(
                    "SELECT base_net, base_vat, base_owed FROM type::record('invoice', $id)
                     WHERE {READ_IN}"
                ))
                .bind(("id", id.to_string()))
                .bind(("xl_open", open))
                .bind(("xl_companies", companies))
                .await
        }
        "invoice_return" => {
            handle
                .conn()
                .query(
                    "SELECT base_settled, base_vat, base_withheld, invoice.base_owed = 0 AS prepaid
                     FROM type::record('invoice_return', $id)",
                )
                .bind(("id", id.to_string()))
                .await
        }
        _ => {
            handle
                .conn()
                .query(
                    "SELECT base_settled, base_gross, base_vat, base_withheld, invoice.base_owed = 0 AS prepaid
                     FROM type::record('invoice_note', $id)",
                )
                .bind(("id", id.to_string()))
                .await
        }
    }
    .map_err(AppError::from)?;
    let found: Option<Stored> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// An invoice's net, VAT and withheld VAT as it stored them at issue.
async fn invoice_stored(
    handle: &Handle,
    id: &str,
    places: u32,
) -> Result<Option<(Decimal, Decimal, Decimal)>> {
    let found = stored(handle, "invoice", id).await?;
    Ok(match (found.base_net, found.base_vat, found.base_owed) {
        (Some(net), Some(vat), Some(owed)) => Some((
            amount(net, places),
            amount(vat, places),
            amount(net, places) + amount(vat, places) - amount(owed, places),
        )),
        _ => None,
    })
}

/// The journal and profit report must use the same net.
async fn return_stored(
    handle: &Handle,
    back: &crate::model::Return,
    rate: Option<Decimal>,
    places: u32,
) -> Result<Option<(Decimal, Decimal, Decimal, Decimal)>> {
    if rate.is_none() {
        return Ok(None);
    }
    let found = stored(handle, "invoice_return", &back.row.id).await?;
    let (Some(taken), Some(vat), Some(held)) =
        (found.base_settled, found.base_vat, found.base_withheld)
    else {
        return Ok(None);
    };
    let payable = back.gross - back.lines.iter().map(|line| line.withheld).sum::<Decimal>();
    let old = Unallocated::read(
        handle,
        &back.row.invoice,
        rate,
        places,
        found.prepaid == Some(true),
    )
    .await?;
    let taken = old.applied(&back.row.id, payable, taken, rate, places)?;
    let gross = amount(taken, places) + amount(held, places);
    let vat = amount(vat, places);
    Ok(Some((gross - vat, vat, amount(held, places), gross)))
}

/// A foreign credit stores its share of 120, a debit its gross.
async fn note_stored(
    handle: &Handle,
    note: &crate::notes::Note,
    places: u32,
) -> Result<Option<(Decimal, Decimal, Decimal, Decimal)>> {
    if note.rate.is_none() {
        return Ok(None);
    }
    let found = stored(handle, "invoice_note", &note.id).await?;
    let held = amount(found.base_withheld.unwrap_or_default(), places);
    let gross = if note.direction == "debit" {
        found.base_gross.map(|gross| amount(gross, places))
    } else if let Some(taken) = found.base_settled {
        let old = Unallocated::read(
            handle,
            &note.invoice,
            note.rate,
            places,
            found.prepaid == Some(true),
        )
        .await?;
        let taken = old.applied(
            &note.id,
            note.gross - note.withheld,
            taken,
            note.rate,
            places,
        )?;
        Some(amount(taken, places) + held)
    } else {
        None
    };
    Ok(gross.zip(found.base_vat).map(|(gross, vat)| {
        let vat = amount(vat, places);
        (gross - vat, vat, held, gross)
    }))
}

fn amount(minor: i64, places: u32) -> Decimal {
    crate::allocation::amount(minor, places)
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
    amount: Decimal,
    id: String,
    partner: String,
    paid_on: String,
    method: String,
    reference: Option<String>,
    invoice_number: Option<String>,
    invoice: String,
    voided_at: Option<String>,
    currency: String,
    base_currency: String,
    company: String,
    base_settled: i64,
    base_cash: i64,
    cash_rate: Option<Decimal>,
    rate: Option<Decimal>,
    prepaid: bool,
}

/// The realised difference of a payment or a refund, as its own document: a
/// gain on 646 or a loss on 656. For cash movements accounting resolves
/// the standing debit account or the profile used for the first posting.
fn exchange_difference(of: &ToPost, id: &str, difference: Decimal) -> ToPost {
    let mut gross = difference.abs();
    gross.rescale(difference.scale());
    ToPost {
        document: format!("fx:{id}"),
        profile: if difference > Decimal::ZERO {
            "fx.gain"
        } else {
            "fx.loss"
        }
        .into(),
        net: Decimal::ZERO,
        gross,
        debit_of: of.debit_of.clone().or_else(|| Some(of.document.clone())),
        vat: Decimal::ZERO,
        other: Decimal::ZERO,
        withheld: Decimal::ZERO,
        ..of.clone()
    }
}

/// What the reversals of a line left of it, as its own document: a price credit's
/// amounts, signed, on the day the line ended. It stands and falls with the
/// return beside it: `undone_on` is the day that was voided.
fn closing_entry(
    of: Closing,
    undone_on: Option<String>,
    partner: &str,
    company: &str,
    places: u32,
) -> ToPost {
    let withheld = amount(of.base_withheld, places);
    let gross = amount(of.base_settled, places) + withheld;
    let vat = amount(of.base_vat, places);
    ToPost {
        document: format!("closing:{}:{}", of.document, of.position),
        profile: of.profile,
        day: of.day,
        partner: partner.to_string(),
        reference: of.words,
        live: undone_on.is_none(),
        undone_on,
        net: gross - vat,
        vat,
        other: Decimal::ZERO,
        gross,
        withheld,
        account: None,
        debit_of: None,
        other_debits: Vec::new(),
        settlement_fx: false,
        contra: None,
        company: Some(company.to_string()),
    }
}

#[derive(Deserialize, SurrealValue)]
pub(crate) struct Refunded {
    amount: Decimal,
    id: String,
    partner: String,
    payment: String,
    currency: String,
    refunded_on: String,
    method: String,
    reference: Option<String>,
    invoice_number: Option<String>,
    invoice: String,
    base_currency: String,
    company: String,
    /// What it put back on 120 and what left, stored when it was recorded.
    base_settled: i64,
    base_cash: i64,
    cash_rate: Option<Decimal>,
}

/// Use the editor connection with the bound company predicate. On a
/// record session an invisible parent looks like an invoice with no
/// company, which falls back to the first company.
pub(crate) async fn refunds(handle: &Handle) -> Result<Vec<Refunded>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(invoice.partner) AS partner, record::id(payment) AS payment, refunded_on,
                    invoice.currency AS currency, payment.method AS method, payment.reference AS reference,
                    invoice.number AS invoice_number, record::id(invoice) AS invoice,
                    invoice.base_currency AS base_currency,
                    record::id(invoice.company ?? type::record('company', 'the')) AS company,
                    amount, base_settled, base_cash, cash_rate
             FROM invoice_refund WHERE invoice.brought != true AND {THROUGH_INVOICE}
             ORDER BY refunded_on, id",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let refunds: Vec<Refunded> = response.take(0).map_err(AppError::from)?;
    Ok(refunds)
}

#[derive(Deserialize, SurrealValue)]
struct Of {
    id: String,
    partner: String,
    rate: Option<Decimal>,
    base_currency: String,
    company: String,
}

/// Every document the ledger posts, in the workspace's currency; days that
/// are instants are read in `timezone`.
pub async fn to_post(handle: &Handle, timezone: &str) -> Result<Vec<ToPost>> {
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
    #[derive(Deserialize, SurrealValue)]
    struct Difference {
        document: String,
        day: String,
        amount: i64,
    }
    #[derive(Deserialize, SurrealValue)]
    struct Issued {
        id: String,
        partner: String,
        base_currency: String,
        currency: String,
        differences: Vec<Difference>,
        closings: Vec<Closing>,
        rounding_account: Option<String>,
    }
    // Invoices that were issued: those standing, and those cancelled since.
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(partner) AS partner, base_currency, currency, number,
                    rounding_account, settlement_fx ?? [] AS differences, reversal_closings ?? [] AS closings
             FROM invoice
             WHERE number != NONE AND brought != true {READ_AND} ORDER BY number"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let issued: Vec<Issued> = response.take(0).map_err(AppError::from)?;
    // What the goods of our returns took off the stock, asked of purchase
    // once, at the first return that needs it.
    let mut sent_back: Option<std::collections::HashMap<String, Decimal>> = None;
    let mut prepaid = std::collections::HashMap::new();
    for Issued {
        id,
        partner,
        base_currency,
        currency,
        differences,
        closings,
        rounding_account,
    } in issued
    {
        // Posted by the profile of the note or the return that ended the line,
        // which a counter sale's invoice has too.
        if !closings.is_empty() {
            let company = crate::invoices::company_of(handle, &id).await?;
            let places = places_of(&base_currency).await?;
            for (mut closing, undone) in crate::allocation::entries(closings) {
                if currency.eq_ignore_ascii_case(&base_currency) {
                    closing.base_settled = closing.payable()?;
                }
                let rounding = closing.is_rounding();
                let mut entry = closing_entry(closing, undone, &partner, &company, places);
                if rounding {
                    // Reverse the sale's own profile and frozen account.
                    if entry.gross.is_zero() {
                        continue;
                    }
                    entry.account.clone_from(&rounding_account);
                    entry.gross = -entry.gross.abs();
                    entry.net = entry.gross;
                }
                out.push(entry);
            }
        }
        // A counter sale already posted the revenue, the VAT and the money
        // (spec 088). Issuing the draft must not post them again.
        if crate::invoices::paid_by_counter_sale(handle, &id).await? {
            continue;
        }
        let invoice = crate::invoices::get(handle, &id).await?;
        let company = crate::invoices::company_of(handle, &id).await?;
        let row = &invoice.row;
        let places = places_of(&row.base_currency).await?;
        // Stored at issue, the VAT converted on its own; an invoice an older
        // build issued converts its net and its VAT each.
        let (net, vat, withheld) = match invoice_stored(handle, &id, places).await? {
            Some(found) => found,
            None => (
                in_base(invoice.net, row.rate, places),
                in_base(invoice.vat, row.rate, places),
                in_base(invoice.withheld, row.rate, places),
            ),
        };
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
        let principal = ToPost {
            document: format!("invoice:{id}"),
            profile: if row.kind == "return" {
                "return.supplier".into()
            } else if row.customer_country != "TR" {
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
            gross: net + vat,
            withheld,
            account: None,
            debit_of: None,
            other_debits: Vec::new(),
            settlement_fx: false,
            contra: None,
            company: Some(company.clone()),
        };
        if principal.gross == principal.withheld && !differences.is_empty() {
            prepaid.insert(id.clone(), out.len()..out.len() + differences.len());
        }
        for difference in differences {
            let mut fx = exchange_difference(
                &principal,
                &difference.document,
                amount(difference.amount, places),
            );
            fx.settlement_fx = true;
            fx.day = difference.day;
            // Retire a spurious local difference from an older void.
            fx.live = !row.currency.eq_ignore_ascii_case(&row.base_currency);
            fx.undone_on = None;
            out.push(fx);
        }
        out.push(principal);
        // The cash-rounding plug, posted apart so 600 and 391 stay the
        // lines' own amounts (spec 178). A counter sale was skipped above:
        // the till already posted the money.
        if row.kind == "sale" && !row.rounding.is_zero() {
            let amount = in_base(row.rounding.abs(), row.rate, places);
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
                    debit_of: None,
                    other_debits: Vec::new(),
                    settlement_fx: false,
                    contra: None,
                    company: Some(company.clone()),
                });
            }
        }
    }

    // Payments, at their invoice's rate.
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(invoice.partner) AS partner, paid_on,
                    method, reference, invoice.number AS invoice_number,
                    record::id(invoice) AS invoice,
                    IF voided_at = NONE THEN NONE ELSE <string> voided_at END AS voided_at,
                    invoice.currency AS currency,
                    invoice.base_currency AS base_currency,
                    record::id(invoice.company ?? type::record('company', 'the')) AS company,
                    amount, base_settled, base_cash, cash_rate, invoice.rate AS rate, invoice.base_owed = 0 AS prepaid
             FROM invoice_payment WHERE invoice.brought != true AND {THROUGH_INVOICE}
             ORDER BY paid_on, id",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let paid: Vec<Paid> = response.take(0).map_err(AppError::from)?;
    let mut corrected = std::collections::HashMap::new();
    for payment in paid {
        if crate::invoices::paid_by_counter_sale(handle, &payment.invoice).await? {
            continue;
        }
        let places = places_of(&payment.base_currency).await?;
        // An old void could leave cash rounding in the next settlement.
        // In local currency the receipt itself is the amount off 120.
        let local = payment
            .currency
            .eq_ignore_ascii_case(&payment.base_currency);
        let rate =
            crate::invoices::exchange_rate(&payment.currency, &payment.base_currency, payment.rate);
        let old =
            Unallocated::read(handle, &payment.invoice, rate, places, payment.prepaid).await?;
        let settled = old.applied(
            &payment.id,
            payment.amount,
            payment.base_settled,
            rate,
            places,
        )?;
        let invoice_base = amount(settled, places);
        let reference = payment
            .reference
            .clone()
            .or(payment.invoice_number.clone())
            .unwrap_or_default();
        let undone = payment
            .voided_at
            .as_deref()
            .and_then(|at| day_of(at, timezone));
        let document = ToPost {
            document: format!("payment:{}", payment.id),
            profile: format!("payment.{}", payment.method),
            day: payment.paid_on.clone(),
            partner: payment.partner.clone(),
            reference,
            live: payment.voided_at.is_none(),
            undone_on: undone,
            net: invoice_base,
            vat: Decimal::ZERO,
            other: Decimal::ZERO,
            gross: invoice_base,
            withheld: Decimal::ZERO,
            account: None,
            debit_of: None,
            other_debits: Vec::new(),
            settlement_fx: false,
            contra: None,
            company: Some(payment.company.clone()),
        };
        // The money arrived at the rate of the payment day. The payment
        // clears the receivable at the invoice's rate. What is left is the
        // realised difference, posted once as its own document. In another
        // currency it is reported even at nought: a part refund an older build
        // recorded can leave it there, and the run then reverses the one it
        // posted before instead of leaving a kurus of gain standing alone.
        let difference = if payment.prepaid && !local {
            let cash = converted(payment.amount, payment.cash_rate, places)?;
            if cash != payment.base_cash {
                corrected.insert(
                    payment.id.clone(),
                    Receipt {
                        amount: minor(payment.amount, places_of(&payment.currency).await?)?,
                        cash,
                        rate: payment.cash_rate,
                        returned_at_rate: 0,
                    },
                );
            }
            amount(cash, places) - invoice_base
        } else {
            amount(payment.base_cash, places) - amount(payment.base_settled, places)
        };
        let fx = (!local || !difference.is_zero()).then(|| {
            let mut fx = exchange_difference(&document, &payment.id, difference);
            fx.live &= !local;
            fx
        });
        out.push(document);
        out.extend(fx);
    }

    // What was given back of them, each on its own day by its payment's
    // profile, below nought: 120 gets back its share, and what left past
    // that, or short of it, is the refund's own exchange difference. Both are
    // read as they were recorded, so nothing typed later moves them.
    for refund in refunds(handle).await? {
        if crate::invoices::paid_by_counter_sale(handle, &refund.invoice).await? {
            continue;
        }
        let places = places_of(&refund.base_currency).await?;
        let local = refund.currency.eq_ignore_ascii_case(&refund.base_currency);
        let back = amount(refund.base_settled, places);
        let mut cash = refund.base_cash;
        // Older refunds shared the inflated receipt. Give back the same
        // fraction of the actual receipt, in the order recorded.
        if let Some(receipt) = corrected.get_mut(&refund.payment)
            && refund.cash_rate == receipt.rate
        {
            let digits = places_of(&refund.currency).await?;
            let part = minor(refund.amount, digits)?;
            cash = receipt.refund_cash(part, digits, refund.cash_rate, places)?;
            receipt.returned_at_rate = plus(receipt.returned_at_rate, part)?;
        }
        let left = amount(cash, places);
        let restored = if local {
            in_base(refund.amount, None, places)
        } else {
            back
        };
        let document = ToPost {
            document: format!("refund:{}", refund.id),
            profile: format!("payment.{}", refund.method),
            day: refund.refunded_on,
            partner: refund.partner,
            reference: refund
                .reference
                .or(refund.invoice_number)
                .unwrap_or_default(),
            live: true,
            undone_on: None,
            net: -restored,
            vat: Decimal::ZERO,
            other: Decimal::ZERO,
            gross: -restored,
            withheld: Decimal::ZERO,
            account: None,
            debit_of: Some(format!("payment:{}", refund.payment)),
            other_debits: Vec::new(),
            settlement_fx: false,
            contra: None,
            company: Some(refund.company),
        };
        let difference = back - left;
        let fx = (cash != refund.base_cash || !difference.is_zero()).then(|| {
            let mut fx = exchange_difference(&document, &refund.id, difference);
            fx.live = !local;
            fx
        });
        out.push(document);
        out.extend(fx);
    }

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
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let returns: Vec<Of> = response.take(0).map_err(AppError::from)?;
    for of in returns {
        let back = crate::collections::get_return(handle, &of.id).await?;
        let places = places_of(&of.base_currency).await?;
        let rate = crate::invoices::exchange_rate(&back.row.currency, &of.base_currency, of.rate);
        let (net, vat, withheld, gross) = match return_stored(handle, &back, rate, places).await? {
            Some(found) => found,
            None => {
                let net = in_base(back.net, rate, places);
                let vat = in_base(back.vat, rate, places);
                // What came back withholds its part of the returned line's
                // withholding, as the book counts it.
                let mut held = Decimal::ZERO;
                for line in &back.lines {
                    held += line.withheld;
                }
                (net, vat, in_base(held, rate, places), net + vat)
            }
        };
        out.push(ToPost {
            document: format!("return:{}", of.id),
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
            debit_of: None,
            other_debits: Vec::new(),
            settlement_fx: false,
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
        // Stored when it was issued; a note an older build issued converts
        // its net and its VAT each.
        let (net, vat, withheld, gross) = match note_stored(handle, &note, places).await? {
            Some(found) => found,
            None => {
                let net = in_base(note.net, note.rate, places);
                let vat = in_base(note.vat, note.rate, places);
                (
                    net,
                    vat,
                    in_base(note.withheld, note.rate, places),
                    net + vat,
                )
            }
        };
        let abroad = note.customer_country != "TR";
        let profile = match (note.direction.as_str(), abroad) {
            ("debit", true) => "debit.note.abroad",
            ("debit", false) => "debit.note",
            (_, true) => "credit.price.abroad",
            (_, false) => "credit.price",
        };
        // The ledger knows which of these claims actually stand.
        if note.direction == "debit"
            && gross != withheld
            && let Some(range) = prepaid.get(&note.invoice)
        {
            for fx in &mut out[range.clone()] {
                if fx
                    .debit_of
                    .as_deref()
                    .is_some_and(|from| from.starts_with("invoice:"))
                {
                    fx.debit_of = Some(format!("note:{id}"));
                } else {
                    fx.other_debits.push(format!("note:{id}"));
                }
            }
        }
        out.push(ToPost {
            document: format!("note:{id}"),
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
            withheld,
            account: None,
            debit_of: None,
            other_debits: Vec::new(),
            settlement_fx: false,
            contra: None,
            company: Some(company),
        });
    }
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
/// largest, so they add up to what the whole document posts: the net it
/// stored when it was recorded, or, for a document an older build wrote, its
/// net converted.
fn in_base_lines(
    nets: &[Decimal],
    rate: Option<Decimal>,
    places: u32,
    posted: Option<Decimal>,
) -> Vec<Decimal> {
    let whole = posted.unwrap_or_else(|| in_base(nets.iter().copied().sum(), rate, places));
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
             ORDER BY id;
             SELECT VALUE record::id(id) FROM invoice
             WHERE reversal_closings != NONE AND brought != true {READ_AND} ORDER BY number;",
        ))
        .bind(("from", from.to_string()))
        .bind(("to", to.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let issued: Vec<String> = response.take(0).map_err(AppError::from)?;
    let returned: Vec<String> = response.take(1).map_err(AppError::from)?;
    let closed: Vec<String> = response.take(2).map_err(AppError::from)?;
    let noted = crate::notes::issued_between(handle, from, to).await?;
    for id in issued {
        let invoice = crate::invoices::get(handle, &id).await?;
        let row = &invoice.row;
        let places = crate::invoices::places_of(handle, &row.base_currency).await?;
        let nets: Vec<Decimal> = invoice.lines.iter().map(|line| line.net).collect();
        let posted = invoice_stored(handle, &id, places)
            .await?
            .map(|(net, _, _)| net);
        for (line, net) in invoice
            .lines
            .iter()
            .zip(in_base_lines(&nets, row.rate, places, posted))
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
        let nets: Vec<Decimal> = back.lines.iter().map(|line| line.net).collect();
        let posted = return_stored(handle, &back, row.rate, places)
            .await?
            .map(|(net, _, _, _)| net);
        for (line, net) in back
            .lines
            .iter()
            .zip(in_base_lines(&nets, row.rate, places, posted))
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
    // What the reversals of a line left of its net, on the day it ended. A
    // voided return is left out above, and so is what it closed.
    for id in closed {
        let invoice = crate::invoices::get(handle, &id).await?;
        let places = crate::invoices::places_of(handle, &invoice.row.base_currency).await?;
        let closings = crate::allocation::closings_of(handle, &id).await?;
        for (mut closing, undone) in crate::allocation::entries(closings) {
            if invoice.row.rate.is_none() {
                closing.base_settled = closing.payable()?;
            }
            if closing.is_rounding()
                || undone.is_some()
                || closing.day.as_str() < from
                || closing.day.as_str() > to
            {
                continue;
            }
            let line = invoice
                .lines
                .iter()
                .find(|line| line.row.id == closing.line);
            let entry = closing_entry(closing, None, &invoice.row.partner, "", places);
            if entry.net.is_zero() {
                continue;
            }
            out.push(Sold {
                product: line.and_then(|line| line.row.product.clone()),
                description: line.map_or_else(String::new, |line| line.row.description.clone()),
                partner: entry.partner,
                partner_name: invoice.row.customer_name.clone(),
                net: -entry.net,
                qty: Decimal::ZERO,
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
        let nets: Vec<Decimal> = note.lines.iter().map(|line| line.net).collect();
        let sign = if note.direction == "debit" {
            Decimal::ONE
        } else {
            -Decimal::ONE
        };
        let posted = note_stored(handle, &note, places)
            .await?
            .map(|(net, _, _, _)| net);
        for (line, net) in note
            .lines
            .iter()
            .zip(in_base_lines(&nets, note.rate, places, posted))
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
