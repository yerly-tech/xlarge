//! iyzico with the workspace's own sealed keys (spec 185).
//!
//! The fake answers in this process. Nothing here opens a socket. A second
//! workspace cannot spend the first workspace's key: the fake is keyed to
//! the first, so the second's checkout is refused.

use std::sync::LazyLock;

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::invoices;
use xlarge_module_payment::engine::{self, Payer};
use xlarge_module_payment::model::{NoticeIn, Save};
use xlarge_module_payment::port::Door;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::Egress;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::iyzico::fake::Fake;
use xlarge_platform::registry::Registry;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;

const PASSWORD: &str = "a long enough password";
const CALLBACK: &str = "https://pay.example.test/back";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

struct StandIn {
    egress: Egress,
}

impl Door for StandIn {
    fn egress(&self) -> Egress {
        self.egress.clone()
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Seen {
    state: String,
    version: i64,
    fee_kurus: i64,
    refunded_kurus: i64,
    provider_ref: Option<String>,
    provider_payment_id: Option<String>,
}

async fn seen(handle: &Handle, id: &str) -> Result<Seen> {
    let mut response = handle
        .conn()
        .query(
            "SELECT state, version, fee_kurus, refunded_kurus, provider_ref,
                    provider_payment_id
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Seen> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move"))
}

async fn row_text(handle: &Handle, id: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT * FROM ONLY type::record('payment_transaction', $id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(row.unwrap_or_default().to_string())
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

fn payer_of(buyer: xlarge_platform::iyzico::Buyer) -> Payer {
    Payer {
        id: buyer.id,
        name: buyer.name,
        surname: buyer.surname,
        email: buyer.email,
        identity_number: buyer.identity_number,
        address: buyer.address,
        city: buyer.city,
        country: buyer.country,
        zip: buyer.zip,
        ip: buyer.ip,
    }
}

fn saving(api_key: &str, secret: &str) -> Save {
    Save {
        kind: "iyzico".into(),
        enabled: true,
        live: false,
        api_key: Some(api_key.into()),
        secret: Some(secret.into()),
        store_number: None,
        merchant_salt: None,
        fee_profile: None,
        iban: None,
        currency: None,
        version: 0,
    }
}

#[tokio::test]
async fn a_signed_notice_finishes_one_payment_and_another_workspace_cannot_use_the_key()
-> Result<()> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let fake = Fake::new("acme-key", "acme-secret")?;
    let db = Db::in_memory().await?;
    let (a_handle, a) = workspace(&db, "acme").await?;
    let (_b_handle, b) = workspace(&db, "beta").await?;
    settings::save(&a, saving("acme-key", "acme-secret")).await?;
    settings::save(&b, saving("other-key", "other-secret")).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_payment::actions::definitions())?;

    let invoice = books::one_invoice(&db, "acme", &a, &a_handle).await?;
    let opened = engine::begin(
        &a,
        "iyzico",
        "invoice",
        &invoice.id,
        engine::minor_of(invoice.open, invoice.places)?,
        &invoice.currency,
    )
    .await?;
    let buyer = payer_of(Fake::buyer());
    let unwired = engine::checkout(&a, &opened.id, buyer.clone(), CALLBACK)
        .await
        .expect_err("the door is not wired yet");
    assert_eq!(unwired.code, "payment.not_wired");
    assert!(seen(&a_handle, &opened.id).await?.provider_ref.is_none());

    let door: &'static StandIn = Box::leak(Box::new(StandIn {
        egress: fake.egress(),
    }));
    xlarge_module_payment::port::wire(door);

    let other = engine::begin(&b, "iyzico", "cart", "cart-b", 1500, "TRY").await?;
    let refused = engine::checkout(&b, &other.id, buyer.clone(), CALLBACK)
        .await
        .expect_err("beta's key is not the one the fake accepts");
    assert_eq!(refused.code, "iyzico.refused");
    assert!(seen(b.handle(), &other.id).await?.provider_ref.is_none());

    let mut missing = buyer.clone();
    missing.email.clear();
    let incomplete = engine::checkout(&a, &opened.id, missing, CALLBACK)
        .await
        .expect_err("an e-mail is required");
    assert_eq!(incomplete.code, "payment.buyer_incomplete");
    assert!(seen(&a_handle, &opened.id).await?.provider_ref.is_none());

    let no_callback = engine::checkout(&a, &opened.id, buyer.clone(), "   ")
        .await
        .expect_err("a callback is required");
    assert_eq!(no_callback.code, "payment.cannot_move");
    assert!(seen(&a_handle, &opened.id).await?.provider_ref.is_none());

    let page = engine::checkout(&a, &opened.id, buyer, CALLBACK).await?;
    assert!(page.url.contains("tok-"));
    let pending = seen(&a_handle, &opened.id).await?;
    assert_eq!(pending.state, "pending");
    assert!(pending.provider_ref.is_some());
    let stored = row_text(&a_handle, &opened.id).await?;
    assert!(!stored.contains("ada@example.com"));
    assert!(!stored.contains("11111111111"));

    let bad = engine::webhook(
        &a,
        NoticeIn {
            signature: Some("not-the-signature".into()),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            token: fake.token_for(&opened.id),
            conversation_id: opened.id.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await
    .expect_err("a bad signature writes nothing");
    assert_eq!(bad.code, "payment.bad_signature");
    let still = seen(&a_handle, &opened.id).await?;
    assert_eq!(still.state, "pending");
    assert_eq!(still.version, pending.version);

    // The card was turned down, and iyzico says so when it is asked. The
    // payment waits: the payer may take another card on the same page.
    fake.set_status(&fake.token_for(&opened.id), "FAILURE");
    let mismatch = fake.webhook_header("CHECKOUT_FORM_AUTH", "pay-1", &opened.id, "FAILURE");
    let unsettled = engine::webhook(
        &a,
        NoticeIn {
            signature: Some(mismatch),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            token: fake.token_for(&opened.id),
            conversation_id: opened.id.clone(),
            status: "FAILURE".into(),
        },
    )
    .await
    .expect_err("a card turned down writes nothing");
    assert_eq!(unsettled.code, "payment.not_settled");
    let open = seen(&a_handle, &opened.id).await?;
    assert_eq!(open.state, "pending");
    assert_eq!(open.version, pending.version);

    fake.set_status(&fake.token_for(&opened.id), "SUCCESS");
    let header = fake.webhook_header("CHECKOUT_FORM_AUTH", "pay-1", &opened.id, "SUCCESS");
    let answered = registry
        .call(
            &a,
            "payment.iyzico_webhook",
            serde_json::json!({
                "signature": header,
                "eventType": "CHECKOUT_FORM_AUTH",
                "paymentId": "pay-1",
                "token": fake.token_for(&opened.id),
                "conversationId": opened.id,
                "status": "SUCCESS",
            }),
        )
        .await?;
    assert_eq!(answered["state"], "done");
    assert_eq!(answered["feeKurus"], 0);
    let done = seen(&a_handle, &opened.id).await?;
    assert_eq!(done.state, "done");
    assert_eq!(done.fee_kurus, 0);
    // iyzico's own number, from its answer and not from the notice.
    let number = fake.payment_id(&fake.token_for(&opened.id));
    assert_eq!(done.provider_payment_id, Some(number));

    let again = engine::webhook(
        &a,
        NoticeIn {
            signature: Some(header),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            token: fake.token_for(&opened.id),
            conversation_id: opened.id.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await?;
    assert_eq!(again.state, "done");
    assert_eq!(again.version, done.version);
    let paid = invoices::get(&a_handle, &invoice.id).await?;
    assert_eq!(paid.payments.len(), 1);
    assert_eq!(paid.payments[0].method, "card");
    assert_eq!(paid.payments[0].amount, invoice.open);

    let crossed = engine::webhook(
        &b,
        NoticeIn {
            signature: Some(fake.webhook_header(
                "CHECKOUT_FORM_AUTH",
                "pay-1",
                &opened.id,
                "SUCCESS",
            )),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            token: fake.token_for(&opened.id),
            conversation_id: opened.id.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await
    .expect_err("beta's secret does not sign acme's notice");
    assert_eq!(crossed.code, "payment.bad_signature");
    assert_eq!(seen(&a_handle, &opened.id).await?.version, done.version);

    let refund = engine::refund(&a, &opened.id, 100)
        .await
        .expect_err("iyzico has no documented refund");
    assert_eq!(refund.code, "payment.refund_not_with_iyzico");
    let kept = seen(&a_handle, &opened.id).await?;
    assert_eq!(kept.state, "done");
    assert_eq!(kept.refunded_kurus, 0);
    assert_eq!(kept.version, done.version);

    // An older ticket page can finish after its seat has been released.
    let seat = engine::begin(&a, "iyzico", "event", "old-seat", 1500, "TRY").await?;
    engine::checkout(&a, &seat.id, payer_of(Fake::buyer()), CALLBACK).await?;
    let late = NoticeIn {
        signature: Some(fake.webhook_header("CHECKOUT_FORM_AUTH", "pay-2", &seat.id, "SUCCESS")),
        event_type: "CHECKOUT_FORM_AUTH".into(),
        payment_id: "pay-2".into(),
        token: fake.token_for(&seat.id),
        conversation_id: seat.id.clone(),
        status: "SUCCESS".into(),
    };
    assert!(
        xlarge_platform::db::stopped_after(
            |s| s.contains("provider_payment_id = $number"),
            engine::webhook(&a, late)
        )
        .await
        .is_none()
    );
    let listed = engine::look_at(&a).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].order, seat.id);
    assert_eq!(listed[0].why, "payment.ticket_unconfirmed");

    let booth = engine::begin(&a, "iyzico", "event_booth", "released", 1500, "TRY").await?;
    engine::checkout(&a, &booth.id, payer_of(Fake::buyer()), CALLBACK).await?;
    engine::webhook(
        &a,
        NoticeIn {
            signature: Some(fake.webhook_header(
                "CHECKOUT_FORM_AUTH",
                "pay-3",
                &booth.id,
                "SUCCESS",
            )),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-3".into(),
            token: fake.token_for(&booth.id),
            conversation_id: booth.id.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await?;
    let listed = engine::look_at(&a).await?;
    assert!(
        listed
            .iter()
            .any(|row| row.order == booth.id && row.why == "payment.booth_unconfirmed")
    );
    engine::dealt_with(&a, &booth.id).await?;
    assert_eq!(engine::look_at(&a).await?.len(), 1);
    Ok(())
}
