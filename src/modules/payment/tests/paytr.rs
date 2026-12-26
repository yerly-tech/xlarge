//! PayTR's three values (spec 185): the store's number, which is shown, and
//! the key and the salt, which are sealed and shown nowhere. Every value here
//! is made up, and nothing here opens a socket.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use serde_json::json;
use xlarge_module_payment::engine;
use xlarge_module_payment::providers::{self, Hosted, Refund};
use xlarge_module_payment::settings;
use xlarge_platform::egress::{Answer, Deliver, Egress, Outgoing, Resolve};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::second_step;
use xlarge_platform::tenant;

use crate::secrets::{Ready, ready};

/// PayTR's place in the list the screen is shown.
const PAYTR: usize = 7;

async fn rows(ready: &Ready, sql: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = ready
        .handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What a build before the store number and the salt kept: a pair, and a
/// provider row with neither.
async fn set_up_before(ready: &Ready, key: &str) -> Result<()> {
    // The first test of this process to serve a sealing key names it.
    let served = second_step::key().expect("a sealing key");
    let sealed = served.seal(
        json!({ "apiKey": key, "secret": "kept-before" })
            .to_string()
            .as_bytes(),
    )?;
    ready
        .handle
        .conn()
        .query(
            "CREATE type::record('payment_provider', 'paytr') SET
                 kind = 'paytr', enabled = true, live = true, version = 1;
             CREATE type::record('payment_secret', 'paytr') SET
                 provider = 'paytr', sealed_secret = $sealed, key_id = $key_id;",
        )
        .bind(("sealed", sealed))
        .bind(("key_id", served.id().to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

#[tokio::test]
async fn the_salt_is_kept_as_the_key_is_and_the_store_number_is_shown() -> Result<()> {
    let ready = ready().await?;
    let key = format!("merchant-key-{}", xlarge_platform::ids::new_id());
    let salt = format!("merchant-salt-{}", xlarge_platform::ids::new_id());
    let log = xlarge_platform::test_support::log::read(tracing::Level::TRACE);

    let shown = ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "version": 0,
                    "storeNumber": " 100001 ", "apiKey": key, "merchantSalt": salt }),
        )
        .await?;
    let read = ready.call("payment.settings", json!({})).await?;
    for answer in [&shown, &read] {
        let paytr = &answer["providers"][PAYTR];
        assert_eq!(paytr["kind"], "paytr", "{answer}");
        assert_eq!(paytr["storeNumber"], "100001", "{answer}");
        assert_eq!(paytr["secretSet"], true, "{answer}");
        assert_eq!(paytr["needsStoreNumber"], false, "{answer}");
        assert_eq!(paytr["needsSalt"], false, "{answer}");
        let text = answer.to_string();
        assert!(!text.contains(&key) && !text.contains(&salt), "{text}");
    }
    for table in ["payment_secret", "payment_provider", "audit"] {
        let found = rows(&ready, &format!("SELECT * FROM {table}")).await?;
        assert!(!found.is_empty(), "{table}");
        let text = serde_json::to_string(&found).expect("text");
        assert!(
            !text.contains(&key) && !text.contains(&salt),
            "{table}: {text}"
        );
    }
    let takeout = tenant::export(&ready.db, &Store::in_memory(), "acme").await?;
    assert!(takeout.contains("payment_provider:"));
    assert!(!takeout.contains("payment_secret:"));
    assert!(!takeout.contains(&key) && !takeout.contains(&salt));
    let logs = log.text();
    assert!(!logs.is_empty(), "the test read the log");
    assert!(!logs.contains(&key) && !logs.contains(&salt), "{logs}");

    let opened = settings::open_keys_for(&ready.handle, "paytr")
        .await?
        .expect("the workspace opens its own key");
    assert_eq!(opened.api_key, key);
    assert_eq!(opened.merchant_salt.as_deref(), Some(salt.as_str()));
    let debug = format!("{opened:?}");
    assert!(!debug.contains(&key) && !debug.contains(&salt), "{debug}");
    Ok(())
}

#[tokio::test]
async fn paytr_is_not_kept_without_all_three_and_says_which_is_missing() -> Result<()> {
    let ready = ready().await?;
    for (lacking, code) in [
        ("apiKey", "payment.paytr_no_key"),
        ("storeNumber", "payment.paytr_no_store_number"),
        ("merchantSalt", "payment.paytr_no_salt"),
    ] {
        let mut input = json!({ "kind": "paytr", "enabled": true, "version": 0,
                                "storeNumber": "100001", "apiKey": "k-1", "merchantSalt": "s-1" });
        input[lacking] = json!("  ");
        let why = ready
            .call("payment.save", input)
            .await
            .expect_err("one is missing");
        assert_eq!(why.code, code);
        assert_eq!(why.field.as_deref(), Some(lacking));
    }
    assert!(
        rows(&ready, "SELECT * FROM payment_provider")
            .await?
            .is_empty()
    );
    assert!(
        rows(&ready, "SELECT * FROM payment_secret")
            .await?
            .is_empty()
    );

    // The two are PayTR's alone: another provider keeps neither.
    let shown = ready
        .call(
            "payment.save",
            json!({ "kind": "iyzico", "enabled": true, "version": 0, "apiKey": "k-1",
                    "secret": "s-1", "storeNumber": "100001", "merchantSalt": "salt-1" }),
        )
        .await?;
    assert_eq!(
        shown["providers"][2]["storeNumber"],
        serde_json::Value::Null
    );
    assert_eq!(shown["providers"][2]["needsSalt"], false);
    let opened = settings::open_keys(&ready.handle).await?.expect("kept");
    assert_eq!(opened.merchant_salt, None);
    Ok(())
}

#[tokio::test]
async fn a_workspace_set_up_before_keeps_its_key_and_is_told_what_to_add() -> Result<()> {
    let ready = ready().await?;
    set_up_before(&ready, "k-before").await?;
    let shown = ready.call("payment.settings", json!({})).await?;
    let paytr = &shown["providers"][PAYTR];
    assert_eq!(paytr["enabled"], true, "{paytr}");
    assert_eq!(paytr["secretSet"], true, "{paytr}");
    assert_eq!(paytr["needsStoreNumber"], true, "{paytr}");
    assert_eq!(paytr["needsSalt"], true, "{paytr}");

    // A change of something else is still taken.
    let shown = ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "live": true, "version": 1,
                    "feeProfile": "fee.card" }),
        )
        .await?;
    assert_eq!(shown["providers"][PAYTR]["feeProfile"], "fee.card");
    assert_eq!(shown["providers"][PAYTR]["needsSalt"], true);

    // One of the two alone names the other.
    let why = ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "version": 2, "storeNumber": "100001" }),
        )
        .await
        .expect_err("the salt is still missing");
    assert_eq!(why.code, "payment.paytr_no_salt");

    // Off is always taken; on again asks for the two.
    ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": false, "version": 2 }),
        )
        .await?;
    let why = ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "version": 3 }),
        )
        .await
        .expect_err("turned on with neither");
    assert_eq!(why.code, "payment.paytr_no_store_number");

    // Adding the two leaves the key that was kept.
    let shown = ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "version": 3,
                    "storeNumber": "100001", "merchantSalt": "salt-1" }),
        )
        .await?;
    assert_eq!(shown["providers"][PAYTR]["needsStoreNumber"], false);
    assert_eq!(shown["providers"][PAYTR]["needsSalt"], false);
    let opened = settings::open_keys_for(&ready.handle, "paytr")
        .await?
        .expect("kept");
    assert_eq!(opened.api_key, "k-before");
    assert_eq!(opened.merchant_salt.as_deref(), Some("salt-1"));
    Ok(())
}

/// The schema is applied again over rows already there, twice, and each time
/// leaves them as they were.
#[tokio::test]
async fn the_schema_runs_twice_over_a_kept_provider_and_changes_nothing() -> Result<()> {
    let ready = ready().await?;
    set_up_before(&ready, "k-before").await?;
    let before = rows(&ready, "SELECT * FROM payment_provider").await?;
    for _ in 0..2 {
        ready
            .handle
            .conn()
            .query(xlarge_module_payment::SCHEMA)
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        assert_eq!(
            rows(&ready, "SELECT * FROM payment_provider").await?,
            before
        );
    }
    Ok(())
}

/// An egress that answers every call with `body` and keeps what was sent.
fn stand_in(body: &'static str) -> (Egress, Arc<Mutex<Vec<Outgoing>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    let resolve: Resolve =
        Arc::new(|_| Box::pin(async { Ok(vec![Ipv4Addr::new(93, 184, 216, 34).into()]) }));
    let send: Deliver = Arc::new(move |outgoing| {
        kept.lock().expect("seen").push(outgoing);
        Box::pin(async move {
            Ok(Answer {
                status: 200,
                body: body.as_bytes().to_vec(),
            })
        })
    });
    (Egress::stand_in(resolve, send), seen)
}

async fn paytr_on(ready: &Ready) -> Result<()> {
    ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "version": 0,
                    "storeNumber": "100001", "apiKey": "k-1", "merchantSalt": "salt-1" }),
        )
        .await?;
    Ok(())
}

/// The number and the salt the settings keep reach the adapter: its refund is
/// signed with them. The token was worked out with openssl.
#[tokio::test]
async fn the_kept_store_signs_a_refund() -> Result<()> {
    let ready = ready().await?;
    let refund = Refund {
        reference: "ORDER1".into(),
        amount_kurus: 1197,
        currency: "TRY".into(),
        places: 2,
    };
    let (egress, seen) = stand_in(r#"{"status":"success"}"#);
    let why = providers::paytr(&ready.handle, egress.clone())
        .await
        .err()
        .expect("nothing is kept yet");
    assert_eq!(why.code, "payment.paytr_no_key");

    paytr_on(&ready).await?;
    let paytr = providers::paytr(&ready.handle, egress).await?;
    paytr.refund(&refund).await?;
    let calls = seen.lock().expect("seen");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].url, "https://www.paytr.com/odeme/iade");
    assert_eq!(
        String::from_utf8_lossy(&calls[0].body),
        "merchant_id=100001&merchant_oid=ORDER1&return_amount=11.97\
         &paytr_token=j8yQTK%2Fo5RgJvs1fX6uRdYa0Yoa1rDvgU6fIMuvYfuQ%3D"
    );
    Ok(())
}

/// A key kept from before the two were asked for builds no adapter, and says
/// what to add.
#[tokio::test]
async fn a_store_set_up_before_is_told_what_its_adapter_lacks() -> Result<()> {
    let ready = ready().await?;
    set_up_before(&ready, "k-before").await?;
    let (egress, _) = stand_in("{}");
    let why = providers::paytr(&ready.handle, egress)
        .await
        .err()
        .expect("no store number");
    assert_eq!(why.code, "payment.paytr_no_store_number");
    Ok(())
}

/// What PayTR posts for ORDER1. The hashes were worked out with openssl, over
/// the order, the salt, the status and the total.
fn notice(status: &str, total: &str, rest: &str, hash: &str) -> Vec<u8> {
    let hash = hash
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D");
    format!("merchant_oid=ORDER1&status={status}&total_amount={total}{rest}&hash={hash}")
        .into_bytes()
}

const PAID: &str = "qa7EnZOVDohyFm8hK82lLH9SlKmk822z5TlgLS/rWX8=";
const PAID_MORE: &str = "mTi3T5t8NaFcnnP5jNibkyRtR2dxAw+7WKNXghHvWO8=";
const PAID_LESS: &str = "fOGvIidWBb//PV51JsT1/6o8Fv1/Ptf9s/ZMkvlJgNU=";
const FAILED: &str = "Zavk30lRx/pI8tAwd/ttmYlj42tGyMEIw2xjbKk9BCw=";
const ASKED: &str = "&payment_amount=1234&currency=TL&test_mode=1";

async fn standing(ready: &Ready) -> Result<(String, i64)> {
    let found = rows(ready, "SELECT state, version FROM payment_transaction").await?;
    Ok((
        found[0]["state"].as_str().expect("a state").to_string(),
        found[0]["version"].as_i64().expect("a version"),
    ))
}

#[tokio::test]
async fn only_a_notice_signed_for_this_amount_pays_and_only_once() -> Result<()> {
    let ready = ready().await?;
    paytr_on(&ready).await?;
    engine::begin_keyed(
        &ready.owner,
        "paytr",
        "cart",
        "cart-1",
        1234,
        "TRY",
        "ORDER1",
    )
    .await?;
    let pending = standing(&ready).await?;
    assert_eq!(pending.0, "pending");

    for (body, code) in [
        // The signature: none of PayTR's, another notice's, a changed total.
        (
            notice("success", "1234", ASKED, "bm90IHRoZSBoYXNo"),
            "payment.bad_signature",
        ),
        (
            notice("success", "1234", ASKED, FAILED),
            "payment.bad_signature",
        ),
        (
            notice("success", "1500", ASKED, PAID),
            "payment.bad_signature",
        ),
        // The amount: less collected, another asked, another currency.
        (
            notice("success", "1233", ASKED, PAID_LESS),
            "payment.not_settled",
        ),
        (
            notice(
                "success",
                "1233",
                "&payment_amount=1233&currency=TL&test_mode=1",
                PAID_LESS,
            ),
            "payment.not_settled",
        ),
        (
            notice(
                "success",
                "1234",
                "&payment_amount=1234&currency=USD&test_mode=1",
                PAID,
            ),
            "payment.not_settled",
        ),
        (
            notice("success", "1234", "", PAID),
            "payment.provider_bad_answer",
        ),
        // The test mark: none, and this store is a test's.
        (
            notice("success", "1234", "&payment_amount=1234&currency=TL", PAID),
            "payment.not_settled",
        ),
        (
            notice("failed", "1234", "&failed_reason_code=6", FAILED),
            "payment.not_settled",
        ),
    ] {
        let why = engine::paytr_notice(&ready.owner, &body)
            .await
            .expect_err("nothing is paid");
        assert_eq!(why.code, code, "{}", String::from_utf8_lossy(&body));
        assert_eq!(standing(&ready).await?, pending);
    }
    let failed = notice(
        "failed",
        "1234",
        "&failed_reason_code=6&test_mode=1",
        FAILED,
    );
    assert_eq!(
        engine::paytr_notice(&ready.owner, &failed).await?.state,
        "pending"
    );
    assert_eq!(standing(&ready).await?, pending);

    let paid = notice("success", "1500", ASKED, PAID_MORE);
    assert_eq!(
        engine::paytr_notice(&ready.owner, &paid).await?.state,
        "done"
    );
    let done = standing(&ready).await?;
    assert_eq!(done, ("done".to_string(), pending.1 + 1));

    // PayTR repeats a notice until it is answered. Nothing moves again, nor
    // for a late failure, nor once the money was given back.
    for again in [&paid, &notice("success", "1234", ASKED, PAID), &failed] {
        assert_eq!(
            engine::paytr_notice(&ready.owner, again).await?.state,
            "done"
        );
        assert_eq!(standing(&ready).await?, done);
    }
    ready
        .handle
        .conn()
        .query(
            "UPDATE payment_transaction SET state = 'refunded', refunded_kurus = 1234,
                 version = version + 1",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert_eq!(
        engine::paytr_notice(&ready.owner, &paid).await?.state,
        "refunded"
    );
    assert_eq!(
        standing(&ready).await?,
        ("refunded".to_string(), done.1 + 1)
    );
    Ok(())
}

/// A payment tried while the store was in test does not count once it is live.
#[tokio::test]
async fn a_test_notice_pays_nothing_on_a_live_store() -> Result<()> {
    let ready = ready().await?;
    ready
        .call(
            "payment.save",
            json!({ "kind": "paytr", "enabled": true, "live": true, "version": 0,
                    "storeNumber": "100001", "apiKey": "k-1", "merchantSalt": "salt-1" }),
        )
        .await?;
    engine::begin_keyed(
        &ready.owner,
        "paytr",
        "cart",
        "cart-1",
        1234,
        "TRY",
        "ORDER1",
    )
    .await?;
    let tried = notice("success", "1234", ASKED, PAID);
    let why = engine::paytr_notice(&ready.owner, &tried)
        .await
        .expect_err("no money came");
    assert_eq!(why.code, "payment.not_settled");
    assert_eq!(standing(&ready).await?.0, "pending");
    Ok(())
}

/// A payment an older build started has PayTR's page token as its reference.
/// The adapter sends it as the order, PayTR knows no such order, and that is
/// what is said; and the engine, which calls no provider for a refund, sends
/// the person to PayTR's panel. Neither moves the payment.
#[tokio::test]
async fn a_payment_kept_with_the_page_s_token_is_refused_clearly() -> Result<()> {
    let ready = ready().await?;
    paytr_on(&ready).await?;
    engine::begin_keyed(
        &ready.owner,
        "paytr",
        "cart",
        "cart-1",
        1234,
        "TRY",
        "ORDER1",
    )
    .await?;
    ready
        .handle
        .conn()
        .query(
            "UPDATE payment_transaction SET state = 'done', provider_ref = 'tokenofapage',
                 version = version + 1",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let kept = standing(&ready).await?;

    let (egress, seen) = stand_in(r#"{"status":"failed"}"#);
    let why = providers::paytr(&ready.handle, egress)
        .await?
        .refund(&Refund {
            reference: "tokenofapage".into(),
            amount_kurus: 1234,
            currency: "TRY".into(),
            places: 2,
        })
        .await
        .expect_err("PayTR knows no such order");
    assert_eq!(why.code, "payment.paytr_no_such_order");
    assert_eq!(seen.lock().expect("seen").len(), 1);

    let why = engine::refund(&ready.owner, "ORDER1", 1234)
        .await
        .expect_err("given back at PayTR");
    assert_eq!(why.code, "payment.refund_at_provider");
    assert_eq!(standing(&ready).await?, kept);
    Ok(())
}
