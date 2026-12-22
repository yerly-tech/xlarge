use rust_decimal::Decimal;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::invoices::tidy;
use crate::model::{NewPayment, Payment, Voiding};

use super::{PAYMENT_FIELDS, day};

const METHODS: [&str; 5] = ["cash", "transfer", "card", "cheque", "other"];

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
