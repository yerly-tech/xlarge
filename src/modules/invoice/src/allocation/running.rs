//! What a line's price credits and customer returns take of its VAT and its
//! withholding, whatever their order.
//!
//! Both count from one running total. After every document the VAT taken back
//! is the line's rate on the net taken back so far, rounded once, and the
//! withholding is the line's fraction of that VAT, rounded once. The document
//! takes the difference, and the one that ends the line takes what is left of
//! it. A void removes the last document of its line, so it moves the total
//! back to where it stood.
//!
//! The difference of two rounded totals is less than one smallest amount of
//! the currency from the document's own net times the rate. That is what the
//! revenue administration's file allows (0.01 in lira). A line whose own VAT
//! is further than that from its rate, because the invoice was rounded on its
//! total or an older build rounded each return alone, cannot keep both. The
//! document then stays within the tolerance, and the difference is spread over
//! the documents that follow.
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

/// The smallest and the largest tax a file may carry on `base`.
fn allowed(base: Decimal, rate: Decimal, places: u32) -> Result<(Decimal, Decimal)> {
    use rust_decimal::RoundingStrategy::{ToNegativeInfinity, ToPositiveInfinity};
    if base <= Decimal::ZERO {
        return Ok((Decimal::ZERO, Decimal::ZERO));
    }
    let due = formula::multiply(base, rate)?;
    let unit = Decimal::new(1, places);
    Ok((
        (due - unit)
            .round_dp_with_strategy(places, ToPositiveInfinity)
            .max(Decimal::ZERO),
        (due + unit).round_dp_with_strategy(places, ToNegativeInfinity),
    ))
}

/// One tax of a document on `base`, when the line has `left` of the tax and
/// `stays` of the base after it. `wanted` brings the running total to the
/// rate. It moves only as far as the rest of the line needs to stay within the
/// tolerance, and never out of the document's own.
fn share_of(
    wanted: Decimal,
    left: Decimal,
    base: Decimal,
    stays: Decimal,
    rate: Decimal,
    places: u32,
) -> Result<Decimal> {
    let (least, most) = allowed(stays, rate, places)?;
    let (low, high) = allowed(base, rate, places)?;
    Ok(wanted.max(left - most).min(left - least).max(low).min(high))
}

impl Credits {
    /// The VAT and the withholding a document takes with `net` of a line. A
    /// price credit and a return both ask this. `line` is one of
    /// `reversible`, `taken` is what the same document takes on other lines,
    /// and `last` says the goods end with it even if the net would not.
    pub(crate) fn taxes_of(
        &self,
        invoice: &Returned,
        line: &Line,
        taken: &Returned,
        net: Decimal,
        last: bool,
        places: u32,
    ) -> Result<(Decimal, Decimal)> {
        let before = self.lines.get(&line.row.id).cloned().unwrap_or_default();
        let left = self.left(invoice, line, taken);
        let total = before.net + net;
        if last || total >= line.net {
            return Ok((left.vat, left.withheld.min(left.vat)));
        }
        let rate = rate_of(line)?;
        let of_line = (line.vat - before.vat).max(Decimal::ZERO);
        let due = crate::notes::amounts(total, line, places)?.1;
        let vat = share_of(
            due - before.vat,
            of_line,
            net,
            line.net - total,
            rate,
            places,
        )?
        .min(left.vat);
        let fraction = line.row.withholding_fraction;
        let held = crate::invoices::withheld_of(before.vat + vat, fraction, places)?;
        let held_left = (line.withheld - before.withheld).max(Decimal::ZERO);
        let stays = of_line - vat;
        let held = share_of(
            held - before.withheld,
            held_left,
            vat,
            stays,
            fraction.unwrap_or_default(),
            places,
        )?
        // The rest of the line withholds no more than its VAT either.
        .max(held_left - stays)
        .min(left.withheld)
        .min(vat)
        .max(Decimal::ZERO);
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
