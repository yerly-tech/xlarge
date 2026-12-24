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
        .map(|&(qty, price, rate, _)| TaxLine {
            qty: Decimal::new(qty, 1),
            unit_price: Decimal::new(price, places + 1),
            discount: Decimal::ZERO,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges: vec![Charge {
                code: "KDV".into(),
                group: "vat".into(),
                percent: Decimal::from(rate),
                per_unit: Decimal::ZERO,
                sequence: 1,
                on_taxes: false,
                slices: Vec::new(),
                formula: None,
            }],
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
                withheld: crate::invoices::withheld_of(vat, fraction, places)?,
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
    fn before(&self, line: usize) -> Returned {
        let id = &self.lines[line].row.id;
        self.credits.lines.get(id).cloned().unwrap_or_default()
    }

    fn left(&self, line: usize) -> Returned {
        self.credits
            .left(&self.whole, &self.lines[line], &Returned::default())
    }

    fn credit(&mut self, line: usize, net: Decimal) -> Result<()> {
        let (vat, withheld) = credit_taxes(
            &self.lines[line],
            net,
            self.places,
            &self.before(line),
            &self.left(line),
        )?;
        let took = Returned { net, vat, withheld };
        self.add(line, &took);
        Ok(())
    }

    fn give_back(&mut self, line: usize, qty: Decimal) -> Result<()> {
        let took = return_taxes(
            &self.lines[line],
            qty,
            self.places,
            qty == self.goods[line],
            &self.before(line),
            &self.left(line),
        )?;
        self.goods[line] -= qty;
        self.add(line, &took);
        self.live.push(Live { line, qty, took });
        Ok(())
    }

    /// Voids the last return, when nothing later was taken off its line.
    fn void(&mut self) {
        if let Some(Live { line, qty, took }) = self.live.pop() {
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
        let id = self.lines[line].row.id.clone();
        self.credits.add_line(id, took.net, took.vat, took.withheld);
        self.check();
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
                // A line below nought moves its share onto the others.
                assert!(
                    self.lines.iter().any(|line| line.vat < Decimal::ZERO)
                        || owed(taken) <= line.net + line.vat - line.withheld,
                    "{taken:?} of {line:?}"
                );
                assert!(
                    taken.net <= line.net
                        && taken.vat <= line.vat.max(Decimal::ZERO)
                        && taken.withheld <= line.withheld.max(Decimal::ZERO),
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
    let lines = issued(drawn, round_at, places)?;
    // Rounding on the total can leave a last line of nought or less.
    if lines.iter().any(|line| line.net <= Decimal::ZERO) {
        return Ok(());
    }
    let mut whole = Returned::default();
    for line in &lines {
        whole.net += line.net;
        whole.vat += line.vat;
        whole.withheld += line.withheld;
    }
    // Nor can a credit or a return take back a withholding below nought, which
    // a last line of a few cents with a VAT below nought can leave alone.
    if whole.withheld < Decimal::ZERO {
        return Ok(());
    }
    let mut now = Reversals {
        places,
        goods: lines.iter().map(|line| line.row.qty).collect(),
        lines,
        whole,
        credits: Credits::default(),
        live: Vec::new(),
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
                    now.void();
                    assert_eq!(figures(&now.credits.total), before);
                }
            }
            7 => now.void(),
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

fn drawn() -> impl Strategy<Value = Vec<Drawn>> {
    prop::collection::vec(
        (
            1i64..=60,
            prop_oneof![1i64..=300, 1i64..=200_000],
            prop::sample::select(vec![0i64, 1, 10, 20]),
            prop::sample::select(vec![0i64, 2, 5, 7, 9, 10]),
        ),
        2..=3,
    )
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 4096, .. ProptestConfig::default() })]
    #[test]
    fn any_order_stays_within_what_is_left_and_ends_at_zero(
        drawn in drawn(),
        steps in prop::collection::vec((0u8..8, 0usize..3, 1i64..=30_000), 0..40),
    ) {
        for places in [0, 2, 3] {
            for round_at in [RoundAt::Line, RoundAt::Total] {
                reverse(&drawn, round_at, places, &steps).expect("nothing still there is refused");
            }
        }
    }
}

/// Ten units of 10.1 take their VAT rounded up and their withholding rounded
/// down, until the last cent of net is less than the withholding left.
#[test]
fn many_rounded_returns_leave_no_more_withholding_than_the_rest_owes() -> Result<()> {
    let drawn = [(101, 130, 20, 5), (10, 1_000, 20, 0)];
    let returns = [(3, 0, 1); 10];
    for round_at in [RoundAt::Line, RoundAt::Total] {
        reverse(&drawn, round_at, 2, &returns)?;
    }
    Ok(())
}
