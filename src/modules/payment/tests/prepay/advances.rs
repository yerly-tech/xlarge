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
        let order = e_invoice_order(&ctx, &handle, &customer).await?;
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
    let page = invoices::sheet(a.ctx.handle(), &bill.row.id, None).await?;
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
    assert_eq!(orders::get(h, &a.order).await?.row.state, "confirmed");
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
            let page = invoices::sheet(a.ctx.handle(), &bill.row.id, None).await?;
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
    assert_eq!(orders::get(h, &a.order).await?.row.state, "confirmed");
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
    let order = e_invoice_order(&ctx, h, &customer).await?;
    district(h, &customer, Some("Konak")).await?;
    let taken = engine::begin(&ctx, "paytr", "order", &order, 3600, "TRY").await?;
    let link = engine::opened(&ctx, &taken.id).await?.link;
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
    let posting = xlarge_module_invoice::published::to_post(h, "UTC")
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
