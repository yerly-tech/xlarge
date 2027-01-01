use super::*;

async fn waiting_payment(typed: &str) -> Result<Advance> {
    let a = Advance::pending("TRY").await?;
    a.ctx.handle().guarded("UPDATE payment_transaction SET amount_kurus=2400,state='done',advance_due=true,version+=1").run().await?;
    assert!(
        stopped_after(numbered, engine::collect(&a.ctx, &a.id))
            .await
            .is_none()
    );
    a.manual(typed).await?;
    engine::collect(&a.ctx, &a.id).await?;
    assert!(a.link().await?.is_none());
    Ok(a)
}

#[tokio::test]
async fn confirm_waits_for_an_answer() -> Result<()> {
    let a = waiting_payment("12").await?;
    let err = engine::take_order(&a.ctx, &a.order, 3600, "TRY")
        .await
        .unwrap_err();
    assert_eq!(err.code, "payment.advance_waiting");
    assert_eq!(
        engine::look_at(&a.ctx).await?[0].why,
        "payment.advance_waiting"
    );
    Ok(())
}

#[tokio::test]
async fn partial_refund_keeps_the_question() -> Result<()> {
    let a = waiting_payment("12").await?;
    engine::refund(&a.ctx, &a.id, 600).await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].amount, d("18"));
    assert_eq!(list[0].why, "payment.advance_waiting");
    a.draft_with("18.00 TRY").await?;
    engine::resolve_advance(&a.ctx, &a.id, false).await?;
    let invoice = a.invoice().await?;
    assert_eq!(invoice.paid, d("30"));
    assert_eq!(invoice.credit, d("6"));
    a.draft_with("6.00 TRY").await
}

#[tokio::test]
async fn full_refund_leaves_the_typed_receipt_for_confirm() -> Result<()> {
    let a = waiting_payment("24").await?;
    engine::refund(&a.ctx, &a.id, 2400).await?;
    a.ctx
        .handle()
        .guarded("UPDATE sales_order SET prepayment_percent=20,version+=1")
        .run()
        .await?;
    engine::take_order(&a.ctx, &a.order, 2400, "TRY").await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    Ok(())
}

#[tokio::test]
async fn another_payment_leaves_credit_once() -> Result<()> {
    let a = waiting_payment("12").await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list[0].review_id.as_ref(), Some(&a.id));
    let resolve = || engine::resolve_advance(&a.ctx, &a.id, false);
    let (first, second) = tokio::join!(resolve(), resolve());
    first?;
    second?;
    engine::resolve_advance(&a.ctx, &a.id, true).await?;
    let bill = a.invoice().await?;
    assert_eq!(bill.paid, d("36"));
    assert_eq!(bill.credit, d("12"));
    assert_eq!(bill.payments.len(), 2);
    assert!(a.link().await?.is_some());
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn same_money_leaves_only_the_typed_receipt() -> Result<()> {
    let a = waiting_payment("12").await?;
    for same in [true, true, false] {
        engine::resolve_advance(&a.ctx, &a.id, same).await?;
    }
    a.draft_with("24.00 TRY").await?;
    assert_eq!(a.invoice().await?.paid, d("12"));
    let rows = engine::look_at(&a.ctx).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].amount, d("12"));
    assert_eq!(rows[0].review_id, None);
    a.manual("12").await?;
    a.ctx
        .handle()
        .guarded("UPDATE sales_order SET prepayment_percent=20,version+=1")
        .run()
        .await?;
    engine::take_order(&a.ctx, &a.order, 2400, "TRY").await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    Ok(())
}
#[tokio::test]
async fn void_after_confirmation_reports_the_gap() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.confirm().await?;
    a.void(a.link().await?.unwrap()).await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    let text = engine::order_instructions(&a.ctx.clone().with_language("en"), &a.order)
        .await?
        .unwrap_or_default();
    assert!(text.contains("short by 36.00 TRY"), "{text}");
    Ok(())
}

#[tokio::test]
async fn replaced_receipt_points_to_the_invoice_for_a_refund() -> Result<()> {
    let a = corrected().await?;
    a.manual("24").await?;
    a.ctx
        .handle()
        .guarded("UPDATE payment_transaction SET provider='paytr',version+=1")
        .run()
        .await?;
    assert_eq!(
        engine::refund(&a.ctx, &a.id, 600).await.unwrap_err().code,
        "payment.refund_replacement"
    );
    Ok(())
}
