use super::*;
use xlarge_module_bank::{banking, model as bank};
use xlarge_module_invoice::{collections, model::Voiding};

impl Advance {
    async fn void(&self, id: String) -> Result<()> {
        let version = collections::payment(self.ctx.handle(), &id).await?.version;
        collections::void_payment(
            &self.ctx,
            Voiding {
                id,
                version,
                void_reason: Some("Wrong receipt".into()),
            },
        )
        .await?;
        Ok(())
    }

    async fn transfers(&self) -> Result<()> {
        let h = self.ctx.handle();
        xlarge_module_bank::migrate(h).await?;
        h.guarded("CREATE bank_account SET name='Lira', bank='Bank', iban='TR330006100519786457841326', currency='TRY', ledger_account='102';
        CREATE payment_provider:transfer SET kind='transfer',enabled=true,live=false;
        CREATE payment_iban SET currency='TRY',iban='TR330006100519786457841326', company=company:the").run().await?;
        Ok(())
    }

    async fn draft_with(&self, held: &str) -> Result<()> {
        assert_eq!(
            orders::get(&self.ctx, &self.order).await?.row.state,
            "draft"
        );
        let text = engine::order_instructions(&self.ctx, &self.order)
            .await?
            .expect("advance instructions");
        assert!(text.contains(held), "{text}");
        Ok(())
    }
    async fn cancel_order(&self) -> Result<()> {
        let before = orders::get(&self.ctx, &self.order).await?;
        orders::cancel(
            &self.ctx,
            At {
                id: self.order.clone(),
                version: before.row.version,
            },
        )
        .await?;
        Ok(())
    }
}

async fn corrected() -> Result<Advance> {
    wire_refresh();
    let a = booked_part().await?;
    a.void(a.link().await?.expect("booked receipt")).await?;
    Ok(a)
}

#[tokio::test]
async fn manual_replacement_counts_once() -> Result<()> {
    let a = corrected().await?;
    a.manual("24").await?;
    a.draft_with("12.00").await
}

#[tokio::test]
async fn matched_replacement_counts_once() -> Result<()> {
    let a = corrected().await?;
    a.transfers().await?;
    let line = banking::add_line(
        &a.ctx,
        bank::NewLine {
            account: "Lira".into(),
            day: a.ctx.today().to_string(),
            amount: d("24"),
            description: Some("Advance".into()),
            bank_id: None,
            direction: None,
            counterparty: None,
            balance: None,
        },
    )
    .await?;
    let matched = banking::confirm(
        &a.ctx,
        bank::Matching {
            id: line.id,
            version: line.version,
            invoice: a.invoice().await?.row.id,
        },
    )
    .await?;
    a.draft_with("12.00").await?;
    let request = engine::take_order(&a.ctx, &a.order, 3600, "TRY").await?;
    assert_eq!(request.amount_kurus, 1200);
    banking::undo(
        &a.ctx,
        bank::At {
            id: matched.id,
            version: matched.version,
        },
    )
    .await?;
    let amounts: Vec<i64> = a
        .ctx
        .handle()
        .conn()
        .query("SELECT VALUE amount_kurus FROM payment_transaction WHERE state='pending'")
        .await?
        .take(0)?;
    assert_eq!(amounts, [3600]);
    Ok(())
}

#[tokio::test]
async fn void_then_lower_advance_holds_nothing() -> Result<()> {
    let a = corrected().await?;
    a.ctx
        .handle()
        .guarded("UPDATE sales_order SET prepayment_percent=20,version+=1")
        .run()
        .await?;
    engine::refresh_order(&a.ctx, &a.order).await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    Ok(())
}

#[tokio::test]
async fn concurrent_replacements_cannot_confirm_short() -> Result<()> {
    let a = corrected().await?;
    let (left, right) = tokio::join!(a.manual("24"), a.manual("24"));
    assert_ne!(left.is_ok(), right.is_ok());
    assert_eq!(a.invoice().await?.paid, d("24"));
    a.draft_with("12.00").await
}

#[tokio::test]
async fn void_after_refund_is_refused_and_keeps_only_the_balance() -> Result<()> {
    let a = booked_part().await?;
    engine::refund(&a.ctx, &a.id, 600).await?;
    assert_eq!(
        a.void(a.link().await?.expect("booked receipt"))
            .await
            .expect_err("refunded receipt cannot be voided")
            .code,
        "invoice.payment_has_refunds"
    );
    a.draft_with("18.00").await
}

#[tokio::test]
async fn typed_before_delivery_does_not_add_to_the_payment() -> Result<()> {
    wire_refresh();
    let a = Advance::pending("TRY").await?;
    a.ctx.handle().guarded("UPDATE payment_transaction SET amount_kurus=2400,provider='paytr',state='done',advance_due=true,version+=1").run().await?;
    assert!(
        stopped_after(numbered, engine::collect(&a.ctx, &a.id))
            .await
            .is_none()
    );
    a.manual("24").await?;
    engine::paytr_ask(&a.ctx).await?;
    a.draft_with("12.00").await?;
    assert_eq!(a.invoice().await?.payments.len(), 1);
    a.ctx
        .handle()
        .guarded("UPDATE sales_order SET prepayment_percent=20,version+=1")
        .run()
        .await?;
    engine::refresh_order(&a.ctx, &a.order).await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    engine::take_order(&a.ctx, &a.order, 2400, "TRY").await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    Ok(())
}

#[tokio::test]
async fn cancelled_top_up_remains_after_the_order_payment_is_refunded() -> Result<()> {
    let a = booked_part().await?;
    engine::refund(&a.ctx, &a.id, 600).await?;
    let extra = a.manual("6").await?;
    a.cancel_order().await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.iter().map(|r| r.amount).sum::<Decimal>(), d("24"));
    engine::refund(&a.ctx, &a.id, 1800).await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].amount, d("6"));
    assert_eq!(list[0].order, extra);
    a.void(extra).await?;
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn cancelled_void_leaves_review() -> Result<()> {
    let a = corrected().await?;
    a.cancel_order().await?;
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}
#[tokio::test]
async fn void_top_up_replaces_the_open_request() -> Result<()> {
    wire_refresh();
    let a = booked_part().await?;
    a.transfers().await?;
    engine::refund(&a.ctx, &a.id, 600).await?;
    let extra = a.manual("6").await?;
    let request = engine::take_order(&a.ctx, &a.order, 3600, "TRY").await?;
    assert_eq!(request.amount_kurus, 1200);
    a.void(extra).await?;
    let amounts: Vec<i64> = a
        .ctx
        .handle()
        .conn()
        .query("SELECT VALUE amount_kurus FROM payment_transaction WHERE state='pending'")
        .await?
        .take(0)?;
    assert_eq!(amounts, [1800]);
    Ok(())
}

#[tokio::test]
async fn confirm_after_all_parts_refunded_and_replaced() -> Result<()> {
    wire_refresh();
    let mut a = booked_part().await?;
    a.ctx
        .handle()
        .guarded("UPDATE sales_order SET prepayment_percent=20,version+=1")
        .run()
        .await?;
    engine::refund(&a.ctx, &a.id, 2400).await?;
    let token = identity::sign_in(a.ctx.handle(), "owner@acme.test", PASSWORD)
        .await?
        .token;
    xlarge_platform::entitlement::mark_read_only(
        &a.db.platform().await?,
        "acme",
        &["sales".into()],
    )
    .await?;
    let seller = Ctx::open(&a.db, &Store::in_memory(), "acme", &token).await?;
    assert!(seller.is_read_only("sales"));
    a.ctx = seller;
    a.manual("24").await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    xlarge_platform::entitlement::grant(&a.db, "acme", "sales", None, None).await?;
    a.ctx = Ctx::open(&a.db, &Store::in_memory(), "acme", &token).await?;
    engine::take_order(&a.ctx, &a.order, 2400, "TRY").await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    Ok(())
}

#[tokio::test]
async fn booked_invoice_link_survives_failed_order_refresh() -> Result<()> {
    let a = booked_part().await?;
    engine::refund(&a.ctx, &a.id, 600).await?;
    a.ctx.handle().guarded("UPDATE sales_order SET prepayment_percent=20,version+=1;
    CREATE payment_transaction:extra SET provider='transfer',document_kind='invoice',document_id=$bill,link='extra',amount_kurus=600,currency='TRY'").bind("bill",a.invoice().await?.row.id).run().await?;
    a.ctx.handle().conn().query("DEFINE EVENT reject_confirmation ON sales_order WHEN $after.state='confirmed' THEN { THROW 'temporarily unavailable' }").await?.check()?;
    assert_eq!(engine::confirm(&a.ctx, "extra").await?.state, "done");
    assert_eq!(a.invoice().await?.paid, d("24"));
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    a.ctx
        .handle()
        .conn()
        .query("REMOVE EVENT reject_confirmation ON sales_order")
        .await?
        .check()?;
    engine::paytr_ask(&a.ctx).await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    Ok(())
}

#[tokio::test]
async fn booked_currency_survives_edits_and_cancellation() -> Result<()> {
    let a = booked_part().await?;
    a.rate("41").await?;
    a.change_currency("USD").await?;
    a.draft_with("24.00 TRY").await?;
    a.draft_with("36.00 USD").await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].amount, d("24"));
    assert_eq!(list[0].currency, "TRY");
    a.change_currency("TRY").await?;
    a.draft_with("12.00 TRY").await?;
    a.change_currency("USD").await?;
    a.cancel_order().await?;
    assert_eq!(engine::look_at(&a.ctx).await?[0].amount, d("24"));
    engine::refund(&a.ctx, &a.id, 2400).await?;
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn foreign_advance_is_not_deducted_as_local_money() -> Result<()> {
    let a = booked_part().await?;
    a.rate("41").await?;
    a.change_currency("USD").await?;
    a.ctx.handle().guarded("CREATE payment_transaction:dollars SET provider='transfer',document_kind='order',document_id=$order,link='dollars',amount_kurus=3600,currency='USD'").bind("order",&a.order).run().await?;
    engine::confirm(&a.ctx, "dollars").await?;
    let bill = invoices::from_order(&a.ctx, &a.order).await?;
    assert_eq!(bill.gross, d("84"));
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].currency, "TRY");
    Ok(())
}
mod answers;
