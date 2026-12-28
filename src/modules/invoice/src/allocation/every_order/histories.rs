//! Draw a sale and a row of acts. Keep the documents and journal apart.
use super::*;
use Act::*;

#[derive(Clone, Copy, Debug)]
enum Act {
    Slip(usize, i64),
    Invoice(usize, i64),
    Credit(usize, i64),
    Debit(usize, i64),
    Pay(i64),
    Void(usize),
    Refund(usize, i64),
    Cancel,
}

impl Act {
    fn line(self) -> Option<usize> {
        match self {
            Slip(i, _) | Invoice(i, _) | Credit(i, _) => Some(i),
            _ => None,
        }
    }
}

struct Draw(u64);

impl Draw {
    fn below(&mut self, n: i64) -> i64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 24) % n as u64) as i64
    }

    fn size(&mut self, n: i64) -> i64 {
        match self.below(10) {
            0 => 1,
            1 => n - 1,
            2 => n / 10,
            3 => n * 9 / 10,
            4 | 5 => n,
            _ => self.below(n) + 1,
        }
        .max(1)
    }

    fn sale(&mut self) -> Result<(Sale, Option<Decimal>)> {
        let (places, rate) = match self.below(4) {
            0 => (2, None),
            1 => (2, Some(Decimal::new(40001 + 2 * self.below(2000), 3))),
            2 => (0, Some(Decimal::new(267, 3))),
            _ => (3, Some(Decimal::new(13553, 2))),
        };
        let price = if self.below(2) == 0 {
            Price::Excluded
        } else {
            Price::Included
        };
        let round = if self.below(2) == 0 {
            RoundAt::Total
        } else {
            RoundAt::Line
        };
        let mut sale = loop {
            let drawn: Vec<_> = (0..=self.below(4))
                .map(|_| {
                    let vat = [0, 1, 10, 20][self.below(4) as usize];
                    let held = if vat == 0 {
                        0
                    } else {
                        [0, 0, 2, 5, 7, 9][self.below(6) as usize]
                    };
                    let scale = 10_i64.pow(places + 1);
                    let price = match self.below(6) {
                        0 => (scale / 100).max(1),
                        1 => scale * 1000,
                        2 => scale * 100,
                        3 => self.size(scale),
                        _ => self.size(scale * 1000),
                    }
                    .max(scale / 100);
                    (10 * (1 + self.below(3)), price, vat, held)
                })
                .collect();
            if let Some(sale) = Sale::of(&drawn, price, round, places)? {
                break sale;
            }
        };
        let mut n = self.below(3);
        let due = payable(&sale.whole, places)?;
        if n > 0 && due > 0 {
            let mut down = self.size(due);
            n = n.min(down);
            for left in (0..n).rev() {
                let part = if left == 0 { down } else { self.size(down - 1) };
                sale.advance(part, [0, 1, 10, 20][self.below(4) as usize])?;
                down -= part;
            }
        }
        Ok((sale, rate))
    }

    fn act(&mut self, sale: &Sale, book: &Book) -> Act {
        let i = self.below(sale.drawn.len() as i64) as usize;
        let line = &sale.lines[i];
        let now = &book.now;
        let unit = 10_i64.pow(sale.places.saturating_sub(2));
        match self.below(13) {
            0..=3 => {
                let left = book.goods[i].mantissa() / 10_i128.pow(book.goods[i].scale());
                let qty = self.size((left as i64).max(1));
                if self.below(2) == 0 {
                    Slip(i, qty)
                } else {
                    Invoice(i, qty)
                }
            }
            4..=5 => {
                let left = units(now.credits.net_left(line), sale.places);
                let room = units(sale.whole.net - now.credits.priced.net, sale.places);
                let n = if self.below(3) == 0 {
                    left
                } else {
                    left.min(room)
                };
                Credit(i, self.size((n / unit).max(1)) * unit)
            }
            6 => Debit(
                i,
                self.size(units(line.net, sale.places).max(unit) / unit) * unit,
            ),
            7 => Pay(self.size((now.owed - now.settled).max(1))),
            8 => Cancel,
            9 | 10 if book.live.iter().any(|d| matches!(d.act, Pay(_))) => {
                let receipts: Vec<_> = book
                    .live
                    .iter()
                    .filter(|d| matches!(d.act, Pay(_)))
                    .collect();
                let which = receipts[self.below(receipts.len() as i64) as usize].id;
                let left = book.held(which).max(1);
                Refund(
                    which,
                    if self.below(2) == 0 {
                        left
                    } else {
                        self.size(left)
                    },
                )
            }
            _ => Void(
                book.live
                    .get(self.below(book.live.len().max(1) as i64) as usize)
                    .map_or(0, |d| d.id),
            ),
        }
    }
}

impl Sale {
    fn advance(&mut self, gross: i64, rate: i64) -> Result<()> {
        let mut down = self.lines[0].clone();
        down.row.id = self.lines.len().to_string();
        down.row.position = self.lines.len() as i64 + 1;
        down.row.line_kind = "down_payment".into();
        down.row.qty = Decimal::ONE;
        down.row.vat_rate = Decimal::from(rate);
        down.row.withholding_fraction = None;
        down.withheld = Decimal::ZERO;
        down.gross = Decimal::new(-gross, self.places);
        down.row.signed_gross = Some(down.gross);
        (down.net, down.vat) =
            crate::down::split_signed(down.gross, down.row.vat_rate, self.places)?;
        down.row.unit_price = down.net;
        self.whole.add(&Returned::of_line(&down));
        self.lines.push(down);
        Ok(())
    }
}

struct Doc {
    id: usize,
    act: Act,
    part: Returned,
    cash: i64,
    base: i64,
    vat: i64,
    held: i64,
}

struct Book {
    now: Standing,
    rate: Option<Decimal>,
    live: Vec<Doc>,
    goods: Vec<Decimal>,
    fx: i64,
    plug: i64,
    step: i64,
    cancelled: bool,
    offered: Option<Part>,
}

impl Book {
    fn new(sale: &Sale, rate: Option<Decimal>, step: i64) -> Result<Self> {
        let mut start = sale.start(rate)?;
        let gap = crate::rounding::difference(
            sale.whole.net + sale.whole.vat,
            amount(step, sale.places),
            sale.places,
        );
        let plug = units(gap, sale.places);
        start.now.owed += plug;
        start.now.base = crate::invoices::at_issue(
            sale.whole.net,
            sale.whole.vat,
            sale.whole.withheld,
            gap,
            rate,
            2,
        )?
        .2 + start.now.convert(gap)?;
        start.now.credits.rounding = gap;
        Ok(Self {
            now: start.now,
            rate,
            goods: start.goods,
            live: vec![],
            fx: 0,
            plug,
            step,
            cancelled: false,
            offered: None,
        })
    }

    fn held(&self, which: usize) -> i64 {
        self.live
            .iter()
            .map(|d| match d.act {
                Pay(n) if d.id == which => n,
                Refund(id, n) if id == which => -n,
                _ => 0,
            })
            .sum()
    }

    // As in the actions, a void removes the row and leaves its closings.
    fn apply(&mut self, sale: &Sale, id: usize, act: Act) -> Result<bool> {
        let refundable = match act {
            Refund(which, _) | Void(which) => self.held(which),
            _ => 0,
        };
        let holds = matches!(act, Cancel) && self.live.iter().any(|d| self.held(d.id) > 0);
        let mut updated;
        let now = if let Credit(i, n) = act {
            updated = self.now.clone();
            let note = crate::notes::NewNoteLine {
                position: i as i64 + 1,
                net: amount(n, sale.places),
            };
            if crate::notes::within_line(
                &updated.credits,
                &sale.lines[i],
                note.net,
                sale.places.min(2),
            )
            .is_err()
            {
                return Ok(false);
            }
            let changes = updated.reserve(
                &sale.whole,
                &sale.lines,
                &[note],
                &id.to_string(),
                "",
                String::new(),
            )?;
            updated.closed.extend(changes);
            &mut updated
        } else {
            &mut self.now
        };
        now.replayed = None;
        let p = sale.places;
        let file = p.min(2);
        let mut doc = Doc {
            id,
            act,
            part: Returned::default(),
            cash: 0,
            base: 0,
            vat: 0,
            held: 0,
        };
        match act {
            Void(which) => {
                let Some(pos) = self.live.iter().position(|d| d.id == which) else {
                    return Ok(false);
                };
                match self.live[pos].act {
                    Pay(n) if n == refundable => {
                        now.settled -= n;
                        now.taken -= self.live.remove(pos).base;
                        now.movements.retain(|m| m.at != which.to_string());
                        let changes = now.adjust(
                            &format!("void_payment:{which}"),
                            None,
                            &sale.lines,
                            "",
                            String::new(),
                        )?;
                        now.closed.extend(changes);
                    }
                    Slip(i, q) | Invoice(i, q) => {
                        if self.live[pos + 1..].iter().any(|d| d.act.line() == Some(i)) {
                            return Ok(false);
                        }
                        let d = self.live.remove(pos);
                        self.goods[i] += Decimal::from(q);
                        now.history.retain(|a| a.version != Some(which as i64));
                        let key = &sale.lines[i].row.id;
                        now.credits.add(key, &Returned::default().less(&d.part));
                        now.credits.came_back(key, -Decimal::from(q), None);
                        now.credits.add_base(-d.vat, -d.held)?;
                        now.settled -= payable(&d.part, p)?;
                        now.taken -= d.base;
                        let changes =
                            now.reopen(&which.to_string(), &sale.lines, "", String::new())?;
                        now.closed.extend(changes);
                    }
                    _ => return Ok(false),
                }
            }
            Cancel => {
                if self.live.iter().any(|d| match d.act {
                    Pay(_) => holds,
                    Refund(..) => false,
                    _ => true,
                }) {
                    return Ok(false);
                }
                self.cancelled = true;
                now.owed = 0;
                now.base = 0;
            }
            Pay(n) | Refund(_, n) => {
                let n = if matches!(act, Refund(..)) {
                    if n > refundable {
                        return Ok(false);
                    }
                    -n
                } else {
                    n
                };
                if n > 0 && n > now.owed - now.settled {
                    return Ok(false);
                }
                doc.base = if n < 0 {
                    -now.gives_back(-n)?
                } else {
                    now.takes(n)?
                };
                // The receipt and the refund are on different days.
                let paid_at = self.rate.map(|r| r + Decimal::TWO);
                doc.cash = if let Refund(which, back) = act {
                    let payment = self.live.iter().find(|d| d.id == which).expect("receipt");
                    let Pay(total) = payment.act else {
                        unreachable!()
                    };
                    let receipt = Receipt {
                        amount: total,
                        cash: payment.cash,
                        rate: paid_at,
                        returned_at_rate: total - refundable,
                    };
                    let rate = self.rate.map(|r| r + Decimal::from(3));
                    -receipt.refund_cash(back, p, rate, 2)?
                } else {
                    converted(amount(n, p), paid_at, 2)?
                };
                now.movements.insert(
                    0,
                    Movement {
                        at: id.to_string(),
                        amount: n,
                        debit: None,
                    },
                );
                now.settled += n;
                now.taken += doc.base;
            }
            Debit(i, n) => {
                let line = &sale.lines[i];
                let (net, vat) = crate::notes::amounts(amount(n, p), line, file)?;
                let withheld =
                    crate::invoices::withheld_of(vat, line.row.withholding_fraction, file)?;
                doc.part = Returned { net, vat, withheld };
                doc.vat = now.convert(vat)?;
                doc.held = now.convert(withheld)?;
                doc.base = now.convert(net + vat)? - doc.held;
                now.base += doc.base;
                now.owed += payable(&doc.part, p)?;
                now.movements.insert(
                    0,
                    Movement {
                        at: id.to_string(),
                        amount: payable(&doc.part, p)?,
                        debit: Some(doc.base),
                    },
                );
            }
            Slip(i, _) | Invoice(i, _) | Credit(i, _) => {
                let line = &sale.lines[i];
                let key = &line.row.id;
                let mut credits = now.credits.clone();
                let (kind, profile, qty) = if let Credit(_, n) = act {
                    let net = amount(n, p);
                    let (vat, withheld) = match credit_taxes(&credits, &sale.whole, line, net, file)
                    {
                        Ok(taxes) => taxes,
                        Err(e)
                            if matches!(
                                e.code.as_str(),
                                "invoice.credit_exceeds_line"
                                    | "invoice.credit_exceeds_invoice_net"
                            ) =>
                        {
                            return Ok(false);
                        }
                        Err(e) => return Err(e),
                    };
                    doc.part = Returned { net, vat, withheld };
                    credits.add_credit(key, &doc.part, file);
                    ("note", "credit.price", None)
                } else {
                    let (q, profile) = match act {
                        Slip(_, q) => (q, "return.slip"),
                        Invoice(_, q) => (q, "return.invoice"),
                        _ => unreachable!(),
                    };
                    let qty = Decimal::from(q);
                    if qty > self.goods[i] {
                        return Ok(false);
                    }
                    self.goods[i] -= qty;
                    doc.part =
                        return_taxes(&credits, &sale.whole, line, qty, self.goods[i].is_zero(), p)?;
                    credits.add(key, &doc.part);
                    credits.came_back(key, qty, None);
                    ("return", profile, Some(qty))
                };
                let stay = credits.stays(&sale.whole, &sale.lines, line, false, p)?;
                if qty.is_none() {
                    credits.priced.add(&doc.part);
                    if let Some(d) = &stay {
                        credits.priced.add(d);
                    }
                    let priced = &credits.priced;
                    self.offered = Some(Part::read(priced, p));
                    if priced.net + priced.vat.min(sale.whole.vat)
                        > sale.whole.net + sale.whole.vat + amount(self.plug, p)
                    {
                        return Ok(false);
                    }
                }
                let due = payable(&doc.part, p)?;
                doc.base = now.takes(due)?;
                (doc.vat, doc.held) = now.credit_taxes(doc.part.vat, doc.part.withheld)?;
                let end = Ending {
                    document: format!("{kind}:{id}"),
                    day: String::new(),
                    profile,
                    words: String::new(),
                };
                let close = now.closings(
                    &doc.part,
                    doc.base,
                    (doc.vat, doc.held),
                    stay.into_iter().map(|d| (line, d)).collect(),
                    &end,
                    p,
                )?;
                now.history.push(Allocation {
                    version: Some(id as i64),
                    line: key.clone(),
                    qty,
                    profile,
                    recorded: doc.part.clone(),
                    at: id.to_string(),
                    posted: Posted {
                        vat: doc.vat,
                        held: doc.held,
                        taken: doc.base,
                    },
                });
                now.credits = credits;
                now.credits.add_base(doc.vat, doc.held)?;
                now.taken += doc.base;
                now.settled += due;
                for c in &close {
                    if c.is_rounding() {
                        now.credits.rounding -= amount(c.net, p);
                    } else {
                        now.credits.close(&c.line, &c.amounts(p));
                    }
                    now.credits.add_base(c.base_vat, c.base_withheld)?;
                    now.taken += c.base_settled;
                    now.settled += c.payable()?;
                }
                now.closed.extend(close);
            }
        }
        if matches!(act, Void(_) | Debit(..) | Cancel) {
            for entry in now.closing_fx(0, 0, id.to_string(), "")? {
                let change = entry["amount"].as_i64().unwrap();
                now.taken -= change;
                self.fx += change;
            }
            now.credits.priced = Returned::default();
            for row in &now.history {
                if row.qty.is_none() {
                    now.credits.priced.add(&row.recorded);
                }
            }
            for c in &now.closed {
                if c.document.starts_with("note:") {
                    now.credits.priced.add(&c.amounts(p));
                }
            }
        }
        if matches!(act, Credit(..)) {
            self.now = now.clone();
        }
        if !matches!(act, Void(_) | Cancel) {
            self.live.push(doc);
        }
        Ok(true)
    }
}

// The check below uses integers, in units of the sale.
fn units(n: Decimal, p: u32) -> i64 {
    let mut n = n.round_dp_with_strategy(p, RoundingStrategy::MidpointAwayFromZero);
    n.rescale(p);
    n.mantissa() as i64
}

#[derive(Default, Debug, PartialEq, Clone, Copy)]
struct Part {
    net: i64,
    vat: i64,
    held: i64,
}

impl Part {
    fn due(self) -> i64 {
        self.net + self.vat - self.held
    }
    fn add(&mut self, b: Self) {
        self.net += b.net;
        self.vat += b.vat;
        self.held += b.held;
    }
    fn read(r: &Returned, p: u32) -> Self {
        Self {
            net: units(r.net, p),
            vat: units(r.vat, p),
            held: units(r.withheld, p),
        }
    }
}

// Read the signed postings. A customer's invoice puts tax on 191.
#[derive(Default, Debug, PartialEq)]
struct Ledger {
    line: [Part; 4],
    back: Part,
    credit: Part,
    debit: Part,
    paid: i64,
    bank: i64,
    exchange: i64,
    customer: i64,
    held: i64,
    output: i64,
    input: i64,
    returns: i64,
    revenue: i64,
    plug: i64,
    rounding: i64,
}

impl Ledger {
    fn take(&mut self, i: usize, part: Part, profile: &str, base: i64, vat: i64, held: i64) {
        self.line[i].add(part);
        self.customer -= base;
        self.held -= held;
        if profile == "return.invoice" {
            self.input += vat;
        } else {
            self.output -= vat;
        }
        if profile == "credit.price" {
            self.revenue -= base + held - vat;
            self.credit.add(part);
        } else {
            self.returns += base + held - vat;
            self.back.add(part);
        }
    }

    fn read(book: &Book, sale: &Sale) -> Self {
        let p = sale.places;
        let base = |d| units(d * book.rate.unwrap_or(Decimal::ONE), 2);
        let mut a = Self {
            customer: base(sale.whole.net + sale.whole.vat) - base(sale.whole.withheld),
            held: base(sale.whole.withheld),
            output: base(sale.whole.vat),
            revenue: base(sale.whole.net + sale.whole.vat) - base(sale.whole.vat),
            ..Self::default()
        };
        if sale.whole.net + sale.whole.vat + amount(book.plug, p) == sale.whole.withheld {
            a.revenue -= a.customer + base(amount(book.plug, p));
            a.customer = -base(amount(book.plug, p));
        }
        if book.cancelled {
            a = Self {
                customer: book.fx,
                ..Self::default()
            };
        } else {
            a.plug = book.plug;
            a.rounding = base(amount(book.plug, p));
            a.customer += a.rounding + book.fx;
        }
        for d in &book.live {
            let part = Part::read(&d.part, p);
            match d.act {
                Debit(..) => {
                    a.debit.add(part);
                    a.customer += d.base;
                    a.held += d.held;
                    a.output += d.vat;
                    a.revenue += d.base + d.held - d.vat;
                }
                Pay(n) | Refund(_, n) => {
                    a.paid += if matches!(d.act, Pay(_)) { n } else { -n };
                    a.customer -= d.base;
                    a.bank += d.cash;
                    a.exchange += d.cash - d.base;
                }
                _ => {
                    let profile = match d.act {
                        Credit(..) => "credit.price",
                        Invoice(..) => "return.invoice",
                        _ => "return.slip",
                    };
                    a.take(d.act.line().unwrap(), part, profile, d.base, d.vat, d.held);
                }
            }
        }
        for c in &book.now.closed {
            if c.position == 0 {
                a.plug -= c.net;
                a.rounding -= c.base_settled;
                a.customer -= c.base_settled;
                continue;
            }
            a.take(
                c.position as usize - 1,
                Part {
                    net: c.net,
                    vat: c.vat,
                    held: c.withheld,
                },
                &c.profile,
                c.base_settled,
                c.base_vat,
                c.base_withheld,
            );
        }
        a
    }
}

type Failure = &'static str;

// The bill is the sale plus debits, less the goods and price cuts.
// Use the signed entries, including any correction of an earlier entry.
impl Ledger {
    fn balance(&self, sale: Part) -> i64 {
        sale.due() + self.plug + self.debit.due() - self.back.due() - self.credit.due() - self.paid
    }
}

impl Book {
    fn fits(&self, sale: &Sale, act: Act) -> bool {
        let p = sale.places;
        let whole = Part::read(&sale.whole, p);
        let a = Ledger::read(self, sale);
        match act {
            Pay(n) => n <= a.balance(whole),
            Refund(id, n) => {
                let given: i64 = self
                    .live
                    .iter()
                    .filter_map(|d| match d.act {
                        Refund(k, amount) if k == id => Some(amount),
                        _ => None,
                    })
                    .sum();
                self.live
                    .iter()
                    .any(|d| d.id == id && matches!(d.act,Pay(paid) if paid>=given+n))
            }
            Cancel => {
                self.live
                    .iter()
                    .all(|d| matches!(d.act, Pay(_) | Refund(..)))
                    && a.paid == 0
            }
            Debit(..) => true,
            Slip(i, q) | Invoice(i, q) => self.returned(i) + q <= sale.drawn[i].0 / 10,
            Void(id) => {
                let Some(d) = self.live.iter().find(|d| d.id == id) else {
                    return false;
                };
                match d.act {
                    Pay(_) => !self
                        .live
                        .iter()
                        .any(|d| matches!(d.act,Refund(k,_) if k==id)),
                    Slip(..) | Invoice(..) => !self
                        .live
                        .iter()
                        .any(|later| later.id > id && later.act.line() == d.act.line()),
                    _ => false,
                }
            }
            Credit(i, n) => {
                let mut typed = 0;
                let mut issued = 0;
                for d in &self.live {
                    if let Credit(_, net) = d.act {
                        typed += net;
                    }
                    if d.act.line() == Some(i) {
                        issued += units(d.part.net, p);
                    }
                }
                if n + issued.max(a.line[i].net) > units(sale.lines[i].net, p)
                    || n + typed > whole.net
                {
                    return false;
                }
                // An invoice with all its goods back cannot be discounted again.
                !self.ended(sale, &a)
            }
        }
    }

    fn ended(&self, sale: &Sale, a: &Ledger) -> bool {
        sale.drawn.iter().enumerate().all(|(i, line)| {
            let net = units(sale.lines[i].net, sale.places);
            let rest = net - a.line[i].net;
            self.returned(i) == line.0 / 10
                || rest <= 0
                || rest < 10_i64.pow(sale.places.saturating_sub(2))
                    && self
                        .live
                        .iter()
                        .any(|d| matches!(d.act,Credit(j,_) if i==j))
        })
    }

    fn returned(&self, i: usize) -> i64 {
        self.live
            .iter()
            .map(|d| match d.act {
                Slip(j, q) | Invoice(j, q) if i == j => q,
                _ => 0,
            })
            .sum()
    }

    fn check(&self, sale: &Sale) -> Option<Failure> {
        let a = Ledger::read(self, sale);
        let p = sale.places;
        let base = |n| units(amount(n, p) * self.rate.unwrap_or(Decimal::ONE), 2);
        let mut seen = std::collections::BTreeSet::new();
        for c in &self.now.closed {
            if !seen.insert((&c.document, c.position)) {
                return Some("duplicate closing");
            }
        }
        if self.rate.is_none()
            && (self.fx != 0
                || self
                    .live
                    .iter()
                    .any(|d| matches!(d.act, Pay(_) | Refund(..)) && d.cash != d.base))
        {
            return Some("domestic FX");
        }
        if self.cancelled {
            return (a.customer != 0 || a.paid != 0 || a.rounding != 0).then_some("cancel");
        }
        let whole = Part::read(&sale.whole, p);
        let mut reversed = a.back;
        reversed.add(a.credit);
        let mut demand = 0;
        let all = self.ended(sale, &a);
        let mut paid = 0;
        let mut cash = 0;
        let mut typed = 0;
        let mut vat = base(whole.vat);
        let mut held = base(whole.held);
        for d in &self.live {
            match d.act {
                Pay(n) => {
                    paid += n;
                    let rate = self.rate.map_or(Decimal::ONE, |r| r + Decimal::TWO);
                    cash += units(amount(n, p) * rate, 2);
                }
                Refund(_, n) => {
                    paid -= n;
                    let rate = self.rate.map_or(Decimal::ONE, |r| r + Decimal::from(3));
                    cash -= units(amount(n, p) * rate, 2);
                }
                Debit(..) => {
                    vat += base(units(d.part.vat, p));
                    held += base(units(d.part.withheld, p));
                }
                _ => {
                    if let Credit(_, net) = d.act {
                        typed += net;
                    }
                    let (_, _, v, h) = sale.drawn[d.act.line().unwrap()];
                    let part = Part::read(&d.part, p);
                    let unit = if matches!(d.act, Credit(..)) {
                        10_i64.pow(p.saturating_sub(2))
                    } else {
                        1
                    };
                    if part.held > part.vat
                        || part.held < 0
                        || (part.held * 10 - h * part.vat).abs() > 10 * unit
                    {
                        return Some("file withholding");
                    }
                    if part.vat < 0 || (part.vat * 100 - v * part.net).abs() > 100 * unit {
                        return Some("file VAT");
                    }
                }
            }
        }
        if a.credit.net < typed {
            return Some("typed credit");
        }
        if a.bank != cash {
            return Some("bank");
        }
        // Each live line is worth the goods kept, less the discounts.
        // A returned unit can only cost its original price, within rounding.
        for (i, &(q, _, _, _)) in sale.drawn.iter().enumerate() {
            let qty = q / 10;
            let line = Part::read(&Returned::of_line(&sale.lines[i]), p);
            let mut notes = 0;
            let mut value = 0;
            for d in &self.live {
                match d.act {
                    Credit(j, n) if i == j => notes += n,
                    Slip(j, n) | Invoice(j, n) if i == j => value += (line.net * n + qty / 2) / qty,
                    _ => {}
                }
            }
            let taken = a.line[i];
            if taken.net > line.net || taken.net < notes + whole.net.min(0) {
                return Some("line net");
            }
            if taken.vat > line.vat {
                return Some("line VAT");
            }
            if taken.held > line.held || taken.held < 0 {
                return Some("line withholding");
            }
            let tiny = notes > 0 && line.net - notes - value < 10_i64.pow(p.saturating_sub(2));
            let done = self.returned(i) == qty || notes + value >= line.net || tiny;

            demand += if done { line.net } else { notes + value };
        }
        if reversed.net != demand.min(whole.net.max(0))
            && !(whole.net < 0 && reversed.net == whole.net)
        {
            return Some("goods net");
        }
        if reversed.vat > whole.vat.max(0) || reversed.held > whole.held {
            return Some("invoice tax");
        }
        if all && (reversed != whole || a.plug != 0) {
            return Some("sale ended");
        }
        if a.plug != if all { 0 } else { self.plug } || a.rounding != base(a.plug) {
            return Some("rounding");
        }
        if a.held != held - base(reversed.held) || a.output - a.input != vat - base(reversed.vat) {
            return Some("tax accounts");
        }
        let balance = a.balance(whole);
        if a.paid != paid || balance != self.now.owed - self.now.settled {
            return Some("open");
        }
        if a.customer != self.now.base - self.now.taken
            || balance == 0 && a.customer != 0
            || self.rate.is_none() && balance != a.customer
        {
            return Some("120");
        }
        // The unpaid part shares the bill's rounding. A credit is worth
        // its own conversion. A later debit has its own entry.
        if self.now.owed > 0 && !matches!(self.live.last().map(|d| d.act), Some(Debit(..))) {
            let bill = i128::from(self.now.owed);
            let value = i128::from(self.now.base);
            let near = |open: i64, customer: i64| {
                if open < 0 {
                    return customer == base(open);
                }
                let error = 2 * (bill * i128::from(customer) - value * i128::from(open));
                -bill <= error && error < bill
            };
            let separate = balance == a.plug && a.customer == a.rounding;
            let closed =
                all && self.plug != 0 && near(balance + self.plug, a.customer + base(self.plug));
            if !near(balance, a.customer) && !separate && !closed {
                return Some("open value");
            }
        }
        if a.revenue - a.returns + a.rounding + a.output - a.input - a.held
            != a.customer + cash - self.fx - a.exchange
        {
            return Some("610");
        }
        None
    }

    fn step(&mut self, sale: &Sale, id: usize, act: Act) -> Result<Option<Failure>> {
        let mut fits = self.fits(sale, act);
        self.offered = None;
        let accepted = self.apply(sale, id, act)?;
        if let Some(price) = self.offered {
            // The file may show excess VAT. Only VAT billed counts.
            let bill = Part::read(&sale.whole, sale.places);
            let excess = (price.vat - bill.vat).max(0);
            fits &= bill.net + bill.vat + self.plug + excess >= price.net + price.vat;
        }
        if accepted != fits {
            return Ok(Some(if fits {
                "wrong refusal"
            } else {
                "wrong acceptance"
            }));
        }
        if let Some(why) = self.check(sale) {
            return Ok(Some(why));
        }
        if accepted && matches!(act, Void(_)) {
            // A fresh issue is another check on the VAT and revenue accounts.
            // A credit issued before the void may no longer fit. Check that
            // refusal as well. The original still has to pass the sums above.
            let mut fresh = Self::new(sale, self.rate, self.step)?;
            for d in &self.live {
                let before = fresh.live.len();
                if let Some(why) = fresh.step(sale, d.id, d.act)? {
                    return Ok(Some(why));
                }
                if before == fresh.live.len() {
                    return Ok(
                        (!matches!(d.act, Credit(..) | Pay(..))).then_some("unexpected dependency")
                    );
                }
            }
            let a = Ledger::read(self, sale);
            let b = Ledger::read(&fresh, sale);
            if a.line != b.line || a.credit != b.credit || a.back != b.back {
                return Ok(Some("fresh amounts"));
            }
            if a.input != b.input || a.output != b.output || a.held != b.held {
                return Ok(Some("fresh VAT"));
            }
            if a.customer != b.customer {
                return Ok(Some("fresh 120"));
            }
            if a.returns != b.returns {
                return Ok(Some("fresh 610"));
            }
        }
        Ok(None)
    }
}

type Row = Vec<(usize, Act)>;

fn shortest(sale: &Sale, rate: Option<Decimal>, step: i64, row: &Row, why: Failure) -> Result<Row> {
    for n in 1..row.len() {
        for mask in 1u32..1 << row.len() {
            if mask.count_ones() as usize != n {
                continue;
            }
            let mut b = Book::new(sale, rate, step)?;
            let mut small = vec![];
            for &(id, a) in row {
                if mask & (1 << id) == 0 {
                    continue;
                }
                small.push((id, a));
                if let Some(err) = b.step(sale, id, a)? {
                    if err == why {
                        return Ok(small);
                    }
                    break;
                }
                if b.cancelled {
                    break;
                }
            }
        }
    }
    Ok(row.clone())
}

fn search(start: u64, count: u64) -> Result<()> {
    let mut errors = BTreeMap::<Failure, usize>::new();
    for seed in start..start + count {
        let mut draw = Draw(seed);
        let (sale, rate) = draw.sale()?;
        let step = if sale.places == 2 {
            [1, 5, 10, 50, 100][draw.below(5) as usize]
        } else {
            1
        };
        let mut book = Book::new(&sale, rate, step)?;
        let mut row = vec![];
        for id in 0..=draw.below(8) as usize {
            let act = draw.act(&sale, &book);
            row.push((id, act));
            if let Some(why) = book.step(&sale, id, act)? {
                let n = errors.entry(why).or_default();
                if *n == 0 {
                    let small = shortest(&sale, rate, step, &row, why)?;
                    eprintln!(
                        "{why}: seed {seed} {small:?} {:?} {:?} {rate:?} plug {}",
                        sale.drawn, sale.whole, book.plug
                    );
                }
                *n += 1;
                break;
            }
            if book.cancelled {
                break;
            }
        }
    }
    println!("{count} rows, seed {start} on: {errors:?}");
    assert!(errors.is_empty());
    Ok(())
}

#[test]
fn mixed_histories() -> Result<()> {
    search(0, 10_000)?;
    search(18_300_178, 1)
}

#[test]
fn returns_past_the_cents_left_by_an_advance() -> Result<()> {
    let mut draw = Draw(413_003);
    // Notes use whole yen, cents in dollars and multiples of ten fils in dinars.
    for (currency, places, rate_start) in [
        ("USD", 2_u32, 410_000),
        ("JPY", 0, 2_500),
        ("KWD", 3, 1_350_000),
    ] {
        let unit = 10_i64.pow(places.saturating_sub(2));
        let scale = 10_i64.pow(places + 1);
        for case in 0..1000 {
            let rate = Decimal::new(rate_start + 2 * draw.below(100) + 1, 4);
            let price = (1 + draw.below(5)) * 10 * scale;
            let lines = [(1000, price, 20, 5), (100, 5 * scale, 0, 0)];
            let mut sale = Sale::of(&lines, Price::Excluded, RoundAt::Line, places)?.unwrap();
            let left = (1 + draw.below(50)) * unit;
            sale.advance(payable(&sale.whole, places)? - left, 20)?;
            let mut book = Book::new(&sale, Some(rate), 1)?;
            assert_eq!(book.now.owed, left);
            let debit = Debit(1, (1 + draw.below(5)) * unit);
            let qty = 10 + draw.below(40);
            let back = if draw.below(2) == 0 {
                Slip(0, qty)
            } else {
                Invoice(0, qty)
            };
            let acts = if draw.below(2) == 0 {
                [back, debit]
            } else {
                [debit, back]
            };
            for (id, act) in acts.into_iter().enumerate() {
                let why = book.step(&sale, id, act)?;
                let ledger = Ledger::read(&book, &sale);
                let open = ledger.balance(Part::read(&sale.whole, places));
                let expected = amount(open, places) * rate;
                let actual = amount(ledger.customer, 2);
                assert!(
                    (actual - expected).abs() <= Decimal::new(1, 2),
                    "{currency} case {case} {acts:?} at {id}, rate {rate}, 120 {actual}, expected {expected}"
                );
                assert_eq!(why, None, "{currency} case {case} {acts:?} at {id}");
            }
            assert!(book.now.settled > book.now.owed);
        }
    }
    Ok(())
}

#[test]
fn crossing_the_cash_step_and_refunding_back_to_it() -> Result<()> {
    // Both prices round to five cents. At 41.5 the plug alone is 42 kurus.
    for price in [4, 6] {
        let sale = Sale::of(&[(10, price * 10, 0, 0)], Price::Excluded, RoundAt::Line, 2)?.unwrap();
        let mut now = Book::new(&sale, Some(Decimal::new(415, 1)), 5)?.now;
        assert_eq!(now.owed, 5);
        assert_eq!(now.takes(5)?, now.base);
        let goods = now.takes(price)?;
        assert_eq!(now.base - goods, (5 - price) * 42);
        let total = now.takes(105)?;
        assert_eq!(total, now.base + 4150);
        now.settled = price;
        now.taken = goods;
        assert_eq!(now.takes(105 - price)?, total - goods);
        now.settled = 105;
        now.taken = total;
        assert_eq!(now.gives_back(100)?, 4150);
        assert_eq!(now.gives_back(105 - price)?, total - goods);
    }
    Ok(())
}

#[test]
#[ignore = "a million sales"]
fn long_histories() -> Result<()> {
    cash_rows(85_000_000..85_000_360)?;
    search(81_000_000, 1_000_000)
}

#[test]
fn cash_histories() -> Result<()> {
    cash_rows(0..240)
}

fn cash_rows(seeds: std::ops::Range<u64>) -> Result<()> {
    use super::cash::{self, Action as A};
    for seed in seeds {
        let draw = cash::draw(seed);
        let sale = Sale::of(
            &[(10, draw.price * 10, 0, 0)],
            Price::Excluded,
            RoundAt::Line,
            2,
        )?
        .unwrap();
        let mut book = Book::new(&sale, draw.foreign.then_some(Decimal::from(40)), draw.step)?;
        let mut second = 0;
        let mut returned = 0;
        for (id, &act) in draw.acts.iter().enumerate() {
            let act = match act {
                A::Pay(n) => {
                    second = id;
                    Pay(n)
                }
                A::Refund(n) => Refund(0, n),
                A::VoidSecond => Void(second),
                A::Return => {
                    returned = id;
                    Slip(0, 1)
                }
                A::VoidReturn => Void(returned),
                A::Debit(n) => Debit(0, n),
                A::Credit(n) => Credit(0, n),
                A::Cancel => Cancel,
            };
            assert_eq!(
                book.step(&sale, id, act)?,
                None,
                "seed {seed} {draw:?} at {id}"
            );
        }
    }
    Ok(())
}

#[test]
fn a_credit_reserved_on_a_smaller_invoice() -> Result<()> {
    let mut sale = Sale::of(&[(10, 100000, 20, 0); 3], Price::Excluded, RoundAt::Line, 2)?.unwrap();
    sale.advance(26400, 20)?;
    let mut b = Book::new(&sale, None, 1)?;
    for (id, act) in [Slip(0, 1), Invoice(1, 1), Credit(1, 7000), Void(0)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(b.step(&sale, id, act)?, None);
    }
    let a = Ledger::read(&b, &sale);
    assert_eq!((a.customer, a.returns, a.input), (0, 1000, 200));
    Ok(())
}
