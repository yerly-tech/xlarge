use super::*;
use xlarge_module_accounting::{ledger, model::Closing};
use xlarge_module_invoice::{
    collections,
    model::{NewReturn, NewReturnLine},
};

impl Advance {
    pub(super) async fn rate(&self, rate: &str) -> Result<()> {
        self.ctx
            .handle()
            .conn()
            .query(
                "CREATE exchange_rate SET
                     currency = (SELECT VALUE id FROM currency WHERE code = 'USD')[0],
                     day = $day, source = 'tcmb', entered_by = 'tcmb', rate = $rate",
            )
            .bind(("day", self.ctx.today().to_string()))
            .bind(("rate", d(rate)))
            .await?
            .check()?;
        Ok(())
    }

    async fn waiting(&self, reason: &str) -> Result<()> {
        let h = self.ctx.handle();
        assert_eq!(attempts(h).await?, [("done".into(), Some(reason.into()))]);
        let due: Vec<bool> = h
            .conn()
            .query("SELECT VALUE advance_due FROM payment_transaction")
            .await?
            .take(0)?;
        assert_eq!(due, [true]);
        assert_eq!(self.link().await?, None);
        Ok(())
    }

    pub(super) async fn change_currency(&self, currency: &str) -> Result<()> {
        let row = orders::get(&self.ctx, &self.order).await?.row;
        orders::update(
            &self.ctx,
            orders::OrderChange {
                id: row.id,
                version: row.version,
                currency: Some(currency.into()),
                partner: None,
                note: None,
                salesperson: None,
            },
        )
        .await?;
        Ok(())
    }
}

#[tokio::test]
async fn refund_after_confirmation_records_the_receipt_and_the_refund() -> Result<()> {
    for given in [1000, 3600] {
        let a = Advance::pending("TRY").await?;
        assert!(
            stopped_after(|body| body.contains("$prepayment"), a.confirm())
                .await
                .is_none()
        );
        assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "confirmed");
        engine::refund(&a.ctx, &a.id, given).await?;
        engine::paytr_ask(&a.ctx).await?;
        let bill = a.invoice().await?;
        assert_eq!(bill.paid, Decimal::new(3600 - given, 2));
        assert_eq!(bill.payments.len(), 1);
        assert_eq!(bill.payments[0].refunded, Decimal::new(given, 2));
        assert_eq!(a.link().await?, Some(bill.payments[0].id.clone()));
    }
    Ok(())
}

#[tokio::test]
async fn without_a_rate_only_the_whole_advance_can_be_given_back() -> Result<()> {
    let a = Advance::pending("USD").await?;
    a.rate("41").await?;
    assert!(stopped_after(numbered, a.confirm()).await.is_none());
    a.ctx
        .handle()
        .conn()
        .query("DELETE exchange_rate")
        .await?
        .check()?;
    a.confirm().await?;
    a.waiting("invoice.no_rate_for_the_day").await?;
    let err = engine::refund(&a.ctx, &a.id, 1000)
        .await
        .expect_err("the kept money needs a receipt");
    assert_eq!(err.code, "payment.refund_unrecorded");
    a.waiting("invoice.no_rate_for_the_day").await?;
    let full = engine::refund(&a.ctx, &a.id, 3600).await?;
    assert_eq!(full.state, "refunded");
    assert_eq!(full.unrecorded, None);
    let due: Vec<Option<bool>> = a
        .ctx
        .handle()
        .conn()
        .query("SELECT VALUE advance_due FROM payment_transaction")
        .await?
        .take(0)?;
    assert_eq!(due, [None]);
    a.rate("41").await?;
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 0);
    assert!(a.invoice().await?.payments.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_changed_order_currency_waits_for_correction_or_a_full_refund() -> Result<()> {
    for refund in [false, true] {
        let a = Advance::pending("TRY").await?;
        a.rate("41").await?;
        a.change_currency("USD").await?;
        a.confirm().await?;
        a.waiting("payment.order_currency").await?;
        let listed = engine::look_at(&a.ctx).await?;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].why, "payment.order_currency");
        let h = a.ctx.handle();
        assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
        let ids: Vec<String> = h
            .conn()
            .query("SELECT VALUE record::id(id) FROM invoice")
            .await?
            .take(0)?;
        assert!(ids.is_empty());
        if refund {
            assert_eq!(engine::refund(&a.ctx, &a.id, 3600).await?.state, "refunded");
        } else {
            a.change_currency("TRY").await?;
            assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 1);
            assert_eq!(a.invoice().await?.paid, d("36"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_return_is_not_a_manual_receipt() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    assert!(stopped_after(numbered, a.confirm()).await.is_none());
    let back = collections::start_return(
        &a.ctx,
        NewReturn {
            id: a.invoice().await?.row.id,
            document_kind: "return_form".into(),
            document_number: None,
            document_on: a.ctx.today().to_string(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &a.ctx,
        NewReturnLine {
            id: back.row.id,
            position: 1,
            qty: Decimal::ONE,
        },
    )
    .await?;
    assert_eq!(a.invoice().await?.open, Decimal::ZERO);
    assert_eq!(a.invoice().await?.paid, Decimal::ZERO);
    engine::paytr_ask(&a.ctx).await?;
    a.waiting("invoice.pays_more_than_open").await?;
    Ok(())
}

async fn fee_profile(h: &Handle) -> Result<()> {
    h.conn()
        .query(
            "CREATE type::record('posting_profile', 'payment.fee') SET lines = [
            { side: 'debit', amount: 'fee', account: '100', partner: false },
            { side: 'credit', amount: 'fee', account: '102', partner: false }
         ]",
        )
        .await?
        .check()?;
    Ok(())
}

async fn fee(h: &Handle) -> Result<()> {
    h.conn()
        .query(
            "UPDATE payment_transaction SET fee_kurus = 30,
                fee_profile = 'payment.fee', version += 1",
        )
        .await?
        .check()?;
    Ok(())
}

async fn with_fee(currency: &str) -> Result<Advance> {
    let mut a = Advance::pending(currency).await?;
    let h = a.ctx.handle();
    xlarge_platform::entitlement::grant(&a.db, "acme", "accounting", None, None).await?;
    xlarge_module_accounting::migrate(h).await?;
    xlarge_module_accounting::extend(h).await?;
    ledger::seed(h).await?;
    let token = identity::sign_in(h, "owner@acme.test", PASSWORD)
        .await?
        .token;
    fee(h).await?;
    a.ctx = Ctx::open(&a.db, &Store::in_memory(), "acme", &token).await?;
    Ok(a)
}

async fn one_fee(ctx: &Ctx, amount: &str) -> Result<()> {
    let mut rows = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE math::sum(lines.debit) FROM journal_entry
             WHERE description = 'payment fee' AND (ledger ?? 'VUK') = 'VUK';
             SELECT VALUE fee_posted FROM payment_transaction;
             SELECT VALUE day FROM journal_entry
             WHERE description = 'payment fee' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .await?;
    assert_eq!(rows.take::<Vec<Decimal>>(0)?, [d(amount)]);
    assert_eq!(rows.take::<Vec<bool>>(1)?, [true]);
    assert_eq!(rows.take::<Vec<String>>(2)?, [ctx.today().to_string()]);
    Ok(())
}

#[tokio::test]
async fn the_fee_posts_today_even_if_the_payment_month_is_closed() -> Result<()> {
    let a = with_fee("TRY").await?;
    fee_profile(a.ctx.handle()).await?;
    let day = a.ctx.today().to_string();
    assert!(
        stopped_after(|body| body.contains("advance_due = IF"), a.confirm())
            .await
            .is_none()
    );
    ledger::close(
        &a.ctx,
        Closing {
            id: day[..7].to_owned(),
        },
    )
    .await?;
    a.db.advance_days(31);
    engine::paytr_ask(&a.ctx).await?;
    assert_eq!(a.invoice().await?.payments[0].paid_on, day);
    one_fee(&a.ctx, "0.30").await
}

#[tokio::test]
async fn a_linked_advance_retries_its_fee_at_the_posting_rate() -> Result<()> {
    let a = with_fee("USD").await?;
    a.rate("41").await?;
    a.confirm().await?;
    assert!(a.link().await?.is_some());
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 0);
    a.db.advance_days(1);
    a.rate("50").await?;
    fee_profile(a.ctx.handle()).await?;
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 1);
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 0);
    assert_eq!(a.invoice().await?.payments.len(), 1);
    one_fee(&a.ctx, "15").await
}

#[tokio::test]
async fn an_invoice_fee_is_in_the_workspace_currency() -> Result<()> {
    let db = Db::in_memory().await?;
    let w = crate::fx::world_of(&db, "100", "40").await?;
    crate::fx::usd_rate_today(&w, "41.25").await?;
    fee_profile(&w.handle).await?;
    let paid = engine::begin(&w.owner, "transfer", "invoice", &w.invoice, 3600, "USD").await?;
    fee(&w.handle).await?;
    engine::confirm(&w.owner, &paid.id).await?;
    one_fee(&w.owner, "12.38").await
}

#[tokio::test]
async fn a_quote_fee_is_in_the_workspace_currency() -> Result<()> {
    let db = Db::in_memory().await?;
    let w = crate::fx::world_of(&db, "100", "40").await?;
    crate::fx::usd_rate_today(&w, "41.25").await?;
    fee_profile(&w.handle).await?;
    let partner = invoices::get(&w.handle, &w.invoice).await?.row.partner;
    let quote = xlarge_module_sales::published::draft_quote(&w.owner, &partner, None).await?;
    w.handle
        .conn()
        .query("UPDATE quote SET currency = 'USD', version += 1")
        .await?
        .check()?;
    let paid = engine::begin(&w.owner, "transfer", "quote", &quote, 3600, "USD").await?;
    fee(&w.handle).await?;
    engine::confirm(&w.owner, &paid.id).await?;
    one_fee(&w.owner, "12.38").await
}

#[tokio::test]
async fn the_whole_given_back_before_the_order_is_confirmed_leaves_a_draft() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    let h = a.ctx.handle();
    h.conn()
        .query(
            "UPDATE payment_transaction SET state = 'done', done_on = $day,
                 advance_due = true, version += 1",
        )
        .bind(("day", a.ctx.today().to_string()))
        .await?
        .check()?;
    let given = engine::refund(&a.ctx, &a.id, 3600).await?;
    assert_eq!(given.state, "refunded");
    assert_eq!(orders::get(&a.ctx, &a.order).await?.row.state, "draft");
    let ids: Vec<String> = h
        .conn()
        .query("SELECT VALUE record::id(id) FROM invoice")
        .await?
        .take(0)?;
    assert!(ids.is_empty());
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 0);
    Ok(())
}

#[tokio::test]
async fn an_invoice_fee_that_was_not_posted_is_left_to_a_person() -> Result<()> {
    let db = Db::in_memory().await?;
    let w = crate::fx::world_of(&db, "100", "40").await?;
    crate::fx::usd_rate_today(&w, "41.25").await?;
    let paid = engine::begin(&w.owner, "transfer", "invoice", &w.invoice, 3600, "USD").await?;
    fee(&w.handle).await?;
    engine::confirm(&w.owner, &paid.id).await?;
    assert!(
        crate::fx::row(&w.handle, &paid.id)
            .await?
            .invoice_payment
            .is_some()
    );
    fee_profile(&w.handle).await?;
    assert_eq!(engine::paytr_ask(&w.owner).await?.finished, 0);
    no_fee(&w.handle).await
}

async fn no_fee(h: &Handle) -> Result<()> {
    let posted: Vec<bool> = h
        .conn()
        .query("SELECT VALUE fee_posted FROM payment_transaction")
        .await?
        .take(0)?;
    assert_eq!(posted, [false]);
    Ok(())
}

#[tokio::test]
async fn an_advance_fee_from_before_the_accounting_is_not_posted_later() -> Result<()> {
    let a = with_fee("TRY").await?;
    a.confirm().await?;
    a.db.advance_days(46);
    fee_profile(a.ctx.handle()).await?;
    assert_eq!(engine::paytr_ask(&a.ctx).await?.finished, 0);
    no_fee(a.ctx.handle()).await
}

#[tokio::test]
async fn the_advance_fee_is_in_the_workspace_currency() -> Result<()> {
    let a = with_fee("USD").await?;
    a.rate("41.25").await?;
    fee_profile(a.ctx.handle()).await?;
    a.confirm().await?;
    one_fee(&a.ctx, "12.38").await
}

#[tokio::test]
async fn a_refund_and_delivery_share_the_interrupted_receipt() -> Result<()> {
    let a = Advance::pending("TRY").await?;
    assert!(
        stopped_after(|body| body.contains("$prepayment"), a.confirm())
            .await
            .is_none()
    );
    let (delivery, refund) = tokio::join!(a.confirm(), engine::refund(&a.ctx, &a.id, 1000));
    delivery?;
    refund?;
    let bill = a.invoice().await?;
    assert_eq!(bill.paid, d("26"));
    assert_eq!(bill.payments.len(), 1);
    Ok(())
}
