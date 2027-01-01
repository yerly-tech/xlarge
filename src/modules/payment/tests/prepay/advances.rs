use super::*;
use xlarge_module_invoice::published::{NewPayment, record_payment};
use xlarge_platform::db::{reply_lost, stopped_after};

struct Advance {
    db: Db,
    ctx: Ctx,
    order: String,
    id: String,
}

impl Advance {
    async fn pending(currency: &str) -> Result<Self> {
        let db = Db::in_memory().await?;
        let (handle, ctx) = workspace(&db, "acme").await?;
        let customer = books(&db, &handle).await?;
        let order = e_invoice_order(&ctx, &customer).await?;
        district(&handle, &customer, Some("Konak")).await?;
        let id = xlarge_platform::ids::new_id();
        handle
            .conn()
            .query(
                "UPDATE sales_order SET prepayment_state = 'due', prepayment_percent = 30,
                     currency = $currency, version += 1;
                 CREATE type::record('payment_transaction', $id) SET provider = 'transfer',
                     document_kind = 'order', document_id = $order, link = $id,
                     amount_kurus = 3600, currency = $currency;",
            )
            .bind(("currency", currency.to_owned()))
            .bind(("order", order.clone()))
            .bind(("id", id.clone()))
            .await?
            .check()?;
        Ok(Self { db, ctx, order, id })
    }

    async fn invoice(&self) -> Result<xlarge_module_invoice::model::Invoice> {
        let h = self.ctx.handle();
        let ids: Vec<String> = h
            .conn()
            .query("SELECT VALUE record::id(invoice) FROM invoice_down_payment")
            .await?
            .take(0)?;
        assert_eq!(ids.len(), 1);
        invoices::get(h, &ids[0]).await
    }

    async fn manual(&self, amount: &str) -> Result<String> {
        record_payment(
            &self.ctx,
            NewPayment {
                id: self.invoice().await?.row.id,
                amount: d(amount),
                paid_on: self.ctx.today().to_string(),
                method: "transfer".into(),
                reference: None,
            },
        )
        .await
    }

    async fn confirm(&self) -> Result<engine::Attempt> {
        engine::confirm(&self.ctx, &self.id).await
    }

    async fn link(&self) -> Result<Option<String>> {
        Ok(self
            .ctx
            .handle()
            .conn()
            .query(
                "SELECT VALUE invoice_payment FROM ONLY type::record('payment_transaction', $id)",
            )
            .bind(("id", self.id.clone()))
            .await?
            .take(0)?)
    }
}

fn numbered(body: &str) -> bool {
    body.contains("$required_payment")
        && !body.contains("CREATE type::record('invoice_down_payment'")
}

#[tokio::test]
async fn a_lost_receipt_reply_and_two_confirmations_leave_one_linked_transfer() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let reply = reply_lost(
        |body| body.contains("invoice_payment = $payment"),
        a.confirm(),
    )
    .await;
    assert_eq!(reply?.unrecorded, None);
    assert!(a.link().await?.is_some());
    let (left, right) = tokio::join!(a.confirm(), a.confirm());
    for done in [left?, right?] {
        assert_eq!(done.unrecorded, None);
    }
    let bill = a.invoice().await?;
    assert_eq!(bill.open, Decimal::ZERO);
    assert!(!bill.payable);
    let page = invoices::sheet(&a.ctx, &bill.row.id, None).await?;
    assert!(page["printed"].get("qr").is_none());
    assert_eq!(bill.payments.len(), 1);
    assert_eq!(bill.payments[0].method, "transfer");
    assert_eq!(a.link().await?, Some(bill.payments[0].id.clone()));
    Ok(())
}

#[tokio::test]
async fn a_missing_rate_leaves_the_order_confirmed_and_the_pass_uses_the_original_day() -> Result<()>
{
    let a = Advance::pending("USD").await?;
    let day = a.ctx.today().to_string();
    let rate = "CREATE exchange_rate:first SET currency = (SELECT VALUE id FROM currency WHERE code = 'USD')[0],
                day = $day, source = 'tcmb', entered_by = 'tcmb', rate = 41.25dec";
    let h = a.ctx.handle();
    h.conn()
        .query(rate)
        .bind(("day", day.clone()))
        .await?
        .check()?;
    assert!(stopped_after(numbered, a.confirm()).await.is_none());
    h.conn().query("DELETE exchange_rate").await?.check()?;
    let waiting = a.confirm().await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    assert_eq!(
        waiting.unrecorded.as_deref(),
        Some("invoice.no_rate_for_the_day")
    );
    a.db.advance_days(1);
    h.conn()
        .query(rate)
        .bind(("day", day.clone()))
        .await?
        .check()?;
    h.conn()
        .query(
            "CREATE exchange_rate:next SET currency = exchange_rate:first.currency,
                 day = $next, source = 'tcmb', entered_by = 'tcmb', rate = 50dec",
        )
        .bind(("next", a.ctx.today().to_string()))
        .await?
        .check()?;
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 1);
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 0);
    assert_eq!(a.invoice().await?.payments[0].paid_on, day);
    let rates: Vec<Decimal> = h
        .conn()
        .query("SELECT VALUE cash_rate FROM invoice_payment")
        .await?
        .take(0)?;
    assert_eq!(rates, [d("41.25")]);
    Ok(())
}

#[tokio::test]
async fn a_person_can_record_some_or_all_before_the_pass() -> Result<()> {
    for amount in ["36", "10", "0"] {
        let a = Advance::pending("TRY").await?;
        assert!(stopped_after(numbered, a.confirm()).await.is_none());
        let manual = if amount == "0" {
            None
        } else {
            Some(a.manual(amount).await?)
        };
        engine::paytr_ask(&a.ctx).await?;
        assert_eq!(a.confirm().await?.unrecorded, None);
        let bill = a.invoice().await?;
        assert_eq!(bill.payments.len(), 1);
        if let Some(id) = manual {
            assert_eq!(bill.payments[0].id, id);
            assert_eq!(a.link().await?, None);
            assert_eq!(bill.paid, d(amount));
        } else {
            assert_eq!(bill.paid, d("36"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn only_new_money_is_recovered_after_confirmation() -> Result<()> {
    for legacy in [true, false] {
        let a = Advance::pending("TRY").await?;
        if legacy {
            let h = a.ctx.handle();
            h.conn()
                .query(
                    "REMOVE FIELD IF EXISTS advance_due ON payment_transaction;
                     UPDATE _schema_version:payment SET version = 14, fingerprint = NONE;
                     UPDATE payment_transaction SET state = 'done', done_on = $day, version += 1",
                )
                .bind(("day", a.ctx.today().to_string()))
                .await?
                .check()?;
            down::issue_down_payment(&a.ctx, &a.order, &a.id, 3600).await?;
            orders::settle_prepayment(&a.ctx, &a.order).await?;
            assert!(xlarge_module_payment::migrate(h).await?);
        } else {
            assert!(
                stopped_after(|body| body.contains("$prepayment"), a.confirm())
                    .await
                    .is_none()
            );
        }
        engine::paytr_ask(&a.ctx).await?;
        if legacy {
            assert_eq!(a.confirm().await?.version, 2);
            let bill = a.invoice().await?;
            assert!(bill.payable);
            let page = invoices::sheet(&a.ctx, &bill.row.id, None).await?;
            assert_eq!(page["printed"]["qrLabel"], "invoice.qr.emv");
            a.manual("36").await?;
            engine::refund(&a.ctx, &a.id, 3600).await?;
            assert_eq!(a.invoice().await?.paid, d("36"));
        } else {
            assert_eq!(a.invoice().await?.paid, d("36"));
        }
    }
    Ok(())
}

/// Settled by the version before, and stopped before the order was confirmed.
#[tokio::test]
async fn an_order_the_version_before_left_unconfirmed_is_confirmed_and_nothing_is_recorded()
-> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    h.conn()
        .query(
            "UPDATE payment_transaction SET state = 'done', done_on = $day,
                 unrecorded = 'entitlement.read_only', version += 1",
        )
        .bind(("day", a.ctx.today().to_string()))
        .await?
        .check()?;
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 1);
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    let marks: Vec<Option<String>> = h
        .conn()
        .query("SELECT VALUE unrecorded FROM payment_transaction")
        .await?
        .take(0)?;
    assert_eq!(marks, [None]);
    assert_eq!(a.link().await?, None);
    assert_eq!(a.invoice().await?.paid, Decimal::ZERO);
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 0);
    Ok(())
}

#[tokio::test]
async fn partial_and_full_refunds_reopen_the_advance_once() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.confirm().await?;
    let h = a.ctx.handle();
    h.conn()
        .query(
            r#"DEFINE EVENT reject_refund ON TABLE invoice_refund
        WHEN $event = 'CREATE' THEN { THROW '{"code":"invoice.refund_kept"}' }"#,
        )
        .await?
        .check()?;
    let rejected = engine::refund(&a.ctx, &a.id, 127)
        .await
        .expect_err("invoice refused");
    assert_eq!(rejected.code, "invoice.refund_kept");
    assert_eq!(engine::opened(&a.ctx, &a.id).await?.refunded_kurus, 0);
    assert_eq!(a.invoice().await?.paid, d("36"));
    h.conn()
        .query("REMOVE EVENT reject_refund ON TABLE invoice_refund")
        .await?
        .check()?;
    for (amount, open) in [(127, "1.27"), (3473, "36")] {
        engine::stop_once_for_test(&a.id, engine::Stop::RefundBusy);
        engine::refund(&a.ctx, &a.id, amount).await?;
        engine::paytr_ask(&a.ctx).await?;
        let bill = a.invoice().await?;
        assert_eq!(bill.open, d(open));
        assert_eq!(bill.payments[0].refunded, d(open));
    }
    Ok(())
}

#[tokio::test]
async fn the_paytr_link_job_and_notice_share_one_card_receipt_and_fee() -> Result<()> {
    use xlarge_module_payment::paytr_fake as fake;
    use xlarge_platform::egress::stand_in_for_this_task;
    let ready = crate::secrets::ready().await?;
    ready
        .call(
            "payment.save",
            json!({
                "kind":"paytr", "enabled":true, "version":0, "storeNumber":fake::STORE,
                "apiKey":fake::KEY, "merchantSalt":fake::SALT, "feeProfile":"payment.fee"
            }),
        )
        .await?;
    let h = &ready.handle;
    xlarge_platform::entitlement::grant(&ready.db, "acme", "accounting", None, None).await?;
    xlarge_module_accounting::migrate(h).await?;
    xlarge_module_accounting::extend(h).await?;
    xlarge_module_accounting::ledger::seed(h).await?;
    let token = identity::sign_in(h, "owner@acme.test", PASSWORD)
        .await?
        .token;
    let ctx = Ctx::open(&ready.db, &Store::in_memory(), "acme", &token).await?;
    let customer = books(&ready.db, h).await?;
    let order = e_invoice_order(&ctx, &customer).await?;
    district(h, &customer, Some("Konak")).await?;
    xlarge_platform::mail::serve_workspaces_under("example.test");
    let taken = engine::take_order(&ctx, &order, 3600, "TRY").await?;
    let link = engine::opened(&ctx, &taken.id).await?.link;
    let instructions = engine::order_instructions(&ctx, &order).await?.unwrap();
    assert!(instructions.ends_with(&format!("//acme.example.test/pay/{link}")));
    h.conn()
        .query(
            "CREATE type::record('posting_profile', 'payment.fee') SET lines = [
                 { side: 'debit', amount: 'fee', account: '100', partner: false },
                 { side: 'credit', amount: 'fee', account: '102', partner: false }
             ];
             UPDATE payment_transaction SET fee_kurus = 30, version += 1",
        )
        .await?
        .check()?;
    let provider = fake::Fake::new();
    stand_in_for_this_task(
        provider.egress(),
        engine::pay_start(
            &ctx,
            &link,
            &crate::paytr_road::payer(),
            "Order",
            "https://acme.example.test/pay/back",
            "en",
        ),
    )
    .await?;
    let key = &provider.opened()[0];
    provider.knows(
        key,
        r#"{"status":"success","payment_amount":"36","payment_total":"36","currency":"TL","test_mode":"1"}"#,
    );
    engine::stop_once_for_test(&taken.id, engine::Stop::AfterFee);
    let stopped = stand_in_for_this_task(provider.egress(), engine::paytr_ask(&ctx)).await;
    assert_eq!(stopped?.waiting, 1);
    assert_eq!(engine::opened(&ctx, &taken.id).await?.state, "done");
    assert_eq!(engine::paytr_ask(&ctx).await?.finished, 1);
    engine::paytr_told(&ctx, &fake::paid(key, 3600)).await?;
    assert_eq!(
        engine::pay_page(&ctx, &link).await?.standing,
        engine::Standing::Paid
    );
    let a = Advance {
        db: ready.db,
        ctx,
        order,
        id: taken.id,
    };
    let bill = a.invoice().await?;
    assert_eq!(bill.payments.len(), 1);
    assert_eq!(bill.payments[0].method, "card");
    assert_eq!(bill.payments[0].reference, Some(format!("TEST {}", a.id)));
    assert_eq!(a.link().await?, Some(bill.payments[0].id.clone()));
    let posting = xlarge_module_invoice::published::to_post(&a.ctx, "UTC")
        .await?
        .into_iter()
        .find(|item| item.document == format!("payment:{}", bill.payments[0].id))
        .expect("card receipt for the ledger");
    assert_eq!(posting.profile, "payment.card");
    assert_eq!(posting.gross, d("36"));
    let fees: Vec<Decimal> = h
        .conn()
        .query(
            "SELECT VALUE math::sum(lines.debit) FROM journal_entry
             WHERE description = 'payment fee' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .await?
        .take(0)?;
    assert_eq!(fees, [d("0.30")]);
    Ok(())
}

mod recovery;

#[tokio::test]
async fn cancelled_order_refuses_a_transfer_and_recovery_ends() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    let order = orders::get(&a.ctx, &a.order).await?;
    assert!(order.awaiting_payment);
    h.guarded(
        "CREATE payment_provider:transfer SET kind='transfer',enabled=true;
        UPDATE payment_transaction SET iban = $iban, reference = 'ADVANCE', version += 1",
    )
    .bind("iban", "TR330006100519786457841326")
    .run()
    .await?;
    let instructions = engine::order_instructions(&a.ctx, &a.order).await?.unwrap();
    assert!(instructions.contains("36 TRY") && instructions.contains("ADVANCE"));
    assert!(instructions.contains("TR330006100519786457841326"));
    let cancelled = orders::cancel(
        &a.ctx,
        At {
            id: a.order.clone(),
            version: order.row.version,
        },
    )
    .await?;
    assert_eq!(cancelled.row.state, "cancelled");
    assert!(cancelled.cancelled_awaiting_payment);
    assert!(!cancelled.awaiting_payment);
    assert_eq!(
        a.confirm().await.expect_err("return the transfer").code,
        "payment.order_cancelled"
    );
    h.conn()
        .query("UPDATE payment_transaction SET state='done', advance_due=true, version+=1")
        .await?
        .check()?;
    engine::paytr_ask(&a.ctx).await?;
    let first = engine::opened(&a.ctx, &a.id).await?;
    engine::paytr_ask(&a.ctx).await?;
    assert_eq!(first.version, engine::opened(&a.ctx, &a.id).await?.version);
    let bills: Vec<String> = h
        .conn()
        .query("SELECT VALUE state FROM invoice")
        .await?
        .take(0)?;
    assert!(bills.is_empty());
    Ok(())
}

#[tokio::test]
async fn retry_asks_for_the_edited_advance() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    xlarge_module_bank::migrate(h).await?;
    h.guarded("CREATE bank_account SET name='Lira', bank='Bank', iban='TR330006100519786457841326', currency='TRY', ledger_account='102';
        UPDATE sales_order_line SET qty=2dec, version+=1;
        CREATE payment_provider:transfer SET kind='transfer',enabled=true,live=false;
        CREATE payment_iban SET currency='TRY',iban='TR330006100519786457841326', company=company:the").run().await?;
    let take = || engine::take_order_keyed(&a.ctx, &a.order, 7200, "TRY", &a.id);
    let taken = take().await?;
    assert_eq!(taken.amount_kurus, 7200);
    assert_eq!(taken.id, take().await?.id);
    // A resumed acceptance can still carry the original quote amount.
    let resumed = engine::take_order_keyed(&a.ctx, &a.order, 3600, "TRY", &a.id).await?;
    assert_eq!(resumed.amount_kurus, 7200);
    assert_eq!(resumed.id, taken.id);
    assert!(
        engine::order_instructions(&a.ctx, &a.order)
            .await?
            .unwrap()
            .starts_with("72")
    );
    Ok(())
}

#[tokio::test]
async fn retired_order_transfer_is_confirmed_once_for_review() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    assert!(
        engine::take_order(&a.ctx, &a.order, 3600, "TRY")
            .await
            .is_err()
    );
    assert_eq!(engine::opened(&a.ctx, &a.id).await?.state, "failed");
    a.confirm().await?;
    a.confirm().await?;
    let listed = engine::look_at(&a.ctx).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].order, a.id);
    assert_eq!(listed[0].why, "payment.transfer_retired");
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    engine::dealt_with(&a.ctx, &a.id).await?;
    a.confirm().await?;
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn disabled_order_provider_leaves_the_advance_payable() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    xlarge_module_bank::migrate(h).await?;
    h.guarded("CREATE bank_account SET name='Lira', bank='Bank', iban='TR330006100519786457841326', currency='TRY', ledger_account='102';
        UPDATE payment_transaction SET provider='paytr', version+=1;
        CREATE payment_provider:transfer SET kind='transfer',enabled=true,live=false;
        CREATE payment_iban SET currency='TRY',iban='TR330006100519786457841326', company=company:the").run().await?;
    let take = || engine::take_order_keyed(&a.ctx, &a.order, 3600, "TRY", &a.id);
    assert!(
        stopped_after(|s| s.contains("state = 'failed'"), take())
            .await
            .is_none()
    );
    let taken = take().await?;
    assert_eq!(taken.provider, "transfer");
    assert_eq!(taken.amount_kurus, 3600);
    assert_eq!(engine::opened(&a.ctx, &a.id).await?.state, "failed");
    Ok(())
}

#[tokio::test]
async fn order_with_only_a_card_without_a_page_does_not_start() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.ctx.handle().conn().query("DELETE payment_transaction; CREATE payment_provider:iyzico SET kind='iyzico', enabled=true, live=false").await?.check()?;
    assert!(
        engine::take_order(&a.ctx, &a.order, 3600, "TRY")
            .await
            .is_err()
    );
    assert!(attempts(a.ctx.handle()).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn cancellation_after_a_transfer_stop_leaves_the_money_for_review() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    assert!(
        stopped_after(|sql| sql.contains("done_on = $day"), a.confirm())
            .await
            .is_none()
    );
    let order = orders::get(&a.ctx, &a.order).await?;
    orders::cancel(
        &a.ctx,
        At {
            id: a.order,
            version: order.row.version,
        },
    )
    .await?;
    engine::paytr_ask(&a.ctx).await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].why, "payment.order_cancelled");
    let invoices: Vec<String> = a
        .ctx
        .handle()
        .conn()
        .query("SELECT VALUE state FROM invoice")
        .await?
        .take(0)?;
    assert!(invoices.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_old_page_cannot_charge_the_previous_advance() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.ctx
        .handle()
        .guarded(
            "UPDATE sales_order_line SET qty=2dec, version+=1;
        UPDATE payment_transaction SET provider='paytr', version+=1;
        CREATE payment_provider:paytr SET kind='paytr',enabled=true,live=false",
        )
        .run()
        .await?;
    let page = engine::pay_page(&a.ctx, &a.id).await?;
    assert!(!page.standing.may_start());
    Ok(())
}

#[tokio::test]
async fn a_stale_request_tells_the_seller_how_to_replace_it() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.ctx
        .handle()
        .guarded("UPDATE sales_order_line SET qty=2dec, version+=1")
        .run()
        .await?;
    let text = engine::order_instructions(&a.ctx.clone().with_language("en"), &a.order)
        .await?
        .unwrap();
    assert_eq!(
        text,
        "Confirm the draft order to try again. Changing only the note won't send a new payment request."
    );
    Ok(())
}

#[tokio::test]
async fn a_confirmed_order_cannot_request_another_advance() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.ctx
        .handle()
        .guarded(
            "UPDATE sales_order_line SET qty=2dec, version+=1;
         UPDATE sales_order SET state='confirmed', prepayment_state='paid',
             confirmed_on='2026-10-02', version+=1",
        )
        .run()
        .await?;
    let order = orders::get(&a.ctx, &a.order).await?;
    assert!(!order.awaiting_payment);
    let at = xlarge_module_sales::model::At {
        id: a.order.clone(),
        version: order.row.version,
    };
    assert_eq!(
        orders::confirm(&a.ctx, at).await.unwrap_err().code,
        "sales.order_not_draft"
    );
    let confirmed = engine::order_instructions(&a.ctx.clone().with_language("en"), &a.order)
        .await?
        .unwrap();
    assert_eq!(
        confirmed,
        "The payment request no longer matches the order. You can't send a new request from this order."
    );
    Ok(())
}

#[tokio::test]
async fn a_customer_waits_for_a_new_request_even_when_invoices_are_read_only() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    h.guarded("UPDATE sales_order_line SET qty=2dec, version+=1")
        .run()
        .await?;
    xlarge_platform::entitlement::mark_read_only(
        &a.db.platform().await?,
        "acme",
        &["invoice".into()],
    )
    .await?;
    let partner = orders::get(&a.ctx, &a.order).await?.row.partner;
    let (token, _) = identity::open_portal_session(h, &partner).await?;
    let customer = Ctx::open(&a.db, &Store::in_memory(), "acme", &token)
        .await?
        .with_language("en");
    assert!(customer.is_read_only("invoice"));
    let text = engine::order_instructions(&customer, &a.order)
        .await?
        .unwrap();
    assert!(
        text.contains("wait for a new request") && !text.contains("Invoices"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn a_draft_can_retry_when_sales_reopens() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    h.guarded("UPDATE sales_order_line SET qty=2dec, version+=1")
        .run()
        .await?;
    let token = identity::sign_in(h, "owner@acme.test", PASSWORD)
        .await?
        .token;
    xlarge_platform::entitlement::mark_read_only(
        &a.db.platform().await?,
        "acme",
        &["sales".into()],
    )
    .await?;
    let seller = Ctx::open(&a.db, &Store::in_memory(), "acme", &token)
        .await?
        .with_language("en");
    assert!(seller.is_read_only("sales"));
    assert_eq!(
        engine::order_instructions(&seller, &a.order)
            .await?
            .unwrap(),
        "Sales is read-only. Once you can edit orders again, confirm this draft to send a new payment request."
    );
    xlarge_platform::entitlement::grant(&a.db, "acme", "sales", None, None).await?;
    let seller = Ctx::open(&a.db, &Store::in_memory(), "acme", &token)
        .await?
        .with_language("en");
    assert!(!seller.is_read_only("sales"));
    assert!(
        engine::order_instructions(&seller, &a.order)
            .await?
            .unwrap()
            .starts_with("Confirm the draft")
    );
    Ok(())
}

#[tokio::test]
async fn a_short_advance_is_booked_but_waits_for_the_rest() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.ctx
        .handle()
        .guarded("UPDATE payment_transaction SET amount_kurus = 3598, version += 1")
        .run()
        .await?;
    a.confirm().await?;
    assert!(a.link().await?.is_some());
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    let text = engine::order_instructions(&a.ctx, &a.order).await?.unwrap();
    for value in ["36.00", "35.98", "0.02"] {
        assert!(text.contains(value), "{text}");
    }
    assert_eq!(
        engine::look_at(&a.ctx).await?[0].why,
        "payment.advance_partial"
    );
    engine::refund(&a.ctx, &a.id, 1000).await?;
    assert!(
        engine::order_instructions(&a.ctx, &a.order)
            .await?
            .unwrap()
            .contains("10.02")
    );
    a.ctx.handle().guarded("CREATE payment_transaction:rest SET provider='transfer',document_kind='order',document_id=$order,link='rest',amount_kurus=1001,currency='TRY'").bind("order",&a.order).run().await?;
    engine::confirm(&a.ctx, "rest").await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_retired_transfer_identifies_the_waiting_order() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    assert!(
        engine::take_order(&a.ctx, &a.order, 3600, "TRY")
            .await
            .is_err()
    );
    a.confirm().await?;
    let listed = serde_json::to_value(engine::look_at(&a.ctx).await?).unwrap();
    assert_eq!(listed[0]["salesOrder"], a.order);
    assert_eq!(listed[0]["applyId"], a.id);
    let screen =
        xlarge_catalog::SurfaceDef::parse(include_str!("../../surfaces/settings.toml")).unwrap();
    let table = screen
        .components
        .iter()
        .find(|part| part.id == "look_at_rows")
        .unwrap();
    let buttons = table.properties["buttons"].as_array().unwrap();
    assert_eq!(buttons.len(), 3);
    for button in buttons {
        let field = button["field"].as_str().unwrap();
        assert!(
            listed[0].get(field).is_some(),
            "unknown payment row field {field}"
        );
    }
    engine::paytr_ask(&a.ctx).await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    a.ctx
        .handle()
        .guarded(
            "CREATE payment_transaction:replacement SET provider='transfer',document_kind='order',
            document_id=$order,link='new',amount_kurus=3600,currency='TRY'",
        )
        .bind("order", &a.order)
        .run()
        .await?;
    let apply = || engine::apply_late(&a.ctx, &a.id);
    let (left, right) = tokio::join!(apply(), apply());
    left?;
    right?;
    apply().await?;
    assert_eq!(engine::opened(&a.ctx, "replacement").await?.state, "failed");
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    assert_eq!(a.invoice().await?.payments.len(), 1);
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn simultaneous_parts_confirm_once() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    h.guarded("UPDATE payment_transaction SET amount_kurus=1600,state='done',advance_due=true, version+=1;
      CREATE payment_transaction:second SET provider='transfer',document_kind='order',document_id=$order,link='second',amount_kurus=2000,currency='TRY',state='done',advance_due=true")
      .bind("order",&a.order).run().await?;
    let (one, two) = tokio::join!(a.confirm(), engine::confirm(&a.ctx, "second"));
    one?;
    two?;
    engine::paytr_ask(&a.ctx).await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
    let receipts: Vec<String> = h
        .conn()
        .query("SELECT VALUE invoice_payment FROM payment_transaction")
        .await?
        .take(0)?;
    assert_eq!(receipts.len(), 2);
    assert_ne!(receipts[0], receipts[1]);
    Ok(())
}

#[tokio::test]
async fn a_cancelled_order_keeps_late_money_for_review() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    assert!(
        engine::take_order(&a.ctx, &a.order, 3600, "TRY")
            .await
            .is_err()
    );
    a.confirm().await?;
    let before = orders::get(&a.ctx, &a.order).await?;
    orders::cancel(
        &a.ctx,
        At {
            id: a.order.clone(),
            version: before.row.version,
        },
    )
    .await?;
    let err = engine::apply_late(&a.ctx, &a.id)
        .await
        .expect_err("no longer waiting");
    assert_eq!(err.code, "payment.order_cancelled");
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list[0].why, "payment.order_cancelled");
    assert_eq!(list[0].apply_id, None);
    assert!(a.link().await?.is_none());
    Ok(())
}

async fn booked_part() -> Result<Advance> {
    let a = Advance::pending("TRY").await?;
    a.ctx
        .handle()
        .guarded("UPDATE payment_transaction SET amount_kurus=2400, version+=1")
        .run()
        .await?;
    a.confirm().await?;
    assert!(a.link().await?.is_some());
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    Ok(a)
}

#[tokio::test]
async fn a_lower_advance_closes_the_request_on_edit_retry_confirm_or_recovery() -> Result<()> {
    for path in ["edit", "retry", "confirm", "pass"] {
        let a = booked_part().await?;
        a.ctx.handle().guarded("UPDATE sales_order SET prepayment_percent=20, version+=1;
            CREATE payment_transaction:remaining SET provider='transfer',document_kind='order',document_id=$order,link='remaining',amount_kurus=1200,currency='TRY'")
            .bind("order",&a.order).run().await?;
        match path {
            "edit" => engine::refresh_order(&a.ctx, &a.order).await?,
            "retry" => {
                a.confirm().await?;
            }
            "confirm" => {
                engine::take_order(&a.ctx, &a.order, 2400, "TRY").await?;
            }
            _ => {
                engine::paytr_ask(&a.ctx).await?;
            }
        }
        assert_eq!(
            orders::get(&a.ctx, &a.order).await?.row.state,
            "confirmed",
            "{path}"
        );
        assert_eq!(engine::opened(&a.ctx, "remaining").await?.state, "failed");
        assert_eq!(a.invoice().await?.payments.len(), 1);
    }
    Ok(())
}
#[tokio::test]
async fn a_portal_customer_cannot_read_another_orders_balance() -> Result<()> {
    let a = booked_part().await?;
    let (token, _) = identity::open_portal_session(a.ctx.handle(), "other").await?;
    let customer = Ctx::open(&a.db, &Store::in_memory(), "acme", &token).await?;
    assert!(
        engine::order_instructions(&customer, &a.order)
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn a_partly_returned_late_card_has_no_dead_button() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.ctx.handle().guarded("CREATE payment_transaction:card SET provider='iyzico',document_kind='order',document_id=$closed,link='card',amount_kurus=2400,currency='TRY',state='partly_refunded',refunded_kurus=600,unrecorded='payment.iyzico_late'")
     .bind("closed",format!("closed:{}:card",a.order)).run().await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list[0].amount, d("18"));
    assert_eq!(list[0].apply_id, None);
    assert_eq!(list[0].why, "payment.late_refunded");
    Ok(())
}

#[tokio::test]
async fn a_late_part_leaves_a_payable_balance() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    xlarge_module_bank::migrate(h).await?;
    h.guarded("CREATE bank_account SET name='Lira', bank='Bank', iban='TR330006100519786457841326', currency='TRY', ledger_account='102';
        CREATE payment_provider:transfer SET kind='transfer',enabled=true,live=false;
        CREATE payment_iban SET currency='TRY',iban='TR330006100519786457841326', company=company:the;
        CREATE payment_transaction:late SET provider='transfer',document_kind='order',document_id=$closed,link='late',amount_kurus=2400,currency='TRY',state='failed',unrecorded='payment.transfer_retired'")
        .bind("closed",format!("closed:{}:late",a.order)).run().await?;
    engine::apply_late(&a.ctx, "late").await?;
    let pending: Vec<i64> = h
        .conn()
        .query("SELECT VALUE amount_kurus FROM payment_transaction WHERE state='pending'")
        .await?
        .take(0)?;
    assert_eq!(pending, [1200]);
    Ok(())
}

#[tokio::test]
async fn a_cancelled_draft_keeps_its_booked_money_visible_until_refund() -> Result<()> {
    let a = booked_part().await?;
    let before = orders::get(&a.ctx, &a.order).await?;
    orders::cancel(
        &a.ctx,
        At {
            id: a.order.clone(),
            version: before.row.version,
        },
    )
    .await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].why, "payment.order_cancelled");
    assert_eq!(list[0].amount, d("24"));
    engine::refund(&a.ctx, &a.id, 2400).await?;
    assert!(engine::look_at(&a.ctx).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_price_change_during_confirmation_keeps_the_draft() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    a.ctx.handle().conn().query("DEFINE EVENT raise_price ON invoice WHEN $after.state='issued' AND $before.state='draft' THEN {
        UPDATE sales_order_line SET unit_price=200dec, version+=1 WHERE sales_order=$after.sales_order;
    }").await?.check()?;
    let _result = a.confirm().await;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    Ok(())
}

#[tokio::test]
async fn an_empty_draft_keeps_its_receipt_in_review() -> Result<()> {
    let a = booked_part().await?;
    let order = orders::get(&a.ctx, &a.order).await?;
    orders::remove_line(&a.ctx, &order.lines[0].row.id).await?;
    let list = engine::look_at(&a.ctx).await?;
    assert_eq!(list[0].sales_order.as_ref(), Some(&a.order));
    assert_eq!(list[0].advance.as_ref(), Some(&order.row.code));
    assert_eq!(list[0].amount, d("24"));
    assert!(list[0].apply_id.is_none());
    Ok(())
}

#[tokio::test]
async fn a_replacement_and_the_final_bill_leave_only_the_unpaid_sale() -> Result<()> {
    let a = booked_part().await?;
    let bill = a.invoice().await?.row.id;
    engine::refund(&a.ctx, &a.id, 600).await?;
    a.ctx.handle().guarded("CREATE payment_transaction:replacement SET provider='transfer',document_kind='order',document_id=$order,link='replacement',amount_kurus=1800,currency='TRY'")
        .bind("order",&a.order).run().await?;
    engine::confirm(&a.ctx, "replacement").await?;
    let final_bill = invoices::from_order(&a.ctx, &a.order).await?;
    // Both issued advances are deducted. The first still has six open.
    let original = invoices::get(a.ctx.handle(), &bill).await?;
    assert_eq!(original.open, d("6"));
    assert_eq!(final_bill.gross + original.open, d("84"));
    Ok(())
}

async fn customer_credit(a: &Advance) -> Result<()> {
    use xlarge_module_invoice::{
        collections,
        model::{Issuing, NewInvoice, NewLine},
        notes,
    };
    let partner = orders::get(&a.ctx, &a.order).await?.row.partner;
    let draft = invoices::create(
        &a.ctx,
        NewInvoice {
            partner: partner.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &a.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Service".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("20"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(a.ctx.handle(), &draft.row.id).await?;
    let issued = invoices::issue(
        &a.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await?;
    record_payment(
        &a.ctx,
        NewPayment {
            id: issued.row.id.clone(),
            amount: d("24"),
            paid_on: a.ctx.today().to_string(),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    notes::credit_note(
        &a.ctx,
        notes::NewNote {
            invoice: issued.row.id,
            id: None,
            lines: vec![notes::NewNoteLine {
                position: 1,
                net: d("20"),
            }],
            note: None,
            day: None,
            credit_note: None,
        },
    )
    .await?;
    let credits = collections::credits(&a.ctx).await?;
    assert_eq!(credits.rows[0].id, partner);
    assert_eq!(credits.rows[0].credit, d("24"));
    Ok(())
}

#[tokio::test]
async fn customer_credit_is_not_an_order_receipt() -> Result<()> {
    let a = booked_part().await?;
    customer_credit(&a).await?;
    engine::paytr_ask(&a.ctx).await?;
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    assert!(
        engine::look_at(&a.ctx).await?[0]
            .advance
            .as_ref()
            .unwrap()
            .contains("12.00")
    );
    Ok(())
}

#[tokio::test]
async fn a_taken_back_part_and_credit_note_reduce_the_advance_only_once() -> Result<()> {
    let a = booked_part().await?;
    let h = a.ctx.handle();
    // Supply the same usage signal as a selling module. Down payments cannot
    // themselves carry price notes, so the customer note is on a sale.
    h.conn()
        .query("DEFINE FIELD trainings_refund ON payment_transaction TYPE string COMPUTED 'unused'")
        .await?
        .check()?;
    h.guarded("CREATE payment_transaction:kept SET provider='transfer',document_kind='order',document_id=$order,link='kept',amount_kurus=600,currency='TRY'")
        .bind("order",&a.order).run().await?;
    engine::confirm(&a.ctx, "kept").await?;
    let refund = xlarge_module_payment::actions::definitions()
        .into_iter()
        .find(|a| a.name == "payment.refund")
        .unwrap();
    let answer = (refund.handler)(a.ctx.clone(), json!({"id":a.id,"amountKurus":2400})).await?;
    assert_eq!(answer["takenBack"], true);
    customer_credit(&a).await?;
    engine::paytr_ask(&a.ctx).await?;
    let list = engine::look_at(&a.ctx).await?;
    let progress = list[0].advance.as_ref().unwrap();
    assert!(progress.contains("30.00"), "{progress}");
    Ok(())
}

#[tokio::test]
async fn an_invoice_top_up_completes_the_advance_once() -> Result<()> {
    for manual in [true, false] {
        let a = booked_part().await?;
        engine::refund(&a.ctx, &a.id, 600).await?;
        a.ctx
            .handle()
            .guarded("UPDATE sales_order SET prepayment_percent=20, version+=1")
            .run()
            .await?;
        if manual {
            wire_refresh();
            a.manual("6").await?;
        } else {
            a.ctx.handle().guarded("CREATE payment_transaction:extra SET provider='transfer',document_kind='invoice',document_id=$bill,link='extra',amount_kurus=600,currency='TRY'")
             .bind("bill",a.invoice().await?.row.id).run().await?;
            engine::confirm(&a.ctx, "extra").await?;
        }
        assert_eq!(a.invoice().await?.paid, d("24"));
        assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
        assert!(
            engine::order_instructions(&a.ctx, &a.order)
                .await?
                .unwrap()
                .contains("24.00")
        );
        assert_eq!(invoices::from_order(&a.ctx, &a.order).await?.gross, d("96"));
    }
    Ok(())
}

mod corrections;
