//! A settlement delivered twice, or stopped half way and delivered again,
//! records the invoice payment once and posts the provider's fee once. Two
//! deliveries at once both read the row before either writes; a stop in the
//! middle leaves what a crash would, and the next delivery finishes the rest.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::invoices;
use xlarge_module_payment::engine::{self, Stop};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;

const PASSWORD: &str = "a long enough password";
/// Less than the invoice's 1200.00, so a second record would still fit.
const PART_KURUS: i64 = 50_000;
const FEE_KURUS: i64 = 30;

fn trial() -> Draft {
    Draft {
        plan: "standart".into(),
        paid_until: None,
        kept_app: None,
        grandfathered: false,
        trial_started: Some("2026-01-01".into()),
        trial_ends: Some("2099-01-01".into()),
        language: Some("en".into()),
        readonly_until: None,
        warned_23: false,
        warned_28: false,
    }
}

struct Books {
    handle: Handle,
    owner: Ctx,
    invoice: String,
    transaction: String,
}

/// A workspace with the ledger and a fee profile, one issued invoice, and a
/// partial card payment on it that the provider has settled with a fee.
async fn settled_part(db: &Db) -> Result<Books> {
    let key = "acme";
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(db, key, "payment", Some("for a test".into()), None)
        .await?;
    xlarge_platform::entitlement::grant(db, key, "accounting", Some("for a test".into()), None)
        .await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: format!("owner@{key}.test"),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    plan::keep(db, key, trial()).await?;
    let grant = identity::sign_in(&handle, &format!("owner@{key}.test"), PASSWORD).await?;
    let owner = Ctx::open(db, &Store::in_memory(), key, &grant.token).await?;
    settings::save(
        &owner,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: Some("payment.fee".into()),
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "CREATE type::record('posting_profile', 'payment.fee') SET lines = [
                 { side: 'debit', amount: 'fee', account: '100', partner: false },
                 { side: 'credit', amount: 'fee', account: '102', partner: false }
             ];",
        )
        .await?
        .check()?;
    let invoice = books::one_invoice(db, key, &owner, &handle).await?;
    let opened = engine::begin(&owner, "demo", "invoice", &invoice.id, PART_KURUS, "TRY").await?;
    // The provider answered: paid, with a fee. What follows is only `finish`.
    handle
        .conn()
        .query(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', fee_kurus = $fee, version = version + 1",
        )
        .bind(("id", opened.id.clone()))
        .bind(("fee", FEE_KURUS))
        .await?
        .check()?;
    Ok(Books {
        handle,
        owner,
        invoice: invoice.id,
        transaction: opened.id,
    })
}

async fn fee_entries(handle: &Handle) -> Result<Vec<Decimal>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE description = 'payment fee' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut amounts = Vec::new();
    for id in ids {
        amounts.push(
            xlarge_module_accounting::ledger::entry(handle, &id)
                .await?
                .debit,
        );
    }
    Ok(amounts)
}

/// Paid once, for the part, and the fee once.
async fn once(books: &Books) -> Result<()> {
    let paid = invoices::get(&books.handle, &books.invoice).await?;
    let amounts: Vec<Decimal> = paid.payments.iter().map(|payment| payment.amount).collect();
    assert_eq!(
        amounts,
        vec![engine::decimal_of(PART_KURUS, 2)?],
        "{amounts:?}"
    );
    assert_eq!(
        fee_entries(&books.handle).await?,
        vec![engine::decimal_of(FEE_KURUS, 2)?]
    );
    let mut response = books
        .handle
        .conn()
        .query(
            "SELECT invoice_payment, fee_posted
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", books.transaction.clone()))
        .await
        .map_err(AppError::from)?;
    let kept: Option<Kept> = response.take(0).map_err(AppError::from)?;
    let kept = kept.ok_or_else(|| AppError::not_found("payment.cannot_move"))?;
    assert!(kept.invoice_payment.is_some(), "the payment is named");
    assert!(kept.fee_posted, "the fee is marked");
    Ok(())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Kept {
    invoice_payment: Option<String>,
    fee_posted: bool,
}

struct Hold;

impl Drop for Hold {
    fn drop(&mut self) {
        engine::overlap_for_test(false);
    }
}

/// Two deliveries of the same settlement at once: a webhook and a retry.
#[tokio::test]
async fn two_deliveries_at_once_pay_the_invoice_and_post_the_fee_once() -> Result<()> {
    let db = Db::in_memory().await?;
    let books = settled_part(&db).await?;
    let _hold = Hold;
    engine::overlap_for_test(true);
    let (left, right) = tokio::join!(
        engine::collect(&books.owner, &books.transaction),
        engine::collect(&books.owner, &books.transaction),
    );
    engine::overlap_for_test(false);
    for done in [left, right] {
        assert_eq!(done?.state, "done");
    }
    once(&books).await
}

/// Stopped after the invoice payment: the next delivery does not pay again.
#[tokio::test]
async fn a_delivery_stopped_after_the_payment_does_not_pay_twice() -> Result<()> {
    let db = Db::in_memory().await?;
    let books = settled_part(&db).await?;
    engine::stop_once_for_test(&books.transaction, Stop::AfterPayment);
    let stopped = engine::collect(&books.owner, &books.transaction)
        .await
        .expect_err("stopped in the middle");
    assert_eq!(stopped.code, "payment.stale");
    let done = engine::collect(&books.owner, &books.transaction).await?;
    assert_eq!(done.state, "done");
    once(&books).await
}

/// Stopped after the fee entry: the next delivery does not post it again.
#[tokio::test]
async fn a_delivery_stopped_after_the_fee_does_not_post_it_twice() -> Result<()> {
    let db = Db::in_memory().await?;
    let books = settled_part(&db).await?;
    engine::stop_once_for_test(&books.transaction, Stop::AfterFee);
    let stopped = engine::collect(&books.owner, &books.transaction)
        .await
        .expect_err("stopped in the middle");
    assert_eq!(stopped.code, "payment.stale");
    let done = engine::collect(&books.owner, &books.transaction).await?;
    assert_eq!(done.state, "done");
    once(&books).await
}
