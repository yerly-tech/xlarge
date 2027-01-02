//! A closed request is evidence of money received, never permission to deliver.
//! Re-read the evidence and the order on the press, then claim it in one write.

use super::{
    finish, orders,
    rows::{self, THROUGH_PAYMENT},
};
use xlarge_module_sales::published::{self as sales, OrderPrepay};
use xlarge_platform::company::{READ_AND, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

pub(super) struct Late {
    pub head: OrderPrepay,
    pub paid: i64,
    pub refusal: Option<&'static str>,
    payment: String,
    version: i64,
    provider_order: Option<String>,
}

pub(super) async fn find(
    ctx: &Ctx,
    id: &str,
    provider_order: Option<String>,
) -> Result<Option<Late>> {
    let row = rows::settled(ctx.handle(), id).await?;
    let mut document = row.document_id.as_str();
    // A separate provider line can itself refer to a retired request.
    while let Some((original, _)) = document
        .strip_prefix("closed:")
        .and_then(|s| s.rsplit_once(':'))
    {
        document = original;
    }
    let order = match row.document_kind.as_str() {
        "order" => document.to_owned(),
        "quote" => {
            let quote = sales::quote_to_pay(ctx.handle(), document).await?;
            let Some(order) = quote.order else {
                return Ok(None);
            };
            order
        }
        _ => return Ok(None),
    };
    let head = match sales::order_prepay(ctx.handle(), &order).await {
        Ok(head) => head,
        Err(err) if err.status == 404 || err.code == "sales.order_has_no_lines" => return Ok(None),
        Err(err) => return Err(err),
    };
    if head.company != super::transaction_company(ctx, id).await? {
        return Ok(None);
    }
    let paid = orders::received(ctx, &head, "").await?;
    let asked = head.advance_minor.unwrap_or(head.gross_minor);
    let refusal = if head.state == "cancelled" {
        Some("payment.order_cancelled")
    } else if row.state == "partly_refunded" {
        Some("payment.late_refunded")
    } else if head.state != "draft" || orders::covered(asked, paid) {
        Some("payment.advance_paid")
    } else if head.currency != row.currency {
        Some("payment.order_currency")
    } else if row.amount_kurus > head.gross_minor - paid {
        Some("payment.quote_review")
    } else {
        None
    };
    Ok(Some(Late {
        head,
        paid,
        refusal,
        payment: row.id,
        version: row.version,
        provider_order,
    }))
}

pub async fn apply_late(ctx: &Ctx, reference: &str) -> Result<()> {
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    if ctx.principal().is_system() {
        return Err(AppError::new("payment.needs_a_person"));
    }
    super::ask_before_the_money(ctx, "order")?;
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
        "SELECT VALUE record::id(payment) FROM type::record('payment_try',$reference)
         WHERE state='paid' AND unplaced='payment.paytr_closed' AND returned_at=NONE AND dealt_at=NONE AND {THROUGH_PAYMENT};
         SELECT VALUE record::id(id) FROM type::record('payment_transaction',$reference)
         WHERE dealt_at=NONE AND invoice_payment=NONE AND ((provider='transfer' AND state='failed' AND unrecorded='payment.transfer_retired')
          OR (provider='iyzico' AND state='done' AND unrecorded='payment.iyzico_late')) {READ_AND}",
        ))
        .bind(("reference", reference.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await?;
    let provider: Option<String> = response.take(0)?;
    let transaction: Option<String> = response.take(1)?;
    let Some(id) = provider.as_ref().or(transaction.as_ref()) else {
        return Ok(());
    };
    let Some(late) = find(ctx, id, provider.as_ref().map(|_| reference.to_owned())).await? else {
        return Err(AppError::new("payment.quote_review"));
    };
    if let Some(code) = late.refusal {
        return Err(AppError::new(code));
    }
    let order = &late.head;
    // A replacement request can still be open for the old balance. Retire it
    // with the claim so a later transfer to that request also needs review.
    let write = ctx
        .handle()
        .guarded(format!(
            "LET $late = (UPDATE type::record('payment_transaction',$payment) SET
            state='done', document_kind='order', document_id=$target, advance_due=true,
            done_on=done_on ?? $today, unrecorded=NONE, version+=1,
            provider_ref=$provider_order ?? provider_ref
         WHERE version=$seen AND dealt_at=NONE AND invoice_payment=NONE AND
          (unrecorded IN ['payment.transfer_retired','payment.iyzico_late'] OR
           ($from_provider AND provider='paytr' AND state IN ['failed','pending'])) {READ_AND}
         RETURN VALUE id);
         IF array::len($late)=0 {{THROW '{{\"code\":\"payment.stale\"}}'}};
         IF $from_provider {{
            LET $claimed=(UPDATE type::record('payment_try',$provider_order) SET unplaced=NONE
                WHERE payment IN $late AND state='paid' AND unplaced='payment.paytr_closed'
                  AND returned_at=NONE AND dealt_at=NONE AND {THROUGH_PAYMENT} RETURN VALUE id);
            IF array::len($claimed)=0 {{THROW '{{\"code\":\"payment.stale\"}}'}}
         }};
         UPDATE payment_transaction SET state='failed', version+=1,
            document_id=string::concat('closed:',document_id,':',record::id(id))
         WHERE document_kind='order' AND document_id=$target AND state='pending'
           AND (company ?? company:the)=type::record('company',$company) {READ_AND};",
        ))
        .bind("payment", &late.payment)
        .bind("target", &order.id)
        .bind("company", &order.company)
        .bind("seen", late.version)
        .bind("today", ctx.today().to_string())
        .bind("from_provider", late.provider_order.is_some())
        .bind("provider_order", late.provider_order)
        .bind("xl_open", open)
        .bind("xl_companies", companies);
    match sales::require_waiting_order(write, order).run().await {
        Ok(_) => {
            finish(ctx, &late.payment).await?;
            // The claim retired the old balance. Offer only what is still
            // missing, without collecting a second charge on this press.
            orders::refresh_balance(ctx, &order.id, true).await
        }
        Err(err)
            if err.code == "payment.stale"
                && rows::settled(ctx.handle(), &late.payment).await?.version != late.version =>
        {
            Ok(())
        }
        Err(err) => Err(err),
    }
}
