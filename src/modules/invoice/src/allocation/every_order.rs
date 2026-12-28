//! Small invoices of up to four lines, taken back in every order of up to four
//! notes and returns, with the arithmetic the actions use and no database.
//! Each tax is held to the revenue administration's range in whole numbers,
//! never by asking `running`, and 120, the withheld account and 391 are counted
//! as the posting run would post them.
use super::parts::{ByHand, Drawn, issued_at, kept};
use super::*;
use crate::collections::return_taxes;
use crate::notes::credit_taxes;
use crate::tax_engine::{Price, RoundAt};

/// Quantity in tenths and unit price in tenths of the smallest amount: nets
/// of 1, 2, 3, 6 and 9, one of them a rounded half.
const GOODS: [(i64, i64); 5] = [(10, 10), (10, 20), (20, 15), (30, 20), (30, 30)];
/// Nets of 1, 3, 3 and 4 whose old returns rounded up and down: of 2 x 1.5 each
/// took 2, and of 2 x 1.3 and 3 x 1.3 each took 1. The two of 2 x 1.3 bring all
/// its goods back and leave 1 of its net.
const ROUNDED: [(i64, i64); 4] = [(10, 10), (20, 15), (20, 13), (30, 13)];
/// Nets of 100, 101 and 100, dear enough that a rounding is not a price.
const DEAR: [(i64, i64); 3] = [(10, 1_000), (20, 505), (30, 334)];
/// What a document rounds at most of what is owed, in smallest amounts.
const ROUNDING: i64 = 1;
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
    /// Differences a void opened beside a document that stands.
    opened: u64,
    /// Orders that left the customer a net a person had typed past the invoice.
    typed: u64,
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
        self.opened += other.opened;
        self.typed += other.typed;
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
    /// The sizes a credit has: every so many smallest amounts, and the rest.
    step: i64,
}

/// An invoice part of the way back.
#[derive(Debug, Clone)]
struct Way {
    now: Standing,
    goods: Vec<Decimal>,
    /// Differences closed so far, one for a line at most.
    closed: usize,
    /// No document of this build has come since an older one's, or since a void.
    waits: bool,
    did: Vec<ByHand>,
    /// The documents of each line in their order. Only the last can be voided,
    /// and only a return.
    documents: Vec<Vec<Option<Back>>>,
    /// How many returns may still be voided, and the number of the next.
    voids: usize,
    voided: bool,
    old_note: bool,
    upgraded: bool,
    next: usize,
    /// What the credits a person typed took off what is owed on each line, and
    /// what the returns that stand did.
    typed: Vec<i64>,
    returned: Vec<i64>,
}

/// A return as it was recorded.
#[derive(Debug, Clone)]
struct Back {
    id: String,
    goods: Decimal,
    took: Returned,
    settled: i64,
    base: (i64, i64),
    old: bool,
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
            step: 1,
        }))
    }

    fn has_down_payment(&self) -> bool {
        self.lines
            .last()
            .is_some_and(|line| line.row.line_kind == "down_payment")
    }

    fn start(&self, rate: Option<Decimal>) -> Result<Way> {
        let base = |value: Decimal| converted(value, rate, 2);
        Ok(Way {
            now: Standing {
                version: 1,
                credits: Credits::for_lines(&self.lines),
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
            waits: false,
            did: vec![ByHand::default(); self.lines.len()],
            documents: vec![Vec::new(); self.lines.len()],
            voids: 0,
            voided: false,
            old_note: false,
            upgraded: false,
            next: 0,
            typed: vec![0; self.lines.len()],
            returned: vec![0; self.lines.len()],
        })
    }

    fn left(&self, way: &Way, at: usize) -> Returned {
        let line = &self.lines[at];
        let taken = way.now.credits.lines.get(&line.row.id);
        Returned::of_line(line).less(&taken.cloned().unwrap_or_default())
    }

    /// One document by this build, its own entry and the one it closes with.
    fn take(&self, way: &Way, at: usize, how: Take, counts: &mut Counts) -> Result<Way> {
        self.document(way, &[(at, how)], counts)
    }

    fn take_line(
        &self,
        way: &Way,
        next: &mut Way,
        at: usize,
        how: Take,
        more: bool,
    ) -> Result<(Returned, Option<Returned>)> {
        let places = self.places;
        let credits = &mut next.now.credits;
        let whole = self.whole.less(&credits.total);
        let line = &self.lines[at];
        let before = self.left(way, at);
        let took = match how {
            Take::Credit(units) => {
                let net = amount(units, places);
                let (vat, withheld) = credit_taxes(credits, &self.whole, line, net, places)?;
                Returned { net, vat, withheld }
            }
            Take::Return(qty) => {
                let last = qty == way.goods[at];
                next.goods[at] -= qty;
                return_taxes(credits, &self.whole, line, qty, last, places)?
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

        credits.add(&line.row.id, &took);
        if let Take::Return(qty) = how {
            credits.came_back(&line.row.id, qty, None);
        }
        let stay = credits.stays(&self.whole, &self.lines, line, more, places)?;

        // One entry, and only where what the document is asked for is not what
        // its file may say: the rest of the invoice when it ends that, or else
        // the rest of its line.
        let ends = took.net >= before.net || next.goods[at].is_zero();
        let last = (0..self.lines.len()).all(|other| {
            if other == at {
                ends
            } else {
                self.left(next, other).net <= Decimal::ZERO || next.goods[other].is_zero()
            }
        });
        let asked = if last && !more {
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
        // Where old documents passed a line or left goods without their net, and
        // after a void, how much stays is checked once the invoice has ended
        // (`ended_well`).
        let mut plain = !way.voided && !self.has_down_payment();
        for (other, line) in self.lines.iter().enumerate() {
            let took = next.did[other].net + if other == at { net } else { 0 };
            let net = minor(line.net, places)?;
            plain &= took <= net && (took == net || !next.goods[other].is_zero());
        }
        if plain {
            assert_eq!(stay.is_some(), needed, "{}", told());
        }

        if self.has_down_payment() {
            if (more || !last)
                && let Some(left) = &stay
            {
                assert!(ends && left.part_of(&before.less(&took)), "{}", told());
            }
        } else if !way.upgraded {
            assert!(
                stay.is_none() || self.round_at == RoundAt::Total,
                "{}",
                told()
            );
        }

        Ok((took, stay))
    }

    /// A return or a note. All lines of a note share one posting.
    fn document(&self, way: &Way, items: &[(usize, Take)], counts: &mut Counts) -> Result<Way> {
        let places = self.places;
        let mut took = Returned::default();
        let mut stays = Vec::new();
        let mut next = way.clone();
        let returning = matches!(items[0].1, Take::Return(_));
        for (index, &(at, how)) in items.iter().enumerate() {
            let more = index + 1 < items.len();
            let (part, stay) = self.take_line(way, &mut next, at, how, more)?;
            took.add(&part);
            if !returning {
                next.record(at, how, &part, 0, (0, 0), false, places)?;
            }
            if let Some(left) = stay {
                let line = &self.lines[at];
                next.now.credits.close(&line.row.id, &left);
                stays.push((line, left));
            }
        }
        counts.documents += 1;
        let told = || format!("{items:?} of {:?}", self.drawn);
        let base_settled = way.now.takes(payable(&took, places)?)?;
        let base = way.now.credit_taxes(took.vat, took.withheld)?;
        let (kind, profile) = if returning {
            let (at, how) = items[0];
            next.record(at, how, &took, base_settled, base, false, places)?;
            ("return", "return.slip")
        } else {
            ("note", "credit.price")
        };
        let closings = way.now.closings(
            &took,
            base_settled,
            base,
            stays,
            &Ending {
                document: format!("{kind}:{}", way.next),
                day: String::new(),
                profile,
                words: String::new(),
            },
            places,
        )?;

        next.waits = false;
        next.now.credits.add_base(base.0, base.1)?;
        next.now.settled += payable(&took, places)?;
        next.now.taken += base_settled;
        for closing in &closings {
            assert_ne!((closing.net, closing.vat, closing.withheld), (0, 0, 0));
            // A deduction or an old document can leave part of the net.
            assert!(
                way.upgraded || self.has_down_payment() || closing.net == 0,
                "{}",
                told()
            );
            next.now
                .credits
                .add_base(closing.base_vat, closing.base_withheld)?;
            next.now.settled += closing.payable()?;
            next.now.taken += closing.base_settled;
        }
        assert!(closings.len() <= items.len());
        next.now.closed.extend(closings.iter().cloned());
        next.closed += closings.len();
        if returning {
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
        let back = now.reopen(id, &self.lines, "", self.places)?;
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
        // It took no more than the line's net into a credit, but goods came back
        // whatever had been credited of them.
        if matches!(how, Take::Credit(_)) && net > self.left(way, at).net {
            return Ok(None);
        }
        let rate = way.now.rate;
        let settled = match how {
            Take::Credit(_) => way.now.takes(payable(&took, places)?)?,
            Take::Return(_) => legacy_return(&took, rate, 2)?,
        };
        let base = (converted(vat, rate, 2)?, converted(withheld, rate, 2)?);
        next.record(at, how, &took, settled, base, true, places)?;
        next.now.taken += settled;
        next.now.settled += payable(&took, places)?;
        let credits = &mut next.now.credits;
        credits.add(&line.row.id, &took);
        credits.add_base(base.0, base.1)?;
        credits.older = true;
        if let Take::Return(qty) = how {
            credits.came_back(&line.row.id, qty, Some(&took));
        }
        next.upgraded = true;
        next.old_note |= matches!(how, Take::Credit(_));
        next.waits = true;
        Ok(Some(next))
    }

    /// Voids the last document of a line, an old return or a new one. None when
    /// there is none, or when it is a credit.
    fn undo(&self, way: &Way, at: usize, counts: &mut Counts) -> Result<Option<Way>> {
        let mut next = way.clone();
        let Some(Some(back)) = next.documents[at].pop() else {
            return Ok(None);
        };
        let (id, places) = (&self.lines[at].row.id, self.places);
        let took = Returned::default().less(&back.took);
        next.goods[at] += back.goods;
        let net = minor(back.took.net, places)?;
        next.did[at].net -= net;
        if back.old {
            next.did[at].old -= net;
            next.did[at].old_goods -= minor(back.goods, 1)?;
        }
        next.now.settled -= payable(&back.took, places)?;
        next.now.taken -= back.settled;
        let credits = &mut next.now.credits;
        credits.add(id, &took);
        credits.came_back(id, -back.goods, back.old.then_some(&took));
        credits.add_base(-back.base.0, -back.base.1)?;
        credits.older = next.old_note || next.did.iter().any(|did| did.old_goods > 0);
        let opened = next.now.reopen(&back.id, &self.lines, "", places)?;
        for closing in &opened {
            let line = next.now.credits.lines.entry(closing.line.clone());
            line.or_default().add(&closing.amounts(places));
        }
        // Count what opened beside another document, even after the last old void.
        let own = format!("return:{}:void", back.id);
        let others = opened.iter().filter(|closing| closing.document != own);
        let others = others.count() as u64;
        assert!(way.upgraded || others == 0, "{opened:?}");
        counts.opened += others;
        next.closed -= opened.len();
        next.now.closed.extend(opened);
        next.returned[at] -= payable(&back.took, places)?;
        next.voids -= 1;
        next.voided = true;
        next.waits = true;
        self.still_open(&next)?;
        // Each is posted once and reversed once, whatever opened it.
        let live = entries(next.now.closed.clone());
        let live = live.iter().filter(|(_, opened)| opened.is_none());
        assert_eq!(live.count(), next.closed, "{next:?}");
        Ok(Some(next))
    }

    /// After a void, in whole numbers and never by asking `closing`. What is
    /// open is no less than what the goods the customer still has cost by the
    /// invoice, less what people typed into the credits of each line, as far as
    /// its returns have not made up for that by taking less than their goods
    /// cost, and less the rounding of the documents that stand. Nor is it more,
    /// but for what those returns took less.
    fn still_open(&self, way: &Way) -> Result<()> {
        let mut all = 1;
        for line in &self.lines {
            all *= minor(line.row.qty, 1)?;
        }
        let (mut cost, mut credit, mut less) = (0, 0, 0);
        for (at, line) in self.lines.iter().enumerate() {
            let (due, qty) = (
                payable(&Returned::of_line(line), self.places)?,
                minor(line.row.qty, 1)?,
            );
            let goods = minor(way.goods[at], 1)?;
            cost += due * goods * (all / qty);
            let back = due * (qty - goods) * (all / qty);
            let short = (back - way.returned[at] * all).max(0);
            credit += (way.typed[at] * all - short).max(0);
            less += short;
        }
        let stand: usize = way.documents.iter().map(Vec::len).sum();
        let rounding = i64::try_from(stand).expect("a few") * ROUNDING * all;
        let open = (way.now.owed - way.now.settled) * all;
        assert!(
            open >= cost - credit - rounding && open <= cost + less + rounding,
            "open {} of {cost} less {credit}, in 1/{all}: {:?} {:?} {way:?}",
            way.now.owed - way.now.settled,
            self.drawn,
            self.round_at
        );
        Ok(())
    }

    /// The lines that have not ended. One does by its net or by its goods.
    fn open(&self, way: &Way) -> Vec<usize> {
        (0..self.lines.len())
            .filter(|&at| {
                let net = way.now.credits.net_left(&self.lines[at]);
                net > Decimal::ZERO && !way.goods[at].is_zero()
            })
            .collect()
    }

    fn credits(&self, left: i64) -> Vec<Take> {
        let sizes = (1..).map(|times| times * self.step);
        let less = sizes.take_while(|&size| size < left);
        less.chain([left]).map(Take::Credit).collect()
    }

    /// Every way on from here with `documents` more, the first `old` of which
    /// an older build may have recorded. A void is not one of them.
    fn walk(&self, way: &Way, documents: usize, old: usize, counts: &mut Counts) -> Result<()> {
        if way.voids > 0 {
            for at in 0..self.lines.len() {
                if let Some(next) = self.undo(way, at, counts)? {
                    counts.voids += 1;
                    let open = self.open(&next).len();
                    self.walk(&next, documents.max(open), 0, counts)?;
                }
            }
        }
        let open = self.open(way);
        if open.is_empty() {
            if !way.waits {
                return self.ended_well(way, counts);
            }
            // Nothing new has closed it yet. Goods that still come back do, for
            // nothing.
            for at in 0..self.lines.len() {
                if !way.goods[at].is_zero() {
                    let next = self.take(way, at, Take::Return(way.goods[at]), counts)?;
                    self.ended_well(&next, counts)?;
                }
            }
            return Ok(());
        }
        if documents == 0 || (!self.has_down_payment() && documents < open.len()) {
            return Ok(());
        }
        for &at in &open {
            if self.has_down_payment() {
                for &other in &open {
                    if other == at {
                        continue;
                    }
                    let first = minor(way.now.credits.net_left(&self.lines[at]), self.places)?;
                    let second = minor(way.now.credits.net_left(&self.lines[other]), self.places)?;
                    for part in self.credits(second) {
                        let note = [(at, Take::Credit(first)), (other, part)];
                        let next = self.document(way, &note, counts)?;
                        self.walk(&next, documents - 1, 0, counts)?;
                    }
                }
            }
            let left = minor(way.now.credits.net_left(&self.lines[at]), self.places)?;
            let goods = way.goods[at];
            // The last documents end a line each.
            let ending = documents == open.len() && !self.has_down_payment();
            let mut takes: Vec<Take> = if ending {
                vec![Take::Credit(left)]
            } else {
                self.credits(left)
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

    /// Every line has ended. Nothing is left to pay, whatever came back and in
    /// whatever order. And no credit a person typed is erased: what the documents
    /// took past the invoice stays the customer's, less what old returns rounded
    /// up. With neither, every account ends at nought.
    fn ended_well(&self, way: &Way, counts: &mut Counts) -> Result<()> {
        let (now, places) = (&way.now, self.places);
        let told = || format!("{:?} {:?} {:?} {now:?}", self.drawn, self.round_at, way.did);
        assert!(now.settled >= now.owed, "left to pay: {}", told());
        let typed = kept(&self.lines[..self.drawn.len()], &way.did, places)?;
        let past = now.credits.total.less(&self.whole);
        assert_eq!(minor(past.net, places)?, typed, "typed: {}", told());
        assert!(now.settled - now.owed >= typed, "erased: {}", told());
        assert!(past.withheld.is_zero(), "{}", told());
        if typed == 0 {
            assert!(self.at_nought(way)?, "{}", told());
        }
        // A return voided after another document closed what it had taken is made
        // again, and the document that ends its line then closes once more.
        assert!(way.voided || way.closed <= self.lines.len(), "{}", told());
        counts.orders += 1;
        counts.closed += u64::from(way.closed > 0);
        counts.typed += u64::from(typed > 0);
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

impl Way {
    /// Writes a document down as its line's last.
    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        at: usize,
        how: Take,
        took: &Returned,
        settled: i64,
        base: (i64, i64),
        old: bool,
        places: u32,
    ) -> Result<()> {
        let net = minor(took.net, places)?;
        self.did[at].net += net;
        let back = match how {
            Take::Credit(_) => {
                self.typed[at] += payable(took, places)?;
                None
            }
            Take::Return(goods) => {
                self.returned[at] += payable(took, places)?;
                if old {
                    self.did[at].old += net;
                    self.did[at].old_goods += minor(goods, 1)?;
                }
                Some(Back {
                    id: self.next.to_string(),
                    goods,
                    took: took.clone(),
                    settled,
                    base,
                    old,
                })
            }
        };
        self.documents[at].push(back);
        self.next += 1;
        Ok(())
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
            let mut takes = self.credits(left);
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

/// Up to three lines, each history begun by an older build and one return of it
/// voided anywhere, then every way on to where nothing can come back any more.
/// `ended_well` holds both sentences of the rule after each.
#[test]
fn nothing_is_left_to_pay_and_no_typed_credit_is_erased() {
    let mut counts = Counts::default();
    for (lines, goods, taxes) in [
        (1, &ROUNDED[..], &TAXES[7..9]),
        (2, &ROUNDED[..], &TAXES[7..9]),
        (3, &ROUNDED[1..], &TAXES[7..8]),
    ] {
        for drawn in taxes
            .iter()
            .flat_map(|&taxed| lists(lines, goods, &[taxed]))
        {
            for round_at in [RoundAt::Line, RoundAt::Total] {
                let walked = Sale::of(&drawn, Price::Excluded, round_at, 2).and_then(|sale| {
                    let Some(sale) = sale else { return Ok(()) };
                    let mut start = sale.start(None)?;
                    start.voids = 1;
                    counts.invoices += 1;
                    sale.walk_upgraded(&start, &mut counts)
                });
                walked.expect("nothing still there is refused");
            }
        }
    }
    println!("{counts:?}");
    assert!(counts.orders > 0 && counts.closed > 0 && counts.typed > 0 && counts.voids > 0);
}

/// Each invoice rounded both ways, with two returns voided anywhere. `undo`
/// holds `still_open` after each void and `ended_well` comes at each end.
fn voided_twice(invoices: &[Vec<Drawn>], step: i64, old: bool) -> Result<Counts> {
    let mut counts = Counts::default();
    for drawn in invoices {
        for round_at in [RoundAt::Line, RoundAt::Total] {
            let Some(mut sale) = Sale::of(drawn, Price::Excluded, round_at, 2)? else {
                continue;
            };
            sale.step = step;
            let mut start = sale.start(None)?;
            start.voids = 2;
            counts.invoices += 1;
            if old {
                sale.walk_upgraded(&start, &mut counts)?;
            } else {
                sale.walk(&start, 4, 0, &mut counts)?;
            }
        }
    }
    Ok(counts)
}

/// Dear lines an older build began, taxed alike and not.
#[test]
fn two_voids_leave_open_what_the_customer_still_has() -> Result<()> {
    let two = lists(2, &DEAR[..2], &[TAXES[0], TAXES[7], TAXES[8]]);
    let three = lists(3, &DEAR[..1], &[TAXES[0], TAXES[7]]);
    for invoices in [two, three] {
        let counts = voided_twice(&invoices, 50, true)?;
        println!("{counts:?}");
        assert!(counts.orders > 0 && counts.closed > 0 && counts.typed > 0);
        assert!(counts.opened > 0);
    }
    Ok(())
}

/// With no old document a void opens what its own return closed: `undo` refuses
/// anything else, and `take` a closed net.
#[test]
fn a_void_opens_nothing_more_where_no_document_is_old() -> Result<()> {
    let invoices = lists(4, &GOODS[1..2], &TAXES[8..9]);
    let counts = voided_twice(&invoices, 1, false)?;
    println!("{counts:?}");
    assert!(counts.orders > 0 && counts.closed > 0 && counts.voids > 0);
    assert_eq!((counts.opened, counts.typed), (0, 0));
    Ok(())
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

#[test]
fn every_order_after_a_down_payment_waits_for_the_last_line() -> Result<()> {
    let mut counts = Counts::default();
    for drawn in lists(3, &[(10, 2000)], &[TAXES[4], TAXES[7], TAXES[8]]) {
        for (places, rate) in CURRENCIES {
            let mut sale =
                Sale::of(&drawn, Price::Excluded, RoundAt::Line, places)?.expect("three lines");
            super::parts::deduct(&mut sale.lines, &mut sale.whole, 0);
            sale.step = 100;
            let start = sale.start(rate.map(|(v, scale)| Decimal::new(v, scale)))?;
            sale.walk(&start, 3, 0, &mut counts)?;
        }
    }
    assert!(counts.orders > 0 && counts.closed > 0);
    Ok(())
}

/// The difference fits in a return file, but it belongs to the other line.
#[test]
fn one_cent_of_vat_stays_on_goods_the_customer_keeps() -> Result<()> {
    let drawn = [(10, 100, 10, 0), (10, 100, 20, 0)];
    let mut sale = Sale::of(&drawn, Price::Excluded, RoundAt::Line, 2)?.expect("two lines");
    super::parts::deduct(&mut sale.lines, &mut sale.whole, 1);
    let mut counts = Counts::default();
    let next = sale.take(
        &sale.start(None)?,
        1,
        Take::Return(Decimal::ONE),
        &mut counts,
    )?;
    assert_eq!(next.now.credits.base_vat, 2);
    assert_eq!(next.now.settled - next.now.owed, 1);
    let end = sale.take(&next, 0, Take::Return(Decimal::ONE), &mut counts)?;
    sale.ended_well(&end, &mut counts)
}
