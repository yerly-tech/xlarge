//! What happens after an invoice is issued (spec 026).
//!
//! Money received against it — a payment, in its currency, never more than is
//! still open — and goods a customer returned against it, with the document
//! that carries the return: the customer's own return invoice, or the
//! workspace's expense voucher or return form (the company,
//! 2026-10-02). Neither is changed or deleted; a mistake is voided with a
//! reason, and money given back is a refund of the payment, a row of its own.
//! What is open, partly paid or paid is worked out every time, never stored (docs/invariants.md 373, 375), and never below nought: a return past
//! what is open is the customer's credit, shown apart (the company,
//! 2026-10-03). The receivables, the aging and a salesperson's invoiced month
//! are read from the same arithmetic.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

pub use crate::meet::meet_for_test;

use crate::model::{Line, Payment, ReturnRow};

const PAYMENT_FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, \
     $header.number AS invoice_number, $header.currency AS currency, paid_on, amount, \
     refunded, held, \
     IF voided_at != NONE THEN 'voided' ELSE IF refunded = 0dec THEN 'recorded' \
        ELSE IF held > 0dec THEN 'partly_refunded' ELSE 'refunded' END AS state, \
     method, reference, fn::named(created_by) AS recorded_by, \
     IF voided_at = NONE THEN NONE ELSE <string> voided_at END AS voided_at, \
     fn::named(voided_by) AS voided_by, void_reason, version, \
     voided_at = NONE AS live, voided_at = NONE AND refunded = 0dec AS voidable";

const RETURN_FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, \
     invoice.number AS invoice_number, invoice.customer_name AS customer_name, \
     invoice.currency AS currency, kind AS document_kind, number AS document_number, \
     document_on, note, fn::named(created_by) AS recorded_by, \
     IF voided_at = NONE THEN NONE ELSE <string> voided_at END AS voided_at, \
     fn::named(voided_by) AS voided_by, void_reason, version, \
     voided_at = NONE AS live";

/// A child row is kept with its invoice. The child has no company of its own.
/// The same predicate `posting` uses: a request that cannot see the invoice
/// cannot see, or void, what hangs off it (spec 189).
pub(crate) const THROUGH_INVOICE: &str = "($xl_open = true OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)";

/// The part of an amount an invoice line came to that `qty` of its quantity
/// is: the amount times the share, half up at the invoice's places. The share
/// is divided first, so the product never passes the amount. The database's
/// `owed` and `total` take a returned part the same way, in the same order.
pub(crate) fn part_of(amount: Decimal, qty: Decimal, of: Decimal, places: u32) -> Result<Decimal> {
    let share = qty
        .checked_div(of)
        .ok_or_else(|| AppError::new("invoice.amount_too_large").on_field("qty"))?;
    let part = amount
        .checked_mul(share)
        .ok_or_else(|| AppError::new("invoice.amount_too_large").on_field("qty"))?;
    let mut part = Rounding::HalfUp.apply(part, places);
    part.rescale(places);
    Ok(part)
}

/// What `qty` of an invoice line comes back as: that part of the line's net,
/// VAT and withholding, as the invoice itself worked them out (its tax
/// policy, the rate's formula, the loyalty discount). The whole quantity is
/// the whole line.
pub(crate) fn returned_part(
    line: &Line,
    qty: Decimal,
    places: u32,
) -> Result<(Decimal, Decimal, Decimal)> {
    Ok((
        part_of(line.net, qty, line.row.qty, places)?,
        part_of(line.vat, qty, line.row.qty, places)?,
        part_of(line.withheld, qty, line.row.qty, places)?,
    ))
}

/// A line's gross at a quantity: its net at the invoice's places, half up, and
/// the VAT on that net. Only for an issued line that kept nothing, written by
/// an older build before its upgrade's backfill ran.
fn gross_of(
    qty: Decimal,
    price: Decimal,
    discount: Decimal,
    rate: Decimal,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    crate::tax_engine::kdv_line(qty, price, discount, rate, places)
}

fn day(text: &str, field: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("invoice.not_a_day").on_field(field))
}

/// What was paid and returned against one invoice, and the rows that say so.
pub(crate) struct Settled {
    /// What the live payments still hold: what came in less what was refunded.
    pub paid: Decimal,
    /// The gross of what came back.
    pub returned: Decimal,
    /// The withholding on that returned quantity, so the credit is the gross
    /// less this: the customer never paid the withheld VAT.
    pub returned_withheld: Decimal,
    pub payments: Vec<Payment>,
    pub returns: Vec<ReturnRow>,
    /// Price credit notes, net of withholding, and what was closed beside the
    /// documents that ended a line.
    pub credited: Decimal,
    /// Price debit notes, net of withholding. They raise what is owed.
    pub debited: Decimal,
}

/// What was paid against an invoice, and what came back priced as part of
/// the line it reverses: `lines` are the invoice's own, as `invoices::get`
/// worked them out.
pub(crate) async fn settled(
    handle: &Handle,
    header: &crate::model::InvoiceRow,
    places: u32,
    lines: &[Line],
) -> Result<Settled> {
    #[derive(Deserialize, SurrealValue)]
    struct Back {
        net: Option<Decimal>,
        vat: Option<Decimal>,
        withheld: Option<Decimal>,
        line: String,
        qty: Decimal,
    }
    // The header is already visible. Following each payment's invoice
    // link would work out all its totals again for the number and currency.
    let invoice = header.id.as_str();
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PAYMENT_FIELDS} FROM invoice_payment
                 WHERE invoice = type::record('invoice', $id) ORDER BY created_at;
             SELECT {RETURN_FIELDS} FROM invoice_return
                 WHERE invoice = type::record('invoice', $id) ORDER BY created_at;
             SELECT record::id(line) AS line, qty, net, vat, withheld FROM invoice_return_line
                 WHERE invoice = type::record('invoice', $id) AND document.voided_at = NONE;"
        ))
        .bind(("id", invoice.to_string()))
        .bind((
            "header",
            serde_json::json!({"number":header.number, "currency":header.currency}),
        ))
        .await
        .map_err(AppError::from)?;
    let payments: Vec<Payment> = response.take(0).map_err(AppError::from)?;
    let returns: Vec<ReturnRow> = response.take(1).map_err(AppError::from)?;
    let back: Vec<Back> = response.take(2).map_err(AppError::from)?;
    let (mut credited, mut debited) = (Decimal::ZERO, Decimal::ZERO);
    let notes = crate::notes::of_invoice(handle, invoice, places, lines).await?;
    if !notes.is_empty() || !back.is_empty() {
        for closing in crate::allocation::closings_of(handle, invoice).await? {
            credited += crate::allocation::amount(closing.payable()?, places);
        }
    }
    for note in notes {
        let payable = note.net + note.vat - note.withheld;
        if note.direction == "debit" {
            debited += payable;
        } else {
            credited += payable;
        }
    }
    let paid = payments
        .iter()
        .filter(|payment| payment.live)
        .map(|payment| payment.held)
        .sum();
    let mut returned = Decimal::ZERO;
    let mut returned_withheld = Decimal::ZERO;
    for came in back {
        let line = lines
            .iter()
            .find(|line| line.row.id == came.line)
            .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
        let (net, vat, held) = returned_part(line, came.qty, places)?;
        returned += came.net.unwrap_or(net) + came.vat.unwrap_or(vat);
        returned_withheld += came.withheld.unwrap_or(held);
    }
    Ok(Settled {
        paid,
        returned,
        returned_withheld,
        payments,
        returns,
        credited,
        debited,
    })
}

/// What an invoice's gross, payments and returns come to.
pub(crate) struct Owed {
    pub paid: Decimal,
    pub returned: Decimal,
    pub open: Decimal,
    pub credit: Decimal,
    pub state: &'static str,
}

impl Owed {
    pub fn of(gross: Decimal, paid: Decimal, returned: Decimal, places: u32) -> Self {
        let left = gross - paid - returned;
        let mut open = left.max(Decimal::ZERO);
        let mut credit = (-left).max(Decimal::ZERO);
        let (mut paid, mut returned) = (paid, returned);
        for amount in [&mut open, &mut credit, &mut paid, &mut returned] {
            amount.rescale(places);
        }
        let state = if open.is_zero() {
            "paid"
        } else if (paid + returned).is_zero() {
            "open"
        } else {
            "partly_paid"
        };
        Owed {
            paid,
            returned,
            open,
            credit,
            state,
        }
    }
}

// ─────────────────────────── the alerts ───────────────────────────

/// Whose invoice it is: that company's people of the rule's role are told.
const COMPANY: &str = "record::id(company ?? type::record('company', 'the')) AS company_id, ";

/// The overdue alert and its escalation, declared: written where a workspace
/// does not have them, left as they are where it does — a manager changes
/// the thirty days, or turns either off, on the alerts screen.
pub async fn alert_rules(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_company_rule};
    ensure_company_rule(
        handle,
        NewRule {
            key: "invoice.overdue".into(),
            name: "Invoice overdue".into(),
            query: "SELECT record::id(id) AS id, \
                    record::id(company ?? type::record('company', 'the')) AS company_id, \
                    number, customer_name AS customer, \
                    due_on AS dueOn FROM invoice \
                    WHERE state = 'issued' AND kind != 'return' AND due_on < $today AND owed > 0dec"
                .into(),
            code: "invoice.alert.overdue".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:invoice.receivables".into()),
        },
        COMPANY,
    )
    .await?;
    ensure_company_rule(
        handle,
        NewRule {
            key: "invoice.overdue_escalated".into(),
            name: "Invoice thirty days overdue".into(),
            query: "SELECT record::id(id) AS id, \
                    record::id(company ?? type::record('company', 'the')) AS company_id, \
                    number, customer_name AS customer, \
                    due_on AS dueOn FROM invoice \
                    WHERE state = 'issued' AND kind != 'return' \
                    AND due_on < time::format(<datetime> ($today + 'T00:00:00Z') - 30d, '%Y-%m-%d') \
                    AND owed > 0dec"
                .into(),
            code: "invoice.alert.overdue_escalated".into(),
            level: Some(Level::Danger),
            role: Some(Role::Owner),
            link: Some("screen:invoice.receivables".into()),
        },
        COMPANY,
    )
    .await?;
    // A draft the daily job left: nobody was there to see the refusal.
    ensure_company_rule(
        handle,
        NewRule {
            key: "invoice.post_refused".into(),
            name: "Invoice not issued on its day".into(),
            query: "SELECT record::id(id) AS id, \
                    record::id(company ?? type::record('company', 'the')) AS company_id, \
                    customer_name AS customer, \
                    post_on AS postOn FROM invoice \
                    WHERE state = 'draft' AND post_refused != NONE"
                .into(),
            code: "invoice.alert.post_refused".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:invoice.invoice".into()),
        },
        COMPANY,
    )
    .await?;
    Ok(())
}

pub(crate) fn receivable(invoice: &crate::model::Invoice) -> Result<()> {
    if !invoice.issued {
        return Err(AppError::new("invoice.not_issued").on_field("id"));
    }
    if invoice.row.kind == "return" {
        return Err(AppError::new("invoice.return_is_not_a_receivable").on_field("id"));
    }
    Ok(())
}

mod book;
mod month;
mod payments;
mod returns;

pub use book::RECEIVABLES_SEARCH;
pub use book::receivables::{aging, credits, receivables, receivables_page};
pub use month::invoiced_month;
pub(crate) use payments::{
    PAYMENT_RECORDED, PAYMENT_VOIDED, REFUND_RECORDED, checked_payment, payment_write,
    refund_write, void_write,
};
pub use payments::{payment, record_payment, void_payment};
pub(crate) use returns::return_taxes;
pub use returns::{add_return_line, get_return, return_sheet, start_return, void_return};
