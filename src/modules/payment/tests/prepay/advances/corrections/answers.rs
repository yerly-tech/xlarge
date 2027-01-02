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
    assert_eq!(
        engine::resolve_advance(&a.ctx, &a.id, true)
            .await
            .unwrap_err()
            .code,
        "payment.advance_separate"
    );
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
    for _ in 0..2 {
        engine::resolve_advance(&a.ctx, &a.id, true).await?;
    }
    assert_eq!(
        engine::resolve_advance(&a.ctx, &a.id, false)
            .await
            .unwrap_err()
            .code,
        "payment.advance_same"
    );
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

#[tokio::test]
async fn confirmed_advance_does_not_grow_with_extra_lines() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.confirm().await?;
    orders::add_line(
        &a.ctx,
        NewLine {
            id: a.order.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: Some(d("25")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.gross, d("150"));
    assert_eq!(engine::order_instructions(&a.ctx, &a.order).await?, None);
    a.void(a.link().await?.unwrap()).await?;
    let text = engine::order_instructions(&a.ctx.clone().with_language("en"), &a.order)
        .await?
        .unwrap();
    assert!(text.contains("short by 36.00 TRY"), "{text}");
    Ok(())
}

#[tokio::test]
async fn same_payment_explains_the_closed_card() -> Result<()> {
    let a = waiting_payment("12").await?;
    engine::resolve_advance(&a.ctx, &a.id, true).await?;
    assert_eq!(engine::dealt(&a.ctx).await?[0].why, "payment.advance_same");
    Ok(())
}

#[tokio::test]
async fn opposite_answers_report_the_winner() -> Result<()> {
    let a = waiting_payment("12").await?;
    let (same, separate) = tokio::join!(
        engine::resolve_advance(&a.ctx, &a.id, true),
        engine::resolve_advance(&a.ctx, &a.id, false)
    );
    match (same, separate) {
        (Ok(()), Err(err)) => assert_eq!(err.code, "payment.advance_same"),
        (Err(err), Ok(())) => assert_eq!(err.code, "payment.advance_separate"),
        answers => panic!("{answers:?}"),
    }
    Ok(())
}

#[tokio::test]
async fn changing_currency_keeps_the_competing_receipt_visible() -> Result<()> {
    let a = waiting_payment("12").await?;
    a.rate("41").await?;
    a.change_currency("USD").await?;
    a.draft_with("24.00 TRY").await?;
    a.draft_with("12.00 TRY").await
}

#[tokio::test]
async fn settings_pass_over_a_thousand_paid_advances() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.confirm().await?;
    let handle = a.ctx.handle();
    // Clone only the confirmed headers and linked transactions read by review.
    handle.conn().query("
        LET $original = (SELECT * FROM sales_order LIMIT 1)[0];
        FOR $i IN 1..1000 {
            LET $key = 'paid' + <string>$i;
            CREATE type::record('sales_order',$key) SET code=$key, partner=$original.partner,
                created_by=$original.created_by, currency='TRY', prepayment_percent=30,
                prepayment_state='paid',state='confirmed';
            CREATE type::record('payment_transaction',$key) SET provider='transfer',document_kind='order',
                document_id=$key,link=$key,amount_kurus=3600,currency='TRY',state='done',invoice_payment=$key;
        }").await?.check()?;
    let started = std::time::Instant::now();
    let shown = settings::shown(&a.ctx).await?;
    eprintln!("Settings with 1000 paid advances: {:?}", started.elapsed());
    assert!(shown.look_at.is_empty());
    let ids: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM sales_order")
        .await?
        .take(0)?;
    assert_eq!(ids.len(), 1000);
    assert!(
        xlarge_module_sales::published::advances_for_review(handle, ids, Vec::new())
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn review_followup_cannot_rewrite_the_confirmed_amount() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.confirm().await?;
    let changed = a
        .ctx
        .handle()
        .guarded("UPDATE sales_order SET confirmed_advance=4500, version+=1")
        .run()
        .await;
    assert_eq!(
        changed.err().expect("amount frozen").code,
        "sales.order_not_draft"
    );
    Ok(())
}

#[tokio::test]
async fn review_followup_cancelled_order_without_a_percentage_keeps_the_whole_receipt() -> Result<()>
{
    xlarge_module_sales::prepay::wire(&BEGIN);
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    // A paid quote without an advance percentage has become a draft.
    h.guarded(
        "UPDATE sales_order SET prepayment_state=NONE, prepayment_percent=NONE, version+=1;
        UPDATE payment_transaction SET state='done',amount_kurus=12000,advance_due=true,version+=1",
    )
    .run()
    .await?;
    let draft = orders::get(&a.ctx, &a.order).await?;
    district(h, &draft.row.partner, None).await?;
    assert_eq!(
        engine::collect(&a.ctx, &a.id).await?.unrecorded.as_deref(),
        Some("invoice.file_needs_district")
    );
    orders::confirm(
        &a.ctx,
        At {
            id: a.order.clone(),
            version: orders::get(&a.ctx, &a.order).await?.row.version,
        },
    )
    .await?;
    district(h, &draft.row.partner, Some("Konak")).await?;
    engine::paytr_ask(&a.ctx).await?;
    assert_eq!(a.invoice().await?.paid, d("120"));
    a.cancel_order().await?;
    let read = orders::definitions()
        .into_iter()
        .find(|def| def.name == "sales.order")
        .unwrap();
    let show = || (read.handler)(a.ctx.clone().with_language("en"), json!({"id":a.order}));
    let shown = show().await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.len(), 1, "{list:?} {shown}");
    assert_eq!(list[0].amount, d("120"));
    assert_eq!(list[0].why, "payment.order_cancelled");
    let notice = shown["instructions"].as_str().unwrap_or_default();
    assert!(
        notice.contains("120.00 TRY") && notice.contains("return"),
        "{notice}"
    );
    engine::refund(&a.ctx, &a.id, 12000).await?;
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    assert!(show().await?["instructions"].is_null());
    Ok(())
}
