//! What happens after an invoice is issued (spec 026).
//!
//! Money received against it — a payment, in its currency, never more than is
//! still open — and goods a customer returned against it, with the document
//! that carries the return: the customer's own return invoice, or the
//! workspace's expense voucher or return form (the company,
//! 2026-10-02). Neither is changed or deleted; a mistake is voided with a
//! reason. What is open, partly paid or paid is worked out every time, never
//! stored (docs/invariants.md 373, 375), and never below nought: a return past
//! what is open is the customer's credit, shown apart (the company,
//! 2026-10-03). The receivables, the aging and a salesperson's invoiced month
//! are read from the same arithmetic.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;
use xlarge_platform::page::{Listing, Page};
use xlarge_platform::{ids, series};

pub use crate::meet::meet_for_test;

use crate::invoices::tidy;
use crate::model::{
    AgingRow, Credit, Invoiced, InvoicedMonth, Line, NewPayment, NewReturn, NewReturnLine, Payment,
    Receivable, ReceivableFilter, Return, ReturnLine, ReturnLineRow, ReturnRow, Returnable,
    Voiding,
};

const PAYMENT_FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, \
     invoice.number AS invoice_number, invoice.currency AS currency, paid_on, amount, method, \
     reference, created_by.email AS recorded_by, \
     IF voided_at = NONE THEN NONE ELSE <string> voided_at END AS voided_at, \
     IF voided_by = NONE THEN NONE ELSE voided_by.email END AS voided_by, void_reason, version, \
     voided_at = NONE AS live";

const RETURN_FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, \
     invoice.number AS invoice_number, invoice.customer_name AS customer_name, \
     invoice.currency AS currency, kind AS document_kind, number AS document_number, \
     document_on, note, created_by.email AS recorded_by, \
     IF voided_at = NONE THEN NONE ELSE <string> voided_at END AS voided_at, \
     IF voided_by = NONE THEN NONE ELSE voided_by.email END AS voided_by, void_reason, version, \
     voided_at = NONE AS live";

const RETURN_LINE_FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, \
     line.position AS position, line.description AS description, qty, line.unit AS unit, \
     line.unit_price AS unit_price, line.discount AS discount, line.vat_code AS vat_code, \
     line.vat_rate AS vat_rate";

const METHODS: [&str; 5] = ["cash", "transfer", "card", "cheque", "other"];

/// A child row is kept with its invoice. The child has no company of its own.
/// The same predicate `posting` uses: a request that cannot see the invoice
/// cannot see, or void, what hangs off it (spec 189).
const THROUGH_INVOICE: &str = "($xl_open = true OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)";

/// The series each of the workspace's own return documents is numbered from.
fn series_of(kind: &str) -> Option<(&'static str, &'static str)> {
    match kind {
        "expense_voucher" => Some(("invoice.expense_voucher", "GP-")),
        "return_form" => Some(("invoice.return_form", "IAF-")),
        _ => None,
    }
}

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
    pub paid: Decimal,
    /// The gross of what came back.
    pub returned: Decimal,
    /// The withholding on that returned quantity, so the credit is the gross
    /// less this: the customer never paid the withheld VAT.
    pub returned_withheld: Decimal,
    pub payments: Vec<Payment>,
    pub returns: Vec<ReturnRow>,
    /// Price credit notes, net of withholding.
    pub credited: Decimal,
    /// Price debit notes, net of withholding. They raise what is owed.
    pub debited: Decimal,
}

/// What was paid against an invoice, and what came back priced as part of
/// the line it reverses: `lines` are the invoice's own, as `invoices::get`
/// worked them out.
pub(crate) async fn settled(
    handle: &Handle,
    invoice: &str,
    places: u32,
    lines: &[Line],
) -> Result<Settled> {
    #[derive(Deserialize, SurrealValue)]
    struct Back {
        line: String,
        qty: Decimal,
    }
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PAYMENT_FIELDS} FROM invoice_payment
                 WHERE invoice = type::record('invoice', $id) ORDER BY created_at;
             SELECT {RETURN_FIELDS} FROM invoice_return
                 WHERE invoice = type::record('invoice', $id) ORDER BY created_at;
             SELECT record::id(line) AS line, qty FROM invoice_return_line
                 WHERE invoice = type::record('invoice', $id) AND document.voided_at = NONE;"
        ))
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let payments: Vec<Payment> = response.take(0).map_err(AppError::from)?;
    let returns: Vec<ReturnRow> = response.take(1).map_err(AppError::from)?;
    let back: Vec<Back> = response.take(2).map_err(AppError::from)?;
    let (mut credited, mut debited) = (Decimal::ZERO, Decimal::ZERO);
    for note in crate::notes::of_invoice(handle, invoice, places, lines).await? {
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
        .map(|payment| payment.amount)
        .sum();
    let mut returned = Decimal::ZERO;
    let mut returned_withheld = Decimal::ZERO;
    for came in back {
        let line = lines
            .iter()
            .find(|line| line.row.id == came.line)
            .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
        let (net, vat, held) = returned_part(line, came.qty, places)?;
        returned += net + vat;
        returned_withheld += held;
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

// ─────────────────────────── payments ───────────────────────────

pub async fn payment(handle: &Handle, id: &str) -> Result<Payment> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PAYMENT_FIELDS} FROM type::record('invoice_payment', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Payment> = response.take(0).map_err(AppError::from)?;
    let found =
        found.ok_or_else(|| AppError::not_found("invoice.no_such_payment").on_field("id"))?;
    // The editor connection can see every company. The invoice read is the
    // wall: a payment whose invoice this request cannot see is not here.
    crate::invoices::get(handle, &found.invoice).await?;
    Ok(found)
}

/// Money received against an issued invoice, never more than is open.
/// What it takes off the receivable is worked out against the invoice as it
/// stands; another document recorded meanwhile moves the invoice, and the
/// payment is worked out again, a few times at most.
pub async fn record_payment(ctx: &Ctx, input: NewPayment) -> Result<Payment> {
    let handle = ctx.handle();
    let mut tries = 0;
    loop {
        tries += 1;
        let write = payment_write(ctx, input.clone()).await?;
        match handle
            .guarded(PAYMENT_RECORDED)
            .bind("invoice_payment", write.values)
            .run()
            .await
        {
            Ok(_) => return payment(handle, &write.id).await,
            Err(err) if err.code == "invoice.stale" && tries < 3 => continue,
            Err(err) => return Err(err),
        }
    }
}

/// A payment checked and written down, not yet run: its id, and the values
/// `PAYMENT_RECORDED` reads as `$invoice_payment`. `record_payment` runs it
/// alone; a module whose own write must land with it runs it inside its own
/// transaction (spec 071).
pub(crate) struct PaymentWrite {
    pub id: String,
    pub values: serde_json::Value,
}

/// The payment, and the invoice's version moved with it, so two payments at
/// once meet on one row and the second is asked again against what the first
/// left open: the database's `invoice_payment_within_what_is_open` refuses it
/// then. The version moves only from the one the payment's share of the
/// receivable was worked out at (`seen`): a document recorded in between
/// refuses this one as stale, so two never take the same kurus. The version
/// is moved ahead of the row, so a payment worked out against an invoice
/// that moved is refused as stale, and worked out again, before the cap is
/// asked of what it read.
pub(crate) const PAYMENT_RECORDED: &str =
    "LET $moved = (UPDATE type::record('invoice', $invoice_payment.invoice) SET version = version + 1
         WHERE version = $invoice_payment.seen RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"invoice.stale\",\"field\":\"version\"}' };
     CREATE type::record('invoice_payment', $invoice_payment.id) SET
         invoice = type::record('invoice', $invoice_payment.invoice),
         paid_on = $invoice_payment.paid_on,
         amount = type::decimal($invoice_payment.amount), method = $invoice_payment.method,
         reference = $invoice_payment.reference ?? NONE,
         base_settled = $invoice_payment.base_settled,
         base_cash = $invoice_payment.base_cash,
         cash_rate = IF ($invoice_payment.cash_rate ?? NONE) = NONE THEN NONE
             ELSE type::decimal($invoice_payment.cash_rate) END,
         created_by = type::record('app_user', $invoice_payment.by);";

pub(crate) async fn payment_write(ctx: &Ctx, input: NewPayment) -> Result<PaymentWrite> {
    let handle = ctx.handle();
    let invoice = crate::invoices::get(handle, &input.id).await?;
    if !invoice.issued {
        return Err(AppError::new("invoice.not_issued").on_field("id"));
    }
    if invoice.row.kind == "return" {
        return Err(AppError::new("invoice.return_is_not_a_receivable").on_field("id"));
    }
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    if input.amount <= Decimal::ZERO {
        return Err(AppError::new("invoice.amount_must_be_positive").on_field("amount"));
    }
    if input.amount.scale() > places && input.amount.normalize().scale() > places {
        return Err(AppError::new("invoice.amount_places")
            .with("places", places.to_string())
            .on_field("amount"));
    }
    if input.amount > invoice.open {
        return Err(AppError::new("invoice.pays_more_than_open")
            .with("open", invoice.open.to_string())
            .with("currency", &invoice.row.currency)
            .on_field("amount"));
    }
    let method = input.method.trim().to_ascii_lowercase();
    if !METHODS.contains(&method.as_str()) {
        return Err(AppError::new("invoice.no_such_method").on_field("method"));
    }
    let paid_on = day(&input.paid_on, "paidOn")?;
    if paid_on > ctx.today().to_string() {
        return Err(AppError::new("invoice.paid_in_the_future").on_field("paidOn"));
    }
    // The lira this payment takes off the receivable, its share of what the
    // invoice put there (the receivables spec, section 3), and the lira that
    // arrived: that share and the difference the rate of the payment day
    // (the latest one typed on or before it) makes on the amount against the
    // invoice's rate, so equal rates bring exactly what 120 gives up. No rate
    // at all is refused by name: the invoice's rate in its place would hide
    // the difference.
    let standing = crate::allocation::standing(handle, &invoice, None).await?;
    let settled = standing.takes(crate::allocation::minor(input.amount, places)?)?;
    let cash_rate = if invoice
        .row
        .currency
        .eq_ignore_ascii_case(&invoice.row.base_currency)
    {
        None
    } else {
        let found =
            xlarge_module_currency::published::rate_on(handle, &invoice.row.currency, &paid_on)
                .await?
                .ok_or_else(|| {
                    AppError::new("invoice.no_rate_for_the_day")
                        .with("currency", &invoice.row.currency)
                        .with("day", &paid_on)
                        .on_field("paidOn")
                })?;
        Some(found.rate)
    };
    let difference = match (cash_rate, invoice.row.rate) {
        (Some(paid_at), Some(issued_at)) => crate::allocation::converted(
            input.amount,
            Some(paid_at - issued_at),
            standing.base_places,
        )?,
        _ => 0,
    };
    let cash = crate::allocation::plus(settled, difference)?;
    let id = ids::new_id();
    Ok(PaymentWrite {
        values: serde_json::json!({
            "id": id,
            "invoice": invoice.row.id,
            "paid_on": paid_on,
            "amount": input.amount.normalize().to_string(),
            "method": method,
            "reference": tidy(input.reference),
            "base_settled": settled,
            "base_cash": cash,
            "cash_rate": cash_rate.map(|rate| rate.normalize().to_string()),
            "seen": standing.version,
            "by": ctx.principal().user,
        }),
        id,
    })
}

/// A payment that was a mistake stops counting; the row stays, with who voided
/// it, when and why.
pub async fn void_payment(ctx: &Ctx, input: Voiding) -> Result<Payment> {
    let handle = ctx.handle();
    let values = void_write(ctx, input).await?;
    let id = values["id"].as_str().unwrap_or_default().to_string();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(PAYMENT_VOIDED)
        .bind("voided_payment", values)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    payment(handle, &id).await
}

/// The payment voided and its invoice's version moved, read as
/// `$voided_payment`; the database refuses a payment voided twice
/// (`invoice_payment_is_only_voided`).
pub(crate) const PAYMENT_VOIDED: &str =
    "LET $voided = (UPDATE type::record('invoice_payment', $voided_payment.id) SET
         voided_at = time::now(),
         voided_by = type::record('app_user', $voided_payment.by),
         void_reason = $voided_payment.reason, version = version + 1
         WHERE ($xl_open = true OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)
         RETURN VALUE id);
     IF array::len($voided) = 0 { THROW '{\"code\":\"invoice.no_such_payment\",\"field\":\"id\"}' };
     UPDATE type::record('invoice', $voided_payment.invoice) SET version = version + 1
         WHERE ($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies);";

/// A voiding checked and written down, not yet run: the values
/// `PAYMENT_VOIDED` reads (spec 071).
pub(crate) async fn void_write(ctx: &Ctx, input: Voiding) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let found = payment(handle, &input.id).await?;
    if found.version != input.version {
        return Err(AppError::conflict("invoice.stale").on_field("version"));
    }
    if !found.live {
        return Err(AppError::new("invoice.already_voided").on_field("voidReason"));
    }
    let reason = tidy(input.void_reason)
        .ok_or_else(|| AppError::new("invoice.void_needs_a_reason").on_field("voidReason"))?;
    Ok(serde_json::json!({
        "id": found.id,
        "invoice": found.invoice,
        "by": ctx.principal().user,
        "reason": reason,
    }))
}

/// A payment reduced by a part of what was given back: the money the invoice
/// still holds. The row stays; only its amount and version move. A full
/// refund voids it instead, as a mistake does (spec 185). The lira stored
/// when it was recorded no longer say what it holds, so they go, and the
/// payment is posted as a payment recorded before they were stored.
pub(crate) const PAYMENT_REFUNDED: &str =
    "LET $refunded = (UPDATE type::record('invoice_payment', $refunded_payment.id) SET
         amount = amount - type::decimal($refunded_payment.amount), version = version + 1,
         base_settled = NONE, base_cash = NONE, cash_rate = NONE
         WHERE ($xl_open = true OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)
           AND voided_at = NONE AND amount >= type::decimal($refunded_payment.amount)
         RETURN VALUE id);
     IF array::len($refunded) = 0 { THROW '{\"code\":\"invoice.no_such_payment\",\"field\":\"id\"}' };
     UPDATE type::record('invoice', $refunded_payment.invoice) SET version = version + 1
         WHERE ($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies);";

/// A part refund checked and written down, not yet run: the values
/// `PAYMENT_REFUNDED` reads. The amount is what the invoice still keeps.
pub(crate) async fn refund_write(
    ctx: &Ctx,
    id: &str,
    amount: Decimal,
) -> Result<serde_json::Value> {
    let found = payment(ctx.handle(), id).await?;
    if !found.live {
        return Err(AppError::new("invoice.already_voided").on_field("voidReason"));
    }
    if amount <= Decimal::ZERO || amount > found.amount {
        return Err(AppError::new("invoice.refund_more_than_payment").on_field("amount"));
    }
    Ok(serde_json::json!({
        "id": found.id,
        "invoice": found.invoice,
        "amount": amount.normalize().to_string(),
    }))
}

// ─────────────────────────── returns ───────────────────────────

async fn return_row(handle: &Handle, id: &str) -> Result<ReturnRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {RETURN_FIELDS} FROM type::record('invoice_return', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ReturnRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("invoice.no_such_return").on_field("id"))
}

/// A return, its lines and what they come to, and the invoice's lines with
/// how much of each may still come back.
pub async fn get_return(handle: &Handle, id: &str) -> Result<Return> {
    #[derive(Deserialize, SurrealValue)]
    struct Back {
        position: i64,
        qty: Decimal,
    }
    let row = return_row(handle, id).await?;
    let invoice = crate::invoices::get(handle, &row.invoice).await?;
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {RETURN_LINE_FIELDS} FROM invoice_return_line
                 WHERE document = type::record('invoice_return', $id) ORDER BY position;
             SELECT line.position AS position, qty FROM invoice_return_line
                 WHERE invoice = type::record('invoice', $invoice) AND document.voided_at = NONE;"
        ))
        .bind(("id", row.id.clone()))
        .bind(("invoice", row.invoice.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ReturnLineRow> = response.take(0).map_err(AppError::from)?;
    let back: Vec<Back> = response.take(1).map_err(AppError::from)?;
    let (mut net, mut vat) = (Decimal::ZERO, Decimal::ZERO);
    let mut lines = Vec::with_capacity(rows.len());
    for line in rows {
        // Priced as the part of the line it reverses: an included price, a
        // formula tax and a loyalty discount come back as they were billed.
        let source = invoice
            .lines
            .iter()
            .find(|source| source.row.position == line.position)
            .ok_or_else(|| AppError::internal("invoice.no_such_line"))?;
        let (line_net, line_vat, line_withheld) = returned_part(source, line.qty, places)?;
        net += line_net;
        vat += line_vat;
        lines.push(ReturnLine {
            row: line,
            currency: row.currency.clone(),
            net: line_net,
            vat: line_vat,
            withheld: line_withheld,
            gross: line_net + line_vat,
        });
    }
    net.rescale(places);
    vat.rescale(places);
    let invoice_lines = invoice
        .lines
        .iter()
        .map(|line| {
            let returned: Decimal = back
                .iter()
                .filter(|came| came.position == line.row.position)
                .map(|came| came.qty)
                .sum();
            Returnable {
                position: line.row.position,
                description: line.row.description.clone(),
                unit: line.row.unit.clone(),
                invoiced: line.row.qty,
                returned,
                left: (line.row.qty - returned).max(Decimal::ZERO),
            }
        })
        .collect();
    Ok(Return {
        printable: row.document_kind != "return_invoice",
        row,
        lines,
        invoice_lines,
        gross: net + vat,
        net,
        vat,
    })
}

/// A return recorded against an issued invoice, with its document: the
/// customer's own return invoice, once per customer, or the workspace's
/// expense voucher or return form, numbered from its series.
pub async fn start_return(ctx: &Ctx, input: NewReturn) -> Result<Return> {
    let handle = ctx.handle();
    let invoice = crate::invoices::get(handle, &input.id).await?;
    if !invoice.issued {
        return Err(AppError::new("invoice.not_issued").on_field("id"));
    }
    if invoice.row.kind == "return" {
        return Err(AppError::new("invoice.return_is_not_a_receivable").on_field("id"));
    }
    let kind = input.document_kind.trim().to_string();
    let document_on = day(&input.document_on, "documentOn")?;
    if document_on > ctx.today().to_string() {
        return Err(AppError::new("invoice.returned_in_the_future").on_field("documentOn"));
    }
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    let body = format!(
        "CREATE type::record('invoice_return', $id) SET
                    invoice = type::record('invoice', $invoice),
                    partner = type::record('partner', $partner), kind = $kind, number = $number,
                    document_on = $document_on, note = $note ?? NONE,
                    created_by = type::record('app_user', $by);
                UPDATE type::record('invoice', $invoice) SET version = version + 1 WHERE {READ_IN};"
    );
    let statement = match (kind.as_str(), series_of(&kind)) {
        ("return_invoice", _) => {
            let given = tidy(input.document_number)
                .map(|number| number.to_ascii_uppercase())
                .ok_or_else(|| AppError::new("field.required").on_field("documentNumber"))?;
            let valid = given.len() == 16
                && given[..3].chars().all(|c| c.is_ascii_alphanumeric())
                && given[3..].chars().all(|c| c.is_ascii_digit());
            if !valid {
                return Err(
                    AppError::new("invoice.not_an_invoice_number").on_field("documentNumber")
                );
            }
            handle
                .guarded(format!("LET $number = $given; {body}"))
                .bind("given", given)
        }
        (_, Some((key, prefix))) => {
            series::ensure(
                handle,
                series::NewSeries {
                    key: key.into(),
                    prefix: prefix.into(),
                    padding: 4,
                    reset: series::Reset::Yearly,
                    show_period: true,
                },
            )
            .await?;
            let period = series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone());
            let take = series::taking(key, &period, "number")?;
            handle.guarded(format!("{take} {body}"))
        }
        _ => return Err(AppError::new("invoice.no_such_document_kind").on_field("documentKind")),
    };
    let _one_at_a_time = series::hold(handle).await;
    statement
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", id.clone())
        .bind("invoice", invoice.row.id.clone())
        .bind("partner", invoice.row.partner.clone())
        .bind("kind", kind)
        .bind("document_on", document_on)
        .bind("note", tidy(input.note))
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    get_return(handle, &id).await
}

/// One invoice line, or part of it, on a return that stands: never more than
/// was invoiced, less what came back already.
pub async fn add_return_line(ctx: &Ctx, input: NewReturnLine) -> Result<ReturnLine> {
    let handle = ctx.handle();
    // The invoice, and so its version, is read before the return's lines: a
    // line another caller adds to this return meanwhile moves that version,
    // and this one is refused as stale, never working out what the return
    // takes off 120 from lines that leave that one out.
    let head = return_row(handle, &input.id).await?;
    let invoice = crate::invoices::get(handle, &head.invoice).await?;
    let found = get_return(handle, &input.id).await?;
    let turn = crate::meet::read(&found.row.id).await;
    if !found.row.live {
        return Err(AppError::new("invoice.already_voided").on_field("id"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("invoice.quantity_must_be_positive").on_field("qty"));
    }
    let line = found
        .invoice_lines
        .iter()
        .find(|line| line.position == input.position)
        .ok_or_else(|| AppError::not_found("invoice.no_such_line").on_field("position"))?;
    if input.qty > line.left {
        return Err(AppError::new("invoice.returns_more_than_invoiced")
            .with("left", line.left.normalize().to_string())
            .on_field("qty"));
    }
    if found
        .lines
        .iter()
        .any(|back| back.row.position == input.position)
    {
        return Err(AppError::conflict("invoice.line_already_returned").on_field("position"));
    }
    // What the whole return now takes off the receivable in the workspace's
    // currency, worked out again with the line: its share of what the invoice
    // put on 120, its VAT and withholding converted on its own (the
    // receivables spec, section 3).
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    let source = invoice
        .lines
        .iter()
        .find(|line| line.row.position == input.position)
        .ok_or_else(|| AppError::not_found("invoice.no_such_line").on_field("position"))?;
    let (line_net, line_vat, line_withheld) = returned_part(source, input.qty, places)?;
    let net = found.net + line_net;
    let vat = found.vat + line_vat;
    let withheld = found
        .lines
        .iter()
        .map(|back| back.withheld)
        .sum::<Decimal>()
        + line_withheld;
    let standing = crate::allocation::standing(handle, &invoice, Some(&found.row.id)).await?;
    let base_settled = standing.takes(crate::allocation::minor(net + vat - withheld, places)?)?;
    let (open, companies) = company::bound(handle);
    let written = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('invoice', $invoice) SET version = version + 1
                 WHERE version = $seen AND {READ_IN} RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}' }};
             LET $line = (SELECT VALUE id FROM invoice_line
                          WHERE invoice = type::record('invoice', $invoice)
                            AND position = $position)[0];
             CREATE invoice_return_line SET document = type::record('invoice_return', $id),
                 invoice = type::record('invoice', $invoice), line = $line,
                 qty = type::decimal($qty);
             UPDATE type::record('invoice_return', $id) SET base_settled = $base_settled,
                 base_vat = $base_vat, base_withheld = $base_withheld
                 WHERE {THROUGH_INVOICE};",
        ))
        .bind("seen", standing.version)
        .bind("base_settled", base_settled)
        .bind("base_vat", standing.convert(vat)?)
        .bind("base_withheld", standing.convert(withheld)?)
        .bind("id", found.row.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("invoice", found.row.invoice.clone())
        .bind("position", input.position)
        .bind("qty", input.qty.normalize().to_string())
        .run()
        .await;
    crate::meet::wrote(turn);
    written?;
    get_return(handle, &found.row.id)
        .await?
        .lines
        .into_iter()
        .find(|back| back.row.position == input.position)
        .ok_or_else(|| AppError::internal("invoice.line_not_written"))
}

/// A return that was a mistake stops counting; the row stays.
pub async fn void_return(ctx: &Ctx, input: Voiding) -> Result<Return> {
    let handle = ctx.handle();
    let found = return_row(handle, &input.id).await?;
    // Same wall as a payment: the invoice read refuses before the write. The
    // statement below is the second wall, so a void that cannot see the
    // invoice fails on its first line and commits nothing.
    crate::invoices::get(handle, &found.invoice).await?;
    if found.version != input.version {
        return Err(AppError::conflict("invoice.stale").on_field("version"));
    }
    if !found.live {
        return Err(AppError::new("invoice.already_voided").on_field("voidReason"));
    }
    let reason = tidy(input.void_reason)
        .ok_or_else(|| AppError::new("invoice.void_needs_a_reason").on_field("voidReason"))?;
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $voided = (UPDATE type::record('invoice_return', $id) SET voided_at = time::now(),
                 voided_by = type::record('app_user', $by), void_reason = $reason,
                 version = version + 1
                 WHERE {THROUGH_INVOICE} RETURN VALUE id);
             IF array::len($voided) = 0 {{ THROW '{{\"code\":\"invoice.no_such_return\",\"field\":\"id\"}}' }};
             UPDATE type::record('invoice', $invoice) SET version = version + 1 WHERE {READ_IN};",
        ))
        .bind("id", found.id.clone())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("invoice", found.invoice.clone())
        .bind("by", ctx.principal().user.clone())
        .bind("reason", reason)
        .run()
        .await?;
    get_return(handle, &found.id).await
}

/// The workspace's own return document as a printed page.
pub async fn return_sheet(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let found = get_return(handle, id).await?;
    let line = |label: &str, value: String| serde_json::json!({ "label": label, "value": value });
    let heading = vec![
        line(
            "invoice.field.document_number",
            found.row.document_number.clone(),
        ),
        line("invoice.field.document_on", found.row.document_on.clone()),
        line("invoice.field.customer", found.row.customer_name.clone()),
        line(
            "invoice.field.number",
            found.row.invoice_number.clone().unwrap_or_default(),
        ),
    ];
    let closing = vec![
        line(
            "invoice.field.net",
            format!("{} {}", found.net, found.row.currency),
        ),
        line(
            "invoice.field.vat",
            format!("{} {}", found.vat, found.row.currency),
        ),
        line(
            "invoice.field.gross",
            format!("{} {}", found.gross, found.row.currency),
        ),
    ];
    Ok(serde_json::json!({
        "rows": found.lines,
        "printed": { "heading": heading, "closing": closing },
    }))
}

// ─────────────────────────── the book ───────────────────────────

/// The receivables' searched rows: the issued customer invoices, found by the
/// state index before the word is checked, so a palette ask does not read
/// every draft (spec 165). A return to a supplier is never a customer
/// receivable.
pub const RECEIVABLES_SEARCH: &str = "state = 'issued' \
     AND kind != 'return' \
     AND (number @@ $query OR customer_name @@ $query)";

/// The book narrowed by the same full-text index the invoices list uses
/// (spec 165), and no more heads than the page asked for: reading every issued
/// invoice and filtering in Rust is the scan this spec removes.
async fn read_book_searched(
    ctx: &Ctx,
    text: &str,
    limit: Option<u32>,
) -> Result<(
    Vec<BookHead>,
    Vec<BookCharge>,
    Vec<BookPaid>,
    Vec<BookBack>,
    Vec<BookCredit>,
)> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, record::id(partner) AS partner, customer_name,
                    currency, places, rounding ?? 0dec AS rounding, issued_on, due_on
                 FROM invoice WITH INDEX invoice_state
                 WHERE {RECEIVABLES_SEARCH}{READ_AND} ORDER BY id LIMIT $limit;
             SELECT record::id(invoice) AS invoice, qty, unit_price, discount, vat_rate,
                    withholding_fraction, line_kind ?? 'product' AS line_kind, signed_gross, position,
                    loyalty_discount ?? 0 AS loyalty_discount, issued_net, issued_vat, issued_withheld
                 FROM invoice_line WHERE invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, amount
                 FROM invoice_payment WHERE voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.withholding_fraction AS withholding_fraction,
                    line.issued_net AS issued_net, line.issued_vat AS issued_vat,
                    line.issued_withheld AS issued_withheld
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, net, withheld, line.vat_rate AS vat_rate,
                    line.vat_formula AS vat_formula, line.issued_net AS issued_net,
                    line.issued_vat AS issued_vat, document.direction AS direction
                 FROM invoice_note_line
                 WHERE document.direction IN ['credit', 'debit'] AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};"
        ))
        .bind(("query", text.to_string()))
        .bind(("limit", limit.unwrap_or(u32::MAX)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<BookHead> = response.take(0).map_err(AppError::from)?;
    let charged: Vec<BookCharge> = response.take(1).map_err(AppError::from)?;
    let paid: Vec<BookPaid> = response.take(2).map_err(AppError::from)?;
    let back: Vec<BookBack> = response.take(3).map_err(AppError::from)?;
    let credits: Vec<BookCredit> = response.take(4).map_err(AppError::from)?;
    Ok((heads, charged, paid, back, credits))
}

/// The whole book, newest first: what the receivables, credits and aging show
/// when nobody has typed a search.
async fn read_book_all(
    ctx: &Ctx,
) -> Result<(
    Vec<BookHead>,
    Vec<BookCharge>,
    Vec<BookPaid>,
    Vec<BookBack>,
    Vec<BookCredit>,
)> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, record::id(partner) AS partner, customer_name,
                    currency, places, rounding ?? 0dec AS rounding, issued_on, due_on
                 FROM invoice WHERE state = 'issued' AND kind != 'return'{READ_AND} ORDER BY id DESC;
             SELECT record::id(invoice) AS invoice, qty, unit_price, discount, vat_rate,
                    withholding_fraction, line_kind ?? 'product' AS line_kind, signed_gross, position,
                    loyalty_discount ?? 0 AS loyalty_discount, issued_net, issued_vat, issued_withheld
                 FROM invoice_line WHERE invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, amount
                 FROM invoice_payment WHERE voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.withholding_fraction AS withholding_fraction,
                    line.issued_net AS issued_net, line.issued_vat AS issued_vat,
                    line.issued_withheld AS issued_withheld
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, net, withheld, line.vat_rate AS vat_rate,
                    line.vat_formula AS vat_formula, line.issued_net AS issued_net,
                    line.issued_vat AS issued_vat, document.direction AS direction
                 FROM invoice_note_line
                 WHERE document.direction IN ['credit', 'debit'] AND invoice.state = 'issued' AND invoice.kind != 'return' AND {THROUGH_INVOICE};",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<BookHead> = response.take(0).map_err(AppError::from)?;
    let charged: Vec<BookCharge> = response.take(1).map_err(AppError::from)?;
    let paid: Vec<BookPaid> = response.take(2).map_err(AppError::from)?;
    let back: Vec<BookBack> = response.take(3).map_err(AppError::from)?;
    let credits: Vec<BookCredit> = response.take(4).map_err(AppError::from)?;
    Ok((heads, charged, paid, back, credits))
}

/// A row of the book's head query, its lines, and its payments.
#[derive(Deserialize, SurrealValue)]
struct BookHead {
    id: String,
    number: Option<String>,
    partner: String,
    customer_name: String,
    currency: String,
    places: i64,
    rounding: Decimal,
    issued_on: Option<String>,
    due_on: String,
}
#[derive(Deserialize, SurrealValue)]
struct BookCharge {
    invoice: String,
    qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
    withholding_fraction: Option<Decimal>,
    line_kind: String,
    signed_gross: Option<Decimal>,
    position: i64,
    loyalty_discount: i64,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    issued_withheld: Option<Decimal>,
}
impl BookCharge {
    /// What the line kept when its invoice was issued: net, VAT, withholding.
    fn kept(&self) -> Option<(Decimal, Decimal, Decimal)> {
        Some((self.issued_net?, self.issued_vat?, self.issued_withheld?))
    }
}
/// A returned quantity, with the line it came back from.
#[derive(Deserialize, SurrealValue)]
struct BookBack {
    invoice: String,
    qty: Decimal,
    line_qty: Decimal,
    unit_price: Decimal,
    discount: Decimal,
    vat_rate: Decimal,
    withholding_fraction: Option<Decimal>,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    issued_withheld: Option<Decimal>,
}
#[derive(Deserialize, SurrealValue)]
struct BookPaid {
    invoice: String,
    amount: Decimal,
}
#[derive(Deserialize, SurrealValue)]
struct BookCredit {
    withheld: Option<Decimal>,
    invoice: String,
    net: Decimal,
    vat_rate: Decimal,
    vat_formula: Option<String>,
    issued_net: Option<Decimal>,
    issued_vat: Option<Decimal>,
    direction: String,
}

/// The lines' gross and the VAT withheld, when the workspace's tax policy is
/// not today's. A down-payment line keeps the signed gross it was paid at.
/// The other lines go through the same engine the invoice screen uses, so a
/// price that already includes the tax, and a document rounded once, are one
/// amount here and there (spec 178).
fn policy_document(
    lines: &[&BookCharge],
    policy: &crate::tax_engine::Policy,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    use crate::tax_engine::{Charge, TaxLine};
    let mut ordered: Vec<&BookCharge> = lines.to_vec();
    ordered.sort_by_key(|line| line.position);
    let mut gross = Decimal::ZERO;
    let mut inputs = Vec::new();
    for line in ordered {
        if line.line_kind == "down_payment" {
            gross += line.signed_gross.unwrap_or(Decimal::ZERO);
            continue;
        }
        let mut charges = vec![Charge {
            code: "kdv".into(),
            group: "kdv".into(),
            percent: line.vat_rate,
            per_unit: Decimal::ZERO,
            sequence: 10,
            on_taxes: false,
            slices: Vec::new(),
            formula: None,
        }];
        if let Some(fraction) = line
            .withholding_fraction
            .filter(|fraction| !fraction.is_zero())
        {
            charges.push(Charge {
                code: "withholding".into(),
                group: "withholding".into(),
                percent: xlarge_platform::formula::multiply(fraction, Decimal::ONE_HUNDRED)?,
                per_unit: Decimal::ZERO,
                sequence: 20,
                on_taxes: true,
                slices: Vec::new(),
                formula: None,
            });
        }
        inputs.push(TaxLine {
            qty: line.qty,
            unit_price: line.unit_price,
            discount: line.discount,
            weight: Decimal::ZERO,
            volume: Decimal::ZERO,
            category: Decimal::ZERO,
            charges,
        });
    }
    let mut withheld = Decimal::ZERO;
    if !inputs.is_empty() {
        for worked in crate::tax_engine::compute(&inputs, policy, places)? {
            gross += worked.gross;
            withheld += worked.of_group("withholding");
        }
    }
    gross.rescale(places);
    withheld.rescale(places);
    Ok((gross, withheld))
}

/// Every issued invoice with what was paid and returned against it: the one
/// read the receivables, the credits and the aging are drawn from. Drafts and
/// cancelled invoices are not owed anything (376).
async fn book(ctx: &Ctx, search: Option<(&str, Option<u32>)>) -> Result<Vec<Receivable>> {
    let (heads, charged, paid, back, credits) = match search {
        Some((text, limit)) => read_book_searched(ctx, text, limit).await?,
        None => read_book_all(ctx).await?,
    };
    let places: BTreeMap<&str, u32> = heads
        .iter()
        .map(|head| (head.id.as_str(), u32::try_from(head.places).unwrap_or(2)))
        .collect();
    let policy = crate::tax_engine::policy(ctx.handle()).await?;
    #[derive(Clone, Copy, Default)]
    struct Sums {
        gross: Decimal,
        paid: Decimal,
        returned: Decimal,
        withheld: Decimal,
        returned_withheld: Decimal,
        credited: Decimal,
        debited: Decimal,
    }
    let mut sums: BTreeMap<&str, Sums> = BTreeMap::new();
    // A return is the part of the line it reverses, as the invoice screen
    // prices it, even when the document itself was rounded once.
    for line in &back {
        let Some(at) = places.get(line.invoice.as_str()) else {
            continue;
        };
        let (net, vat, held) = match (line.issued_net, line.issued_vat, line.issued_withheld) {
            (Some(net), Some(vat), Some(held)) => (
                part_of(net, line.qty, line.line_qty, *at)?,
                part_of(vat, line.qty, line.line_qty, *at)?,
                part_of(held, line.qty, line.line_qty, *at)?,
            ),
            _ => {
                let (net, vat) =
                    gross_of(line.qty, line.unit_price, line.discount, line.vat_rate, *at)?;
                let held = crate::invoices::withheld_of(vat, line.withholding_fraction, *at)?;
                (net, vat, held)
            }
        };
        let sum = sums.entry(line.invoice.as_str()).or_default();
        sum.returned += net + vat;
        sum.returned_withheld += held;
    }
    // An issued invoice reads what its lines kept when it was issued: the
    // screen's arithmetic, with the tax policy, a formula tax and a loyalty
    // discount in it. One whose lines kept nothing (an older build's, before
    // its backfill) is worked out again below.
    let mut kept: BTreeMap<&str, Option<(Decimal, Decimal)>> = BTreeMap::new();
    for line in &charged {
        if !places.contains_key(line.invoice.as_str()) {
            continue;
        }
        let entry = kept
            .entry(line.invoice.as_str())
            .or_insert(Some((Decimal::ZERO, Decimal::ZERO)));
        *entry = match (*entry, line.kept()) {
            (Some((gross, withheld)), Some((net, vat, held))) => {
                Some((gross + net + vat, withheld + held))
            }
            _ => None,
        };
    }
    let mut unkept: Vec<&BookCharge> = Vec::new();
    for line in &charged {
        match kept.get(line.invoice.as_str()) {
            Some(Some(_)) | None => {}
            Some(None) => unkept.push(line),
        }
    }
    for (id, figures) in &kept {
        if let Some((gross, withheld)) = figures {
            let sum = sums.entry(id).or_default();
            sum.gross += *gross;
            sum.withheld += *withheld;
        }
    }
    for line in &unkept {
        if line.line_kind == "down_payment" || line.loyalty_discount <= 0 {
            continue;
        }
        let at = places[line.invoice.as_str()];
        sums.entry(line.invoice.as_str()).or_default().gross -=
            xlarge_module_sales::published::money_of(line.loyalty_discount, at);
    }
    if policy.is_today() {
        for line in &unkept {
            let at = places[line.invoice.as_str()];
            let sum = sums.entry(line.invoice.as_str()).or_default();
            if line.line_kind == "down_payment" {
                sum.gross += line.signed_gross.unwrap_or(Decimal::ZERO);
                continue;
            }
            let (net, vat) = gross_of(line.qty, line.unit_price, line.discount, line.vat_rate, at)?;
            let held = crate::invoices::withheld_of(vat, line.withholding_fraction, at)?;
            sum.gross += net + vat;
            sum.withheld += held;
        }
    } else {
        let mut grouped: BTreeMap<&str, Vec<&BookCharge>> = BTreeMap::new();
        for line in &unkept {
            grouped.entry(line.invoice.as_str()).or_default().push(line);
        }
        for (id, lines) in grouped {
            let at = places[id];
            let (gross, withheld) = policy_document(&lines, &policy, at)?;
            let sum = sums.entry(id).or_default();
            sum.gross += gross;
            sum.withheld += withheld;
        }
    }
    for payment in &paid {
        sums.entry(payment.invoice.as_str()).or_default().paid += payment.amount;
    }
    for line in &credits {
        let Some(at) = places.get(line.invoice.as_str()) else {
            continue;
        };
        let kept = line.issued_net.zip(line.issued_vat);
        let (net, vat) = crate::notes::priced(
            line.net,
            line.vat_rate,
            line.vat_formula.as_deref(),
            kept,
            *at,
        )?;
        let sum = sums.entry(line.invoice.as_str()).or_default();
        let payable = net + vat - line.withheld.unwrap_or_default();
        if line.direction == "debit" {
            sum.debited += payable;
        } else {
            sum.credited += payable;
        }
    }
    let today = ctx.today().to_string();
    let today = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d")
        .map_err(|_| AppError::internal("invoice.bad_day"))?;
    let mut rows = Vec::with_capacity(heads.len());
    for head in &heads {
        let at = places.get(head.id.as_str()).copied().unwrap_or(2);
        let mut sums = sums.get(head.id.as_str()).copied().unwrap_or_default();
        sums.gross += head.rounding;
        sums.gross.rescale(at);
        sums.withheld.rescale(at);
        sums.credited.rescale(at);
        sums.debited.rescale(at);
        // Collected at the till (spec 088): nothing stays open to chase.
        // What was collected is the gross less any withholding.
        if crate::invoices::paid_by_counter_sale(ctx.handle(), &head.id).await? {
            sums.paid += sums.gross - sums.withheld;
        }
        let owed = Owed::of(
            sums.gross - sums.withheld - sums.credited + sums.debited,
            sums.paid,
            sums.returned - sums.returned_withheld,
            at,
        );
        let gross = sums.gross;
        let withheld = sums.withheld;
        let days_overdue = chrono::NaiveDate::parse_from_str(&head.due_on, "%Y-%m-%d")
            .map(|due| (today - due).num_days().max(0))
            .unwrap_or(0);
        rows.push(Receivable {
            id: head.id.clone(),
            number: head.number.clone(),
            partner: head.partner.clone(),
            customer_name: head.customer_name.clone(),
            currency: head.currency.clone(),
            issued_on: head.issued_on.clone(),
            due_on: head.due_on.clone(),
            days_overdue,
            gross,
            withheld,
            paid: owed.paid,
            returned: owed.returned,
            open: owed.open,
            credit: owed.credit,
            payment_state: owed.state.to_string(),
        });
    }
    Ok(rows)
}

/// The issued invoices still open, newest first — every one when asked
/// (374) — searched by number or customer.
pub async fn receivables(
    ctx: &Ctx,
    filter: ReceivableFilter,
    query: Option<&str>,
) -> Result<Listing<Receivable>> {
    receivables_with(ctx, filter, query, None).await
}

/// The same list, as a screen or the palette asks it: a searched page takes
/// what the index found and no more than the page asked for (spec 165).
pub async fn receivables_page(
    ctx: &Ctx,
    filter: ReceivableFilter,
    page: Page,
) -> Result<Listing<Receivable>> {
    let limit = page.searched().map(|_| page.limit());
    receivables_with(ctx, filter, page.searched(), limit).await
}

async fn receivables_with(
    ctx: &Ctx,
    filter: ReceivableFilter,
    query: Option<&str>,
    limit: Option<u32>,
) -> Result<Listing<Receivable>> {
    let every = filter.show.as_deref() == Some("all");
    let wanted = query.map(xlarge_platform::import::fold);
    Ok(Listing {
        rows: book(ctx, query.map(|query| (query, limit)))
            .await?
            .into_iter()
            .filter(|row| every || row.open > Decimal::ZERO)
            .filter(|row| {
                wanted.as_deref().is_none_or(|wanted| {
                    xlarge_platform::import::fold(row.number.as_deref().unwrap_or(""))
                        .contains(wanted)
                        || xlarge_platform::import::fold(&row.customer_name).contains(wanted)
                })
            })
            .collect(),
        next_cursor: None,
    })
}

/// What the workspace owes its customers: returns past what was open, one row
/// per customer and currency.
pub async fn credits(ctx: &Ctx) -> Result<Listing<Credit>> {
    let mut rows: BTreeMap<(String, String), Credit> = BTreeMap::new();
    for row in book(ctx, None).await? {
        if row.credit.is_zero() {
            continue;
        }
        let credit = rows
            .entry((row.partner.clone(), row.currency.clone()))
            .or_insert_with(|| Credit {
                id: row.partner.clone(),
                customer_name: row.customer_name.clone(),
                currency: row.currency.clone(),
                credit: Decimal::ZERO,
                invoices: String::new(),
            });
        credit.credit += row.credit;
        if !credit.invoices.is_empty() {
            credit.invoices.push_str(", ");
        }
        credit
            .invoices
            .push_str(row.number.as_deref().unwrap_or(""));
    }
    Ok(Listing {
        rows: rows.into_values().collect(),
        next_cursor: None,
    })
}

/// Each customer's open amount in each currency by how long past due — not
/// yet due, 1–30, 31–60, 61–90 and over 90 days — the total the sum of those,
/// and their credit in a column of its own (373, 376, 377).
pub async fn aging(ctx: &Ctx) -> Result<Listing<AgingRow>> {
    let mut rows: BTreeMap<(String, String), AgingRow> = BTreeMap::new();
    for row in book(ctx, None).await? {
        if row.open.is_zero() && row.credit.is_zero() {
            continue;
        }
        let aged = rows
            .entry((row.customer_name.clone(), row.currency.clone()))
            .or_insert_with(|| AgingRow {
                id: row.partner.clone(),
                customer_name: row.customer_name.clone(),
                currency: row.currency.clone(),
                not_due: Decimal::ZERO,
                days_1_30: Decimal::ZERO,
                days_31_60: Decimal::ZERO,
                days_61_90: Decimal::ZERO,
                over_90: Decimal::ZERO,
                total: Decimal::ZERO,
                credit: Decimal::ZERO,
            });
        let bucket = match row.days_overdue {
            0 => &mut aged.not_due,
            1..=30 => &mut aged.days_1_30,
            31..=60 => &mut aged.days_31_60,
            61..=90 => &mut aged.days_61_90,
            _ => &mut aged.over_90,
        };
        *bucket += row.open;
        aged.total += row.open;
        aged.credit += row.credit;
    }
    Ok(Listing {
        rows: rows.into_values().collect(),
        next_cursor: None,
    })
}

// ─────────────────────────── a salesperson's month ───────────────────────────

/// Each salesperson's invoiced month: the issued invoices of the month under
/// their name, net of what came back, in the workspace's currency at each
/// invoice's own rate, against their target, with the commission on it.
pub async fn invoiced_month(ctx: &Ctx, month: Option<&str>) -> Result<InvoicedMonth> {
    #[derive(Deserialize, SurrealValue)]
    struct Head {
        id: String,
        currency: String,
        base_currency: String,
        places: i64,
        rate: Option<Decimal>,
        person: String,
    }
    #[derive(Deserialize, SurrealValue)]
    struct Charge {
        invoice: String,
        qty: Decimal,
        /// The invoice line's own quantity: the returned part is a share of it.
        line_qty: Decimal,
        unit_price: Decimal,
        discount: Decimal,
        vat_rate: Decimal,
        /// The net the line kept when its invoice was issued.
        issued_net: Option<Decimal>,
    }
    let handle = ctx.handle();
    let month = match month.map(str::trim).filter(|month| !month.is_empty()) {
        Some(month) => {
            chrono::NaiveDate::parse_from_str(&format!("{month}-01"), "%Y-%m-%d")
                .map_err(|_| AppError::new("invoice.not_a_month").on_field("month"))?;
            month.to_string()
        }
        None => ctx.today().to_string().chars().take(7).collect(),
    };
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, currency, base_currency, places, rate,
                    record::id(salesperson ?? created_by) AS person
                 FROM invoice
                 WHERE state = 'issued' AND kind != 'return'
                   AND string::starts_with(issued_on ?? '', $month){READ_AND};
             SELECT record::id(invoice) AS invoice, qty, qty AS line_qty, unit_price, discount,
                    vat_rate, issued_net
                 FROM invoice_line
                 WHERE invoice.state = 'issued' AND invoice.kind != 'return'
                   AND string::starts_with(invoice.issued_on ?? '', $month)
                   AND {THROUGH_INVOICE};
             SELECT record::id(invoice) AS invoice, qty, line.qty AS line_qty,
                    line.unit_price AS unit_price, line.discount AS discount,
                    line.vat_rate AS vat_rate, line.issued_net AS issued_net
                 FROM invoice_return_line
                 WHERE document.voided_at = NONE AND invoice.state = 'issued'
                   AND invoice.kind != 'return'
                   AND string::starts_with(invoice.issued_on ?? '', $month)
                   AND {THROUGH_INVOICE};",
        ))
        .bind(("month", month.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut heads: Vec<Head> = response.take(0).map_err(AppError::from)?;
    // The company session cannot read `app_user` (spec 177). The id came
    // off the invoice; the address is read on the editor connection, which
    // is what a target is keyed by.
    for head in &mut heads {
        if let Ok(user) = xlarge_platform::identity::get_by_id(handle, &head.person).await {
            head.person = user.email;
        }
    }
    let charged: Vec<Charge> = response.take(1).map_err(AppError::from)?;
    let back: Vec<Charge> = response.take(2).map_err(AppError::from)?;
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    let base_places = crate::invoices::places_of(handle, &base).await?;
    let mut rows: BTreeMap<String, Invoiced> = BTreeMap::new();
    let blank = |person: &str| Invoiced {
        person: person.to_string(),
        name: String::new(),
        invoices: 0,
        invoiced: Decimal::ZERO,
        target: None,
        reached: None,
        commission_rate: None,
        commission: None,
    };
    for head in &heads {
        let places = u32::try_from(head.places).unwrap_or(2);
        let mut net = Decimal::ZERO;
        for (lines, sign) in [(&charged, Decimal::ONE), (&back, Decimal::NEGATIVE_ONE)] {
            for line in lines.iter().filter(|line| line.invoice == head.id) {
                // The net the line kept when it was issued, or the part of it
                // that came back: the invoice's own arithmetic.
                let line_net = match line.issued_net {
                    Some(kept) => part_of(kept, line.qty, line.line_qty, places)?,
                    None => {
                        gross_of(
                            line.qty,
                            line.unit_price,
                            line.discount,
                            line.vat_rate,
                            places,
                        )?
                        .0
                    }
                };
                net += sign * line_net;
            }
        }
        if head.currency != head.base_currency {
            net *= head.rate.unwrap_or(Decimal::ZERO);
        }
        let row = rows
            .entry(head.person.clone())
            .or_insert_with(|| blank(&head.person));
        row.invoices += 1;
        row.invoiced += net;
    }
    for target in xlarge_module_sales::published::targets_of_month(handle, &month).await? {
        let row = rows
            .entry(target.person.clone())
            .or_insert_with(|| blank(&target.person));
        row.target = Some(target.amount);
        row.commission_rate = target.commission_rate;
    }
    for row in rows.values_mut() {
        if let Ok(user) = xlarge_platform::identity::get_user(handle, &row.person).await {
            row.name = user.name;
        }
        let mut invoiced = Rounding::HalfUp.apply(row.invoiced, base_places);
        invoiced.rescale(base_places);
        row.invoiced = invoiced;
        row.reached = row
            .target
            .filter(|target| !target.is_zero())
            .map(|target| Rounding::HalfUp.apply(invoiced * Decimal::ONE_HUNDRED / target, 1));
        row.commission = row.commission_rate.map(|rate| {
            let mut paid =
                Rounding::HalfUp.apply(invoiced * rate / Decimal::ONE_HUNDRED, base_places);
            paid.rescale(base_places);
            paid
        });
    }
    Ok(InvoicedMonth {
        month,
        currency: base,
        rows: rows.into_values().collect(),
        next_cursor: None,
    })
}

// ─────────────────────────── the alerts ───────────────────────────

/// The overdue alert and its escalation, declared: written where a workspace
/// does not have them, left as they are where it does — a manager changes
/// the thirty days, or turns either off, on the alerts screen.
pub async fn alert_rules(handle: &Handle) -> Result<()> {
    use xlarge_platform::identity::Role;
    use xlarge_platform::notify::{Level, NewRule, ensure_rule};
    ensure_rule(
        handle,
        NewRule {
            key: "invoice.overdue".into(),
            name: "Invoice overdue".into(),
            query: "SELECT record::id(id) AS id, number, customer_name AS customer, \
                    due_on AS dueOn FROM invoice \
                    WHERE state = 'issued' AND kind != 'return' AND due_on < $today AND owed > 0dec"
                .into(),
            code: "invoice.alert.overdue".into(),
            level: Some(Level::Warning),
            role: Some(Role::Manager),
            link: Some("screen:invoice.receivables".into()),
        },
    )
    .await?;
    ensure_rule(
        handle,
        NewRule {
            key: "invoice.overdue_escalated".into(),
            name: "Invoice thirty days overdue".into(),
            query: "SELECT record::id(id) AS id, number, customer_name AS customer, \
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
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod book_company {
    use rust_decimal::Decimal;
    use xlarge_platform::clock::Clock;
    use xlarge_platform::context::Ctx;
    use xlarge_platform::db::{Db, Handle, TenantId};
    use xlarge_platform::error::Result;
    use xlarge_platform::files::Store;
    use xlarge_platform::identity::{self, NewUser, Role};
    use xlarge_platform::tenant;

    use crate::invoices;
    use crate::model::{Issuing, NewInvoice, NewLine, NewPayment, NewReturn, NewReturnLine};
    use crate::notes::{self, NewNote, NewNoteLine};

    use super::{read_book_all, read_book_searched};

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    async fn north_and_south() -> Result<(Ctx, String, String)> {
        let db = Db::in_memory()
            .await?
            .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
        tenant::create(
            &db,
            tenant::NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&handle).await?;
        xlarge_module_partners::migrate(&handle).await?;
        xlarge_module_uom::migrate(&handle).await?;
        xlarge_module_uom::actions::seed(&handle).await?;
        xlarge_module_tax::migrate(&handle).await?;
        xlarge_module_tax::actions::seed(&handle).await?;
        xlarge_module_currency::migrate(&handle).await?;
        xlarge_module_currency::actions::seed(&handle).await?;
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_sales::migrate(&handle).await?;
        xlarge_module_sales::extend(&handle).await?;
        xlarge_module_sales::actions::seed(&handle).await?;
        crate::migrate(&handle).await?;
        crate::extend(&handle).await?;
        crate::seed(&handle).await?;
        for module in ["partners", "sales", "invoice"] {
            xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
        }
        for (email, name, role) in [
            ("owner@example.com", "Owner", Role::Owner),
            ("seller@example.com", "Seller", Role::Manager),
        ] {
            identity::create_user(
                &handle,
                NewUser {
                    email: email.into(),
                    name: name.into(),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?;
        }
        let customer = xlarge_module_partners::actions::create(
            &handle,
            serde_json::from_value(serde_json::json!({ "name": "Deniz Su", "kind": "customer" }))
                .expect("a partner"),
        )
        .await?
        .id;
        let north = open(&db, &handle, "owner@example.com").await?;
        let north_invoice = issue(&north, &customer).await?;
        handle
            .conn()
            .query("CREATE type::record('company', 'south') SET name = 'South'")
            .await?
            .check()?;
        let seller = identity::get_user(&handle, "seller@example.com").await?;
        identity::add_company_member(&handle, "south", &seller.id).await?;
        let south = open(&db, &handle, "seller@example.com").await?;
        let south_invoice = issue(&south, &customer).await?;
        crate::collections::record_payment(
            &south,
            NewPayment {
                id: south_invoice.clone(),
                paid_on: "2026-09-30".into(),
                amount: d("10"),
                method: "transfer".into(),
                reference: None,
            },
        )
        .await?;
        let back = crate::collections::start_return(
            &south,
            NewReturn {
                id: south_invoice.clone(),
                document_kind: "return_invoice".into(),
                document_number: Some("abc2026000000099".into()),
                document_on: "2026-09-30".into(),
                note: None,
            },
        )
        .await?;
        crate::collections::add_return_line(
            &south,
            NewReturnLine {
                id: back.row.id,
                position: 1,
                qty: d("1"),
            },
        )
        .await?;
        notes::credit_note(
            &south,
            NewNote {
                invoice: south_invoice.clone(),
                id: None,
                lines: vec![NewNoteLine {
                    position: 1,
                    net: d("5"),
                }],
                note: None,
                day: None,
                credit_note: None,
            },
        )
        .await?;
        Ok((north, north_invoice, south_invoice))
    }

    async fn open(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
        let grant = identity::sign_in(handle, email, "a long enough password").await?;
        Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
    }

    async fn issue(ctx: &Ctx, partner: &str) -> Result<String> {
        let draft = invoices::create(
            ctx,
            NewInvoice {
                partner: partner.into(),
                currency: None,
                payment_days: Some(30),
                note: None,
            },
        )
        .await?;
        invoices::add_line(
            ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d("1"),
                unit: None,
                unit_price: d("100"),
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code: None,
            },
        )
        .await?;
        let draft = invoices::get(ctx.handle(), &draft.row.id).await?;
        let issued = invoices::issue(
            ctx,
            Issuing {
                id: draft.row.id,
                version: draft.row.version,
                rate: None,
            },
        )
        .await?;
        Ok(issued.row.id)
    }

    fn keeps_theirs_out(ids: &[String], theirs: &str) {
        assert!(
            !ids.iter().any(|id| id == theirs),
            "another company's row was loaded"
        );
    }

    /// The receivables book must not load another company's lines, payments,
    /// returns or price notes into this process (spec 189).
    #[tokio::test]
    async fn the_book_does_not_load_another_companys_lines() -> Result<()> {
        let (north, ours, theirs) = north_and_south().await?;
        let (heads, charged, paid, back, credits) = read_book_all(&north).await?;
        assert!(heads.iter().any(|head| head.id == ours));
        keeps_theirs_out(
            &heads.iter().map(|head| head.id.clone()).collect::<Vec<_>>(),
            &theirs,
        );
        assert!(
            charged.iter().any(|line| line.invoice == ours),
            "our line was not loaded"
        );
        keeps_theirs_out(
            &charged
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );
        keeps_theirs_out(
            &paid
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );
        keeps_theirs_out(
            &back
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );
        keeps_theirs_out(
            &credits
                .iter()
                .map(|line| line.invoice.clone())
                .collect::<Vec<_>>(),
            &theirs,
        );

        let (heads, charged, paid, back, credits) =
            read_book_searched(&north, "Deniz", Some(20)).await?;
        assert!(heads.iter().any(|head| head.id == ours));
        assert!(charged.iter().all(|line| line.invoice != theirs));
        assert!(paid.iter().all(|line| line.invoice != theirs));
        assert!(back.iter().all(|line| line.invoice != theirs));
        assert!(credits.iter().all(|line| line.invoice != theirs));
        Ok(())
    }

    /// Each book read names the wall on its child queries. The company session
    /// already hides a linked invoice it cannot see; the predicate is what
    /// keeps the rows out when that link is readable.
    #[test]
    fn the_book_reads_name_the_invoice_company() {
        let src = include_str!("collections.rs");
        for name in [
            "async fn read_book_searched",
            "async fn read_book_all",
            "pub async fn invoiced_month",
        ] {
            let start = src
                .find(name)
                .unwrap_or_else(|| panic!("{name} is missing"));
            let rest = &src[start + name.len()..];
            let end = rest
                .find("\nasync fn ")
                .or_else(|| rest.find("\npub async fn "))
                .or_else(|| rest.find("\n// ─"))
                .unwrap_or(rest.len());
            assert!(
                rest[..end].contains("THROUGH_INVOICE"),
                "{name} reads child rows without the company predicate"
            );
        }
    }
}
