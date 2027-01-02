//! Resolve a receipt entered before settlement. The transaction version
//! fences both answers against each other and against a concurrent refund.
use super::{READ_AND, bound, invoice_payment_for, orders, rows};
use xlarge_platform::{
    context::Ctx,
    error::{AppError, Result},
};

pub async fn resolve_advance(ctx: &Ctx, id: &str, same: bool) -> Result<()> {
    xlarge_platform::gate::reached(xlarge_platform::gate::Gate::Money)?;
    if ctx.principal().is_system() || ctx.principal().portal.is_some() {
        return Err(AppError::new("payment.needs_a_person"));
    }
    super::ask_before_the_money(ctx, "order")?;
    let row = rows::settled(ctx.handle(), id).await?;
    if let Some(result) = answered(&row, same) {
        return result;
    }
    if row.document_kind != "order" || row.advance_due != Some(false) || row.amount_kurus <= 0 {
        return Err(AppError::conflict("payment.stale"));
    }
    let company = super::transaction_company(ctx, id).await?;
    let invoice = xlarge_module_invoice::published::advance_invoice(
        ctx.handle(),
        id,
        &row.document_id,
        &company,
        &row.currency,
    )
    .await?;
    let (open, companies) = bound(ctx.handle());
    let receipt = if same {
        None
    } else {
        Some(invoice_payment_for(ctx, &row, &invoice).await?)
    };
    let mut write = ctx.handle().guarded(format!(
        "LET $answered=(UPDATE type::record('payment_transaction',$id) SET
              dealt_kurus=IF $same THEN amount_kurus-refunded_kurus ELSE NONE END,
              dealt_at=IF $same THEN <datetime>$now ELSE NONE END,
              dealt_by=IF $same THEN type::record('app_user',$by) ELSE NONE END,
              invoice_payment=$receipt ?? NONE,
              advance_due=IF $same THEN false ELSE NONE END, version+=1
          WHERE version=$version AND document_kind='order' AND advance_due=false AND invoice_payment=NONE
          AND state IN ['done','partly_refunded'] AND dealt_at=NONE AND unrecorded=NONE
          AND (company ?? company:the)=type::record('company',$company)
          AND (provider!='paytr' OR type::record('payment_try',provider_ref ?? record::id(id)).returned_at=NONE)
          {READ_AND} RETURN VALUE id);
         IF array::len($answered)=0 {{ THROW '{{\"code\":\"payment.stale\"}}' }};"
    ))
        .bind("same",same)
        .bind("receipt",receipt.as_ref().map(|(id,_)|id.clone()))
        .bind("id",id.to_owned())
        .bind("version",row.version)
        .bind("company",company)
        .bind("xl_open",open).bind("xl_companies",companies)
        .bind("by",ctx.principal().user.clone()).bind("now",ctx.now().to_rfc3339());
    if let Some((_, written)) = receipt {
        write = write
            .and(written.statement)
            .bind(written.bind, written.values);
    }
    match write.run().await {
        Ok(_) => {
            if let Err(err) = orders::refresh_order(ctx, &row.document_id).await {
                tracing::warn!(order=%row.document_id,code=%err.code,"advance refresh deferred");
            }
            Ok(())
        }
        // Both the transaction and its invoice can have changed while
        // the seller was answering. Only a matching answer is a retry.
        Err(err) => answered(&rows::settled(ctx.handle(), id).await?, same).unwrap_or(Err(err)),
    }
}

fn answered(row: &rows::Settled, same: bool) -> Option<Result<()>> {
    if row.document_kind != "order" {
        return None;
    }
    let closed = row.advance_due == Some(false) && row.dealt;
    if !closed && row.invoice_payment.is_none() {
        return None;
    }
    Some(if closed == same {
        Ok(())
    } else if closed {
        Err(AppError::conflict("payment.advance_same"))
    } else {
        Err(AppError::conflict("payment.advance_separate"))
    })
}
