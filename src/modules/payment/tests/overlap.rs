//! Two callers that both passed the read. A refund must add the kuruş it
//! gives back and refuse a version it did not read. A second `begin` for the
//! same document must come back with the row that won the unique index.

use xlarge_module_payment::engine;
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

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

async fn demo(db: &Db) -> Result<Ctx> {
    tenant::create(
        db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(db, "acme", "payment", Some("for a test".into()), None)
        .await?;
    xlarge_module_payment::migrate(&handle).await?;
    plan::keep(db, "acme", trial()).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", PASSWORD).await?;
    let owner = Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await?;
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
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    Ok(owner)
}

struct Hold;

impl Drop for Hold {
    fn drop(&mut self) {
        engine::overlap_for_test(false);
    }
}

#[tokio::test]
async fn two_partial_refunds_add_instead_of_replacing() -> Result<()> {
    let db = Db::in_memory().await?;
    let owner = demo(&db).await?;
    let opened = engine::begin(&owner, "demo", "cart", "cart-1", 1500, "TRY").await?;
    owner
        .handle()
        .conn()
        .query(
            "UPDATE type::record('payment_transaction', $id) SET
                 state = 'done', version = version + 1",
        )
        .bind(("id", opened.id.clone()))
        .await?
        .check()?;

    let _hold = Hold;
    engine::overlap_for_test(true);
    let (left, right) = tokio::join!(
        engine::refund(&owner, &opened.id, 400),
        engine::refund(&owner, &opened.id, 500),
    );
    engine::overlap_for_test(false);

    let mut accepted = 0i64;
    for result in [left, right] {
        match result {
            Ok(_) => accepted += 1,
            Err(err) => assert_eq!(err.code, "payment.stale", "{err:?}"),
        }
    }
    let stored = engine::opened(&owner, &opened.id).await?;
    // Both writes landing with only one of the two amounts is the lost update.
    assert_ne!(
        (accepted, stored.refunded_kurus),
        (2, 400),
        "the second write replaced the first"
    );
    assert_ne!(
        (accepted, stored.refunded_kurus),
        (2, 500),
        "the second write replaced the first"
    );
    let landed = stored.refunded_kurus;
    assert!(
        landed == 400 || landed == 500 || landed == 900,
        "refunded {landed}"
    );
    if accepted == 1 {
        let other = if landed == 400 { 500 } else { 400 };
        let again = engine::refund(&owner, &opened.id, other).await?;
        assert_eq!(again.refunded_kurus, 900);
        assert_eq!(again.state, "partly_refunded");
    }
    Ok(())
}

#[tokio::test]
async fn a_begin_that_loses_the_unique_index_returns_the_row_that_won() -> Result<()> {
    let db = Db::in_memory().await?;
    let owner = demo(&db).await?;
    let _hold = Hold;
    engine::overlap_for_test(true);
    let (left, right) = tokio::join!(
        engine::begin(&owner, "demo", "cart", "cart-race", 1000, "TRY"),
        engine::begin(&owner, "demo", "cart", "cart-race", 1000, "TRY"),
    );
    engine::overlap_for_test(false);
    let left = left?;
    let right = right?;
    assert_eq!(left.id, right.id);
    assert_eq!(left.amount_kurus, 1000);
    assert_eq!(right.state, "pending");
    Ok(())
}
