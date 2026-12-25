//! What the documents of a line did not take back, or took too much, closed once
//! the line is wholly taken back.
//!
//! Every note and return says the tax of its own net (`running`), the last one
//! too, so together they can end a little off the line. There are two causes.
//! Rounding on the invoice's total can put more or less tax on a line than any
//! file may carry on its net. And before schema 39 each return rounded its own
//! share and a price credit gave back no withholding; those documents and
//! their entries stay as they are. What is still missing when the line ends,
//! or was taken too much, is stored here beside the document that ended it and
//! posted as an entry of its own. An invoice whose documents add up to its
//! lines never gets one.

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
        if credits.older.is_empty() {
            "invoice.closes_a_difference"
        } else {
            "invoice.closes_an_old_difference"
        },
        &[("number", invoice.row.number.as_deref().unwrap_or_default())],
    )
}

impl Credits {
    /// What stays of `line`, or of the whole invoice, when a document counted
    /// here has just ended it: none when it did not, or when nothing stays.
    /// `lines` are `reversible` ones.
    pub(crate) fn stays(
        &self,
        invoice: &Returned,
        lines: &[Line],
        line: &Line,
        places: u32,
    ) -> Option<Returned> {
        // Each old reversal rounded its net by half a unit at most. More than
        // that past a line is an old credit a person meant. This build never
        // takes more net than a line has.
        let rounded = |net: Decimal, rows: i64| {
            net <= Decimal::ZERO && -net <= Decimal::new(rows, places) / Decimal::TWO
        };
        let net_of = |line: &Line| {
            self.lines
                .get(&line.row.id)
                .map_or(Decimal::ZERO, |taken| taken.net)
        };
        let whole = invoice.less(&self.total);
        let ended = || {
            lines
                .iter()
                .all(|line| line.row.line_kind == "down_payment" || net_of(line) >= line.net)
        };
        // The invoice first: an old document can have ended a line alone, and
        // then the one that ends the last line closes what that one left.
        let left =
            if whole.net.is_zero() || (rounded(whole.net, self.older.values().sum()) && ended()) {
                whole
            } else {
                let id = &line.row.id;
                let rows = self.older.get(id).copied().unwrap_or_default();
                let own = Returned::of_line(line).less(self.lines.get(id)?);
                if !rounded(own.net, rows) {
                    return None;
                }
                own
            };
        (!(left.net.is_zero() && left.vat.is_zero() && left.withheld.is_zero())).then_some(left)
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
