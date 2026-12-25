//! Demo, scripted (spec 185). The next answer is queued by the test. Nothing
//! in this file, or in the engine, opens a socket.

use xlarge_module_invoice::invoices;
use xlarge_module_payment::engine::{self, Step};
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;

const PASSWORD: &str = "a long enough password";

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

async fn workspace(db: &Db, key: &str) -> Result<(Handle, Ctx)> {
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(db, key, "payment", Some("for a test".into()), None)
        .await?;
    xlarge_module_payment::migrate(&handle).await?;
    let email = format!("owner@{key}.test");
    identity::create_user(
        &handle,
        NewUser {
            email: email.clone(),
            name: email.clone(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, &email, PASSWORD).await?;
    let owner = Ctx::open(db, &Store::in_memory(), key, &grant.token).await?;
    Ok((handle, owner))
}

async fn scripted_demo() -> Result<()> {
    engine::clear_script();
    let db = Db::in_memory().await?;
    let (handle, owner) = workspace(&db, "acme").await?;
    plan::keep(&db, "acme", trial()).await?;
    let invoice = books::one_invoice(&db, "acme", &owner, &handle).await?;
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

    engine::script(Step {
        paid: true,
        fee_kurus: 25,
    });
    let opened = engine::begin(&owner, "demo", "invoice", &invoice.id, 1500, "TRY").await?;
    assert_eq!(opened.state, "pending");
    let done = engine::collect(&owner, &opened.id).await?;
    assert_eq!(done.state, "done");
    assert_eq!(done.amount_kurus, 1500);
    assert_eq!(done.fee_kurus, 25);
    assert_eq!(done.refunded_kurus, 0);
    let paid = invoices::get(&handle, &invoice.id).await?;
    assert_eq!(paid.payments.len(), 1);
    assert_eq!(paid.payments[0].method, "card");
    assert_eq!(
        paid.payments[0].amount,
        engine::decimal_of(1500, invoice.places)?
    );
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE fee_posted FROM ONLY type::record('payment_transaction', $id);
             SELECT VALUE fee_profile FROM ONLY type::record('payment_transaction', $id);",
        )
        .bind(("id", opened.id.clone()))
        .await?;
    let posted: Option<bool> = response.take(0)?;
    let profile: Option<String> = response.take(1)?;
    assert_eq!(posted, Some(false));
    assert_eq!(profile.as_deref(), Some("payment.fee"));

    engine::script(Step {
        paid: true,
        fee_kurus: 99,
    });
    let again = engine::collect(&owner, &opened.id).await?;
    assert_eq!(again.fee_kurus, 25);
    assert_eq!(again.state, "done");
    assert_eq!(engine::scripted(), 1);
    assert_eq!(invoices::get(&handle, &invoice.id).await?.payments.len(), 1);
    engine::clear_script();

    let part = engine::refund(&owner, &opened.id, 400).await?;
    assert_eq!(part.state, "partly_refunded");
    assert_eq!(part.refunded_kurus, 400);
    assert_eq!(part.amount_kurus, 1500);
    assert_eq!(part.fee_kurus, 25);
    let over = engine::refund(&owner, &opened.id, 2000)
        .await
        .expect_err("above what is still taken");
    assert_eq!(over.code, "payment.refund_state");
    let full = engine::refund(&owner, &opened.id, 1100).await?;
    assert_eq!(full.state, "refunded");
    assert_eq!(full.refunded_kurus, 1500);
    assert_eq!(full.fee_kurus, 25);
    assert_eq!(invoices::get(&handle, &invoice.id).await?.payments.len(), 1);

    engine::script(Step {
        paid: false,
        fee_kurus: 25,
    });
    let failing = engine::begin(&owner, "demo", "invoice", "inv-fail", 800, "TRY").await?;
    let failed = engine::collect(&owner, &failing.id).await?;
    assert_eq!(failed.state, "failed");
    assert_eq!(failed.amount_kurus, 800);
    assert_eq!(failed.fee_kurus, 0);
    assert_eq!(engine::scripted(), 0);

    let currency = engine::begin(&owner, "iyzico", "invoice", "inv-usd", 100, "USD")
        .await
        .expect_err("iyzico takes TRY");
    assert_eq!(currency.code, "payment.currency");

    let off = engine::begin(&owner, "transfer", "invoice", "inv-off", 100, "TRY")
        .await
        .expect_err("transfer is off");
    assert_eq!(off.code, "payment.provider_off");

    owner
        .handle()
        .conn()
        .query(
            "UPSERT type::record('payment_provider', 'iyzico') SET
                 kind = 'iyzico', enabled = true, live = false",
        )
        .await?
        .check()?;
    let pending = engine::begin(&owner, "iyzico", "invoice", "inv-iy", 100, "TRY").await?;
    let held = engine::collect(&owner, &pending.id).await?;
    assert_eq!(held.state, "pending");
    assert_eq!(held.version, pending.version);

    let (live_handle, live) = workspace(&db, "live").await?;
    live_handle
        .conn()
        .query(
            "UPSERT type::record('payment_provider', 'demo') SET
                 kind = 'demo', enabled = true, live = false",
        )
        .await?
        .check()?;
    let refused = engine::begin(&live, "demo", "invoice", "inv-live", 100, "TRY")
        .await
        .expect_err("a live workspace has no demo");
    assert_eq!(refused.code, "payment.demo_live");

    let source = include_str!("../src/engine.rs");
    assert!(!source.contains("std::net"));
    assert!(!source.contains("TcpListener"));
    assert!(!source.contains("Egress"));
    Ok(())
}

#[test]
fn a_scripted_demo_payment_keeps_the_fee_and_refunds_part() -> Result<()> {
    let _hold = crate::pay::hold_demo_script();
    engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(scripted_demo());
    engine::clear_script();
    ran
}
