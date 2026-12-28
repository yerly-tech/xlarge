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
pub(super) type Drawn = (i64, i64, i64, i64);

fn issued(drawn: &[Drawn], round_at: RoundAt, places: u32) -> Result<Vec<Line>> {
    issued_at(drawn, Price::Excluded, round_at, places)
}

pub(super) fn issued_at(
    drawn: &[Drawn],
    price: Price,
    round_at: RoundAt,
    places: u32,
) -> Result<Vec<Line>> {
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
    let policy = Policy { price, round_at };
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
                    exemption_reason: None,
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
    /// What was posted beside it when it ended its line.
    closed: Returned,
}

/// The reversals of one invoice so far.
struct Reversals {
    places: u32,
    lines: Vec<Line>,
    whole: Returned,
    credits: Credits,
    goods: Vec<Decimal>,
    live: Vec<Live>,
    /// The running totals looked at before their line ended, and the taxes
    /// among them that were off their rate.
    totals: std::cell::Cell<usize>,
    missed: std::cell::Cell<usize>,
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
            credits: Credits::for_lines(&lines),
            lines,
            whole,
            live: Vec::new(),
            totals: std::cell::Cell::default(),
            missed: std::cell::Cell::default(),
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
            net,
            self.places,
        )?;
        let took = Returned { net, vat, withheld };
        self.add(line, &took, Decimal::ZERO)?;
        Ok(())
    }

    fn give_back(&mut self, line: usize, qty: Decimal) -> Result<()> {
        let took = return_taxes(
            &self.credits,
            &self.whole,
            &self.lines[line],
            qty,
            qty == self.goods[line],
            self.places,
        )?;
        self.goods[line] -= qty;
        let closed = self.add(line, &took, qty)?;
        self.live.push(Live {
            line,
            qty,
            took,
            closed,
        });
        Ok(())
    }

    /// Voids the last return of a line, when nothing later was taken off it.
    /// Returns of the other lines may be later.
    fn void(&mut self, line: usize) {
        if let Some(last) = self.live.iter().rposition(|back| back.line == line) {
            let Live {
                line,
                qty,
                took,
                closed,
            } = self.live.remove(last);
            self.goods[line] += qty;
            let id = self.lines[line].row.id.clone();
            let nought = Returned::default();
            self.credits.add(&id, &nought.less(&took));
            self.credits.came_back(&id, -qty, None);
            self.credits.close(&id, &nought.less(&closed));
            self.check();
        }
    }

    /// Counts a document and the goods it brought back, and hands back what is
    /// closed beside it.
    fn add(&mut self, line: usize, took: &Returned, goods: Decimal) -> Result<Returned> {
        assert!(
            figures(took).iter().all(|part| *part >= Decimal::ZERO),
            "{took:?}"
        );
        let before = self.before(line);
        let id = self.lines[line].row.id.clone();
        self.credits.add(&id, took);
        self.credits.came_back(&id, goods, None);
        let stays = self.credits.stays(
            &self.whole,
            &self.lines,
            &self.lines[line],
            false,
            self.places,
        )?;
        self.check_taxes(line, took, &before, stays.as_deref());
        let closed = stays.unwrap_or_default().goods;
        self.credits.close(&id, &closed);
        self.check();
        Ok(closed)
    }

    /// The document's own taxes are within one smallest amount of the rate on
    /// its own net, the last one's too, and the line's running total is the rate
    /// on all of it as far as `holds_to` says. `stays` is what is closed.
    fn check_taxes(&self, at: usize, took: &Returned, before: &Returned, stays: Option<&Returned>) {
        let line = &self.lines[at];
        let told = || format!("{took:?} after {before:?} of {line:?}");
        assert!(took.withheld <= took.vat, "{}", told());
        let unit = Decimal::new(1, self.places);
        let rate = line.row.vat_rate / Decimal::ONE_HUNDRED;
        let fraction = line.row.withholding_fraction.unwrap_or_default();
        let total = self.before(at);
        let ends = total.net == line.net;
        for (tax, base, rate, of_line, taken) in [
            (took.vat, took.net, rate, line.vat, total.vat),
            (
                took.withheld,
                took.vat,
                fraction,
                line.withheld,
                total.withheld,
            ),
        ] {
            let away = tax - base * rate;
            assert!(away.abs() <= unit, "{}", told());
            // More than the line has only when the file cannot say less.
            assert!(taken <= of_line || away <= Decimal::ZERO, "{}", told());
        }
        if ends {
            let mut total = total.clone();
            total.add(&stays.cloned().unwrap_or_default());
            assert_eq!(
                figures(&total),
                [line.net, line.vat, line.withheld],
                "{}",
                told()
            );
            // A line rounded on its own needs nothing beside it.
            let own = (line.vat - line.net * rate).abs();
            let own_held = (line.withheld - line.vat * fraction).abs();
            assert!(
                stays.is_none() || own > unit / Decimal::TWO || own_held > unit / Decimal::TWO,
                "{}",
                told()
            );
        } else {
            let correction = stays.cloned().unwrap_or_default();
            assert_eq!(correction.net, Decimal::ZERO);
            assert_eq!(correction.vat, (line.vat - total.vat).min(Decimal::ZERO));
            assert_eq!(
                correction.withheld,
                (line.withheld - total.withheld).min(Decimal::ZERO)
            );
            // More than the line owes only when it asks for more withholding
            // than the file may say, and the document says all its own.
            assert!(
                owed(&total) <= line.net + line.vat - line.withheld
                    || total.vat > line.vat
                    || took.withheld >= took.vat * fraction,
                "{}",
                told()
            );
            for (rate, base, tax, taken, capped) in [
                (
                    rate,
                    [line.net, total.net, took.net],
                    [line.vat, total.vat, took.vat],
                    before.vat,
                    false,
                ),
                (
                    fraction,
                    [line.vat, total.vat, took.vat],
                    [line.withheld, total.withheld, took.withheld],
                    before.withheld,
                    true,
                ),
            ] {
                let missed = self.holds_to(rate, base, tax, taken, capped);
                assert!(missed.is_ok(), "{missed:?}: {}", told());
                self.missed
                    .set(self.missed.get() + usize::from(missed == Ok(true)));
            }
            self.totals.set(self.totals.get() + 1);
        }
    }

    /// What holds of a running total before the line ends. It is the rate on
    /// everything taken back so far, rounded once, unless that is out of reach:
    /// it would put this document, or the rest of the line taken back in one
    /// piece, more than one smallest amount from the rate on its own base, or
    /// withhold more than the VAT. Then it moves towards the line's own
    /// difference from its rate, and is never further off than that or than half
    /// a smallest amount.
    ///
    /// `base` and `tax` are the line's, the running total's and the
    /// document's. True is a total that missed.
    fn holds_to(
        &self,
        rate: Decimal,
        base: [Decimal; 3],
        tax: [Decimal; 3],
        taken: Decimal,
        capped: bool,
    ) -> std::result::Result<bool, &'static str> {
        let unit = Decimal::new(1, self.places);
        let exact = base[1] * rate;
        let wanted = exact.round_dp_with_strategy(
            self.places,
            rust_decimal::RoundingStrategy::MidpointAwayFromZero,
        );
        if tax[1] == wanted {
            return Ok(false);
        }
        // A document that cannot reach the rate rounds its own tax towards it,
        // so it never leaves the total further off than it found it. Past the
        // line's own VAT its withholding is all there is to take.
        let (off, half) = (tax[1] - exact, unit / Decimal::TWO);
        let most = tax[0] - base[0] * rate;
        let least = tax[0] - base[0].max(base[1]) * rate;
        if off > most.max(half) || off < least.min(-half) {
            return Err("further off than the line itself");
        }
        let reaches = |base: Decimal, tax: Decimal| {
            tax >= Decimal::ZERO
                && (tax - base * rate).abs() <= unit
                && !(capped && tax > base)
                && !(base.is_zero() && !tax.is_zero())
        };
        if reaches(base[2], wanted - taken) && reaches(base[0] - base[1], tax[0] - wanted) {
            return Err("off where the rate was in reach");
        }
        Ok(true)
    }

    /// The file can round up. The books stay within both limits.
    fn check(&self) {
        assert!(self.credits.total.part_of(&self.whole));
        for line in &self.lines {
            if let Some(taken) = self.credits.lines.get(&line.row.id) {
                assert!(
                    taken.part_of(&Returned::of_line(line)),
                    "{taken:?} of {line:?}"
                );
                if taken.net == line.net {
                    assert_eq!(owed(taken), line.net + line.vat - line.withheld);
                }
            }
        }
    }
}

fn reverse(
    drawn: &[Drawn],
    round_at: RoundAt,
    places: u32,
    steps: &[(u8, usize, i64)],
) -> Result<Option<(usize, usize)>> {
    let Some(mut now) = Reversals::of(drawn, round_at, places)? else {
        return Ok(None);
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
    Ok(Some((now.missed.get(), now.totals.get())))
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

/// The last line of eight is two or more off its rate. Its file may not say so
/// much, and a return of another line that is ahead of its tax for now must
/// not take from what this one may still give back.
#[test]
fn a_line_far_from_its_rate_ends_with_what_its_file_may_say() -> Result<()> {
    let drawn = [
        (60, 105, 20, 5),
        (9, 181, 10, 2),
        (9, 12, 0, 0),
        (1, 50, 0, 0),
        (1, 50, 0, 0),
        (27, 33, 1, 5),
        (1, 50, 0, 0),
        (46, 165_455, 1, 0),
    ];
    for places in [0, 2, 3] {
        for round_at in [RoundAt::Line, RoundAt::Total] {
            reverse(&drawn, round_at, places, &[(0, 7, 11_029)])?;
        }
    }
    Ok(())
}

/// Drawn once and found wrong: the last line of four is credited but for its
/// smallest amount, and the credit after it must still find a tax that its own
/// net carries.
#[test]
fn a_credit_of_all_but_the_last_cent_leaves_what_that_cent_may_say() -> Result<()> {
    let drawn = [
        (11, 8_143, 10, 0),
        (20, 250, 1, 0),
        (19, 67_110, 1, 2),
        (6, 198, 10, 5),
    ];
    for places in [0, 2, 3] {
        for round_at in [RoundAt::Line, RoundAt::Total] {
            reverse(&drawn, round_at, places, &[(0, 3, 8_749)])?;
        }
    }
    Ok(())
}

/// Lines of 1, 1 and 3 at 0.02 with 20% VAT rounded on the total: 0.02 of VAT on
/// 0.10, all of it on the last line, whose 0.06 would carry 0.012. One unit
/// comes back, then 0.02 is credited twice. The rate asks 0.00, 0.01 and 0.02
/// of the running total, and the first document already takes a kurus.
#[test]
fn a_line_rounded_on_the_total_gives_its_vat_before_it_is_too_late() -> Result<()> {
    let drawn = [(10, 20, 20, 0), (10, 20, 20, 0), (30, 20, 20, 0)];
    let (cent, two) = (Decimal::new(1, 2), Decimal::new(2, 2));
    let line = |now: &Reversals| (now.lines[2].net, now.lines[2].vat);
    let mut now = Reversals::of(&drawn, RoundAt::Total, 2)?.expect("three lines");
    assert_eq!(line(&now), (Decimal::new(6, 2), two));
    let mut taken = Vec::new();
    now.give_back(2, Decimal::ONE)?;
    taken.push(now.before(2).vat);
    for _ in 0..2 {
        now.credit(2, two)?;
        taken.push(now.before(2).vat);
    }
    assert_eq!(taken, [cent, cent, two]);
    assert_eq!((now.missed.get(), now.totals.get()), (1, 2));

    // Had the first taken none, as the rate asks, the 0.04 left could still be
    // credited in one piece. The line would have 0.02 left where that net
    // carries 0.008, and its file allows 0.01 of difference. Nobody knows, when
    // the first is written, which of the two follows.
    let mut waited = Reversals::of(&drawn, RoundAt::Total, 2)?.expect("three lines");
    let first = Returned {
        net: two,
        ..Default::default()
    };
    waited.credits.add("2", &first);
    let rest = two + two;
    let line = &waited.lines[2];
    let (vat, withheld) = credit_taxes(&waited.credits, &waited.whole, line, rest, 2)?;
    // So it says 0.01, and the other 0.01 would need an entry of its own.
    assert!(two - rest * Decimal::new(20, 2) > cent);
    assert_eq!(vat, cent);
    let took = Returned {
        net: rest,
        vat,
        withheld,
    };
    waited.credits.add("2", &took);
    let stays = waited
        .credits
        .stays(&waited.whole, &waited.lines, &waited.lines[2], false, 2)?
        .expect("a kurus is left");
    assert_eq!(figures(&stays), [Decimal::ZERO, cent, Decimal::ZERO]);
    Ok(())
}

/// The same net on a three-place document leaves seven fils available.
/// Only a two-place credit has taken the last amount it can name.
#[test]
fn only_a_credit_at_two_places_closes_the_last_fils() -> Result<()> {
    let mut sale = Reversals::of(&[(10, 1570, 20, 5)], RoundAt::Line, 3)?.expect("one line");
    let line = &sale.lines[0];
    let net = Decimal::new(15, 2);
    let (vat, withheld) = credit_taxes(&sale.credits, &sale.whole, line, net, 2)?;
    let took = Returned { net, vat, withheld };
    let mut old = sale.credits.clone();
    old.add(&line.row.id, &took);
    // Only the excess withholding comes back. Seven fils remain.
    let tax = old
        .stays(&sale.whole, &sale.lines, line, false, 3)?
        .unwrap();
    assert_eq!(
        figures(&tax),
        [Decimal::ZERO, Decimal::ZERO, Decimal::new(-4, 3)]
    );

    sale.credits.add_credit(&line.row.id, &took, 2);
    let left = sale
        .credits
        .stays(&sale.whole, &sale.lines, line, false, 3)?
        .expect("the remaining fils");
    assert_eq!(left.net, Decimal::new(7, 3));
    assert_eq!(figures(&left), figures(&sale.whole.less(&took)));
    Ok(())
}

/// How often a running total is off its rate, on two hundred invoices of every
/// currency's places and each rounding: never when a line is rounded alone.
/// `holds_to` has already refused one that was off without need.
#[test]
fn only_rounding_on_the_total_puts_a_running_total_off_its_rate() -> Result<()> {
    use proptest::strategy::ValueTree;
    let mut runner = proptest::test_runner::TestRunner::deterministic();
    let small = prop::collection::vec(
        (
            1i64..=60,
            1i64..=300,
            Just(20i64),
            prop::sample::select(vec![0i64, 5, 7]),
        ),
        1..=3,
    );
    let steps = prop::collection::vec((0u8..8, 0usize..3, 1i64..=300), 0..12);
    for (currency, places) in [("TRY", 2), ("JPY", 0), ("KWD", 3), ("USD", 2)] {
        for round_at in [RoundAt::Line, RoundAt::Total] {
            let (mut invoices, mut off, mut missed, mut totals) = (0, 0, 0, 0);
            while invoices < 200 {
                let drawn = small.new_tree(&mut runner).expect("lines").current();
                let steps = steps.new_tree(&mut runner).expect("steps").current();
                let Some(done) = reverse(&drawn, round_at, places, &steps)? else {
                    continue;
                };
                invoices += 1;
                off += usize::from(done.0 > 0);
                missed += done.0;
                totals += done.1;
            }
            println!("{currency} {round_at:?}: {missed} of {totals} on {off} of {invoices}");
            if round_at == RoundAt::Line {
                assert_eq!(missed, 0, "{currency}");
            }
        }
    }
    Ok(())
}

/// What the documents took of a line's net, in smallest amounts, and of it what
/// old returns took for how many tenths of a unit.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ByHand {
    pub net: i64,
    pub old: i64,
    pub old_goods: i64,
}

/// The net the customer keeps past the invoice once every line has ended, in
/// whole numbers and never by asking `closing`: what the documents took past
/// it, less what old returns took of a line past the exact share of their
/// goods. Nought says that the invoice ends where it began.
pub(super) fn kept(lines: &[Line], did: &[ByHand], places: u32) -> Result<i64> {
    let (mut past, mut rounded) = (0, 0);
    for (line, did) in lines.iter().zip(did) {
        let (net, qty) = (minor(line.net, places)?, minor(line.row.qty, 1)?);
        let share = (net * did.old_goods + qty - 1).div_euclid(qty);
        past += did.net - net;
        rounded += (did.old - share).min(did.net - net).max(0);
    }
    Ok((past - rounded).max(0))
}

/// One document an older build recorded: a return of `goods`, each part of the
/// line rounded on its own, or a price credit that gave back no withholding.
/// Nothing when the line had no net left to credit. That build let goods come
/// back whatever had been credited of them.
fn older(
    credits: &mut Credits,
    line: &Line,
    goods: Option<Decimal>,
    size: i64,
    places: u32,
) -> Result<Option<Returned>> {
    let id = &line.row.id;
    let took = if let Some(qty) = goods {
        let (net, vat, withheld) = crate::collections::returned_part(line, qty, places)?;
        Returned { net, vat, withheld }
    } else {
        let before = credits.lines.get(id).map_or(Decimal::ZERO, |line| line.net);
        let net = (line.net - before).min(Decimal::new(size, places));
        if net <= Decimal::ZERO {
            return Ok(None);
        }
        let (net, vat) = crate::notes::amounts(net, line, places)?;
        Returned {
            net,
            vat,
            withheld: Decimal::ZERO,
        }
    };
    credits.add(id, &took);
    credits.older = true;
    if let Some(qty) = goods {
        credits.came_back(id, qty, Some(&took));
    }
    Ok(Some(took))
}

/// A line credited whole and then returned too, by an older build, gave the
/// customer the money twice. Ending the invoice does not hide it.
#[test]
fn money_given_twice_is_not_closed_as_a_rounding() -> Result<()> {
    let drawn = [(10, 100_000, 20, 5), (10, 100_000, 20, 5)];
    let sale = Reversals::of(&drawn, RoundAt::Line, 2)?.expect("two lines");
    let (first, second) = (&sale.lines[0], &sale.lines[1]);
    let mut credits = sale.credits;
    older(&mut credits, first, None, i64::MAX, 2)?;
    older(&mut credits, first, Some(first.row.qty), 0, 2)?;
    credits.add(&second.row.id, &Returned::of_line(second));
    credits.came_back(&second.row.id, second.row.qty, None);
    for line in [first, second] {
        let stays = credits.stays(&sale.whole, &sale.lines, line, false, 2)?;
        assert!(stays.is_none(), "{stays:?}");
    }
    Ok(())
}

/// Old documents first, then new ones until every line has ended. Every new one
/// is one a person can read. The last leaves nothing to pay, and nothing taken
/// too much but the net a person typed.
fn end_an_older_invoice(
    drawn: &[Drawn],
    round_at: RoundAt,
    places: u32,
    before: &[(bool, usize, i64)],
    steps: &[(bool, usize, i64)],
) -> Result<()> {
    let Some(sale) = Reversals::of(drawn, round_at, places)? else {
        return Ok(());
    };
    let (lines, whole) = (sale.lines, sale.whole);
    let mut goods: Vec<Decimal> = lines.iter().map(|line| line.row.qty).collect();
    let mut credits = sale.credits;
    let mut did = vec![ByHand::default(); lines.len()];
    for &(credit, at, size) in before {
        let at = at % lines.len();
        let back = Decimal::ONE.min(goods[at]);
        if credit {
            if let Some(took) = older(&mut credits, &lines[at], None, size, places)? {
                did[at].net += minor(took.net, places)?;
            }
        } else if back > Decimal::ZERO
            && let Some(took) = older(&mut credits, &lines[at], Some(back), size, places)?
        {
            goods[at] -= back;
            did[at].net += minor(took.net, places)?;
            did[at].old += minor(took.net, places)?;
            did[at].old_goods += minor(back, 1)?;
        }
    }
    let left = |credits: &Credits, line: &Line| {
        let taken = credits.lines.get(&line.row.id);
        line.net - taken.map_or(Decimal::ZERO, |taken| taken.net)
    };
    // Old documents that brought every line back leave no new one to close with.
    if goods.iter().all(Decimal::is_zero) {
        return Ok(());
    }
    let ends: Vec<(bool, usize, i64)> = (0..lines.len())
        .flat_map(|line| [(true, line, i64::MAX), (false, line, 0)])
        .collect();
    for &(credit, at, size) in steps.iter().chain(&ends) {
        let at = at % lines.len();
        let line = &lines[at];
        // Nobody can take more than the invoice has once every line has ended.
        let open = if credits.all_ended(&lines) {
            credits.left(&whole, line).net
        } else {
            left(&credits, line)
        };
        let mut back = Decimal::ZERO;
        let took = if credit && open > Decimal::ZERO {
            let net = open.min(Decimal::new(size, places));
            let (vat, withheld) = credit_taxes(&credits, &whole, line, net, places)?;
            Returned { net, vat, withheld }
        } else if !credit && goods[at] > Decimal::ZERO {
            back = if size == 0 {
                goods[at]
            } else {
                goods[at].min(Decimal::ONE)
            };
            let last = back == goods[at];
            goods[at] -= back;
            return_taxes(&credits, &whole, line, back, last, places)?
        } else {
            continue;
        };
        assert!(
            figures(&took).iter().all(|part| *part >= Decimal::ZERO) && took.withheld <= took.vat,
            "{took:?} of {line:?}"
        );
        let (unit, rate) = (
            Decimal::new(1, places),
            line.row.vat_rate / Decimal::ONE_HUNDRED,
        );
        let fraction = line.row.withholding_fraction.unwrap_or_default();
        assert!(
            (took.vat - took.net * rate).abs() <= unit
                && (took.withheld - took.vat * fraction).abs() <= unit,
            "{took:?} of {line:?}"
        );
        did[at].net += minor(took.net, places)?;
        credits.add(&line.row.id, &took);
        credits.came_back(&line.row.id, back, None);
        if let Some(stays) = credits.stays(&whole, &lines, line, false, places)? {
            credits.close(&line.row.id, &stays);
        }
    }
    let keeps = kept(&lines, &did, places)?;
    let past = credits.total.less(&whole);
    assert_eq!(minor(past.net, places)?, keeps, "{did:?} {credits:?}");
    assert!(
        owed(&past) >= past.net,
        "{credits:?} leaves something to pay"
    );
    if keeps == 0 {
        assert_eq!(figures(&credits.total), figures(&whole), "{credits:?}");
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 4096, .. ProptestConfig::default() })]
    #[test]
    fn an_invoice_older_builds_reversed_in_part_leaves_nothing_to_pay(
        drawn in drawn(),
        before in prop::collection::vec((any::<bool>(), 0usize..8, 1i64..=3_000), 0..12),
        steps in prop::collection::vec((any::<bool>(), 0usize..8, 1i64..=3_000), 0..12),
    ) {
        for places in [0, 2, 3] {
            for round_at in [RoundAt::Line, RoundAt::Total] {
                end_an_older_invoice(&drawn, round_at, places, &before, &steps)
                    .expect("nothing still there is refused");
            }
        }
    }
}

/// Deduct one line's gross. The down payment had no withholding.
pub(super) fn deduct(lines: &mut Vec<Line>, whole: &mut Returned, at: usize) {
    deduct_part(lines, whole, at, Decimal::ONE, 0);
}

pub(super) fn deduct_part(
    lines: &mut Vec<Line>,
    whole: &mut Returned,
    at: usize,
    size: Decimal,
    tenths: i64,
) {
    let mut down = lines[at].clone();
    down.row.id = format!("down{}", lines.len());
    down.row.line_kind = "down_payment".into();
    down.row.position = lines.len() as i64 + 1;
    down.row.qty = Decimal::ONE;
    let fraction = Decimal::new(tenths, 1);
    down.row.withholding_fraction = (tenths > 0).then_some(fraction);
    down.net *= -size;
    down.vat *= -size;
    down.gross = down.net + down.vat;
    down.withheld = down.vat * fraction;
    down.row.unit_price = down.net;
    down.row.signed_gross = Some(down.gross);
    whole.add(&Returned::of_line(&down));
    lines.push(down);
}

/// A note credits several lines in part or in full. Return the rest in turn.
/// The amounts are whole hundreds so there is no rounding on a single line.
fn after_down_payment(drawn: &[(i64, i64, bool)], down: usize, places: u32) -> Result<()> {
    let goods: Vec<_> = drawn
        .iter()
        .map(|&(vat, held, _)| (10, 2000, vat, held))
        .collect();
    let mut lines = issued(&goods, RoundAt::Line, places)?;
    let mut whole = Returned::default();
    for line in &lines {
        whole.add(&Returned::of_line(line));
    }
    deduct(&mut lines, &mut whole, down % goods.len());
    let mut credits = Credits::for_lines(&lines);
    let mut ended = vec![false; goods.len()];
    for note in [true, false] {
        for (at, &(_, _, full)) in drawn.iter().enumerate() {
            let line = &lines[at];
            let took = if note {
                let net = if full {
                    line.net
                } else {
                    line.net / Decimal::TWO
                };
                let taxes = credit_taxes(&credits, &whole, line, net, places);
                if net > whole.net - credits.total.net {
                    assert_eq!(
                        taxes.expect_err("past the invoice").code,
                        "invoice.credit_exceeds_invoice_net"
                    );
                    continue;
                }
                let (vat, withheld) = taxes?;
                ended[at] = full;
                Returned { net, vat, withheld }
            } else if !ended[at] {
                let took = return_taxes(&credits, &whole, line, Decimal::ONE, true, places)?;
                credits.came_back(&line.row.id, Decimal::ONE, None);
                ended[at] = true;
                took
            } else {
                continue;
            };
            credits.add(&line.row.id, &took);
            let more = note && at + 1 < goods.len();
            let left = credits.stays(&whole, &lines, line, more, places)?;
            if let Some(left) = left {
                if more || !ended.iter().all(|&done| done) {
                    assert!(ended[at] || left.net.is_zero());
                    let mut after = credits.total.clone();
                    after.add(&left);
                    assert!(
                        after.vat <= whole.vat && after.withheld <= whole.withheld,
                        "{drawn:?} at {at}: {left:?}"
                    );
                }
                credits.close(&line.row.id, &left);
            }
        }
    }
    assert_eq!(figures(&credits.total), figures(&whole));
    Ok(())
}

proptest! {
    #[test]
    fn a_note_after_a_down_payment_leaves_the_other_goods_open(
        lines in prop::collection::vec((prop::sample::select(vec![10i64, 20]),
            prop::sample::select(vec![0i64, 5, 7]), any::<bool>()), 2..=8),
        down in 0usize..8,
    ) {
        for places in [0, 2, 3] {
            after_down_payment(&lines, down, places).expect("the rest can come back");
        }
    }
}

proptest! {
    #[test]
    fn two_advances_and_two_voids(
        rates in prop::collection::vec(prop::sample::select(vec![10i64,20]), 3),
        held in prop::collection::vec(prop::sample::select(vec![0i64, 5, 7]), 3),
        units in prop::collection::vec(1i64..=3, 3),
        first in 0usize..3,
        step in 1usize..3,
        size in prop::sample::select(vec![125i64, 150, 175]),
    ) {
        let drawn: Vec<_> = rates.into_iter().zip(held).zip(units)
            .map(|((rate, held), qty)| (qty * 10, 6000 / qty, rate, held)).collect();
        for places in [0, 2, 3] {
            super::every_order::void_after_advances(&drawn, first, (first+step)%3, places, size)
                .expect("both returns can be voided");
        }
    }
}
