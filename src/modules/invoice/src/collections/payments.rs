use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::invoices::tidy;
use crate::model::{NewPayment, Payment, Voiding};

use super::{PAYMENT_FIELDS, THROUGH_INVOICE, day};

const METHODS: [&str; 5] = ["cash", "transfer", "card", "cheque", "other"];

// ─────────────────────────── payments ───────────────────────────

/// A payment, when its invoice is one of this request's companies'. Another
/// company's is answered as one that is not there.
pub async fn payment(handle: &Handle, id: &str) -> Result<Payment> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $parent = (SELECT VALUE record::id(invoice) FROM invoice_payment
                 WHERE id = type::record('invoice_payment', $id))[0];
             SELECT record::id(id) AS id, number, currency FROM invoice
                 WHERE id = type::record('invoice', $parent) AND {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await?
        .check()?;
    let header: Option<serde_json::Value> = response.take(1)?;
    let header =
        header.ok_or_else(|| AppError::not_found("invoice.no_such_payment").on_field("id"))?;
    // The company reader cannot resolve user names. Read them in the
    // editor session only for a payment of the invoice just authorized.
    let found: Option<Payment> = handle
        .conn()
        .query(format!(
            "SELECT {PAYMENT_FIELDS} FROM invoice_payment
             WHERE id = type::record('invoice_payment', $id)
               AND invoice = type::record('invoice', $header.id)"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("header", header))
        .await?
        .take(0)?;
    found.ok_or_else(|| AppError::not_found("invoice.no_such_payment").on_field("id"))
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
            Ok(_) => {
                crate::down::refresh_paid_advance(ctx, &input.id).await;
                return payment(handle, &write.id).await;
            }
            Err(err) if matches!(err.code.as_str(), "invoice.stale" | "db.busy") && tries < 3 => {
                continue;
            }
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
         reviewed_advance = IF ($invoice_payment.reviewed ?? NONE) != NONE THEN type::record('invoice_down_payment', $invoice_payment.reviewed) ELSE NONE END,
         base_settled = $invoice_payment.base_settled,
         base_cash = $invoice_payment.base_cash,
         cash_rate = IF ($invoice_payment.cash_rate ?? NONE) = NONE THEN NONE
             ELSE type::decimal($invoice_payment.cash_rate) END,
         created_by = type::record('app_user', $invoice_payment.by);";

pub(crate) async fn payment_write(ctx: &Ctx, input: NewPayment) -> Result<PaymentWrite> {
    checked_payment(ctx, input, None).await
}

pub(crate) async fn checked_payment(
    ctx: &Ctx,
    input: NewPayment,
    reviewed: Option<&str>,
) -> Result<PaymentWrite> {
    let handle = ctx.handle();
    let invoice = crate::invoices::get(handle, &input.id).await?;
    super::receivable(&invoice)?;
    let places = u32::try_from(invoice.row.places).unwrap_or(2);
    if input.amount <= Decimal::ZERO {
        return Err(AppError::new("invoice.amount_must_be_positive").on_field("amount"));
    }
    if input.amount.scale() > places && input.amount.normalize().scale() > places {
        return Err(AppError::new("invoice.amount_places")
            .with("places", places.to_string())
            .on_field("amount"));
    }
    if input.amount > invoice.open && reviewed.is_none() {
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
    let standing = crate::allocation::standing(handle, &invoice, None).await?;
    let settled = standing.takes(crate::allocation::minor(input.amount, places)?)?;
    let cash_rate = if invoice
        .row
        .currency
        .eq_ignore_ascii_case(&invoice.row.base_currency)
    {
        None
    } else {
        Some(
            rate_of(handle, &invoice.row.currency, &paid_on)
                .await
                .map_err(|err| err.on_field("paidOn"))?,
        )
    };
    let cash = match (cash_rate, standing.rate) {
        // Only live instalments share rounding.
        (Some(paid), Some(issued))
            if standing.credits.lines.is_empty()
                && invoice.gross != invoice.withheld
                && (input.amount < invoice.open || !invoice.paid.is_zero()) =>
        {
            let difference = crate::allocation::converted(
                input.amount,
                Some(paid - issued),
                standing.base_places,
            )?;
            crate::allocation::plus(settled, difference)?
        }
        _ => crate::allocation::converted(input.amount, cash_rate, standing.base_places)?,
    };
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
            "reviewed":reviewed,
            "by": ctx.principal().user,
        }),
        id,
    })
}

/// A payment that was a mistake stops counting; the row stays, with who voided
/// it, when and why. One with a refund is refused: its money came in.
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
    let voided = payment(handle, &id).await?;
    crate::down::refresh_paid_advance(ctx, &voided.invoice).await;
    Ok(voided)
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
     LET $moved = (UPDATE type::record('invoice', $voided_payment.invoice) SET version = version + 1,
         settlement_fx = array::concat(settlement_fx ?? [], $voided_payment.differences),
         reversal_closings = IF array::len($voided_payment.closings) = 0 THEN reversal_closings
             ELSE array::concat(reversal_closings ?? [], $voided_payment.closings) END
         WHERE version = $voided_payment.seen AND ($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies) RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"invoice.stale\",\"field\":\"version\"}' };";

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
    // Voiding takes back the whole payment; part of it is given back already.
    if !found.voidable {
        return Err(AppError::new("invoice.payment_has_refunds").on_field("id"));
    }
    let reason = tidy(input.void_reason)
        .ok_or_else(|| AppError::new("invoice.void_needs_a_reason").on_field("voidReason"))?;
    let invoice = crate::invoices::get(handle, &found.invoice).await?;
    let mut standing = crate::allocation::standing(handle, &invoice, Some(&found.id)).await?;
    let lines = crate::allocation::reversible(&invoice.lines, standing.places)?;
    let closings = standing.adjust(
        &format!("void_payment:{}", found.id),
        None,
        &lines,
        &ctx.today().to_string(),
        crate::allocation::words(ctx.language(), &invoice, &standing.credits),
    )?;
    let differences = standing.closing_fx(
        0,
        0,
        format!("void_payment:{}", found.id),
        &ctx.today().to_string(),
    )?;
    Ok(serde_json::json!({
        "seen": standing.version,
        "differences": differences,
        "closings": closings,
        "id": found.id,
        "invoice": found.invoice,
        "by": ctx.principal().user,
        "reason": reason,
    }))
}

/// A refund and its payment's invoice's version, moved from the one the
/// refund's share of the receivable was worked out at (`seen`): a document
/// recorded in between refuses it as stale, so two never move the same kurus.
/// The payment's row is not written. The database refuses a refund past what
/// the payment holds, or of a voided one (`invoice_refund_within_what_is_held`).
pub(crate) const REFUND_RECORDED: &str =
    "LET $moved = (UPDATE type::record('invoice', $invoice_refund.invoice) SET version = version + 1
         WHERE version = $invoice_refund.seen
           AND ($xl_open = true OR record::id(company ?? type::record('company', 'the')) IN $xl_companies)
         RETURN VALUE id);
     IF array::len($moved) = 0 { THROW '{\"code\":\"invoice.stale\",\"field\":\"version\"}' };
     CREATE type::record('invoice_refund', $invoice_refund.id) SET
         invoice = type::record('invoice', $invoice_refund.invoice),
         payment = type::record('invoice_payment', $invoice_refund.payment),
         amount = type::decimal($invoice_refund.amount),
         refunded_on = $invoice_refund.refunded_on,
         base_settled = $invoice_refund.base_settled,
         base_cash = $invoice_refund.base_cash,
         cash_rate = IF ($invoice_refund.cash_rate ?? NONE) = NONE THEN NONE
             ELSE type::decimal($invoice_refund.cash_rate) END,
         created_by = type::record('app_user', $invoice_refund.by);";

/// A payment as a refund of it is worked out: what it took and brought, and
/// what its refunds took of that.
#[derive(Deserialize, SurrealValue)]
struct Refundable {
    amount: Decimal,
    held: Decimal,
    live: bool,
    base_cash: i64,
    cash_rate: Option<Decimal>,
    given: Vec<PreviousRefund>,
}

#[derive(Deserialize, SurrealValue)]
struct PreviousRefund {
    amount: Decimal,
    cash_rate: Option<Decimal>,
}

async fn refundable(handle: &Handle, id: &str) -> Result<Refundable> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT amount, held, voided_at = NONE AS live, base_cash, cash_rate,
                    (SELECT amount, cash_rate FROM invoice_refund
                         WHERE payment = type::record('invoice_payment', $id) AND {THROUGH_INVOICE}) AS given
             FROM type::record('invoice_payment', $id) WHERE {THROUGH_INVOICE}",
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Refundable> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("invoice.no_such_payment").on_field("id"))
}

/// A refund checked and written down, not yet run: the values
/// `REFUND_RECORDED` reads as `$invoice_refund`. It is dated today. What it
/// puts back on the receivable is the allocation rule moved back by its
/// amount. Refunds at the payment rate share its cash cumulatively.
/// A different rate converts only this refund, even at the invoice rate.
pub(crate) async fn refund_write(
    ctx: &Ctx,
    id: &str,
    amount: Decimal,
) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let of = payment(handle, id).await?;
    // The invoice is read first, its version with it: what moves it after
    // this refuses the write as stale.
    let invoice = crate::invoices::get(handle, &of.invoice).await?;
    let paid = refundable(handle, &of.id).await?;
    if !paid.live {
        return Err(AppError::new("invoice.already_voided").on_field("voidReason"));
    }
    if amount <= Decimal::ZERO || amount > paid.held {
        return Err(AppError::new("invoice.refund_more_than_payment").on_field("amount"));
    }
    let row = &invoice.row;
    let places = u32::try_from(row.places).unwrap_or(2);
    let standing = crate::allocation::standing(handle, &invoice, None).await?;
    let back = crate::allocation::minor(amount, places)?;
    let settled = standing.gives_back(back)?;
    let refunded_on = ctx.today().to_string();
    let cash_rate = if row.currency.eq_ignore_ascii_case(&row.base_currency) {
        None
    } else {
        Some(rate_of(handle, &row.currency, &refunded_on).await?)
    };
    let amount_paid = crate::allocation::minor(paid.amount, places)?;
    let receipt = crate::allocation::Receipt {
        amount: amount_paid,
        cash: if cash_rate.is_none() {
            amount_paid
        } else {
            paid.base_cash
        },
        rate: paid.cash_rate,
        returned_at_rate: paid
            .given
            .iter()
            .filter(|refund| refund.cash_rate == paid.cash_rate)
            .try_fold(0, |sum, refund| {
                crate::allocation::plus(sum, crate::allocation::minor(refund.amount, places)?)
            })?,
    };
    let cash = receipt.refund_cash(back, places, cash_rate, standing.base_places)?;
    Ok(serde_json::json!({
        "id": ids::new_id(),
        "invoice": row.id,
        "payment": of.id,
        "amount": amount.normalize().to_string(),
        "refunded_on": refunded_on,
        "base_settled": settled,
        "base_cash": cash,
        "cash_rate": cash_rate.map(|rate| rate.normalize().to_string()),
        "seen": standing.version,
        "by": ctx.principal().user,
    }))
}

/// The rate of a day, the latest typed on or before it. None at all is
/// refused by name: the invoice's rate in its place would hide the difference.
async fn rate_of(handle: &Handle, currency: &str, day: &str) -> Result<Decimal> {
    xlarge_module_currency::published::rate_on(handle, currency, day)
        .await?
        .map(|found| found.rate)
        .ok_or_else(|| {
            AppError::new("invoice.no_rate_for_the_day")
                .with("currency", currency)
                .with("day", day)
        })
}
