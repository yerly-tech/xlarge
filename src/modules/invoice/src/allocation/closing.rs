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
//! - Of what was taken too much, only what old returns rounded up: what they
//!   took of a line, less the exact share of their goods. The rest is a net a
//!   person typed into an old price credit. It stays the customer's.
//!
//! A line that ends while others stand closes its own difference by the same
//! two, read for that line, and never more than the invoice has left.
//!
//! Both are worked out from the documents alone, so what is closed already is
//! never closed again. It is stored here beside the document that ended the
//! line and posted as an entry of its own. A void takes back what its return
//! closed. An invoice whose documents add up to its lines never gets one.

use xlarge_platform::formula;

use super::*;

/// One difference, in whole minor units: the net, the VAT and the withholding
/// in the invoice's currency, and what they come to in the workspace's. Each is
/// signed as a price credit's: above nought is taken off the invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub(crate) struct Closing {
    /// The document that ended the line: `note:<id>`, `return:<id>`, or
    /// `void_return:<id>`, which takes back what its return had closed.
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
    fn undone(&self, document: String, day: &str) -> Result<Closing> {
        Ok(Closing {
            document,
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

/// The differences as the posting run and a profit read them: each with the day
/// its return was voided, when it was. What took one back is not an entry of its
/// own. So a difference is posted, waits for a closed month and is reversed as
/// its return is.
pub(crate) fn entries(closings: Vec<Closing>) -> Vec<(Closing, Option<String>)> {
    let undone: BTreeMap<(String, i64), String> = closings
        .iter()
        .filter_map(|back| {
            let closed = back.document.strip_prefix("void_")?;
            Some(((closed.to_string(), back.position), back.day.clone()))
        })
        .collect();
    closings
        .into_iter()
        .filter(|closing| !closing.document.starts_with("void_"))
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

impl Credits {
    fn documents_of(&self, line: &Line) -> Documents {
        let found = self.documents.get(&line.row.id);
        found.cloned().unwrap_or_default()
    }

    /// Whether nothing of a line can come back any more.
    fn ended(&self, line: &Line) -> bool {
        let did = self.documents_of(line);
        line.row.line_kind == "down_payment"
            || did.took.net >= line.net
            || did.goods >= line.row.qty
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
    ) -> Result<Option<Returned>> {
        let whole = invoice.less(&self.total);
        let left = if whole.net.is_zero() || (!more && self.all_ended(lines)) {
            let (mut took, mut rounded) = (Returned::default(), Returned::default());
            for line in lines {
                took.add(&self.documents_of(line).took);
                rounded.add(&self.rounded_up(line, places)?);
            }
            let mut left = whole;
            left.add(&typed(&took.less(invoice), &rounded));
            left
        } else if self.ended(line) {
            let own = Returned::of_line(line);
            let past = self.documents_of(line).took.less(&own);
            let mut left = own.less(&self.lines.get(&line.row.id).cloned().unwrap_or_default());
            left.add(&typed(&past, &self.rounded_up(line, places)?));
            left.at_most(&whole)
        } else {
            return Ok(None);
        };
        let nothing = left.net.is_zero() && left.vat.is_zero() && left.withheld.is_zero();
        Ok((!nothing).then_some(left))
    }
}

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
        self.credits.total.net += of.net;
        self.credits.total.vat += of.vat;
        self.credits.total.withheld += of.withheld;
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
        stay: Vec<(&Line, Returned)>,
        ending: &Ending<'_>,
        places: u32,
    ) -> Result<Vec<Closing>> {
        if stay.is_empty() {
            return Ok(Vec::new());
        }
        let mut now = self.clone();
        let payable = |of: &Returned| minor(of.net + of.vat - of.withheld, places);
        now.count(payable(took)?, base_settled, took, base)?;
        let mut out = Vec::with_capacity(stay.len());
        for (line, left) in stay {
            let settles = now.takes(payable(&left)?)?;
            let taxes = now.credit_taxes(left.vat, left.withheld)?;
            now.count(payable(&left)?, settles, &left, taxes)?;
            out.push(Closing {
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
            });
        }
        Ok(out)
    }

    /// Takes back what a return closed, now that the return is voided.
    pub(crate) fn reopen(&mut self, id: &str, day: &str, places: u32) -> Result<Vec<Closing>> {
        let closed = format!("return:{id}");
        let mut out = Vec::new();
        for closing in self.closed.clone() {
            if closing.document != closed {
                continue;
            }
            let back = closing.undone(format!("void_return:{id}"), day)?;
            self.count(
                back.payable()?,
                back.base_settled,
                &back.amounts(places),
                (back.base_vat, back.base_withheld),
            )?;
            out.push(back);
        }
        Ok(out)
    }
}
