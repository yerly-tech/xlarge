//! What a document that settles an invoice takes off the receivable in the
//! workspace's own currency, worked out when it is recorded and stored on its
//! row (the receivables spec, sections 2 and 3). Amounts here are whole minor
//! units: kurus for the lira, cents for the dollar. Nothing is a float.
//!
//! Per invoice, F is what is owed in its currency: the gross less the
//! withheld VAT, the cash-rounding plug and its debit notes. B is the lira
//! those put on 120, each converted on its own. C is what its live payments,
//! credit notes and customer returns settle, less what was refunded of the
//! payments, in its currency. A document that
//! moves C from C0 to C1 takes A = R½(B·C1/F) − S0 off 120, where S0 is what
//! the other live settling documents of the invoice took. When C1 = F, A is
//! B − S0, so 120 ends at exactly nought. A refund moves C down, and its A is
//! below nought: what 120 gets back. If F is zero, convert the running
//! credit at the issue rate. Cash rounding keeps its own conversion.
//! In local currency every document settles its own amount.
//!
//! The recording action reads this and writes its row in the transaction that
//! moves the invoice's version from the one read here, so two writers never
//! share an S0: the second is refused as stale.

use std::collections::BTreeMap;

use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

use crate::collections::THROUGH_INVOICE;
use crate::model::{Invoice, Line};

mod closing;
mod running;
pub(crate) use closing::{Closing, Ending, KEEP_CLOSINGS, entries, words};
pub(crate) use running::reversible;

fn too_large() -> AppError {
    AppError::new("invoice.amount_too_large")
}

/// An amount as whole minor units at `places`, half up.
pub(crate) fn minor(amount: Decimal, places: u32) -> Result<i64> {
    let mut at = Rounding::HalfUp.apply(amount, places);
    at.rescale(places);
    i64::try_from(at.mantissa()).map_err(|_| too_large())
}

/// Whole minor units at `places` as an amount.
pub(crate) fn amount(minor: i64, places: u32) -> Decimal {
    Decimal::new(minor, places)
}

/// An amount in an invoice's currency at its rate, half up, as whole minor
/// units of the workspace's currency. No rate is the workspace's own currency.
pub(crate) fn converted(value: Decimal, rate: Option<Decimal>, places: u32) -> Result<i64> {
    let product = value
        .checked_mul(rate.unwrap_or(Decimal::ONE))
        .ok_or_else(too_large)?;
    minor(product, places)
}

/// On a fully prepaid foreign sale the old allocator gave the first
/// credits zero. Convert their running total once, in document order.
#[derive(Default)]
pub(crate) struct Unallocated {
    shares: BTreeMap<String, i64>,
    total: i64,
}

impl Unallocated {
    pub(crate) async fn read(
        handle: &Handle,
        id: &str,
        rate: Option<Decimal>,
        places: u32,
        prepaid: bool,
    ) -> Result<Self> {
        let mut out = Self::default();
        if !prepaid || rate.is_none() {
            return Ok(out);
        }
        #[derive(Deserialize, SurrealValue)]
        struct Part {
            id: String,
            due: Decimal,
            allocation_version: i64,
        }
        let mut response = handle
            .conn()
            .query(
                "SELECT record::id(document) AS id, allocation_version, net + vat - (withheld ?? 0dec) AS due
             FROM invoice_return_line WHERE invoice = type::record('invoice',$id)
                 AND allocation_version != NONE AND document.base_settled = 0;
             SELECT record::id(document) AS id, allocation_version, net + vat - (withheld ?? 0dec) AS due
             FROM invoice_note_line WHERE invoice = type::record('invoice',$id)
                 AND allocation_version != NONE AND document.base_settled = 0;",
            )
            .bind(("id", id.to_owned()))
            .await?;
        let mut rows: Vec<Part> = response.take(0)?;
        rows.extend(response.take::<Vec<Part>>(1)?);
        rows.sort_by_key(|part| part.allocation_version);
        let mut credit = Decimal::ZERO;
        for row in rows {
            credit = credit.checked_add(row.due).ok_or_else(too_large)?;
            let next = converted(credit, rate, places)?;
            let share = out.shares.entry(row.id).or_default();
            *share = plus(*share, minus(next, out.total)?)?;
            out.total = next;
        }
        Ok(out)
    }

    /// Only remove a credit from a later share that actually includes it.
    pub(crate) fn applied(
        &self,
        id: &str,
        value: Decimal,
        stored: i64,
        rate: Option<Decimal>,
        places: u32,
    ) -> Result<i64> {
        if rate.is_none() {
            return minor(value, places);
        }
        if let Some(share) = self.shares.get(id) {
            return Ok(*share);
        }
        if self.total != 0 {
            let rest = minus(stored, self.total)?;
            if rest == converted(value, rate, places)? {
                return Ok(rest);
            }
        }
        Ok(stored)
    }
}

/// Two sums of whole minor units, or the named refusal when they pass what
/// an integer holds: never wrapped, never held at the edge.
pub(crate) fn plus(left: i64, right: i64) -> Result<i64> {
    left.checked_add(right).ok_or_else(too_large)
}

pub(crate) fn minus(left: i64, right: i64) -> Result<i64> {
    left.checked_sub(right).ok_or_else(too_large)
}

/// R½(B·C/F): B's share of what is owed that C settles, half up, in integers:
/// floor((2·B·C + F) / (2·F)). Nothing owed hands B back whole. A share past
/// what an integer holds is refused by name.
pub(crate) fn share(base: i64, settled: i64, owed: i64) -> Result<i64> {
    if owed <= 0 {
        return Ok(base);
    }
    let (base, settled, owed) = (i128::from(base), i128::from(settled), i128::from(owed));
    let half_up = base
        .checked_mul(settled)
        .and_then(|product| product.checked_mul(2))
        .and_then(|twice| twice.checked_add(owed))
        .ok_or_else(too_large)?
        .div_euclid(2 * owed);
    i64::try_from(half_up).map_err(|_| too_large())
}

/// Refunds at the receipt rate share the actual cash the payment brought.
/// Round the cumulative share at each end so splits telescope exactly.
/// Other rates convert independently and never enter this running total.
pub(crate) struct Receipt {
    pub amount: i64,
    pub cash: i64,
    pub rate: Option<Decimal>,
    pub returned_at_rate: i64,
}

impl Receipt {
    pub(crate) fn refund_cash(
        &self,
        back: i64,
        places: u32,
        rate: Option<Decimal>,
        base_places: u32,
    ) -> Result<i64> {
        if rate != self.rate {
            return converted(amount(back, places), rate, base_places);
        }
        let before = self.returned_at_rate;
        minus(
            share(self.cash, plus(before, back)?, self.amount)?,
            share(self.cash, before, self.amount)?,
        )
    }
}

/// Freeze main's two independent conversions on upgrade or restore. Each
/// update is atomic and skips amounts already saved by another writer.
pub(crate) async fn freeze_payments(handle: &Handle) -> Result<()> {
    #[derive(Deserialize, SurrealValue)]
    struct Old {
        id: String,
        amount: Decimal,
        paid_on: String,
        currency: String,
        base: String,
        rate: Option<Decimal>,
    }
    let (open, companies) = company::bound(handle);
    loop {
        let rows: Vec<Old> = handle
            .conn()
            .query(format!(
                "SELECT record::id(id) AS id, amount, paid_on, invoice.currency AS currency,
                    invoice.base_currency AS base, invoice.rate AS rate
             FROM invoice_payment WHERE base_settled = NONE AND {THROUGH_INVOICE}
             ORDER BY paid_on, id LIMIT 256"
            ))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await?
            .take(0)?;
        if rows.is_empty() {
            return Ok(());
        }
        for row in rows {
            let places = crate::invoices::places_of(handle, &row.base).await?;
            let issued = crate::invoices::exchange_rate(&row.currency, &row.base, row.rate);
            let rate = if row.currency.eq_ignore_ascii_case(&row.base) {
                None
            } else {
                xlarge_module_currency::published::rate_on(handle, &row.currency, &row.paid_on)
                    .await?
                    .map(|day| day.rate)
                    .or(issued)
            };
            handle
                .conn()
                .query(
                    "UPDATE type::record('invoice_payment', $id) SET
                    base_settled = $settled, base_cash = $cash, cash_rate = $rate ?? NONE
                 WHERE base_settled = NONE AND amount = $amount;",
                )
                .bind(("id", row.id))
                .bind(("amount", row.amount))
                .bind(("settled", converted(row.amount, issued, places)?))
                .bind(("cash", converted(row.amount, rate, places)?))
                .bind(("rate", rate))
                .await?
                .check()?;
        }
    }
}

/// One invoice as its settling documents stand, read for a document about
/// to be recorded against it.
#[derive(Debug, Clone)]
pub(crate) struct Standing {
    /// The invoice's version this was read at.
    pub version: i64,
    pub credits: Credits,
    pub rate: Option<Decimal>,
    /// The places of the workspace's currency.
    pub base_places: u32,
    pub places: u32,
    /// F, in the invoice's currency.
    pub owed: i64,
    /// B, in the workspace's currency.
    pub base: i64,
    /// C0, in the invoice's currency.
    pub settled: i64,
    /// S0, in the workspace's currency.
    pub taken: i64,
    /// The differences already closed, counted above.
    closed: Vec<Closing>,
    history: Vec<Allocation>,
    movements: Vec<Movement>,
    replayed: Option<i64>,
}

impl Standing {
    /// What a document that settles `more` (in the invoice's minor units)
    /// takes off 120. Signed: below nought when what the others took already
    /// passed this one's share.
    pub(crate) fn takes(&self, more: i64) -> Result<i64> {
        let settled = plus(self.settled, more)?;
        if self.rate.is_none() {
            return Ok(more);
        }
        // Cash rounding was converted on its own. Leave exactly that entry
        // when the goods have all been settled.
        let plug = self.credits.rounding;
        let target = if !plug.is_zero() && settled == minus(self.owed, minor(plug, self.places)?)? {
            minus(self.base, self.convert(plug)?)?
        } else if self.owed <= 0 {
            // Rounding can leave less than the withholding. Value the
            // customer's credit once, even when there is no price to divide by.
            let balance = amount(minus(self.owed, settled)?, self.places);
            minus(self.base, self.convert(balance)?)?
        } else {
            share(self.base, settled, self.owed)?
        };
        minus(target, self.taken)
    }

    /// What a refund of `back` (in the invoice's minor units) puts back on
    /// 120: the same share, moved the other way.
    pub(crate) fn gives_back(&self, back: i64) -> Result<i64> {
        minus(0, self.takes(minus(0, back)?)?)
    }

    /// A debit or cancellation moves what is owed, a void removes a
    /// settlement. In each case, if nothing is open or in credit afterwards,
    /// 120 must be zero. A positive difference debits 120 against a gain.
    /// Record it once with the movement, never infer it at posting time.
    pub(crate) fn closing_fx(
        &self,
        change: i64,
        base_change: i64,
        document: String,
        day: &str,
    ) -> Result<Vec<serde_json::Value>> {
        if self.rate.is_none() {
            return Ok(Vec::new());
        }
        let owed = plus(self.owed, change)?;
        let base = plus(self.base, base_change)?;
        let base = if owed == self.settled {
            base
        } else {
            self.replayed.unwrap_or(self.taken)
        };
        if base == self.taken {
            return Ok(Vec::new());
        }
        Ok(vec![serde_json::json!({
            "document": document,
            "day": day,
            "amount": minus(self.taken, base)?,
        })])
    }

    /// An amount of the invoice's currency at its rate, on its own.
    pub(crate) fn convert(&self, value: Decimal) -> Result<i64> {
        converted(value, self.rate, self.base_places)
    }
}

#[derive(Deserialize, SurrealValue)]
struct InvoiceStored {
    differences: Vec<i64>,
    closings: Vec<Closing>,
    base_owed: Option<i64>,
}

#[derive(Deserialize, SurrealValue)]
struct PaymentStored {
    id: String,
    amount: Decimal,
    base_settled: i64,
}

#[derive(Deserialize, SurrealValue)]
struct RefundStored {
    at: String,
    amount: Decimal,
    base_settled: i64,
}

#[derive(Deserialize, SurrealValue)]
struct ReturnStored {
    base_vat: Option<i64>,
    base_withheld: Option<i64>,
    id: String,
    base_settled: Option<i64>,
}

#[derive(Deserialize, SurrealValue)]
struct ReturnLineStored {
    live: bool,
    at: String,
    allocation_version: Option<i64>,
    kind: String,
    net: Option<Decimal>,
    vat: Option<Decimal>,
    withheld: Option<Decimal>,
    document: String,
    line: String,
    qty: Decimal,
}

/// Cash and debits change the share of 120 taken by the next document.
#[derive(Debug, Clone)]
struct Movement {
    at: String,
    amount: i64,
    debit: Option<i64>,
}

/// One live return line or credit. Lines of a note share a version.
#[derive(Debug, Clone)]
struct Allocation {
    at: String,
    version: Option<i64>,
    line: String,
    qty: Option<Decimal>,
    profile: &'static str,
    recorded: Returned,
    /// Count the document head once, even for a multi-line document.
    posted: Posted,
}

#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Posted {
    taken: i64,
    vat: i64,
    held: i64,
}

/// Amounts taken back by a credit or a live return, in invoice currency.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Returned {
    pub net: Decimal,
    pub vat: Decimal,
    pub withheld: Decimal,
}

impl Returned {
    /// What a whole invoice comes to.
    pub(crate) fn whole(invoice: &Invoice) -> Returned {
        Returned {
            net: invoice.net,
            vat: invoice.vat,
            withheld: invoice.withheld,
        }
    }

    /// What a whole line came to.
    pub(crate) fn of_line(line: &Line) -> Returned {
        Returned {
            net: line.net,
            vat: line.vat,
            withheld: line.withheld,
        }
    }

    pub(crate) fn add(&mut self, other: &Returned) {
        self.net += other.net;
        self.vat += other.vat;
        self.withheld += other.withheld;
    }

    pub(crate) fn less(&self, other: &Returned) -> Returned {
        Returned {
            net: self.net - other.net,
            vat: self.vat - other.vat,
            withheld: self.withheld - other.withheld,
        }
    }

    /// Whether each amount lies between nought and what `all` has of it.
    #[cfg(test)]
    fn part_of(&self, all: &Returned) -> bool {
        let part = |own: Decimal, all: Decimal| {
            own >= all.min(Decimal::ZERO) && own <= all.max(Decimal::ZERO)
        };
        part(self.net, all.net) && part(self.vat, all.vat) && part(self.withheld, all.withheld)
    }

    /// Each amount no further above nought than what `left` still has of it.
    fn at_most(&self, left: &Returned) -> Returned {
        let most = |own: Decimal, left: Decimal| own.min(left.max(Decimal::ZERO));
        Returned {
            net: most(self.net, left.net),
            vat: most(self.vat, left.vat),
            withheld: most(self.withheld, left.withheld),
        }
    }
}

/// What the documents of one line did, the differences closed beside them left
/// out.
#[derive(Debug, Clone, Default)]
struct Documents {
    /// The net and quantity sold. A deduction has neither to take back.
    sold_net: Decimal,
    sold_qty: Decimal,
    /// Net reserved for later typed credits during replay.
    reserved: Decimal,
    took: Returned,
    /// A new price credit can finish an old line only to the last whole cent.
    note_places: Option<u32>,
    /// How much its live returns brought back.
    goods: Decimal,
    /// The same of the returns recorded before schema 43.
    old: Returned,
    old_goods: Decimal,
}

struct Remaining {
    net: Decimal,
    ended: bool,
}

impl Documents {
    /// What a return can take and whether the line can close.
    fn remaining(&self, counted: Option<&Returned>, older: bool) -> Remaining {
        // A void may have restored net beside a partial return.
        let taken = counted.map_or(Decimal::ZERO, |of| of.net);
        let left = self.sold_net
            - if older {
                taken.max(self.took.net)
            } else {
                taken
            };
        // A credit cannot name a fraction of its smallest unit.
        let least = self.note_places.map(|places| Decimal::new(1, places));
        let ended = left <= Decimal::ZERO
            || least.is_some_and(|least| left < least)
            || self.goods >= self.sold_qty;
        Remaining {
            net: left - self.reserved,
            ended: ended && self.reserved.is_zero(),
        }
    }
}

/// Tax already reversed by live returns and price credits. The sale rounded
/// each line in document currency, then converted the invoice totals once.
#[derive(Debug, Clone, Default)]
pub(crate) struct Credits {
    pub lines: BTreeMap<String, Returned>,
    /// What the price credits took, with the differences they closed.
    pub priced: Returned,
    /// Cash rounding still on the invoice, separate from the goods.
    rounding: Decimal,
    pub total: Returned,
    /// Whether any of them was recorded before schema 43.
    pub older: bool,
    documents: BTreeMap<String, Documents>,
    base_vat: i64,
    base_withheld: i64,
}

impl Credits {
    /// Include untouched lines so a document can tell if it ends the sale.
    fn for_lines(lines: &[Line]) -> Self {
        let mut credits = Self::default();
        for line in lines {
            if line.row.line_kind != "down_payment" {
                let did = credits.documents.entry(line.row.id.clone()).or_default();
                did.sold_net = line.net;
                did.sold_qty = line.row.qty;
            }
        }
        credits
    }

    /// A document's amounts on a line, counted with the ones before it.
    pub(crate) fn add(&mut self, line: &str, of: &Returned) {
        self.documents.entry(line.into()).or_default().took.add(of);
        self.close(line, of);
    }

    pub(crate) fn add_credit(&mut self, line: &str, of: &Returned, places: u32) {
        self.add(line, of);
        self.documents.entry(line.into()).or_default().note_places = Some(places);
    }

    /// A difference closed beside a document of a line.
    pub(crate) fn close(&mut self, line: &str, of: &Returned) {
        self.lines.entry(line.into()).or_default().add(of);
        self.total.add(of);
    }

    /// The goods a return brought back of a line. `old` is what it took, when
    /// it was recorded before schema 43.
    pub(crate) fn came_back(&mut self, line: &str, goods: Decimal, old: Option<&Returned>) {
        let line = self.documents.entry(line.into()).or_default();
        line.goods += goods;
        if let Some(took) = old {
            line.old.add(took);
            line.old_goods += goods;
            self.older = true;
        }
    }

    /// The net a line has left. What was closed beside it can have been for
    /// another line, whose return was voided since: that gives this one nothing
    /// back to take again.
    pub(crate) fn net_left(&self, line: &Line) -> Decimal {
        let id = &line.row.id;
        let counted = self.lines.get(id);
        let Some(did) = self.documents.get(id) else {
            return line.net - counted.map_or(Decimal::ZERO, |of| of.net);
        };
        did.remaining(counted, self.older)
            .net
            .min(line.net - did.took.net)
    }

    // Old returns are fixed. They can overlap a price cut. Once the sale
    // ends, no part of that overlap is available to a new note.
    pub(crate) fn unpriced(&self, invoice: &Returned) -> Decimal {
        let open_old = self.older
            && self
                .documents
                .iter()
                .any(|(id, did)| !did.remaining(self.lines.get(id), true).ended);
        invoice.net
            - if open_old {
                self.priced.net
            } else {
                self.total.net
            }
    }

    // A typed credit has first claim on both its line and the invoice.
    fn available(&self, invoice: &Returned) -> Returned {
        let mut left = invoice.less(&self.total);
        for line in self.documents.values() {
            left.net -= line.reserved;
        }
        left
    }

    pub(crate) fn left(&self, invoice: &Returned, line: &Line) -> Returned {
        let prior = self.lines.get(&line.row.id).cloned().unwrap_or_default();
        let left = self.available(invoice);
        // A negative tax remainder is a correction due now.
        Returned {
            net: self.net_left(line).min(left.net).max(Decimal::ZERO),
            vat: (line.vat - prior.vat).min(left.vat - invoice.vat.min(Decimal::ZERO)),
            withheld: (line.withheld - prior.withheld).min(left.withheld),
        }
    }

    fn add_base(&mut self, vat: i64, held: i64) -> Result<()> {
        self.base_vat = plus(self.base_vat, vat)?;
        self.base_withheld = plus(self.base_withheld, held)?;
        Ok(())
    }
}

impl Standing {
    /// Subtract what the earlier documents actually posted, including any
    /// rounding in the base currency. The last part clears both tax accounts.
    pub fn credit_taxes(&self, vat: Decimal, held: Decimal) -> Result<(i64, i64)> {
        Ok((
            minus(
                self.convert(self.credits.total.vat + vat)?,
                self.credits.base_vat,
            )?,
            minus(
                self.convert(self.credits.total.withheld + held)?,
                self.credits.base_withheld,
            )?,
        ))
    }
}

#[derive(Default)]
struct ReturnParts {
    sum: Returned,
    old: Returned,
    unstamped: Option<usize>,
    stamped: Option<usize>,
}

/// The live returns of an invoice, each priced as the part of the lines it
/// reverses, as `collections::get_return` prices them.
async fn returned(
    handle: &Handle,
    invoice: &Invoice,
    except: Option<&str>,
    credits: &mut Credits,
    history: &mut Vec<Allocation>,
    moves: &[Movement],
) -> Result<BTreeMap<String, ReturnParts>> {
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(document) AS document, record::id(line) AS line, qty, net, vat, withheld,
                    document.kind AS kind, document.voided_at = NONE AS live, record::id(id) AS at, allocation_version
             FROM invoice_return_line
             WHERE invoice = type::record('invoice', $id)",
        )
        .bind(("id", invoice.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ReturnLineStored> = response.take(0).map_err(AppError::from)?;
    // Each cash movement, note and return head advanced the version.
    // A void used another version no earlier than its document.
    let mut timeline = Vec::new();
    if rows
        .iter()
        .any(|r| r.live && r.allocation_version.is_some() && !xlarge_platform::ids::is_id(&r.at))
    {
        timeline.extend(moves.iter().map(|m| m.at.clone()));
        timeline.extend(history.iter().map(|n| n.at.clone()));
        timeline.extend(invoice.payments.iter().map(|p| p.id.clone()));
        timeline.extend(invoice.returns.iter().map(|r| r.id.clone()));
        timeline.sort_unstable();
        timeline.dedup();
        timeline.extend(
            invoice
                .payments
                .iter()
                .filter(|p| !p.live)
                .map(|p| p.id.clone()),
        );
        timeline.extend(
            invoice
                .returns
                .iter()
                .filter(|r| !r.live)
                .map(|r| r.id.clone()),
        );
        timeline.sort_unstable();
    }
    let mut out = BTreeMap::<String, ReturnParts>::new();
    for row in &rows {
        if !row.live || Some(row.document.as_str()) == except {
            continue;
        }
        let line = invoice
            .lines
            .iter()
            .find(|line| line.row.id == row.line)
            .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
        let (net, vat, withheld) = crate::collections::returned_part(line, row.qty, places)?;
        let took = Returned {
            net: row.net.unwrap_or(net),
            vat: row.vat.unwrap_or(vat),
            withheld: row.withheld.unwrap_or(withheld),
        };
        credits.add(&row.line, &took);
        credits.came_back(&row.line, row.qty, row.net.is_none().then_some(&took));
        // Random ids predate ordered line ids. Count back from the current
        // version, allowing for each later return line. The head and this
        // lower bound are the only dates we can prove.
        let mut at = row.at.clone();
        if !xlarge_platform::ids::is_id(&at) {
            at = row.document.clone();
            if let Some(version) = row.allocation_version {
                let later = rows
                    .iter()
                    .filter(|r| r.allocation_version > Some(version))
                    .count();
                let slots = invoice
                    .row
                    .version
                    .saturating_sub(version)
                    .saturating_sub(1)
                    .max(0) as usize;
                if let Some(bound) = timeline.iter().rev().nth(slots.saturating_sub(later))
                    && bound > &at
                {
                    at.clone_from(bound);
                }
            }
        }
        let parts = out.entry(row.document.clone()).or_default();
        parts.sum.add(&took);
        if row.allocation_version.is_none() {
            parts.old.add(&took);
            parts.unstamped = Some(history.len());
        } else {
            parts.stamped = Some(history.len());
        }
        history.push(Allocation {
            at,
            posted: Posted::default(),
            version: row.allocation_version,
            line: row.line.clone(),
            qty: Some(row.qty),
            profile: if row.kind == "return_invoice" {
                "return.invoice"
            } else {
                "return.slip"
            },
            recorded: took,
        });
    }
    for ReturnParts { sum, .. } in out.values_mut() {
        sum.net.rescale(places);
        sum.vat.rescale(places);
        sum.withheld.rescale(places);
    }
    Ok(out)
}

/// What a return an older build recorded took off 120: its net, VAT and
/// withholding each converted, the owed part the gross less the withholding.
pub(crate) fn legacy_return(back: &Returned, rate: Option<Decimal>, places: u32) -> Result<i64> {
    minus(
        plus(
            converted(back.net, rate, places)?,
            converted(back.vat, rate, places)?,
        )?,
        converted(back.withheld, rate, places)?,
    )
}

/// The differences closed on an invoice.
pub(crate) async fn closings_of(handle: &Handle, id: &str) -> Result<Vec<Closing>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE reversal_closings ?? [] FROM type::record('invoice', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?;
    let found: Vec<Vec<Closing>> = response.take(0)?;
    Ok(found.into_iter().flatten().collect())
}

/// The invoice as its settling documents stand, leaving out `except`: the
/// payment or return being voided, or a return being recomputed.
pub(crate) async fn standing(
    handle: &Handle,
    invoice: &Invoice,
    except: Option<&str>,
) -> Result<Standing> {
    let row = &invoice.row;
    let places = u32::try_from(row.places).unwrap_or(2);
    let base_places = crate::invoices::places_of(handle, &row.base_currency).await?;
    let local = row.currency.eq_ignore_ascii_case(&row.base_currency);
    let rate = row.rate;
    let prepaid = invoice.gross == invoice.withheld;
    let old = Unallocated::read(handle, &row.id, rate, base_places, prepaid).await?;
    let applied = |id: &str, value, stored| old.applied(id, value, stored, rate, base_places);
    let (open, companies) = company::bound(handle);
    let mut invoice_response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT base_owed, settlement_fx.amount ?? [] AS differences,
                    reversal_closings ?? [] AS closings
             FROM type::record('invoice', $id) WHERE {READ_IN}"
        ))
        .bind(("id", row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await?;
    let stored: Option<InvoiceStored> = invoice_response.take(0)?;
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, amount, base_settled FROM invoice_payment
                 WHERE invoice = type::record('invoice', $id) AND voided_at = NONE AND {THROUGH_INVOICE};
             SELECT record::id(id) AS id, base_settled, base_vat, base_withheld FROM invoice_return
                 WHERE invoice = type::record('invoice', $id) AND voided_at = NONE AND {THROUGH_INVOICE};
             SELECT record::id(id) AS at, amount, base_settled FROM invoice_refund
                 WHERE invoice = type::record('invoice', $id) AND {THROUGH_INVOICE};",
        ))
        .bind(("id", row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let payments: Vec<PaymentStored> = response.take(0).map_err(AppError::from)?;
    let returns: Vec<ReturnStored> = response.take(1).map_err(AppError::from)?;
    let refunds: Vec<RefundStored> = response.take(2).map_err(AppError::from)?;

    // B and F: the invoice, its cash-rounding plug, its debit notes.
    let mut base = match stored.as_ref().and_then(|found| found.base_owed) {
        Some(owed) => owed,
        None => minus(
            plus(
                converted(invoice.net, rate, base_places)?,
                converted(invoice.vat, rate, base_places)?,
            )?,
            converted(invoice.withheld, rate, base_places)?,
        )?,
    };
    if row.kind == "sale" && !row.rounding.is_zero() {
        let plug = converted(row.rounding.abs(), rate, base_places)?;
        base = if row.rounding.is_sign_positive() {
            plus(base, plug)?
        } else {
            minus(base, plug)?
        };
    }
    let mut owed = minor(invoice.gross - invoice.withheld, places)?;
    let (mut settled, mut taken) = (0i64, 0i64);
    let mut credits = Credits::for_lines(&invoice.lines);
    credits.rounding = row.rounding;
    let mut history = Vec::new();
    let mut movements = Vec::new();
    for note in crate::notes::of_invoice(handle, &row.id, places, &invoice.lines).await? {
        let payable = minor(note.net + note.vat - note.withheld, places)?;
        let stored = if local {
            Some(payable)
        } else if note.direction == "debit" {
            note.base_gross
                .map(|gross| minus(gross, note.base_withheld.unwrap_or_default()))
                .transpose()?
        } else {
            note.base_settled
                .map(|stored| applied(&note.id, note.net + note.vat - note.withheld, stored))
                .transpose()?
        };
        let lira = match stored {
            Some(stored) => stored,
            None => plus(
                converted(note.net, rate, base_places)?,
                converted(note.vat, rate, base_places)?,
            )?,
        };
        if note.direction == "debit" {
            movements.push(Movement {
                at: note.id,
                amount: payable,
                debit: Some(lira),
            });
            owed = plus(owed, payable)?;
            base = plus(base, lira)?;
        } else {
            credits.priced.add(&Returned {
                net: note.net,
                vat: note.vat,
                withheld: note.withheld,
            });
            let vat = match note.base_vat {
                Some(stored) => stored,
                None => converted(note.vat, rate, base_places)?,
            };
            credits.add_base(vat, note.base_withheld.unwrap_or_default())?;
            credits.older |= note.older;
            let mut posted = Posted {
                taken: lira,
                vat,
                held: note.base_withheld.unwrap_or_default(),
            };
            for (line, amounts) in note.lines {
                if note.older {
                    credits.add(&line, &amounts);
                } else {
                    let at = crate::invoices::file_places(places, &row.base_currency);
                    credits.add_credit(&line, &amounts, at);
                }
                history.push(Allocation {
                    at: note.id.clone(),
                    posted: std::mem::take(&mut posted),
                    version: note.version,
                    line,
                    qty: None,
                    profile: if row.customer_country == "TR" {
                        "credit.price"
                    } else {
                        "credit.price.abroad"
                    },
                    recorded: amounts,
                });
            }
            settled = plus(settled, payable)?;
            taken = plus(taken, lira)?;
        }
    }
    let mut closed = Vec::new();
    if let Some(stored) = stored {
        if !local {
            for difference in stored.differences {
                taken = minus(taken, difference)?;
            }
        }
        closed = stored.closings;
        if local {
            for closing in &mut closed {
                closing.base_settled = closing.payable()?;
            }
        }
    }
    for closing in &closed {
        let of = closing.amounts(places);
        if closing.is_rounding() {
            credits.rounding -= of.net;
        } else {
            if closing.document.starts_with("note:") {
                credits.priced.add(&of);
            }
            credits.close(&closing.line, &of);
        }
        credits.add_base(closing.base_vat, closing.base_withheld)?;
        settled = plus(settled, closing.payable()?)?;
        taken = plus(taken, closing.base_settled)?;
    }
    for payment in payments {
        if except == Some(payment.id.as_str()) {
            continue;
        }
        let amount = minor(payment.amount, places)?;
        let posted = applied(&payment.id, payment.amount, payment.base_settled)?;
        movements.push(Movement {
            at: payment.id,
            amount,
            debit: None,
        });
        settled = plus(settled, amount)?;
        taken = plus(taken, posted)?;
    }
    // A payment with a refund is never voided, so each of these is of one
    // counted above.
    for refund in refunds {
        let amount = minor(refund.amount, places)?;
        movements.push(Movement {
            at: refund.at,
            amount: minus(0, amount)?,
            debit: None,
        });
        settled = minus(settled, amount)?;
        taken = minus(taken, if local { amount } else { refund.base_settled })?;
    }
    let backs = returned(
        handle,
        invoice,
        except,
        &mut credits,
        &mut history,
        &movements,
    )
    .await?;
    for back in returns {
        if except == Some(back.id.as_str()) {
            continue;
        }
        let Some(ReturnParts {
            sum,
            old,
            unstamped,
            stamped,
        }) = backs.get(&back.id)
        else {
            // A return with no line yet settles nothing.
            continue;
        };
        let (vat, held) = match (back.base_vat, back.base_withheld) {
            (Some(vat), Some(held)) => (vat, held),
            _ => (
                converted(sum.vat, rate, base_places)?,
                converted(sum.withheld, rate, base_places)?,
            ),
        };
        credits.add_base(vat, held)?;
        settled = plus(settled, minor(sum.net + sum.vat - sum.withheld, places)?)?;
        let posted = match back.base_settled {
            Some(stored) => applied(&back.id, sum.net + sum.vat - sum.withheld, stored)?,
            None => legacy_return(sum, rate, base_places)?,
        };
        // A return can straddle an upgrade. Its one head includes both
        // parts. Freeze the old part and replay only the rest.
        let mut head = Posted {
            taken: posted,
            vat,
            held,
        };
        if let Some(first) = unstamped {
            let frozen = if stamped.is_some() {
                Posted {
                    taken: legacy_return(old, rate, base_places)?,
                    vat: converted(old.vat, rate, base_places)?,
                    held: converted(old.withheld, rate, base_places)?,
                }
            } else {
                head
            };
            history[*first].posted = frozen;
            head.subtract(frozen)?;
        }
        if let Some(last) = stamped {
            history[*last].posted = head;
        }
        taken = plus(taken, posted)?;
    }
    Ok(Standing {
        credits,
        version: row.version,
        rate,
        base_places,
        places,
        owed,
        base,
        settled,
        taken,
        closed,
        history,
        movements,
        replayed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_a_kurus_rounds_up_and_the_last_part_takes_the_rest() -> Result<()> {
        // 10.00 dollars at 41.50: B = 41500 kurus, F = 1000 cents.
        assert_eq!(share(41500, 333, 1000)?, 13820);
        assert_eq!(share(41500, 1000, 1000)? - 13820, 27680);
        // 0.04 dollars at 0.5: B = 2, paid a cent at a time.
        let mut taken = Vec::new();
        for c in 1..=4 {
            taken.push(share(2, c, 4)? - share(2, c - 1, 4)?);
        }
        assert_eq!(taken, vec![1, 0, 1, 0]);
        assert_eq!(share(7, 0, 0)?, 7);
        Ok(())
    }

    #[test]
    fn a_share_or_a_sum_past_an_integer_is_refused_by_name() {
        let refused = |found: Result<i64>| found.map_err(|err| err.code);
        assert_eq!(
            refused(share(i64::MAX, i64::MAX, 1)),
            Err("invoice.amount_too_large".to_string())
        );
        assert_eq!(
            refused(plus(i64::MAX, 1)),
            Err("invoice.amount_too_large".to_string())
        );
        assert_eq!(
            refused(minus(i64::MIN, 1)),
            Err("invoice.amount_too_large".to_string())
        );
    }

    #[test]
    fn a_conversion_is_half_up_at_the_workspace_s_places() -> Result<()> {
        let rate = Some(Decimal::new(415, 1));
        assert_eq!(converted(Decimal::new(167, 2), rate, 2)?, 6931);
        assert_eq!(converted(Decimal::new(1000, 2), rate, 2)?, 41500);
        assert_eq!(converted(Decimal::new(1000, 2), None, 2)?, 1000);
        assert_eq!(amount(27680, 2), Decimal::new(27680, 2));
        Ok(())
    }
}

#[cfg(test)]
mod every_order;
#[cfg(test)]
mod parts;
#[cfg(test)]
mod sequences;
