//! What a document that settles an invoice takes off the receivable in the
//! workspace's own currency, worked out when it is recorded and stored on its
//! row (the receivables spec, sections 2 and 3). Amounts here are whole minor
//! units: kurus for the lira, cents for the dollar. Nothing is a float.
//!
//! Per invoice, F is what is owed in its currency: the gross less the
//! withheld VAT, the cash-rounding plug and its debit notes. B is the lira
//! those put on 120, each converted on its own. C is what its live payments,
//! credit notes and customer returns settle, in its currency. A document that
//! moves C from C0 to C1 takes A = R½(B·C1/F) − S0 off 120, where S0 is what
//! the other live settling documents of the invoice took. When C1 = F, A is
//! B − S0, so 120 ends at exactly nought. A row an older build wrote has no
//! stored amount; it counts at the formula it was posted with.
//!
//! The recording action reads this and writes its row in the transaction that
//! moves the invoice's version from the one read here, so two writers never
//! share an S0: the second is refused as stale.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

use crate::model::Invoice;

fn too_large() -> AppError {
    AppError::new("invoice.amount_too_large")
}

/// An amount as whole minor units at `places`, half up.
pub(crate) fn minor(amount: Decimal, places: u32) -> Result<i64> {
    let mut at = Rounding::HalfUp.apply(amount, places);
    at.rescale(places);
    i64::try_from(at.mantissa()).map_err(|_| too_large())
}

/// Whole minor units at `places` as an amount.
pub(crate) fn amount(minor: i64, places: u32) -> Decimal {
    Decimal::new(minor, places)
}

/// An amount in an invoice's currency at its rate, half up, as whole minor
/// units of the workspace's currency. No rate is the workspace's own currency.
pub(crate) fn converted(value: Decimal, rate: Option<Decimal>, places: u32) -> Result<i64> {
    let product = value
        .checked_mul(rate.unwrap_or(Decimal::ONE))
        .ok_or_else(too_large)?;
    minor(product, places)
}

/// R½(B·C/F): B's share of what is owed that C settles, half up, in integers:
/// floor((2·B·C + F) / (2·F)). Nothing owed hands B back whole.
pub(crate) fn share(base: i64, settled: i64, owed: i64) -> i64 {
    if owed <= 0 {
        return base;
    }
    let (base, settled, owed) = (i128::from(base), i128::from(settled), i128::from(owed));
    let half_up = (2 * base * settled + owed).div_euclid(2 * owed);
    i64::try_from(half_up).unwrap_or(if half_up > 0 { i64::MAX } else { i64::MIN })
}

/// One invoice as its settling documents stand, read for a document about
/// to be recorded against it.
#[derive(Debug, Clone)]
pub(crate) struct Standing {
    /// The invoice's version this was read at.
    pub version: i64,
    pub rate: Option<Decimal>,
    /// The places of the workspace's currency.
    pub base_places: u32,
    /// F, in the invoice's currency.
    pub owed: i64,
    /// B, in the workspace's currency.
    pub base: i64,
    /// C0, in the invoice's currency.
    pub settled: i64,
    /// S0, in the workspace's currency.
    pub taken: i64,
}

impl Standing {
    /// What a document that settles `more` (in the invoice's minor units)
    /// takes off 120.
    pub(crate) fn takes(&self, more: i64) -> i64 {
        share(self.base, self.settled + more, self.owed) - self.taken
    }

    /// An amount of the invoice's currency at its rate, on its own.
    pub(crate) fn convert(&self, value: Decimal) -> Result<i64> {
        converted(value, self.rate, self.base_places)
    }
}

#[derive(Deserialize, SurrealValue)]
struct InvoiceStored {
    base_owed: Option<i64>,
}

#[derive(Deserialize, SurrealValue)]
struct PaymentStored {
    amount: Decimal,
    base_settled: Option<i64>,
}

#[derive(Deserialize, SurrealValue)]
struct ReturnStored {
    id: String,
    base_settled: Option<i64>,
}

#[derive(Deserialize, SurrealValue)]
struct ReturnLineStored {
    document: String,
    line: String,
    qty: Decimal,
}

/// What one live customer return of an invoice comes to, in its currency.
#[derive(Debug, Clone, Default)]
pub(crate) struct Returned {
    pub net: Decimal,
    pub vat: Decimal,
    pub withheld: Decimal,
}

/// The live returns of an invoice, each priced as the part of the lines it
/// reverses, as `collections::get_return` prices them.
async fn returned(handle: &Handle, invoice: &Invoice) -> Result<BTreeMap<String, Returned>> {
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(document) AS document, record::id(line) AS line, qty
             FROM invoice_return_line
             WHERE invoice = type::record('invoice', $id) AND document.voided_at = NONE",
        )
        .bind(("id", invoice.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ReturnLineStored> = response.take(0).map_err(AppError::from)?;
    let mut out: BTreeMap<String, Returned> = BTreeMap::new();
    for row in rows {
        let line = invoice
            .lines
            .iter()
            .find(|line| line.row.id == row.line)
            .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
        let (net, vat, withheld) = crate::collections::returned_part(line, row.qty, places)?;
        let sum = out.entry(row.document).or_default();
        sum.net += net;
        sum.vat += vat;
        sum.withheld += withheld;
    }
    for sum in out.values_mut() {
        sum.net.rescale(places);
        sum.vat.rescale(places);
        sum.withheld.rescale(places);
    }
    Ok(out)
}

/// What a return an older build recorded took off 120: its net, VAT and
/// withholding each converted, the owed part the gross less the withholding.
pub(crate) fn legacy_return(back: &Returned, rate: Option<Decimal>, places: u32) -> Result<i64> {
    Ok(
        converted(back.net, rate, places)? + converted(back.vat, rate, places)?
            - converted(back.withheld, rate, places)?,
    )
}

/// The invoice as its settling documents stand, leaving out `except`: the
/// return being worked out again as a line is added to it.
pub(crate) async fn standing(
    handle: &Handle,
    invoice: &Invoice,
    except: Option<&str>,
) -> Result<Standing> {
    let row = &invoice.row;
    let places = u32::try_from(row.places).unwrap_or(2);
    let base_places = crate::invoices::places_of(handle, &row.base_currency).await?;
    let rate = row.rate;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT base_owed FROM type::record('invoice', $id) WHERE {READ_IN};
             SELECT amount, base_settled FROM invoice_payment
                 WHERE invoice = type::record('invoice', $id) AND voided_at = NONE;
             SELECT record::id(id) AS id, base_settled FROM invoice_return
                 WHERE invoice = type::record('invoice', $id) AND voided_at = NONE;",
        ))
        .bind(("id", row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let stored: Option<InvoiceStored> = response.take(0).map_err(AppError::from)?;
    let payments: Vec<PaymentStored> = response.take(1).map_err(AppError::from)?;
    let returns: Vec<ReturnStored> = response.take(2).map_err(AppError::from)?;

    // B and F: the invoice, its cash-rounding plug, its debit notes.
    let mut base = match stored.and_then(|found| found.base_owed) {
        Some(owed) => owed,
        None => {
            converted(invoice.net, rate, base_places)? + converted(invoice.vat, rate, base_places)?
                - converted(invoice.withheld, rate, base_places)?
        }
    };
    if row.kind == "sale" && !row.rounding.is_zero() {
        let plug = converted(row.rounding.abs(), rate, base_places)?;
        base += if row.rounding.is_sign_positive() {
            plug
        } else {
            -plug
        };
    }
    let mut owed = minor(invoice.gross - invoice.withheld, places)?;
    let (mut settled, mut taken) = (0i64, 0i64);
    for note in crate::notes::of_invoice(handle, &row.id, places, &invoice.lines).await? {
        let gross = note.net + note.vat;
        if note.direction == "debit" {
            owed += minor(gross, places)?;
            base += match note.base_gross {
                Some(stored) => stored,
                None => {
                    converted(note.net, rate, base_places)?
                        + converted(note.vat, rate, base_places)?
                }
            };
        } else {
            settled += minor(gross, places)?;
            taken += match note.base_settled {
                Some(stored) => stored,
                None => {
                    converted(note.net, rate, base_places)?
                        + converted(note.vat, rate, base_places)?
                }
            };
        }
    }
    for payment in payments {
        settled += minor(payment.amount, places)?;
        taken += match payment.base_settled {
            Some(stored) => stored,
            None => converted(payment.amount, rate, base_places)?,
        };
    }
    let backs = returned(handle, invoice).await?;
    for back in returns {
        if except == Some(back.id.as_str()) {
            continue;
        }
        let Some(sum) = backs.get(&back.id) else {
            // A return with no line yet settles nothing.
            continue;
        };
        settled += minor(sum.net + sum.vat - sum.withheld, places)?;
        taken += match back.base_settled {
            Some(stored) => stored,
            None => legacy_return(sum, rate, base_places)?,
        };
    }
    Ok(Standing {
        version: row.version,
        rate,
        base_places,
        owed,
        base,
        settled,
        taken,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_a_kurus_rounds_up_and_the_last_part_takes_the_rest() {
        // 10.00 dollars at 41.50: B = 41500 kurus, F = 1000 cents.
        assert_eq!(share(41500, 333, 1000), 13820);
        assert_eq!(share(41500, 1000, 1000) - 13820, 27680);
        // 0.04 dollars at 0.5: B = 2, paid a cent at a time.
        let taken: Vec<i64> = (1..=4)
            .map(|c| share(2, c, 4) - share(2, c - 1, 4))
            .collect();
        assert_eq!(taken, vec![1, 0, 1, 0]);
        assert_eq!(share(7, 0, 0), 7);
    }

    #[test]
    fn a_conversion_is_half_up_at_the_workspace_s_places() -> Result<()> {
        let rate = Some(Decimal::new(415, 1));
        assert_eq!(converted(Decimal::new(167, 2), rate, 2)?, 6931);
        assert_eq!(converted(Decimal::new(1000, 2), rate, 2)?, 41500);
        assert_eq!(converted(Decimal::new(1000, 2), None, 2)?, 1000);
        assert_eq!(amount(27680, 2), Decimal::new(27680, 2));
        Ok(())
    }
}
