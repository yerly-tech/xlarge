//! Small invoices of up to four lines, taken back in every order of up to four
//! notes and returns, with the arithmetic the actions use and no database.
//! Each tax is held to the revenue administration's range in whole numbers,
//! never by asking `running`, and 120, the withheld account and 391 are counted
//! as the posting run would post them.
use super::parts::{Drawn, issued_at};
use super::*;
use crate::collections::return_taxes;
use crate::notes::credit_taxes;
use crate::tax_engine::{Price, RoundAt};

/// Quantity in tenths and unit price in tenths of the smallest amount: nets
/// of 1, 2, 3, 6 and 9, one of them a rounded half.
const GOODS: [(i64, i64); 5] = [(10, 10), (10, 20), (20, 15), (30, 20), (30, 30)];
/// VAT per cent, and tenths of it withheld.
const TAXES: [(i64, i64); 10] = [
    (0, 0),
    (1, 0),
    (1, 5),
    (1, 7),
    (10, 0),
    (10, 5),
    (10, 7),
    (20, 0),
    (20, 5),
    (20, 7),
];
/// The places of the invoice's currency, and its rate to one of two places.
const CURRENCIES: [(u32, Option<(i64, u32)>); 3] =
    [(0, Some((26, 2))), (2, None), (3, Some((1355, 1)))];

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Counts {
    invoices: u64,
    /// Orders in which the whole invoice came back, and the ones among them
    /// that needed an entry of their own.
    orders: u64,
    closed: u64,
    documents: u64,
    voids: u64,
    /// Documents after which the invoice had more VAT or withholding back than
    /// it charged, or the customer more than was owed, until the line ended.
    past: u64,
    ahead: u64,
}

impl Counts {
    fn add(&mut self, other: Counts) {
        self.invoices += other.invoices;
        self.orders += other.orders;
        self.closed += other.closed;
        self.documents += other.documents;
        self.voids += other.voids;
        self.past += other.past;
        self.ahead += other.ahead;
    }
}

struct Sale {
    lines: Vec<Line>,
    whole: Returned,
    drawn: Vec<Drawn>,
    places: u32,
    round_at: RoundAt,
}

/// An invoice part of the way back.
#[derive(Clone)]
struct Way {
    now: Standing,
    goods: Vec<Decimal>,
    /// Differences closed so far, one for a line at most.
    closed: usize,
    /// The last document was an older build's.
    by_older: bool,
}

#[derive(Clone, Copy, Debug)]
enum Take {
    Credit(i64),
    Return(Decimal),
}

/// The tax is within one of `base * part / of`, all in smallest amounts.
fn fits(tax: i64, base: i64, part: i64, of: i64) -> bool {
    tax >= 0 && (tax * of - base * part).abs() <= of && (base > 0 || tax == 0)
}

fn payable(of: &Returned, places: u32) -> Result<i64> {
    minor(of.net + of.vat - of.withheld, places)
}

impl Sale {
    fn of(drawn: &[Drawn], price: Price, round_at: RoundAt, places: u32) -> Result<Option<Sale>> {
        let own = issued_at(drawn, price, round_at, places)?;
        // Rounding on the total can leave a last line of less than nought.
        if own.iter().any(|line| line.net <= Decimal::ZERO) {
            return Ok(None);
        }
        let mut whole = Returned::default();
        for line in &own {
            whole.add(&Returned::of_line(line));
        }
        Ok(Some(Sale {
            lines: reversible(&own, places)?,
            whole,
            drawn: drawn.to_vec(),
            places,
            round_at,
        }))
    }

    fn start(&self, rate: Option<Decimal>) -> Result<Way> {
        let base = |value: Decimal| converted(value, rate, 2);
        Ok(Way {
            now: Standing {
                version: 1,
                credits: Credits::default(),
                rate,
                base_places: 2,
                owed: payable(&self.whole, self.places)?,
                base: minus(
                    plus(base(self.whole.net)?, base(self.whole.vat)?)?,
                    base(self.whole.withheld)?,
                )?,
                settled: 0,
                taken: 0,
                closed: Vec::new(),
            },
            goods: self.lines.iter().map(|line| line.row.qty).collect(),
            closed: 0,
            by_older: false,
        })
    }

    fn left(&self, way: &Way, at: usize) -> Returned {
        let line = &self.lines[at];
        let taken = way.now.credits.lines.get(&line.row.id);
        Returned::of_line(line).less(&taken.cloned().unwrap_or_default())
    }

    /// One document by this build, its own entry and the one it closes with.
    fn take(&self, way: &Way, at: usize, how: Take, counts: &mut Counts) -> Result<Way> {
        let (line, places) = (&self.lines[at], self.places);
        let before = self.left(way, at);
        let mut next = way.clone();
        let mut credits = way.now.credits.clone();
        let took = match how {
            Take::Credit(units) => {
                let net = amount(units, places);
                let (vat, withheld) = credit_taxes(&credits, &self.whole, line, net, places)?;
                Returned { net, vat, withheld }
            }
            Take::Return(qty) => {
                let last = qty == way.goods[at];
                next.goods[at] -= qty;
                return_taxes(&credits, &self.whole, line, qty, last, places)?
            }
        };
        let told = || {
            format!(
                "{how:?} of line {at} takes {took:?} with {before:?} left; {:?} {:?} {places}",
                self.drawn, self.round_at
            )
        };
        let (_, _, percent, tenths) = self.drawn[at];
        let [net, vat, held] = [
            minor(took.net, places)?,
            minor(took.vat, places)?,
            minor(took.withheld, places)?,
        ];
        assert!(fits(vat, net, percent, 100), "the VAT: {}", told());
        assert!(
            held <= vat && fits(held, vat, tenths, 10),
            "the withholding: {}",
            told()
        );
        counts.documents += 1;

        credits.add(&line.row.id, &took);
        let stay = credits.stays(&self.whole, &self.lines, line, places);
        if let Some(left) = &stay {
            credits.add(&line.row.id, left);
        }
        let base_settled = way.now.takes(payable(&took, places)?)?;
        let base = way.now.credit_taxes(took.vat, took.withheld)?;
        let id = format!("return:{at}");
        let closings = way.now.closings(
            &took,
            base_settled,
            base,
            stay.iter().map(|left| (line, left.clone())).collect(),
            &Ending {
                document: id.clone(),
                day: String::new(),
                profile: "return.slip",
                words: String::new(),
            },
            places,
        )?;

        // One entry, and only where what the document is asked for is not what
        // its file may say: the rest of the invoice when it ends that, or else
        // the rest of its line.
        let whole = self.whole.less(&way.now.credits.total);
        let ends = took.net >= before.net;
        let last = (0..self.lines.len()).all(|other| {
            if other == at {
                ends
            } else {
                self.left(way, other).net <= Decimal::ZERO
            }
        });
        let asked = if last || whole.net == took.net {
            Some(&whole)
        } else {
            ends.then_some(&before)
        };
        let needed = match asked {
            Some(asked) => {
                let (tax, withheld) = (minor(asked.vat, places)?, minor(asked.withheld, places)?);
                asked.net != took.net
                    || !fits(tax, net, percent, 100)
                    || withheld > tax
                    || !fits(withheld, tax, tenths, 10)
            }
            None => false,
        };
        assert_eq!(closings.len(), usize::from(needed), "{}", told());
        if way.now.credits.older.is_empty() {
            assert!(
                closings.is_empty() || self.round_at == RoundAt::Total,
                "{}",
                told()
            );
        }

        next.by_older = false;
        next.now.credits = credits;
        next.now.credits.add_base(base.0, base.1)?;
        next.now.settled += payable(&took, places)?;
        next.now.taken += base_settled;
        for closing in &closings {
            assert_ne!((closing.net, closing.vat, closing.withheld), (0, 0, 0));
            next.now
                .credits
                .add_base(closing.base_vat, closing.base_withheld)?;
            next.now.settled += closing.payable()?;
            next.now.taken += closing.base_settled;
        }
        next.now.closed.extend(closings.iter().cloned());
        next.closed += closings.len();
        if matches!(how, Take::Return(_)) {
            self.void(way, &next, &closings, &told)?;
            counts.voids += 1;
        }
        let total = &next.now.credits.total;
        counts.past +=
            u64::from(total.vat > self.whole.vat || total.withheld > self.whole.withheld);
        counts.ahead += u64::from(next.now.settled > next.now.owed);
        Ok(next)
    }

    /// Voids the return again, as `collections::void_return` does, with the
    /// return itself left out and what it closed still counted.
    fn void(
        &self,
        before: &Way,
        after: &Way,
        closings: &[Closing],
        told: &dyn Fn() -> String,
    ) -> Result<()> {
        let mut now = before.now.clone();
        now.closed = after.now.closed.clone();
        // A return of the same line, voided long ago, is not in this history.
        now.closed.retain(|closing| closings.contains(closing));
        for closing in closings {
            now.count(
                closing.payable()?,
                closing.base_settled,
                &closing.amounts(self.places),
                (closing.base_vat, closing.base_withheld),
            )?;
        }
        let Some(document) = closings.first().map(|closing| closing.document.clone()) else {
            return Ok(());
        };
        let id = document.trim_start_matches("return:");
        let back = now.reopen(id, "", self.places)?;
        assert_eq!(back.len(), closings.len(), "{}", told());
        assert_eq!(books(&now), books(&before.now), "{}", told());
        Ok(())
    }

    /// One document an older build recorded: a return whose parts were each
    /// rounded on their own, or a price credit with no withholding. None when
    /// that build would not have taken it.
    fn older(&self, way: &Way, at: usize, how: Take) -> Result<Option<Way>> {
        let (line, places) = (&self.lines[at], self.places);
        let mut next = way.clone();
        let (net, vat, withheld) = match how {
            Take::Credit(units) => {
                let (net, vat) = crate::notes::amounts(amount(units, places), line, places)?;
                (net, vat, Decimal::ZERO)
            }
            Take::Return(qty) => {
                next.goods[at] -= qty;
                crate::collections::returned_part(line, qty, places)?
            }
        };
        let took = Returned { net, vat, withheld };
        let rows = way.now.credits.older.get(&line.row.id);
        let rows = rows.copied().unwrap_or_default() + 1;
        let past = net - self.left(way, at).net;
        if past > Decimal::new(rows, places) / Decimal::TWO {
            return Ok(None);
        }
        let rate = way.now.rate;
        next.now.taken += match how {
            Take::Credit(_) => way.now.takes(payable(&took, places)?)?,
            Take::Return(_) => legacy_return(&took, rate, 2)?,
        };
        next.now.settled += payable(&took, places)?;
        let credits = &mut next.now.credits;
        credits.add(&line.row.id, &took);
        credits.add_base(converted(vat, rate, 2)?, converted(withheld, rate, 2)?)?;
        credits.older.insert(line.row.id.clone(), rows);
        next.by_older = true;
        Ok(Some(next))
    }

    /// Every way on from here with `documents` more, the first `old` of which
    /// an older build may have recorded.
    fn walk(&self, way: &Way, documents: usize, old: usize, counts: &mut Counts) -> Result<()> {
        let open: Vec<usize> = (0..self.lines.len())
            .filter(|&at| self.left(way, at).net > Decimal::ZERO)
            .collect();
        if open.is_empty() {
            let told = || format!("{:?} {:?}", self.drawn, self.round_at);
            // Nothing new ended it, so there is nothing to close it with.
            if way.by_older {
                return Ok(());
            }
            assert!(self.at_nought(way)?, "{:?}: {}", way.now, told());
            assert!(way.closed <= self.lines.len(), "{}", told());
            counts.orders += 1;
            counts.closed += u64::from(way.closed > 0);
            return Ok(());
        }
        if documents < open.len() {
            return Ok(());
        }
        for &at in &open {
            let left = minor(self.left(way, at).net, self.places)?;
            let goods = way.goods[at];
            // The last documents end a line each.
            let ending = documents == open.len();
            let mut takes: Vec<Take> = if ending {
                vec![Take::Credit(left)]
            } else {
                (1..=left).map(Take::Credit).collect()
            };
            let mut qty = if ending { goods } else { Decimal::ONE };
            while qty <= goods && qty > Decimal::ZERO {
                takes.push(Take::Return(qty));
                qty += Decimal::ONE;
            }
            for how in takes {
                let next = self.take(way, at, how, counts)?;
                self.walk(&next, documents - 1, 0, counts)?;
                if old > 0
                    && let Some(next) = self.older(way, at, how)?
                {
                    self.walk(&next, documents - 1, old - 1, counts)?;
                }
            }
        }
        Ok(())
    }

    /// The invoice, 120, the withheld account and 391 all end at nought.
    fn at_nought(&self, way: &Way) -> Result<bool> {
        let now = &way.now;
        Ok(books(now)
            == (
                [self.whole.net, self.whole.vat, self.whole.withheld],
                [
                    now.owed,
                    now.base,
                    now.convert(self.whole.vat)?,
                    now.convert(self.whole.withheld)?,
                ],
            ))
    }
}

/// What the documents took: of the invoice, and of what is open, 120, 391 and
/// the withheld account.
fn books(now: &Standing) -> ([Decimal; 3], [i64; 4]) {
    let (total, credits) = (&now.credits.total, &now.credits);
    (
        [total.net, total.vat, total.withheld],
        [
            now.settled,
            now.taken,
            credits.base_vat,
            credits.base_withheld,
        ],
    )
}

/// Walks each invoice in every currency and both roundings, on as many threads
/// as the machine has. The first count is of new invoices, the second of ones
/// an older build began: up to two of their documents are its.
fn every(invoices: &[Vec<Drawn>], price: Price) -> [[Counts; 2]; 2] {
    let threads = std::thread::available_parallelism().map_or(4, usize::from);
    let size = invoices.len().div_ceil(threads * 8).max(1);
    let chunks = std::sync::Mutex::new(invoices.chunks(size));
    let found = std::sync::Mutex::new([[Counts::default(); 2]; 2]);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                loop {
                    let Some(chunk) = chunks.lock().expect("the chunks").next() else {
                        return;
                    };
                    let mut sums = [[Counts::default(); 2]; 2];
                    for drawn in chunk {
                        one(drawn, price, &mut sums).expect("nothing still there is refused");
                    }
                    let mut found = found.lock().expect("the counts");
                    for (all, some) in found.iter_mut().flatten().zip(sums.iter().flatten()) {
                        all.add(*some);
                    }
                }
            });
        }
    });
    found.into_inner().expect("the counts")
}

fn one(drawn: &[Drawn], price: Price, sums: &mut [[Counts; 2]; 2]) -> Result<()> {
    for (places, rate) in CURRENCIES {
        let rate = rate.map(|(value, scale)| Decimal::new(value, scale));
        for (round_at, sums) in [RoundAt::Line, RoundAt::Total].into_iter().zip(&mut *sums) {
            let Some(sale) = Sale::of(drawn, price, round_at, places)? else {
                continue;
            };
            let start = sale.start(rate)?;
            sums[0].invoices += 1;
            sale.walk(&start, 4, 0, &mut sums[0])?;
            sums[1].invoices += 1;
            sale.walk_upgraded(&start, &mut sums[1])?;
        }
    }
    Ok(())
}

impl Sale {
    /// Only the histories that begin with an older build's document.
    fn walk_upgraded(&self, start: &Way, counts: &mut Counts) -> Result<()> {
        for at in 0..self.lines.len() {
            let left = minor(self.lines[at].net, self.places)?;
            let mut takes: Vec<Take> = (1..=left).map(Take::Credit).collect();
            let mut qty = Decimal::ONE;
            while qty <= start.goods[at] {
                takes.push(Take::Return(qty));
                qty += Decimal::ONE;
            }
            for how in takes {
                if let Some(next) = self.older(start, at, how)? {
                    self.walk(&next, 3, 1, counts)?;
                }
            }
        }
        Ok(())
    }
}

/// Every list of `lines` of these goods, each taxed as `taxed` says.
fn lists(lines: usize, goods: &[(i64, i64)], taxed: &[(i64, i64)]) -> Vec<Vec<Drawn>> {
    let mut out: Vec<Vec<Drawn>> = vec![Vec::new()];
    for _ in 0..lines {
        out = out
            .into_iter()
            .flat_map(|list| {
                goods.iter().flat_map(move |&(qty, price)| {
                    let list = list.clone();
                    taxed.iter().map(move |&(percent, tenths)| {
                        let mut list = list.clone();
                        list.push((qty, price, percent, tenths));
                        list
                    })
                })
            })
            .collect();
    }
    out
}

/// Every list whose lines are all taxed the same way.
fn alike(lines: usize, goods: &[(i64, i64)]) -> Vec<Vec<Drawn>> {
    TAXES
        .iter()
        .flat_map(|&taxed| lists(lines, goods, &[taxed]))
        .collect()
}

fn told(name: &str, invoices: &[Vec<Drawn>]) {
    told_at(name, invoices, Price::Excluded);
}

fn told_at(name: &str, invoices: &[Vec<Drawn>], price: Price) {
    let [line, total] = every(invoices, price);
    for (rounding, [new, upgraded]) in [("line", line), ("total", total)] {
        println!("{name}, rounded on the {rounding}, new: {new:?}");
        println!("{name}, rounded on the {rounding}, upgraded: {upgraded:?}");
        assert!(new.orders > 0 && upgraded.orders > 0);
        if rounding == "line" {
            assert_eq!((new.closed, new.past, new.ahead), (0, 0, 0), "{name}");
        }
    }
}

#[test]
fn a_file_is_in_its_range_in_every_order_of_a_few_small_lines() {
    told("one line", &alike(1, &GOODS));
    told("two lines", &alike(2, &GOODS[1..3]));
    let prices = lists(2, &GOODS[1..3], &TAXES[7..]);
    told_at(
        "two lines with the VAT in the price",
        &prices,
        Price::Included,
    );
    told("three lines", &alike(3, &GOODS[1..3]));
    told("four lines", &lists(4, &GOODS[1..2], &TAXES[8..]));
}

#[test]
#[ignore = "takes long: run it by name when a note's or a return's tax changes"]
fn a_file_is_in_its_range_in_every_order_of_up_to_four_lines() {
    told("one line", &lists(1, &GOODS, &TAXES));
    told("two lines", &lists(2, &GOODS, &TAXES));
    told("three lines", &alike(3, &GOODS));
    told("four lines", &alike(4, &GOODS[..4]));
    let prices = lists(2, &GOODS, &TAXES);
    told_at(
        "two lines with the VAT in the price",
        &prices,
        Price::Included,
    );
    // Lines taxed differently: every pair of the taxes with a withholding.
    let taxes = [TAXES[0], TAXES[6], TAXES[8], TAXES[9]];
    told("three mixed lines", &lists(3, &GOODS[1..4], &taxes));
    told("four mixed lines", &lists(4, &GOODS[1..3], &taxes));
}
