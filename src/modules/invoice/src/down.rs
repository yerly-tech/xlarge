//! A down-payment invoice, and the one deduction of it (spec 191).
//!
//! The gross is the paid minor units. VAT is split from that gross at the
//! order's main rate, half up, so the gross stays exact. The final invoice
//! keeps every unit price and adds one negative line per down-payment
//! invoice. The database admits that deduction once.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};

use crate::model::{Invoice, Issuing};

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
    let order = xlarge_module_sales::published::order_prepay(ctx.handle(), order_id).await?;
    issue_down_payment_checked(ctx, &order, payment_id, gross_minor, std::convert::identity).await
}

/// The engine supplies the same payment check for drafting and for issuing.
/// A replay can find a draft if the first run stopped before numbering it.
pub async fn issue_down_payment_checked<'a>(
    ctx: &'a Ctx,
    order: &xlarge_module_sales::published::OrderPrepay,
    payment_id: &str,
    gross_minor: i64,
    check: impl Fn(Guarded<'a>) -> Guarded<'a>,
) -> Result<String> {
    let payment_id = payment_id.trim();
    if payment_id.is_empty() || gross_minor <= 0 {
        return Err(AppError::new("invoice.down_payment_empty").on_field("amount"));
    }
    let id = match linked(ctx.handle(), payment_id).await? {
        Some(id) => id,
        None => claim(ctx, order, payment_id, gross_minor, &check).await?,
    };
    ensure_issued(ctx, &id, &order.id, gross_minor, check).await
}

/// The payment transaction supplies the ids it just stopped in
/// `$stopped_payments`. Issued advances and their deductions stay intact.
pub fn discard_unissued_advances<'a>(handle: &Handle, write: Guarded<'a>) -> Guarded<'a> {
    let (open, companies) = company::bound(handle);
    let drop_draft = crate::invoices::DROP_DRAFT;
    write.and(format!(
        "FOR $stopped IN $stopped_payments {{
             LET $advance = (SELECT VALUE invoice FROM type::record('invoice_down_payment', record::id($stopped)))[0];
             FOR $draft_id IN (SELECT VALUE record::id(id) FROM invoice
                 WHERE id = $advance AND state = 'draft' AND kind = 'down_payment'{READ_AND}) {{
                 {drop_draft}
             }};
         }}"
    ))
    .bind("xl_open", open)
    .bind("xl_companies", companies)
}

/// Deduct each matching-currency down payment of this order onto the final invoice.
/// Nothing to deduct is a success. A down payment already deducted is refused.
pub async fn deduct_down_payments(ctx: &Ctx, invoice_id: &str, order_id: &str) -> Result<()> {
    let (open, companies) = company::bound(ctx.handle());
    let mut response = ctx.handle().company_read().conn().query(format!(
            "LET $target=(SELECT currency, company FROM ONLY type::record('invoice',$target_id) WHERE {READ_IN});
             SELECT VALUE record::id(id) FROM invoice WHERE kind='down_payment' AND state='issued'
             AND currency=$target.currency AND (company ?? company:the)=($target.company ?? company:the)
             AND id IN (SELECT VALUE invoice FROM invoice_down_payment WHERE order=type::record('sales_order',$order)) {READ_AND}"
        )).bind(("target_id",invoice_id.to_owned())).bind(("xl_open",open)).bind(("xl_companies",companies))
        .bind(("order", order_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let downs: Vec<String> = response.take(1).map_err(AppError::from)?;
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
             FROM ONLY type::record('invoice_down_payment', $payment) WHERE record::exists(invoice)",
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

/// The draft, its one line and the payment's unique record commit together.
/// A competing CREATE rolls back the whole draft. Only an older build could
/// have left an unclaimed draft on this order.
async fn claim<'a>(
    ctx: &'a Ctx,
    order: &xlarge_module_sales::published::OrderPrepay,
    payment_id: &str,
    gross_minor: i64,
    check: impl FnOnce(Guarded<'a>) -> Guarded<'a>,
) -> Result<String> {
    let gross = xlarge_module_sales::published::money_of(gross_minor, order.places);
    let (id, places, draft, needs_line) = if let Some(id) = orphan(ctx.handle(), &order.id).await? {
        let old = crate::invoices::get(ctx.handle(), &id).await?;
        if !old.lines.is_empty()
            && (old.lines.len() != 1 || old.lines[0].row.signed_gross != Some(gross))
        {
            return Err(AppError::new("invoice.down_payment_is_one_line").on_field("lines"));
        }
        let draft = crate::invoices::onto(ctx.handle(), &old.row).and(format!(
            "IF array::len(SELECT id FROM invoice_down_payment
                WHERE invoice = type::record('invoice', $invoice)) > 0 {{
                THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}'
             }};
             UPDATE type::record('invoice', $invoice) SET version += 1 WHERE {READ_IN};"
        ));
        (
            id,
            u32::try_from(old.row.places).unwrap_or(2),
            draft,
            old.lines.is_empty(),
        )
    } else {
        let (id, places, draft) = crate::invoices::draft_down_payment(ctx, order).await?;
        (id, places, draft, true)
    };
    let description = words(ctx);
    crate::invoices::fits(gross, places, &description, &order.currency)?;
    let (net, _) = split_signed(gross, order.vat_rate, places)?;
    let draft = if needs_line {
        draft.and(
            "CREATE invoice_line SET
                 invoice = type::record('invoice', $invoice), position = 1, product = NONE,
                 description = $description, qty = 1dec, unit = NONE,
                 line_kind = 'down_payment',
                 unit_price = type::decimal($net), discount = 0dec,
                 vat_code = $vat_code, vat_rate = type::decimal($rate),
                 signed_gross = type::decimal($gross),
                 withholding_code = NONE, withholding_fraction = NONE;",
        )
    } else {
        draft
    };
    let written = check(draft)
        .and(
            "-- A draft deleted by an older build may have left its claim.
             DELETE type::record('invoice_down_payment', $payment) WHERE !record::exists(invoice);
             CREATE type::record('invoice_down_payment', $payment) SET
                 invoice = type::record('invoice', $invoice),
                 order = type::record('sales_order', $order),
                 gross_minor = $minor, rate = type::decimal($rate);",
        )
        .bind("invoice", &id)
        .bind("description", description)
        .bind("net", net.to_string())
        .bind("rate", order.vat_rate.to_string())
        .bind("vat_code", &order.vat_code)
        .bind("gross", gross.to_string())
        .bind("payment", payment_id)
        .bind("order", &order.id)
        .bind("minor", gross_minor)
        .run()
        .await;
    match written {
        Ok(_) => Ok(id),
        Err(err)
            if matches!(err.code.as_str(), "db.duplicate" | "invoice.stale")
                || err.code.contains("exists") =>
        {
            linked(ctx.handle(), payment_id).await?.ok_or(err)
        }
        Err(err) => Err(err),
    }
}

async fn ensure_issued<'a>(
    ctx: &'a Ctx,
    invoice_id: &str,
    order_id: &str,
    gross_minor: i64,
    check: impl FnOnce(Guarded<'a>) -> Guarded<'a>,
) -> Result<String> {
    let invoice = crate::invoices::get(ctx.handle(), invoice_id).await?;
    if invoice.row.state != "draft" {
        return Ok(invoice.row.id);
    }
    let issued = crate::invoices::issue_checked(
        ctx,
        Issuing {
            id: invoice.row.id,
            version: invoice.row.version,
            rate: None,
        },
        None,
        Some((order_id, gross_minor)),
        check,
    )
    .await;
    match issued {
        Ok(issued) => Ok(issued.row.id),
        Err(err)
            if matches!(err.code.as_str(), "invoice.stale" | "invoice.not_a_draft")
                && crate::invoices::get(ctx.handle(), invoice_id).await?.issued =>
        {
            Ok(invoice_id.to_string())
        }
        Err(err) => Err(err),
    }
}

/// A manual issue takes the order and amount from the payment's claim.
pub(crate) async fn check_draft(
    handle: &Handle,
    draft: &Invoice,
    payment: Option<(&str, i64)>,
) -> Result<()> {
    let mismatch = || AppError::new("invoice.down_payment_mismatch");
    let order_id = draft.row.sales_order.as_deref().ok_or_else(mismatch)?;
    let minor = match payment {
        Some((id, amount)) if id == order_id => amount,
        Some(_) => return Err(mismatch()),
        None => {
            let claimed: Option<i64> = handle
                .conn()
                .query(
                    "SELECT VALUE gross_minor FROM invoice_down_payment
                     WHERE invoice = type::record('invoice', $id)
                       AND order = type::record('sales_order', $order)",
                )
                .bind(("id", draft.row.id.clone()))
                .bind(("order", order_id.to_string()))
                .await
                .and_then(|mut rows| rows.take(0))
                .map_err(AppError::from)?;
            // An earlier version's draft has no claim to hold it to.
            let Some(minor) = claimed else {
                return if draft.lines.is_empty() {
                    Err(AppError::new("invoice.empty").on_field("lines"))
                } else {
                    Ok(())
                };
            };
            minor
        }
    };
    let order = xlarge_module_sales::published::order_prepay(handle, order_id).await?;
    let gross = xlarge_module_sales::published::money_of(minor, order.places);
    if draft.row.partner != order.partner
        || draft.row.currency != order.currency
        || draft.gross != gross
        || draft.lines.len() != 1
        || draft.lines[0].row.signed_gross != Some(gross)
    {
        return Err(mismatch());
    }
    Ok(())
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

/// The payment engine supplies eligible parts and all previously linked
/// receipt ids. Restrict both the origin lookup and receipts to this order.
pub struct AdvanceBills;
pub const ADVANCE_BILLS: AdvanceBills = AdvanceBills;

impl std::fmt::Display for AdvanceBills {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "SELECT VALUE id FROM invoice WHERE kind='down_payment' AND state='issued'
             AND currency=$advance_currency AND sales_order=type::record('sales_order',$advance_id)
             AND (company ?? company:the)=type::record('company',$advance_company) {READ_AND}"
        )
    }
}

pub const ADVANCE_RECEIPTS: &str = "
    LET $awaiting = (SELECT VALUE invoice FROM invoice_down_payment
        WHERE invoice IN $advance_bills AND record::id(id) IN $unwritten.key);
    LET $live = (SELECT record::id(id) AS receipt, <int>(held * $factor) AS amount,
            created_at, invoice IN $awaiting AS uncertain
        FROM invoice_payment WHERE invoice IN $advance_bills AND held > 0dec
        AND (record::id(id) NOT IN $linked OR record::id(id) IN $parts.receipt))";

/// A concurrent receipt, void or refund writes the same invoice.
pub fn guard_advance_collections(write: Guarded<'_>) -> Guarded<'_> {
    write.and(format!(
        "UPDATE invoice SET version+=1 WHERE id IN $advance_bills {READ_AND}"
    ))
}

pub async fn advance_invoice(
    handle: &Handle,
    transaction: &str,
    order: &str,
    company: &str,
    currency: &str,
) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let id: Option<String> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice WHERE kind='down_payment' AND state='issued'
         AND id=type::record('invoice_down_payment',$transaction).invoice
         AND sales_order=type::record('sales_order',$order) AND currency=$currency
         AND (company ?? company:the)=type::record('company',$company) {READ_AND}"
        ))
        .bind(("transaction", transaction.to_owned()))
        .bind(("order", order.to_owned()))
        .bind(("company", company.to_owned()))
        .bind(("currency", currency.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(0)?;
    id.ok_or_else(|| AppError::new("invoice.not_issued"))
}

pub async fn advance_order(handle: &Handle, invoice: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    Ok(handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(sales_order) FROM ONLY type::record('invoice',$invoice)
         WHERE kind='down_payment' AND state='issued' AND sales_order!=NONE AND {READ_IN}"
        ))
        .bind(("invoice", invoice.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(0)?)
}

/// A committed payment must not be retried if refreshing the order fails.
/// The payment recovery pass checks booked advances again.
pub async fn refresh_paid_advance(ctx: &Ctx, invoice: &str) {
    if !ctx.workspace_has("payment") {
        return;
    }
    match advance_order(ctx.handle(), invoice).await {
        Ok(Some(id)) => xlarge_module_sales::published::refresh_advance(ctx, &id).await,
        Ok(None) => {}
        Err(err) => tracing::warn!(code=%err.code,"advance refresh deferred"),
    }
}
