//! What a line of the file says one unit costs, and what was taken off it.
//!
//! The authority's documents, read on its own site on 2027-01-02:
//!
//! - UBL-TR common elements 0.7 (April 2017), InvoiceLine: the line's amount is
//!   the quantity times the unit price, less the discount where there is one,
//!   and the line's AllowanceCharge is that discount. AllowanceCharge: false is
//!   a discount, the factor is a fraction (0.1), BaseAmount is what it is of.
//! - The same guide, MonetaryTotal: LineExtensionAmount is the quantities times
//!   the prices, TaxExclusiveAmount the same less the discounts and without the
//!   taxes, AllowanceTotalAmount all the discounts. The commercial invoice
//!   among the examples of the UBL-TR 1.2.1 package adds its lines' discounts
//!   up there, and its LineExtensionAmount is the sum before them.
//! - The places of a price: no document gives a limit. The rule package of
//!   2026-12-23 holds the totals to two (decimalCheck) and asks of a price only
//!   that an export has one, and the schema takes any decimal. The authority's
//!   own viewer (general.xslt, in the UBL-TR 1.2.1 package) prints at most
//!   eight.
//!
//! No sentence says that a price is before tax. It follows from the amount it
//! comes to, which is what the tax is charged on.

use rust_decimal::Decimal;
use xlarge_platform::money::Rounding;

use crate::model::{Line, LineRow};
use crate::tax_engine::{Policy, Price};

/// The most places a price is written with: what the authority's viewer shows.
const MOST_PLACES: u32 = 8;

/// The rules of December 2026: a price as it was typed, and no discount said.
const AS_TYPED: &str = "2026-12";
/// The rules of January 2027, for an invoice whose prices had the tax in them.
const TAX_INSIDE: &str = "2027-01-tax-inside";

/// What an invoice issued now is marked with. Whether the typed prices had the
/// tax in them is a part of it: the workspace may change that afterwards, and
/// the file is written again from the invoice each time it is asked for.
pub(crate) fn rules_of(policy: Policy) -> &'static str {
    match policy.price {
        Price::Included => TAX_INSIDE,
        Price::Excluded => super::RULES,
    }
}

/// What was taken off a line.
pub(super) struct Allowance {
    /// As a fraction, where it gives the amount to the last place.
    pub(super) rate: Option<Decimal>,
    pub(super) amount: Decimal,
    pub(super) base: Decimal,
}

/// The price of one unit before tax and what was taken off the line, for an
/// invoice issued under `rules`. The quantity times the price, rounded, less
/// the discount is the line's net.
///
/// Two lines may not come to it. Where prices are typed without the tax, one
/// with no discount that took what rounding on the document's total left over
/// is written as it was typed, and so is one whose discount is under a cent. And eight places may not be enough for a price
/// taken out of one with tax in it when the quantity is a million or more.
pub(super) fn said(line: &Line, rules: Option<&str>) -> (Decimal, Option<Allowance>) {
    let row = &line.row;
    // An advance's line is the program's own, and its price is its net.
    if rules == Some(AS_TYPED) || row.line_kind == "down_payment" {
        return (row.unit_price, None);
    }
    let inside = rules == Some(TAX_INSIDE);
    let reduced = is_reduced(row);
    let places = line.net.scale().min(2);
    let factor = taken_out(row, inside);
    let worth = rounded(row.qty * row.unit_price / factor, places);
    // A tax-inside net is rounded twice, and can pass what it was before a
    // discount smaller than that: then the line says its net and no discount.
    let full = if reduced {
        worth.max(line.net)
    } else {
        line.net
    };
    let price = if !inside || (factor == Decimal::ONE && full == worth) {
        row.unit_price
    } else {
        shortest(row.unit_price / factor, row.qty, full, places, places)
    };
    if !reduced {
        return (price, None);
    }
    let base = rounded(row.qty * price, places);
    let amount = base - line.net;
    if amount <= Decimal::ZERO {
        return (price, None);
    }
    let rate = (row.discount / Decimal::ONE_HUNDRED).normalize();
    let allowance = Allowance {
        rate: (row.loyalty_discount == 0 && rounded(base * rate, places) == amount).then_some(rate),
        amount,
        base,
    };
    (price, Some(allowance))
}

/// The price of one unit before tax and after the discount, for a file where
/// the discount is a part of the price: the European ones, whose price is "the
/// price of an item, exclusive of VAT, after subtracting item price discount"
/// (EN 16931, BT-146). The quantity times it, at two places, is the line's net,
/// which the file's own rule asks within 0.02 (PEPPOL-EN16931-R120). The norm
/// sets no limit to its places; it takes `least` or more, as many as it needs.
///
/// None is a line whose price stays what those files always gave: one of an
/// invoice issued under the rules before, an advance's, and one typed without
/// tax and with no discount whose price at `least` places is enough
/// ([`typed_further`]).
pub(crate) fn after_discount(line: &Line, rules: Option<&str>, least: u32) -> Option<Decimal> {
    let row = &line.row;
    let inside = rules == Some(TAX_INSIDE);
    let reduced = is_reduced(row);
    if rules.is_none_or(|rules| rules == AS_TYPED) || row.line_kind == "down_payment" {
        return None;
    }
    if !(inside || reduced) {
        return typed_further(row, line.net, least);
    }
    let price = if reduced {
        line.net.checked_div(row.qty)?
    } else {
        row.unit_price / taken_out(row, inside)
    };
    Some(shortest(price, row.qty, line.net, 2, least))
}

/// The typed price with more places than `least`, where the quantity times it
/// comes to the net only then: 1000 at 0.0375 is 37.50, and at 0.04 it is not.
///
/// A line that took what rounding on the whole invoice left over comes to its
/// net at no place of its typed price. It keeps that price as far as the norm
/// lets the two be apart, and past that has the one its net gives.
fn typed_further(row: &LineRow, net: Decimal, least: u32) -> Option<Decimal> {
    /// The slack of PEPPOL-EN16931-R120.
    const APART: Decimal = Decimal::from_parts(2, 0, 0, false, 2);
    let typed = row.unit_price;
    let before = rounded(typed, least);
    if rounded(row.qty * before, 2) == net {
        return None;
    }
    let price = shortest(typed, row.qty, net, 2, least);
    let is_typed = price == rounded(typed, price.scale());
    (is_typed || (row.qty * before - net).abs() > APART).then_some(price)
}

fn is_reduced(row: &LineRow) -> bool {
    !row.discount.is_zero() || row.loyalty_discount > 0
}

/// What a typed price is divided by to have no tax in it. A formula's VAT is
/// added to the price in every workspace.
fn taken_out(row: &LineRow, inside: bool) -> Decimal {
    let formula = row
        .vat_formula
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    if inside && !formula {
        Decimal::ONE + row.vat_rate / Decimal::ONE_HUNDRED
    } else {
        Decimal::ONE
    }
}

/// `price` with the fewest places, `least` or more, that still come to `full`
/// over the quantity. Where none does, because the line took what a rounding left over, the price
/// that `full` itself gives.
fn shortest(price: Decimal, qty: Decimal, full: Decimal, places: u32, least: u32) -> Decimal {
    let comes_to = |price: Decimal| {
        (least..=MOST_PLACES)
            .map(|at| rounded(price, at))
            .find(|price| rounded(qty * price, places) == full)
    };
    comes_to(price)
        .or_else(|| full.checked_div(qty).and_then(comes_to))
        .unwrap_or_else(|| rounded(price, MOST_PLACES))
}

fn rounded(value: Decimal, places: u32) -> Decimal {
    let mut value = Rounding::HalfUp.apply(value, places);
    value.rescale(places);
    value
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use xlarge_platform::error::Result;

    use super::*;
    use crate::tax_engine::{Charge, RoundAt, TaxLine, compute};

    fn d(text: &str) -> Decimal {
        text.parse().expect("a number")
    }

    /// A line as it is issued in a workspace of this policy, `loyalty` minor
    /// units taken off it as an order's discount is.
    fn line(typed: [&str; 4], loyalty: i64, policy: &Policy, places: u32) -> Result<Line> {
        let [qty, unit_price, discount, rate] = typed.map(d);
        let worked = compute(
            &[TaxLine {
                qty,
                unit_price,
                discount,
                weight: Decimal::ZERO,
                volume: Decimal::ZERO,
                category: Decimal::ZERO,
                charges: vec![Charge {
                    code: "KDV".into(),
                    group: "kdv".into(),
                    percent: rate,
                    per_unit: Decimal::ZERO,
                    sequence: 10,
                    on_taxes: false,
                    slices: Vec::new(),
                    formula: None,
                }],
            }],
            policy,
            places,
        )?;
        let (net, vat) = xlarge_module_sales::published::loyalty_reduction(
            worked[0].net,
            worked[0].of_group("kdv"),
            xlarge_module_sales::published::money_of(loyalty, places),
            places,
        );
        Ok(Line {
            row: serde_json::from_value(json!({
                "id": "a", "position": 1, "description": "Press", "qty": qty,
                "unitPrice": unit_price, "discount": discount, "vatCode": "KDV",
                "vatRate": rate, "loyaltyDiscount": loyalty,
            }))
            .expect("a line"),
            currency: "TRY".into(),
            net,
            vat,
            withheld: Decimal::ZERO,
            gross: net + vat,
        })
    }

    #[test]
    fn a_line_comes_to_its_amount_at_any_price() -> Result<()> {
        let quantities = [
            "0.001", "0.37", "1", "3", "7", "12.5", "144", "9999", "750000",
        ];
        let prices = [
            "0", "0.01", "0.0375", "1", "9.99", "12.35", "333.333", "1999.9",
        ];
        let discounts = ["0", "0.5", "7.5", "10", "33.33", "100"];
        let mut seen = 0;
        for price_has in [Price::Excluded, Price::Included] {
            let policy = Policy {
                price: price_has,
                round_at: RoundAt::Line,
            };
            for places in [0, 2] {
                for qty in quantities {
                    for typed in prices {
                        for discount in discounts {
                            for rate in ["0", "1", "10", "20"] {
                                for loyalty in [0, 137] {
                                    let typed = [qty, typed, discount, rate];
                                    let line = line(typed, loyalty, &policy, places)?;
                                    let (price, off) = said(&line, Some(rules_of(policy)));
                                    let told = format!("{typed:?} {loyalty} {policy:?} {places}");
                                    let taken =
                                        off.as_ref().map_or(Decimal::ZERO, |off| off.amount);
                                    assert_eq!(
                                        rounded(line.row.qty * price, places) - taken,
                                        line.net,
                                        "{told}: {price}"
                                    );
                                    assert!(price.scale() <= MOST_PLACES, "{told}: {price}");
                                    if let Some(off) = off {
                                        assert_eq!(off.base - off.amount, line.net, "{told}");
                                        assert!(off.amount > Decimal::ZERO, "{told}");
                                        if let Some(rate) = off.rate {
                                            let of_base = rounded(off.base * rate, places);
                                            assert_eq!(of_base, off.amount, "{told}");
                                        }
                                    }
                                    seen += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(seen, 2 * 2 * 9 * 8 * 6 * 4 * 2);
        Ok(())
    }

    /// What was typed without the tax is written as it was typed, whatever its
    /// places; what had the tax in it takes no more places than it needs.
    #[test]
    fn a_price_takes_the_places_it_needs() -> Result<()> {
        let (out, inside) = (
            Policy::today(),
            Policy {
                price: Price::Included,
                ..Policy::today()
            },
        );
        for (policy, qty, typed, price) in [
            (out, "10", "10", "10"),
            (out, "1", "10.1267", "10.1267"),
            (inside, "10", "12", "10.00"),
            (inside, "1", "10", "8.33"),
            (inside, "3", "10", "8.333"),
            (inside, "1000", "10", "8.33333"),
            (inside, "750000", "0.07", "0.05833333"),
        ] {
            let line = line([qty, typed, "0", "20"], 0, &policy, 2)?;
            let (said, off) = said(&line, Some(rules_of(policy)));
            assert_eq!(said.to_string(), price, "{qty} at {typed}");
            assert!(off.is_none());
        }
        // A price that cannot be told apart at eight places over a quantity
        // this large is the nearest there is, and a cent is left.
        let line = line(["3000000", "10", "0", "20"], 0, &inside, 2)?;
        let (said, _) = said(&line, Some(TAX_INSIDE));
        assert_eq!((line.net, said), (d("25000000.00"), d("8.33333333")));
        assert_eq!(rounded(line.row.qty * said, 2), d("24999999.99"));
        Ok(())
    }
}
