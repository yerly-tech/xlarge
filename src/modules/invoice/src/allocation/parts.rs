//! Credits, returns and voids of an invoice's lines in any order, with the
//! arithmetic the actions use and no database, so thousands of orders are
//! cheap. The accounting tests run fewer of them through the journal.
use super::*;
use crate::collections::return_taxes;
use crate::model::LineRow;
use crate::notes::credit_taxes;
use crate::tax_engine::{Charge, Policy, Price, RoundAt, TaxLine, compute};
use proptest::prelude::*;

/// A line as drawn: quantity in tenths, unit price in tenths of the
/// currency's smallest amount, VAT per cent, and tenths of the VAT withheld.
type Drawn = (i64, i64, i64, i64);

fn issued(drawn: &[Drawn], round_at: RoundAt, places: u32) -> Result<Vec<Line>> {
    let asked: Vec<TaxLine> = drawn
        .iter()
        .map(|&(qty, price, rate, tenths)| TaxLine {
            qty: Decimal::new(qty, 1),
            unit_price: Decimal::new(price, places + 1),
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            // As `invoices::get` asks for them, so a total rounded once rounds
            // the withholding once too.
            charges: [
                ("KDV", "vat", rate, 10, false),
                ("W", "held", tenths * 10, 20, true),
            ]
            .into_iter()
            .filter(|&(code, _, percent, _, _)| code == "KDV" || percent > 0)
            .map(|(code, group, percent, sequence, on_taxes)| Charge {
                code: code.into(),
                group: group.into(),
                percent: Decimal::from(percent),
                per_unit: Decimal::ZERO,
                sequence,
                on_taxes,
                slices: Vec::new(),
                formula: None,
            })
            .collect(),
        })
        .collect();
    let policy = Policy {
        price: Price::Excluded,
        round_at,
    };
    compute(&asked, &policy, places)?
        .into_iter()
        .zip(asked)
        .zip(drawn)
        .enumerate()
        .map(|(at, ((worked, asked), &(_, _, rate, tenths)))| {
            let vat = worked.of_group("vat");
            let fraction = (tenths > 0).then(|| Decimal::new(tenths, 1));
            Ok(Line {
                row: LineRow {
                    id: at.to_string(),
                    position: at as i64 + 1,
                    product: None,
                    description: "Analysis".into(),
                    qty: asked.qty,
                    unit: None,
                    unit_price: asked.unit_price,
                    discount: Decimal::ZERO,
                    vat_code: "KDV".into(),
                    vat_rate: Decimal::from(rate),
                    exemption_code: None,
                    customs_code: None,
                    withholding_code: None,
                    withholding_fraction: fraction,
                    declaration_tag: None,
                    vat_formula: None,
                    line_kind: "product".into(),
                    signed_gross: None,
                    down_payment: None,
                    loyalty_discount: 0,
                },
                currency: "TRY".into(),
                net: worked.net,
                vat,
                withheld: worked.of_group("held"),
                gross: worked.net + vat,
            })
        })
        .collect()
}

fn owed(of: &Returned) -> Decimal {
    of.net + of.vat - of.withheld
}

fn figures(of: &Returned) -> [Decimal; 3] {
    [of.net, of.vat, of.withheld]
}

struct Live {
    line: usize,
    qty: Decimal,
    took: Returned,
}

/// The reversals of one invoice so far.
struct Reversals {
    places: u32,
    lines: Vec<Line>,
    whole: Returned,
    credits: Credits,
    goods: Vec<Decimal>,
    live: Vec<Live>,
}

impl Reversals {
    /// The invoice as issued, or none when nothing of it can come back.
    fn of(drawn: &[Drawn], round_at: RoundAt, places: u32) -> Result<Option<Self>> {
        let lines = issued(drawn, round_at, places)?;
        // Rounding on the total can leave a last line of nought or less.
        if lines.iter().any(|line| line.net <= Decimal::ZERO) {
            return Ok(None);
        }
        let mut whole = Returned::default();
        for line in &lines {
            whole.net += line.net;
            whole.vat += line.vat;
            whole.withheld += line.withheld;
        }
        // Nor can a credit or a return take back a withholding below nought,
        // which a last line of a few cents with a VAT below nought can leave
        // alone.
        if whole.withheld < Decimal::ZERO {
            return Ok(None);
        }
        let own = lines;
        let lines = reversible(&own, places)?;
        for (line, own) in lines.iter().zip(&own) {
            assert!(
                line.vat >= line.withheld && line.withheld >= Decimal::ZERO,
                "{line:?} of {own:?}"
            );
        }
        // Lines a document can carry are left as the invoice has them.
        if own
            .iter()
            .all(|line| line.vat >= line.withheld && line.withheld >= Decimal::ZERO)
        {
            for (line, own) in lines.iter().zip(&own) {
                assert_eq!((line.vat, line.withheld), (own.vat, own.withheld));
            }
        }
        Ok(Some(Reversals {
            places,
            goods: lines.iter().map(|line| line.row.qty).collect(),
            lines,
            whole,
            credits: Credits::default(),
            live: Vec::new(),
        }))
    }

    fn before(&self, line: usize) -> Returned {
        let id = &self.lines[line].row.id;
        self.credits.lines.get(id).cloned().unwrap_or_default()
    }

    fn credit(&mut self, line: usize, net: Decimal) -> Result<()> {
        let (vat, withheld) = credit_taxes(
            &self.credits,
            &self.whole,
            &self.lines[line],
            &Returned::default(),
            net,
            self.places,
        )?;
        let took = Returned { net, vat, withheld };
        self.add(line, &took);
        Ok(())
    }

    fn give_back(&mut self, line: usize, qty: Decimal) -> Result<()> {
        let took = return_taxes(
            &self.credits,
            &self.whole,
            &self.lines[line],
            &Returned::default(),
            qty,
            qty == self.goods[line],
            self.places,
        )?;
        self.goods[line] -= qty;
        self.add(line, &took);
        self.live.push(Live { line, qty, took });
        Ok(())
    }

    /// Voids the last return of a line, when nothing later was taken off it.
    /// Returns of the other lines may be later.
    fn void(&mut self, line: usize) {
        if let Some(last) = self.live.iter().rposition(|back| back.line == line) {
            let Live { line, qty, took } = self.live.remove(last);
            self.goods[line] += qty;
            let id = self.lines[line].row.id.clone();
            self.credits
                .add_line(id, -took.net, -took.vat, -took.withheld);
            self.check();
        }
    }

    fn add(&mut self, line: usize, took: &Returned) {
        assert!(
            figures(took).iter().all(|part| *part >= Decimal::ZERO),
            "{took:?}"
        );
        let before = self.before(line);
        let id = self.lines[line].row.id.clone();
        self.credits.add_line(id, took.net, took.vat, took.withheld);
        self.check();
        self.check_taxes(line, took, &before);
    }

    /// The document's own taxes are within one smallest amount of the rate on
    /// its own net, and the line's running total is the rate on all of it.
    fn check_taxes(&self, at: usize, took: &Returned, before: &Returned) {
        let line = &self.lines[at];
        let told = || format!("{took:?} after {before:?} of {line:?}");
        assert!(took.withheld <= took.vat, "{}", told());
        let unit = Decimal::new(1, self.places);
        let rate = line.row.vat_rate / Decimal::ONE_HUNDRED;
        let fraction = line.row.withholding_fraction.unwrap_or_default();
        let total = self.before(at);
        let ends = total.net == line.net;
        // How far the invoice itself put the line from its rate.
        let own = (line.vat - line.net * rate).abs();
        let own_held = (line.withheld - line.vat * fraction).abs();
        let away = took.vat - took.net * rate;
        if own <= unit {
            assert!(away.abs() <= unit, "{}", told());
        } else if !ends {
            // Such a line can run out of VAT before it runs out of net.
            let all = took.vat == line.vat - before.vat;
            assert!(away <= unit && (away >= -unit || all), "{}", told());
        }
        if own_held <= unit && (own <= unit || !ends) {
            let away = took.withheld - took.vat * fraction;
            assert!(away.abs() <= unit, "{}", told());
        }
        let rounded = |of: Decimal| {
            of.round_dp_with_strategy(
                self.places,
                rust_decimal::RoundingStrategy::MidpointAwayFromZero,
            )
        };
        if ends {
            assert_eq!(
                figures(&total),
                [line.net, line.vat, line.withheld],
                "{}",
                told()
            );
        } else if line.vat == rounded(line.net * rate)
            && line.withheld == rounded(line.vat * fraction)
        {
            let vat = rounded(total.net * rate);
            assert_eq!(total.vat, vat, "{}", told());
            assert_eq!(total.withheld, rounded(vat * fraction), "{}", told());
        }
    }

    fn check(&self) {
        let taken = &self.credits.total;
        for (part, whole) in figures(taken).iter().zip(figures(&self.whole)) {
            assert!(*part <= whole, "{taken:?} of {:?}", self.whole);
        }
        assert!(
            owed(taken) <= owed(&self.whole),
            "{taken:?} of {:?}",
            self.whole
        );
        for line in &self.lines {
            if let Some(taken) = self.credits.lines.get(&line.row.id) {
                assert!(
                    owed(taken) <= line.net + line.vat - line.withheld,
                    "{taken:?} of {line:?}"
                );
                assert!(
                    taken.net <= line.net
                        && taken.vat <= line.vat
                        && taken.withheld <= line.withheld,
                    "{taken:?} of {line:?}"
                );
            }
        }
    }
}

fn reverse(
    drawn: &[Drawn],
    round_at: RoundAt,
    places: u32,
    steps: &[(u8, usize, i64)],
) -> Result<()> {
    let Some(mut now) = Reversals::of(drawn, round_at, places)? else {
        return Ok(());
    };
    let unit = Decimal::new(1, places);
    for &(action, line, size) in steps {
        let line = line % now.lines.len();
        let net = now.lines[line].net - now.before(line).net;
        match action {
            0..=2 if net > Decimal::ZERO => {
                let some = match size % 4 {
                    0 => unit,
                    1 if net > unit => net - unit,
                    _ => (unit * Decimal::from(size)).min(net),
                };
                now.credit(line, some)?;
                // A later credit on its line is what refuses a void.
                now.live.retain(|back| back.line != line);
            }
            3..=5 if now.goods[line] > Decimal::ZERO => {
                let qty = [Decimal::new(1, 1), Decimal::ONE][usize::from(size % 3 > 0)];
                let qty = qty.min(now.goods[line]);
                now.give_back(line, qty)?;
            }
            6 => {
                let before = figures(&now.credits.total);
                if now.goods[line] > Decimal::ZERO {
                    now.give_back(line, now.goods[line])?;
                    now.void(line);
                    assert_eq!(figures(&now.credits.total), before);
                }
            }
            7 => now.void(line),
            _ => {}
        }
    }
    for line in 0..now.lines.len() {
        let net = now.lines[line].net - now.before(line).net;
        if net > Decimal::ZERO {
            now.credit(line, net)?;
        }
    }
    assert_eq!(figures(&now.credits.total), figures(&now.whole));
    Ok(())
}

/// Small returns must leave the credit after them the VAT and the withholding
/// its own net carries.
#[test]
fn a_credit_after_many_small_returns_takes_the_vat_of_its_own_net() -> Result<()> {
    // Quantity, price, returns, credited units, what the credit takes.
    for (drawn, returns, net, vat, held) in [
        ([(101, 130, 20, 5)], 8, 1, 0, 0),
        ([(1_000, 30, 20, 0)], 60, 120, 24, 0),
    ] {
        let mut now = Reversals::of(&drawn, RoundAt::Line, 2)?.expect("a line");
        for _ in 0..returns {
            now.give_back(0, Decimal::ONE)?;
        }
        let before = now.before(0);
        now.credit(0, Decimal::new(net, 2))?;
        let after = now.before(0);
        assert_eq!(after.vat - before.vat, Decimal::new(vat, 2));
        assert_eq!(after.withheld - before.withheld, Decimal::new(held, 2));
    }
    Ok(())
}

fn drawn() -> impl Strategy<Value = Vec<Drawn>> {
    prop::collection::vec(
        (
            1i64..=60,
            prop_oneof![1i64..=300, 1i64..=200_000],
            prop::sample::select(vec![0i64, 1, 10, 20]),
            prop::sample::select(vec![0i64, 2, 5, 7, 9, 10]),
        ),
        1..=8,
    )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 4096, .. ProptestConfig::default() })]
    #[test]
    fn any_order_stays_within_what_is_left_and_ends_at_zero(
        drawn in drawn(),
        steps in prop::collection::vec((0u8..8, 0usize..8, 1i64..=30_000), 0..40),
    ) {
        for places in [0, 2, 3] {
            for round_at in [RoundAt::Line, RoundAt::Total] {
                reverse(&drawn, round_at, places, &steps).expect("nothing still there is refused");
            }
        }
    }
}

/// Ten units of 10.1, each rounded on its own, would take their VAT rounded up
/// and their withholding rounded down, until the last cent of net is less than
/// the withholding left.
#[test]
fn many_rounded_returns_leave_no_more_withholding_than_the_rest_owes() -> Result<()> {
    let drawn = [(101, 130, 20, 5), (10, 1_000, 20, 0)];
    let returns = [(3, 0, 1); 10];
    for round_at in [RoundAt::Line, RoundAt::Total] {
        reverse(&drawn, round_at, 2, &returns)?;
    }
    Ok(())
}
