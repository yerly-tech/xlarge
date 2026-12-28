//! What a line's price credits and customer returns take of its VAT and its
//! withholding, whatever their order.
//!
//! One rule holds for every document, the last of a line too: its VAT is what
//! its own net carries at the line's rate, its withholding what that VAT
//! carries at the line's fraction, each within one smallest amount of the
//! currency, and the withholding is never above the VAT. The revenue
//! administration judges each file alone and allows that much (0.01 in lira).
//! `share_of` is the only place that decides it, and nothing narrows or
//! widens what it answers.
//!
//! Inside that range the documents of a line count from one running total.
//! After each, the VAT taken back is the line's rate on the net taken back so
//! far, rounded once, and the withholding the line's fraction of that VAT,
//! rounded once. The one that ends the line asks for what is left of it. A
//! void removes the last document of its line, so it moves the total back to
//! where it stood.
//!
//! What follows from it:
//! - Of a line whose own VAT and withholding are its rates, rounded once, every
//!   running total is its rate, rounded once, and the last document takes
//!   exactly what is left. Each line rounded on its own is such a line.
//! - An invoice rounded on its total can leave a line further from its rate.
//!   The running total then moves towards the line's own difference only where
//!   meeting the rate would put this document, or the rest of the line taken
//!   back in one piece, out of the range. Which documents follow is not known
//!   when one is written. Of 1 x 0.02, 1 x 0.02 and 3 x 0.02 at 20% the last
//!   line has 0.02 of VAT. A first 0.02 of it takes 0.01, not 0.00: the 0.04
//!   that stay may come back as one, and 0.02 on 0.04 is 0.012 from the rate.
//! - What the last document's range leaves on the line, or has taken past it,
//!   `closing` posts on its own. That is so of a line the total rounded too far
//!   from its rate, and of one a build before schema 43 reversed in part.
//!   On new sales an excess is corrected as soon as it arises.
use xlarge_platform::formula;

use super::*;

/// The rate a line charged on its net. A formula's is the share it came to.
fn rate_of(line: &Line) -> Result<Decimal> {
    let by_formula = line
        .row
        .vat_formula
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    if by_formula && !line.net.is_zero() {
        return formula::divide(line.vat, line.net);
    }
    formula::divide(line.row.vat_rate, Decimal::ONE_HUNDRED)
}

/// One tax of a document: what the line asks for, as far as a file with this
/// `base` may carry it at `rate`. The line asks for `wanted`, which brings the
/// running total to the rate, moved as far as the rest of the line needs: it
/// has `left` of the tax before this document and `stays` of the base after
/// it. The last document is asked for all that is left, and nothing stays.
/// Where the file may not say what is asked, it says the tax of its own base,
/// rounded towards it. `capped` is a withholding, never above its VAT.
fn share_of(
    wanted: Decimal,
    left: Decimal,
    [base, stays]: [Decimal; 2],
    rate: Decimal,
    capped: bool,
    places: u32,
) -> Result<Decimal> {
    use rust_decimal::RoundingStrategy::{ToNegativeInfinity, ToPositiveInfinity};
    let up = |tax: Decimal| tax.round_dp_with_strategy(places, ToPositiveInfinity);
    let down = |tax: Decimal| tax.round_dp_with_strategy(places, ToNegativeInfinity);
    let unit = Decimal::new(1, places);
    let range = |base: Decimal| -> Result<(Decimal, Decimal, Decimal)> {
        if base <= Decimal::ZERO {
            return Ok(Default::default());
        }
        let due = formula::multiply(base, rate)?;
        let most = down(due + unit);
        Ok((
            up(due - unit).max(Decimal::ZERO),
            due,
            if capped { most.min(base) } else { most },
        ))
    };
    let (least, _, most) = range(stays)?;
    let asked = wanted.max(left - most).min(left - least);
    let (low, due, high) = range(base)?;
    Ok(if asked > high {
        up(due)
    } else if asked < low {
        down(due)
    } else {
        // A sale or an earlier return can leave a fraction of the
        // smallest amount this note can carry.
        Rounding::HalfUp.apply(asked, places)
    })
}

impl Credits {
    /// The VAT and the withholding a document takes with `net` of a line. A
    /// price credit and a return both ask this. `line` is one of
    /// `reversible`, the document's own other lines are counted already, and
    /// `last` says the goods end with it even if the net would not.
    pub(crate) fn taxes_of(
        &self,
        invoice: &Returned,
        line: &Line,
        net: Decimal,
        last: bool,
        places: u32,
    ) -> Result<(Decimal, Decimal)> {
        let before = self.lines.get(&line.row.id).cloned().unwrap_or_default();
        let rate = rate_of(line)?;
        let fraction = line.row.withholding_fraction;
        let share = fraction.unwrap_or_default();
        let total = before.net + net;
        if last || total >= line.net {
            // Even a single cent can belong to goods still with the customer.
            // Ask for the invoice's remaining tax only on its last line.
            let ends = self.total.net + net >= invoice.net
                && self.documents.iter().all(|(id, did)| {
                    id == &line.row.id || did.remaining(self.lines.get(id), self.older).ended
                });
            let left = if ends {
                invoice.less(&self.total)
            } else {
                Returned::of_line(line).less(&before)
            };
            let asked = left.vat.max(Decimal::ZERO);
            let alone = [net, Decimal::ZERO];
            let vat = share_of(asked, asked, alone, rate, false, places)?;
            let asked = left.withheld.max(Decimal::ZERO);
            let alone = [vat, Decimal::ZERO];
            let held = share_of(asked, asked, alone, share, true, places)?;
            return Ok((vat, held));
        }
        let left = (line.vat - before.vat).max(Decimal::ZERO);
        let due = crate::notes::amounts(total, line, places)?.1;
        let bases = [net, line.net - total];
        let vat = share_of(due - before.vat, left, bases, rate, false, places)?;
        let bases = [vat, left - vat];
        let left = (line.withheld - before.withheld).max(Decimal::ZERO);
        let due = crate::invoices::withheld_of(before.vat + vat, fraction, places)?;
        let held = share_of(due - before.withheld, left, bases, share, true, places)?;
        Ok((vat, held))
    }
}

/// The lines of an invoice as credits and returns take them back. They are the
/// invoice's own, unless rounding on the total left one with a VAT below
/// nought or a withholding above its VAT. No document can carry such a line,
/// so its smallest amounts move one by one to the lines whose own rounding
/// went the other way. The invoice's totals stay.
pub(crate) fn reversible(lines: &[Line], places: u32) -> Result<Vec<Line>> {
    let mut out = lines.to_vec();
    let unit = Decimal::new(1, places);
    let goods: Vec<usize> = (0..out.len())
        .filter(|&at| out[at].row.line_kind != "down_payment")
        .collect();
    let rates = lines.iter().map(rate_of).collect::<Result<Vec<_>>>()?;
    let fraction = |line: &Line| line.row.withholding_fraction.unwrap_or_default();
    let dearest = |out: &[Line], room: &dyn Fn(&Line) -> bool| {
        goods
            .iter()
            .copied()
            .filter(|&at| room(&out[at]))
            .max_by_key(|&at| out[at].vat - out[at].net * rates[at])
    };
    // Rounding on the total is off by at most half a unit a line.
    for _ in 0..goods.len() * 4 {
        let find =
            |wrong: &dyn Fn(&Line) -> bool| goods.iter().copied().find(|&at| wrong(&out[at]));
        if let Some(to) = find(&|line| line.vat < Decimal::ZERO) {
            let Some(from) = dearest(&out, &|line| line.vat > Decimal::ZERO) else {
                break;
            };
            out[to].vat += unit;
            out[from].vat -= unit;
        } else if let Some(to) = find(&|line| line.withheld < Decimal::ZERO) {
            let Some(from) = goods
                .iter()
                .copied()
                .filter(|&at| out[at].withheld > Decimal::ZERO)
                .max_by_key(|&at| out[at].withheld - out[at].vat * fraction(&out[at]))
            else {
                break;
            };
            out[to].withheld += unit;
            out[from].withheld -= unit;
        } else if let Some(over) = find(&|line| line.withheld > line.vat) {
            let room = goods
                .iter()
                .copied()
                .filter(|&at| !fraction(&out[at]).is_zero() && out[at].withheld < out[at].vat)
                .min_by_key(|&at| out[at].withheld - out[at].vat * fraction(&out[at]));
            if let Some(to) = room {
                out[over].withheld -= unit;
                out[to].withheld += unit;
            } else if let Some(from) = dearest(&out, &|line| line.vat > line.withheld) {
                out[over].vat += unit;
                out[from].vat -= unit;
            } else {
                break;
            }
        } else {
            break;
        }
    }
    for line in &mut out {
        line.gross = line.net + line.vat;
    }
    Ok(out)
}
