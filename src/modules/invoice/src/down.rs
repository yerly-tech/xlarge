//! A down-payment invoice, and the one deduction of it (spec 191).
//!
//! The gross is the paid minor units. VAT is split from that gross at the
//! order's main rate, half up, so the gross stays exact. The final invoice
//! keeps every unit price and adds one negative line per down-payment
//! invoice. The database admits that deduction once.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Issuing;

/// Net and VAT of a signed gross, at `rate`, half up to `places`.
/// The two sum to the gross.
pub(crate) fn split_signed(
    signed: Decimal,
    rate: Decimal,
    places: u32,
) -> Result<(Decimal, Decimal)> {
    let negative = signed.is_sign_negative();
    let minor = xlarge_module_sales::published::minor_of(signed.abs(), places)?;
    let (net_minor, vat_minor) = xlarge_module_sales::published::split_gross(minor, rate);
    let mut net = xlarge_module_sales::published::money_of(net_minor, places);
    let mut vat = xlarge_module_sales::published::money_of(vat_minor, places);
    if negative {
        net = -net;
        vat = -vat;
    }
    Ok((net, vat))
}

/// Ask for what the invoice of this prepayment will need, before the money is
/// taken: afterwards the customer has paid and there is nothing to give them.
/// Writes nothing.
pub async fn check_down_payment(ctx: &Ctx, order_id: &str, gross_minor: i64) -> Result<()> {
    let order = xlarge_module_sales::published::order_prepay(ctx.handle(), order_id).await?;
    crate::invoices::check_down_payment(ctx, &order, gross_minor).await
}

/// Issue the down-payment invoice for one paid prepayment. A second call for
/// the same payment returns the invoice already written.
pub async fn issue_down_payment(
    ctx: &Ctx,
    order_id: &str,
    payment_id: &str,
    gross_minor: i64,
) -> Result<String> {
    let payment_id = payment_id.trim();
    if payment_id.is_empty() || gross_minor <= 0 {
        return Err(AppError::new("invoice.down_payment_empty").on_field("amount"));
    }
    if let Some(existing) = linked(ctx.handle(), payment_id).await? {
        return ensure_issued(ctx, &existing).await;
    }
    let order = xlarge_module_sales::published::order_prepay(ctx.handle(), order_id).await?;
    let id = match orphan(ctx.handle(), &order.id).await? {
        Some(id) => id,
        None => {
            crate::invoices::draft_down_payment(
                ctx,
                &order.partner,
                &order.currency,
                &order.salesperson,
                &order.id,
                &order.company,
            )
            .await?
        }
    };
    ensure_line(
        ctx,
        &id,
        gross_minor,
        &order.vat_code,
        order.vat_rate,
        order.places,
    )
    .await?;
    let id = link(ctx, payment_id, &id, &order.id, gross_minor, order.vat_rate).await?;
    ensure_issued(ctx, &id).await
}

/// Deduct every issued down payment of this order onto the final invoice.
/// Nothing to deduct is a success. A down payment already deducted is refused.
pub async fn deduct_down_payments(ctx: &Ctx, invoice_id: &str, order_id: &str) -> Result<()> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE record::id(invoice) FROM invoice_down_payment
             WHERE order = type::record('sales_order', $order) AND invoice.state = 'issued'",
        )
        .bind(("order", order_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let downs: Vec<String> = response.take(0).map_err(AppError::from)?;
    for down in downs {
        deduct_one(ctx, invoice_id, &down).await?;
    }
    Ok(())
}

async fn linked(handle: &Handle, payment_id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(invoice)
             FROM ONLY type::record('invoice_down_payment', $payment)",
        )
        .bind(("payment", payment_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.filter(|id| !id.is_empty()))
}

/// A draft down-payment invoice on the order that no payment owns yet.
async fn orphan(handle: &Handle, order_id: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice
             WHERE sales_order = type::record('sales_order', $order)
               AND kind = 'down_payment' AND state = 'draft'
               AND id NOT IN (SELECT VALUE invoice FROM invoice_down_payment)
               AND {READ_IN}
             ORDER BY id LIMIT 1"
        ))
        .bind(("order", order_id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// What the one line of a down-payment invoice says.
pub(crate) fn words(ctx: &Ctx) -> String {
    xlarge_platform::i18n::say_from(
        crate::dictionary,
        ctx.language(),
        "invoice.line.down_payment",
        &[],
    )
}

async fn ensure_line(
    ctx: &Ctx,
    invoice_id: &str,
    gross_minor: i64,
    vat_code: &str,
    vat_rate: Decimal,
    places: u32,
) -> Result<()> {
    let invoice = crate::invoices::get(ctx.handle(), invoice_id).await?;
    if !invoice.lines.is_empty() {
        return Ok(());
    }
    let gross = xlarge_module_sales::published::money_of(gross_minor, places);
    let description = words(ctx);
    let counted = u32::try_from(invoice.row.places).unwrap_or(2);
    crate::invoices::fits(gross, counted, &description, &invoice.row.currency)?;
    let (net, _) = split_signed(gross, vat_rate, counted)?;
    let _turn = xlarge_platform::series::hold(ctx.handle()).await;
    crate::invoices::onto(ctx.handle(), &invoice.row)
        .and(
            "CREATE invoice_line SET
                 invoice = type::record('invoice', $invoice), position = 1, product = NONE,
                 description = $description, qty = 1dec, unit = NONE,
                 line_kind = 'down_payment',
                 unit_price = type::decimal($net), discount = 0dec,
                 vat_code = $vat_code, vat_rate = type::decimal($rate),
                 signed_gross = type::decimal($gross),
                 withholding_code = NONE, withholding_fraction = NONE;",
        )
        .bind("invoice", invoice_id.to_string())
        .bind("description", description)
        .bind("net", net.to_string())
        .bind("rate", vat_rate.to_string())
        .bind("vat_code", vat_code.to_string())
        .bind("gross", gross.to_string())
        .run()
        .await?;
    Ok(())
}

async fn link(
    ctx: &Ctx,
    payment_id: &str,
    invoice_id: &str,
    order_id: &str,
    gross_minor: i64,
    rate: Decimal,
) -> Result<String> {
    let written = ctx
        .handle()
        .guarded(
            "CREATE type::record('invoice_down_payment', $payment) SET
                 invoice = type::record('invoice', $invoice),
                 order = type::record('sales_order', $order),
                 gross_minor = $gross, rate = type::decimal($rate);",
        )
        .bind("payment", payment_id.to_string())
        .bind("invoice", invoice_id.to_string())
        .bind("order", order_id.to_string())
        .bind("gross", gross_minor)
        .bind("rate", rate.to_string())
        .run()
        .await;
    match written {
        Ok(_) => Ok(invoice_id.to_string()),
        Err(err) if err.code == "db.duplicate" || err.code.contains("exists") => {
            linked(ctx.handle(), payment_id).await?.ok_or(err)
        }
        Err(err) => Err(err),
    }
}

async fn ensure_issued(ctx: &Ctx, invoice_id: &str) -> Result<String> {
    let invoice = crate::invoices::get(ctx.handle(), invoice_id).await?;
    if invoice.row.state != "draft" {
        return Ok(invoice.row.id);
    }
    let issued = crate::invoices::issue(
        ctx,
        Issuing {
            id: invoice.row.id,
            version: invoice.row.version,
            rate: None,
        },
    )
    .await?;
    Ok(issued.row.id)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct DownLine {
    unit_price: Decimal,
    signed_gross: Option<Decimal>,
    vat_code: String,
    vat_rate: Decimal,
    description: String,
}

async fn deduct_one(ctx: &Ctx, invoice_id: &str, down_id: &str) -> Result<()> {
    if deduction_exists(ctx.handle(), down_id).await? {
        return Err(AppError::new("invoice.down_payment_deducted").on_field("downPayment"));
    }
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT unit_price, signed_gross, vat_code, vat_rate, description
             FROM invoice_line
             WHERE invoice = type::record('invoice', $down) AND line_kind = 'down_payment'
             ORDER BY id LIMIT 1",
        )
        .bind(("down", down_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let line: Option<DownLine> = response.take(0).map_err(AppError::from)?;
    let line =
        line.ok_or_else(|| AppError::new("invoice.down_payment_is_one_line").on_field("lines"))?;
    let net = -line.unit_price;
    let gross = -line.signed_gross.unwrap_or(Decimal::ZERO);
    match take_off(ctx, invoice_id, down_id, &line, net, gross).await {
        // Somebody changed the draft in between: asked again of what it is
        // now, once.
        Err(err) if err.code == "invoice.stale" => {
            take_off(ctx, invoice_id, down_id, &line, net, gross).await
        }
        done => done,
    }
}

/// The advance's line on the draft and the mark that it is taken, together or
/// not at all, for the draft as it was asked whether the advance fits it.
async fn take_off(
    ctx: &Ctx,
    invoice_id: &str,
    down_id: &str,
    line: &DownLine,
    net: Decimal,
    gross: Decimal,
) -> Result<()> {
    let onto = crate::invoices::get(ctx.handle(), invoice_id).await?.row;
    crate::invoices::fits(
        gross.abs(),
        u32::try_from(onto.places).unwrap_or(2),
        &line.description,
        &onto.currency,
    )?;
    // In turn with an issue, as every new line of a draft is.
    let _turn = xlarge_platform::series::hold(ctx.handle()).await;
    let written = crate::invoices::onto(ctx.handle(), &onto)
        .and(
            "LET $taken_by = (SELECT VALUE invoice
                 FROM type::record('invoice_down_deduction', $down))[0];
             IF $taken_by != NONE AND record::exists($taken_by) {
                 THROW '{\"code\":\"invoice.down_payment_deducted\",\"field\":\"downPayment\"}';
             };
             LET $taken = SELECT VALUE position FROM invoice_line
                 WHERE invoice = type::record('invoice', $invoice);
             LET $next = IF array::len($taken) = 0 THEN 1 ELSE math::max($taken) + 1 END;
             CREATE invoice_line SET
                 invoice = type::record('invoice', $invoice), position = $next, product = NONE,
                 description = $description, qty = 1dec, unit = NONE,
                 line_kind = 'down_payment',
                 unit_price = type::decimal($net), discount = 0dec,
                 vat_code = $vat_code, vat_rate = type::decimal($rate),
                 signed_gross = type::decimal($gross),
                 down_payment = type::record('invoice', $down),
                 withholding_code = NONE, withholding_fraction = NONE;
             -- One an earlier version left for a draft that is gone.
             DELETE type::record('invoice_down_deduction', $down);
             CREATE type::record('invoice_down_deduction', $down) SET
                 invoice = type::record('invoice', $invoice),
                 down_payment = type::record('invoice', $down);",
        )
        .bind("down", down_id.to_string())
        .bind("invoice", invoice_id.to_string())
        .bind("description", line.description.clone())
        .bind("net", net.to_string())
        .bind("vat_code", line.vat_code.clone())
        .bind("rate", line.vat_rate.to_string())
        .bind("gross", gross.to_string())
        .run()
        .await;
    match written {
        Ok(_) => Ok(()),
        Err(err) if err.code == "db.duplicate" || err.code.contains("exists") => {
            Err(AppError::new("invoice.down_payment_deducted").on_field("downPayment"))
        }
        Err(err) => Err(err),
    }
}

/// Whether an invoice that is there has taken this advance off.
async fn deduction_exists(handle: &Handle, down_id: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "LET $taken_by = (SELECT VALUE invoice
                 FROM type::record('invoice_down_deduction', $down))[0];
             RETURN $taken_by != NONE AND record::exists($taken_by);",
        )
        .bind(("down", down_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<bool> = response.take(1).map_err(AppError::from)?;
    Ok(found.unwrap_or(false))
}
