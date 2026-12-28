//! What the documents of an invoice did not take back, or took too much, closed
//! once.
//!
//! Every note and return says the tax of its own net (`running`), the last one
//! too, so together they can end a little off their line. Rounding on the
//! invoice's total can put more or less tax on a line than any file may carry
//! on its net. And before schema 43 each return rounded its own share and a
//! price credit gave back no withholding; those documents and their entries
//! stay as they are.
//!
//! The rule. A line has ended when all its net or all its goods are back. Once
//! every line has, nobody can take anything back any more, and the document
//! that ended the last one closes what is left:
//! - What is still to pay, all of it, whichever line it stands on. The goods are
//!   back, so nobody owes it.
//! - A down payment already reduced the bill. An old return may also have
//!   rounded up. Keep the customer's credit only for what went past both
//!   the goods and the bill after allowing for that rounding.
//!
//! A line that ends while others stand closes its own difference by the same
//! two, read for that line, and never more than the invoice has left.
//!
//! Both are worked out from the documents alone, so what is closed already is
//! never closed again. It is stored here beside the document that ended the
//! line and posted as an entry of its own. An invoice whose documents add up to
//! its lines never gets one.
//!
//! On a void count the live documents again in order. Compare each line
//! and posting profile with what was recorded. Only the difference moves.

use xlarge_platform::formula;

use super::*;

/// One difference, in whole minor units: the net, the VAT and the withholding
/// in the invoice's currency, and what they come to in the workspace's. Each is
/// signed as a price credit's: above nought is taken off the invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub(crate) struct Closing {
    /// A note, a return, or the void that freed net for a standing return.
    /// The suffix `:void` marks the row that opens this difference again.
    pub document: String,
    pub line: String,
    pub position: i64,
    pub day: String,
    /// The posting profile of that document, so the entry uses its accounts.
    pub profile: String,
    /// What the entry says, in the words of the person who ended the line.
    pub words: String,
    pub net: i64,
    pub vat: i64,
    pub withheld: i64,
    pub base_settled: i64,
    pub base_vat: i64,
    pub base_withheld: i64,
}

impl Closing {
    pub(crate) fn is_rounding(&self) -> bool {
        self.profile.starts_with("sale.rounding.")
    }

    /// What it takes off what the customer owes, in the invoice's currency.
    pub(crate) fn payable(&self) -> Result<i64> {
        minus(plus(self.net, self.vat)?, self.withheld)
    }

    pub(crate) fn amounts(&self, places: u32) -> Returned {
        Returned {
            net: amount(self.net, places),
            vat: amount(self.vat, places),
            withheld: amount(self.withheld, places),
        }
    }

    /// The same difference the other way round.
    fn undone(&self, day: &str) -> Result<Closing> {
        Ok(Closing {
            document: format!("{}{OPENED}", self.document),
            line: self.line.clone(),
            position: self.position,
            day: day.to_string(),
            profile: self.profile.clone(),
            words: self.words.clone(),
            net: minus(0, self.net)?,
            vat: minus(0, self.vat)?,
            withheld: minus(0, self.withheld)?,
            base_settled: minus(0, self.base_settled)?,
            base_vat: minus(0, self.base_vat)?,
            base_withheld: minus(0, self.base_withheld)?,
        })
    }
}

/// What the document of a row that opens a difference again ends with.
const OPENED: &str = ":void";

/// The differences as the posting run and a profit read them: each with the day
/// a void opened it again, when one did. What opened it is not an entry of its
/// own. So a difference is posted, waits for a closed month and is reversed as
/// a return is.
pub(crate) fn entries(closings: Vec<Closing>) -> Vec<(Closing, Option<String>)> {
    let undone: BTreeMap<(String, i64), String> = closings
        .iter()
        .filter_map(|back| {
            let closed = back.document.strip_suffix(OPENED)?;
            Some(((closed.to_string(), back.position), back.day.clone()))
        })
        .collect();
    closings
        .into_iter()
        .filter(|closing| !closing.document.ends_with(OPENED))
        .map(|closing| {
            let of = (closing.document.clone(), closing.position);
            let day = undone.get(&of).cloned();
            (closing, day)
        })
        .collect()
}

/// Sets the invoice's differences from `$closings`. With none, the row stays
/// without the field.
pub(crate) const KEEP_CLOSINGS: &str = "reversal_closings = IF array::len($closings) = 0
                 THEN reversal_closings
                 ELSE array::concat(reversal_closings ?? [], $closings) END";

/// The document that ends a line, as its differences name it.
pub(crate) struct Ending<'a> {
    pub document: String,
    pub day: String,
    pub profile: &'a str,
    pub words: String,
}

/// The words of the entry, naming the invoice. `credits` are counted with the
/// document that ends the line.
pub(crate) fn words(language: &str, invoice: &Invoice, credits: &Credits) -> String {
    xlarge_platform::i18n::say_from(
        crate::dictionary,
        language,
        if credits.older {
            "invoice.closes_an_old_difference"
        } else {
            "invoice.closes_a_difference"
        },
        &[("number", invoice.row.number.as_deref().unwrap_or_default())],
    )
}

/// What stays with the customer of what the documents took `past` a line or the
/// invoice, once the rounding of old returns is off it: a net a person typed,
/// with its VAT. An old price credit gave back no withholding.
fn typed(past: &Returned, rounded: &Returned) -> Returned {
    let more = |past: Decimal, rounded: Decimal| (past - rounded).max(Decimal::ZERO);
    let net = more(past.net, rounded.net);
    Returned {
        net,
        vat: if net.is_zero() {
            net
        } else {
            more(past.vat, rounded.vat)
        },
        withheld: Decimal::ZERO,
    }
}

/// Only the goods count against a line or the price credit limit.
#[derive(Debug, Default)]
pub(crate) struct Difference {
    pub goods: Returned,
    rounding: Decimal,
}

impl std::ops::Deref for Difference {
    type Target = Returned;

    fn deref(&self) -> &Returned {
        &self.goods
    }
}

impl Credits {
    pub(crate) fn reserve_net(&mut self, line: &Line, net: Decimal) {
        if let Some(did) = self.documents.get_mut(&line.row.id) {
            did.reserved = net;
        }
    }

    fn documents_of(&self, line: &Line) -> Documents {
        let found = self.documents.get(&line.row.id);
        found.cloned().unwrap_or_default()
    }

    /// Whether nothing of a line can come back any more.
    fn ended(&self, line: &Line) -> bool {
        line.row.line_kind == "down_payment"
            || self.documents.get(&line.row.id).is_some_and(|did| {
                did.remaining(self.lines.get(&line.row.id), self.older)
                    .ended
            })
    }

    /// Whether nothing of the invoice can.
    pub(crate) fn all_ended(&self, lines: &[Line]) -> bool {
        lines.iter().all(|line| self.ended(line))
    }

    /// What old returns rounded up on a line, as far as it is past the line. In
    /// whole smallest amounts: a part of one proves nothing, and is left.
    fn rounded_up(&self, line: &Line, places: u32) -> Result<Returned> {
        let did = self.documents_of(line);
        let up = |took: Decimal, of: Decimal, all: Decimal| -> Result<Decimal> {
            if did.old_goods.is_zero() {
                return Ok(Decimal::ZERO);
            }
            let share = formula::divide(formula::multiply(of, did.old_goods)?, line.row.qty)?
                .round_dp_with_strategy(places, RoundingStrategy::ToPositiveInfinity);
            Ok((took - share).min(all - of).max(Decimal::ZERO))
        };
        Ok(Returned {
            net: up(did.old.net, line.net, did.took.net)?,
            vat: up(did.old.vat, line.vat, did.took.vat)?,
            withheld: Decimal::ZERO,
        })
    }

    /// What the documents of a line leave of it: what it closes for itself once
    /// it has ended.
    fn own(&self, line: &Line, places: u32) -> Result<Returned> {
        let mut left = Returned::of_line(line).less(&self.documents_of(line).took);
        let past = Returned::default().less(&left);
        left.add(&typed(&past, &self.rounded_up(line, places)?));
        Ok(left)
    }

    /// What a document counted here closes, now that it has ended `line` or the
    /// whole invoice: none when it ended neither, or when nothing is left.
    /// `lines` are `reversible` ones, and `more` says the document still has
    /// lines to come.
    pub(crate) fn stays(
        &self,
        invoice: &Returned,
        lines: &[Line],
        line: &Line,
        more: bool,
        places: u32,
    ) -> Result<Option<Difference>> {
        let whole = self.available(invoice);
        // A deduction or an old credit can use up the net before the goods come back.
        let last = !more && self.all_ended(lines);
        let left = if last {
            // A down payment alone can put the documents past the invoice.
            // Keep only credit that also went past a goods line.
            let (mut took, mut rounded) = (Returned::default(), Returned::default());
            let mut on_lines = Returned::default();
            for line in lines {
                let of = self.documents_of(line).took;
                let up = self.rounded_up(line, places)?;
                if line.row.line_kind != "down_payment" {
                    on_lines.add(&typed(&of.less(&Returned::of_line(line)), &up));
                }
                took.add(&of);
                rounded.add(&up);
            }
            let mut left = whole;
            left.add(&typed(&took.less(invoice), &rounded).at_most(&on_lines));
            left
        } else if !self.older {
            // A file can carry more tax than the sale has left. Put
            // that part back now, even on a partial return.
            let room = self.left(invoice, line);
            if self.ended(line) {
                room
            } else {
                room.at_most(&Returned::default())
            }
        } else if self.ended(line) {
            let counted = self.lines.get(&line.row.id).cloned().unwrap_or_default();
            let closed = counted.less(&self.documents_of(line).took);
            self.own(line, places)?.less(&closed).at_most(&whole)
        } else {
            return Ok(None);
        };
        let nothing = left == Returned::default();
        let rounding = if last { self.rounding } else { Decimal::ZERO };
        Ok((!nothing || !rounding.is_zero()).then_some(Difference {
            goods: left,
            rounding,
        }))
    }
}

impl Posted {
    pub(super) fn subtract(&mut self, other: Self) -> Result<()> {
        self.taken = minus(self.taken, other.taken)?;
        self.vat = minus(self.vat, other.vat)?;
        self.held = minus(self.held, other.held)?;
        Ok(())
    }
}

impl Closing {
    fn posted(&self) -> Posted {
        Posted {
            taken: self.base_settled,
            vat: self.base_vat,
            held: self.base_withheld,
        }
    }
}

/// VAT is converted once per document. Keep 191 separate from 391.
#[derive(Default)]
struct Adjustment<'a> {
    lines: BTreeMap<i64, (&'a Line, Returned)>,
    base: Posted,
}

type Adjustments<'a> = BTreeMap<&'static str, Adjustment<'a>>;

impl Standing {
    /// Counts a document that settles, or a difference, as recorded.
    pub(super) fn count(
        &mut self,
        settled: i64,
        taken: i64,
        of: &Returned,
        base: (i64, i64),
    ) -> Result<()> {
        self.settled = plus(self.settled, settled)?;
        self.taken = plus(self.taken, taken)?;
        self.credits.total.add(of);
        self.credits.add_base(base.0, base.1)
    }

    /// The differences a document closes: `stay` of each line it ends, in
    /// the order of its lines. The document itself comes first, with what it
    /// takes (`took`), so 120 and both taxes end where the invoice put them.
    pub(crate) fn closings(
        &self,
        took: &Returned,
        base_settled: i64,
        base: (i64, i64),
        stay: Vec<(&Line, Difference)>,
        ending: &Ending<'_>,
        places: u32,
    ) -> Result<Vec<Closing>> {
        if stay.is_empty() {
            return Ok(Vec::new());
        }
        let mut now = self.clone();
        now.count(
            minor(took.net + took.vat - took.withheld, places)?,
            base_settled,
            took,
            base,
        )?;
        let mut out = Vec::with_capacity(stay.len());
        for (line, difference) in stay {
            let left = difference.goods;
            let plug = difference.rounding;
            if !plug.is_zero() {
                // Position zero belongs to the invoice. No goods or tax move.
                out.push(Closing {
                    document: ending.document.clone(),
                    line: String::new(),
                    position: 0,
                    day: ending.day.clone(),
                    profile: if plug.is_sign_positive() {
                        "sale.rounding.up"
                    } else {
                        "sale.rounding.down"
                    }
                    .into(),
                    words: ending.words.clone(),
                    net: minor(plug, places)?,
                    base_settled: self.convert(plug)?,
                    vat: 0,
                    withheld: 0,
                    base_vat: 0,
                    base_withheld: 0,
                });
            }
            if left == Returned::default() {
                continue;
            }
            out.push(now.close_line(line, &left, ending, None)?);
        }
        Ok(out)
    }

    fn close_line(
        &mut self,
        line: &Line,
        left: &Returned,
        ending: &Ending<'_>,
        base: Option<Posted>,
    ) -> Result<Closing> {
        let places = self.places;
        let payable = minor(left.net + left.vat - left.withheld, places)?;
        let (settles, taxes) = if let Some(base) = base {
            (base.taken, (base.vat, base.held))
        } else {
            (
                self.takes(payable)?,
                self.credit_taxes(left.vat, left.withheld)?,
            )
        };
        self.count(payable, settles, left, taxes)?;
        Ok(Closing {
            document: ending.document.clone(),
            line: line.row.id.clone(),
            position: line.row.position,
            day: ending.day.clone(),
            profile: ending.profile.to_string(),
            words: ending.words.clone(),
            net: minor(left.net, places)?,
            vat: minor(left.vat, places)?,
            withheld: minor(left.withheld, places)?,
            base_settled: settles,
            base_vat: taxes.0,
            base_withheld: taxes.1,
        })
    }

    /// Count old rows as posted. Replay newer rows in invoice version order.
    /// Keep the net of a credit even if it would no longer fit.
    fn replay<'a>(&mut self, lines: &'a [Line]) -> Result<(Adjustments<'a>, bool)> {
        let mut whole = Returned::default();
        for line in lines {
            whole.add(&Returned::of_line(line));
        }
        let mut live = Credits::for_lines(lines);
        live.older = self.credits.older;
        for (key, did) in &mut live.documents {
            did.reserved = self.credits.documents[key].reserved;
        }
        let mut fresh = self.clone();
        // Start before the rounding was returned. Put it back once, on
        // the act that ends the goods, before any later cash moves.
        for c in self.closed.iter().filter(|c| c.is_rounding()) {
            fresh.credits.rounding += amount(c.net, self.places);
        }
        live.rounding = fresh.credits.rounding;
        fresh.taken = 0;
        fresh.settled = 0;
        for m in &self.movements {
            if let Some(base) = m.debit {
                fresh.base = minus(fresh.base, base)?;
                fresh.owed = minus(fresh.owed, m.amount)?;
            }
        }
        self.movements.sort_by(|a, b| a.at.cmp(&b.at));
        let mut moves = self.movements.iter().peekable();
        let mut before = Posted::default();
        for row in self.history.iter().filter(|row| row.version.is_some()) {
            if row.qty.is_none() {
                live.documents.entry(row.line.clone()).or_default().reserved += row.recorded.net;
            }
        }
        let mut needed = Adjustments::new();
        self.history.sort_by_key(|row| row.version);
        let mut rows = self.history.iter().peekable();
        while let Some(row) = rows.next() {
            let id = &row.line;
            let line = lines
                .iter()
                .find(|line| line.row.id == *id)
                .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
            if row.version.is_none() {
                fresh.settled = plus(
                    fresh.settled,
                    minor(
                        row.recorded.net + row.recorded.vat - row.recorded.withheld,
                        self.places,
                    )?,
                )?;
                fresh.taken = plus(fresh.taken, row.posted.taken)?;
                before.vat = plus(before.vat, row.posted.vat)?;
                before.held = plus(before.held, row.posted.held)?;
                live.add(id, &row.recorded);
                if let Some(qty) = row.qty {
                    live.came_back(id, qty, Some(&row.recorded));
                }
                continue;
            }
            while let Some(m) = moves.next_if(|m| m.at <= row.at) {
                fresh.move_by(m)?;
            }
            let mut took = if let Some(qty) = row.qty {
                let last = live.documents_of(line).goods + qty == line.row.qty;
                let took =
                    crate::collections::return_taxes(&live, &whole, line, qty, last, self.places)?;
                live.add(id, &took);
                live.came_back(id, qty, None);
                took
            } else {
                let net = row.recorded.net;
                live.documents.entry(id.clone()).or_default().reserved -= net;
                let places = self
                    .credits
                    .documents_of(line)
                    .note_places
                    .unwrap_or(self.places);
                let (vat, withheld) = live.taxes_of(&whole, line, net, false, places)?;
                let took = Returned { net, vat, withheld };
                live.add_credit(id, &took, places);
                took
            };
            let more = rows.peek().is_some_and(|next| next.version == row.version);
            let mut plug = Decimal::ZERO;
            if let Some(left) = live.stays(&whole, lines, line, more, self.places)? {
                plug = left.rounding;
                live.close(id, &left);
                took.add(&left);
            }
            let entry = needed.entry(row.profile).or_default();
            let due = minor(took.net + took.vat - took.withheld, self.places)?;
            let mut share = Posted {
                taken: fresh.takes(due)?,
                vat: self.convert(live.total.vat)?,
                held: self.convert(live.total.withheld)?,
            };
            fresh.taken = plus(fresh.taken, share.taken)?;
            fresh.settled = plus(fresh.settled, due)?;
            if !plug.is_zero() {
                fresh.settled = plus(fresh.settled, minor(plug, self.places)?)?;
                fresh.taken = plus(fresh.taken, fresh.convert(plug)?)?;
                fresh.credits.rounding = Decimal::ZERO;
                live.rounding = Decimal::ZERO;
            }
            let after = Posted { taken: 0, ..share };
            share.subtract(before)?;
            before = after;
            let mut difference = row.posted;
            difference.subtract(share)?;
            entry.base.subtract(difference)?;
            entry
                .lines
                .entry(line.row.position)
                .or_insert_with(|| (line, Returned::default()))
                .1
                .add(&took.less(&row.recorded));
        }
        for m in moves {
            fresh.move_by(m)?;
        }
        self.replayed = Some(fresh.taken);
        Ok((needed, live.all_ended(lines)))
    }

    fn move_by(&mut self, m: &Movement) -> Result<()> {
        if let Some(base) = m.debit {
            self.base = plus(self.base, base)?;
            self.owed = plus(self.owed, m.amount)?;
            if self.owed == self.settled {
                self.taken = self.base;
            }
        } else {
            self.taken = plus(self.taken, self.takes(m.amount)?)?;
            self.settled = plus(self.settled, m.amount)?;
        }
        Ok(())
    }

    // A credit may need net already taken by a return after an advance.
    // Make room before pricing the credit, as on a later void.
    pub(crate) fn reserve(
        &mut self,
        invoice: &Returned,
        lines: &[Line],
        note: &[crate::notes::NewNoteLine],
        id: &str,
        day: &str,
        words: String,
    ) -> Result<Vec<Closing>> {
        if self.credits.older
            || self.credits.all_ended(lines)
            || self.history.is_empty()
            || !lines
                .iter()
                .any(|line| line.row.line_kind == "down_payment")
        {
            return Ok(Vec::new());
        }
        // The action checked all the lines before reserving any net.
        for item in note {
            if let Some(line) = lines.iter().find(|line| line.row.position == item.position) {
                self.credits.reserve_net(line, item.net);
            }
        }
        let changes = if self.credits.available(invoice).net < Decimal::ZERO {
            self.adjust(&format!("reserve:{id}"), None, lines, day, words)?
        } else {
            Vec::new()
        };
        for did in self.credits.documents.values_mut() {
            did.reserved = Decimal::ZERO;
        }
        for c in &changes {
            if c.document.starts_with("note:") {
                self.credits.priced.add(&c.amounts(self.places));
            }
        }
        Ok(changes)
    }

    /// Leave matching entries alone. Reverse each obsolete one once and
    /// post any missing share on the void day, on its own VAT account.
    pub(crate) fn reopen(
        &mut self,
        id: &str,
        lines: &[Line],
        day: &str,
        words: String,
    ) -> Result<Vec<Closing>> {
        self.adjust(
            &format!("void_return:{id}"),
            Some(format!("return:{id}")),
            lines,
            day,
            words,
        )
    }

    pub(crate) fn adjust(
        &mut self,
        source: &str,
        own: Option<String>,
        lines: &[Line],
        day: &str,
        words: String,
    ) -> Result<Vec<Closing>> {
        let (mut needed, ended) = self.replay(lines)?;
        let mut out = Vec::new();
        let active: Vec<_> = entries(self.closed.clone())
            .into_iter()
            .filter_map(|(c, day)| day.is_none().then_some(c))
            .collect();
        let mut standing = BTreeMap::<_, Returned>::new();
        for c in &active {
            if Some(&c.document) != own.as_ref() {
                standing
                    .entry((c.profile.as_str(), c.position))
                    .or_default()
                    .add(&c.amounts(self.places));
            }
        }
        standing.retain(|(profile, position), sum| {
            let Some((_, left)) = needed
                .get_mut(profile)
                .and_then(|e| e.lines.get_mut(position))
            else {
                return false;
            };
            if left != sum {
                return false;
            }
            *left = Returned::default();
            true
        });
        for closing in &active {
            let of = closing.amounts(self.places);
            if closing.is_rounding() {
                if ended {
                    continue;
                }
                self.credits.rounding += of.net;
            } else {
                if Some(&closing.document) != own.as_ref()
                    && let Some(entry) = needed.get_mut(closing.profile.as_str())
                    && standing.contains_key(&(closing.profile.as_str(), closing.position))
                {
                    entry.base.subtract(closing.posted())?;
                    continue;
                }
                self.credits
                    .close(&closing.line, &Returned::default().less(&of));
            }
            let back = closing.undone(day)?;
            self.settled = plus(self.settled, back.payable()?)?;
            self.taken = plus(self.taken, back.base_settled)?;
            self.credits.add_base(back.base_vat, back.base_withheld)?;
            out.push(back);
        }
        for (profile, entry) in needed {
            let ending = Ending {
                document: if profile.starts_with("credit.") {
                    format!("note:{source}")
                } else {
                    format!("{source}:{profile}")
                },
                day: day.into(),
                profile,
                words: words.clone(),
            };
            let mut base = entry.base;
            let mut rows = entry.lines.into_values().peekable();
            while let Some((line, left)) = rows.next() {
                // The last line takes this profile's remaining share.
                // Even when the amounts agree, conversion can differ.
                let last = rows.peek().is_none();
                if !last && left == Returned::default() {
                    continue;
                }
                let closing = self.close_line(line, &left, &ending, last.then_some(base))?;
                base.subtract(closing.posted())?;
                if left != Returned::default()
                    || closing.base_settled != 0
                    || closing.base_vat != 0
                    || closing.base_withheld != 0
                {
                    out.push(closing);
                    self.credits
                        .lines
                        .entry(line.row.id.clone())
                        .or_default()
                        .add(&left);
                }
            }
        }
        Ok(out)
    }
}
