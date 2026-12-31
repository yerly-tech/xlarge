//! Paying a month by card through the door and the callback (spec 171).
#![cfg(test)]

use serde_json::{Value, json};
use tower::ServiceExt;
use xlarge_platform::identity::Role;
use xlarge_platform::iyzico::fake::Fake;
use xlarge_platform::pay;
use xlarge_platform::prices;

use crate::walk_helpers::{Fixture, ready};

async fn plant(server: &Fixture) {
    plant_in(server, "TRY").await;
}

/// The same, priced in one of the list's three currencies.
async fn plant_in(server: &Fixture, currency: &str) {
    let platform = server.db.platform().await.expect("platform");
    let catalog = xlarge_catalog::apps::catalog();
    let known = xlarge_platform::prices::Known {
        apps: catalog.apps.iter().map(|app| app.key.clone()).collect(),
        bundles: xlarge_catalog::apps::declared_bundles()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    };
    prices::save_draft(
        &platform,
        xlarge_platform::prices::ListDraft {
            currency_source: "USD".into(),
            cap_usd: 100_000,
            cap_lira: 100_000,
            cap_eur: 100_000,
            proposed_by: "agent".into(),
            sources: None,
            note: None,
            lines: vec![xlarge_platform::prices::LineDraft {
                app: Some("sales".into()),
                bundle: None,
                usd: 700,
                lira: 34_900,
                eur: 650,
                outside_cap: false,
            }],
        },
        &known,
        "test",
    )
    .await
    .expect("a draft");
    prices::publish(&platform, 1, "seed")
        .await
        .expect("published");
    prices::keep_billing(
        &platform,
        "acme",
        prices::Billing {
            apps: vec!["sales".into()],
            bundles: Vec::new(),
            free_app: None,
            period: "month".into(),
            paid_until: Some("2026-06-01".into()),
            price_version: Some(1),
            country: Some("TR".into()),
            currency: Some(currency.into()),
            grandfathered: false,
        },
        "test",
    )
    .await
    .expect("billing");
    platform
        .conn()
        .query("DELETE workspace_app WHERE tenant = $tenant AND app = $app")
        .bind(("tenant", "acme"))
        .bind(("app", "sales"))
        .await
        .and_then(|response| response.check())
        .expect("clear the first day");
    prices::note_app(&platform, "acme", "sales", "2020-01-01")
        .await
        .expect("past the free month");
}

fn agreed() -> Value {
    json!({ "preInformation": true, "distanceContract": true, "noWithdrawal": true })
}

async fn ask(fixture: &Fixture, token: &str, action: &str) -> (u16, Value) {
    ask_with(fixture, token, action, json!({})).await
}

async fn ask_with(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

#[tokio::test]
async fn the_owner_pays_a_month_by_card_against_the_fake() {
    let fake = Fake::new("api-key", "secret").expect("fake");
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let server = ready().await;
        plant(&server).await;
        let owner = server.owner().await;
        let (status, shown) = ask(&server, &owner, "workspace.subscription").await;
        assert_eq!(status, 200, "{shown}");
        assert_eq!(shown["mayPay"], true, "{shown}");
        assert_eq!(shown["mayPayCard"], true, "{shown}");

        let (status, away) = ask_with(&server, &owner, "workspace.buy", agreed()).await;
        assert_eq!(status, 200, "{away}");
        assert_eq!(away["away"], true, "{away}");
        let link = away["secretLink"].as_str().expect("a page");
        assert!(link.starts_with("https://"), "{link}");
        let token = link.rsplit('/').next().expect("a token");

        let manager = server.joins(Role::Manager).await;
        let (status, refused) = ask(&server, &manager, "workspace.buy").await;
        assert_eq!(status, 403, "{refused}");
        assert_eq!(refused["code"], "action.not_allowed");

        let before = prices::billing_of(&server.db.platform().await.expect("platform"), "acme")
            .await
            .expect("read")
            .expect("billing");
        assert_eq!(before.paid_until.as_deref(), Some("2026-06-01"));

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/pay/iyzico/callback")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(axum::body::Body::from(format!("token={token}")))
            .expect("a request");
        let response = server.router().oneshot(request).await.expect("a response");
        assert_eq!(response.status().as_u16(), 303, "callback");

        let after = prices::billing_of(&server.db.platform().await.expect("platform"), "acme")
            .await
            .expect("read")
            .expect("billing");
        assert_ne!(after.paid_until.as_deref(), Some("2026-06-01"));
        let paid_until = after.paid_until.clone();
        let conversation_id = fake
            .conversation_of(token)
            .expect("the fake saw this checkout");

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/pay/iyzico/webhook")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(
                json!({
                    "iyziEventType": "CHECKOUT_FORM_AUTH",
                    "iyziPaymentId": 28157797,
                    "token": fake.token_for(&conversation_id),
                    "paymentConversationId": conversation_id,
                    "status": "SUCCESS"
                })
                .to_string(),
            ))
            .expect("a request");
        let response = server.router().oneshot(request).await.expect("a response");
        assert_eq!(response.status().as_u16(), 401, "missing signature");

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/pay/iyzico/webhook")
            .header("content-type", "application/json")
            .header("x-iyz-signature-v3", "deadbeef")
            .body(axum::body::Body::from(
                json!({
                    "iyziEventType": "CHECKOUT_FORM_AUTH",
                    "iyziPaymentId": 28157797,
                    "token": fake.token_for(&conversation_id),
                    "paymentConversationId": conversation_id,
                    "status": "SUCCESS"
                })
                .to_string(),
            ))
            .expect("a request");
        let response = server.router().oneshot(request).await.expect("a response");
        assert_eq!(response.status().as_u16(), 401, "wrong signature");

        let header = fake.webhook_header(
            "CHECKOUT_FORM_AUTH",
            "28157797",
            &conversation_id,
            "SUCCESS",
        );
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/pay/iyzico/webhook")
            .header("content-type", "application/json")
            .header("x-iyz-signature-v3", header)
            .body(axum::body::Body::from(
                json!({
                    "iyziEventType": "CHECKOUT_FORM_AUTH",
                    "iyziPaymentId": 28157797,
                    "token": fake.token_for(&conversation_id),
                    "paymentConversationId": conversation_id,
                    "status": "SUCCESS"
                })
                .to_string(),
            ))
            .expect("a request");
        let response = server.router().oneshot(request).await.expect("a response");
        assert_eq!(response.status().as_u16(), 200, "already applied");

        let still = prices::billing_of(&server.db.platform().await.expect("platform"), "acme")
            .await
            .expect("read")
            .expect("billing");
        assert_eq!(still.paid_until, paid_until);
    })
    .await;
}

/// The card's entries in the workspace's own chain.
async fn card_entries(server: &Fixture) -> Vec<xlarge_platform::audit::Entry> {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    xlarge_platform::audit::all(&handle)
        .await
        .expect("entries")
        .into_iter()
        .filter(|entry| entry.action == "workspace.card_paid")
        .collect()
}

async fn chain_is_whole(server: &Fixture) {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let verdict = xlarge_platform::audit::verify(&handle)
        .await
        .expect("the chain");
    assert!(verdict.is_whole(), "{verdict:?}");
}

async fn call_back(server: &Fixture, token: &str) -> u16 {
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/pay/iyzico/callback")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from(format!("token={token}")))
        .expect("a request");
    let response = server.router().oneshot(request).await.expect("a response");
    response.status().as_u16()
}

async fn hook(server: &Fixture, fake: &Fake, conversation_id: &str) -> u16 {
    let header = fake.webhook_header("CHECKOUT_FORM_AUTH", "28157797", conversation_id, "SUCCESS");
    let request = axum::http::Request::builder()
        .method("POST")
        .uri("/pay/iyzico/webhook")
        .header("content-type", "application/json")
        .header("x-iyz-signature-v3", header)
        .body(axum::body::Body::from(
            json!({
                "iyziEventType": "CHECKOUT_FORM_AUTH",
                "iyziPaymentId": 28157797,
                "token": fake.token_for(conversation_id),
                "paymentConversationId": conversation_id,
                "status": "SUCCESS"
            })
            .to_string(),
        ))
        .expect("a request");
    let response = server.router().oneshot(request).await.expect("a response");
    response.status().as_u16()
}

/// One entry, by the machine, naming the order and the new day; nothing of
/// the card, the token or the keys.
async fn one_card_entry(server: &Fixture, conversation_id: &str, token: &str) {
    let paid_until = prices::billing_of(&server.db.platform().await.expect("platform"), "acme")
        .await
        .expect("read")
        .expect("billing")
        .paid_until
        .expect("a paid-through day");
    assert_ne!(paid_until, "2026-06-01");
    let entries = card_entries(server).await;
    assert_eq!(entries.len(), 1, "{entries:?}");
    let entry = &entries[0];
    assert_eq!(entry.actor, "system", "{entry:?}");
    let input = entry.input.clone().expect("what was paid");
    assert_eq!(input["conversationId"], conversation_id, "{input}");
    assert_eq!(input["paidUntil"], paid_until, "{input}");
    let said = input.to_string();
    assert!(!said.contains(token), "the token is in the chain: {said}");
    assert!(!said.contains("secret"), "a key is in the chain: {said}");
    chain_is_whole(server).await;
}

/// ADR 0011: the money moves in the platform database, and the workspace's
/// own chain says so once, whichever of iyzico's two calls lands first. Each
/// test keeps its own fake, so a parallel test's checkout is not this one's.
async fn one_entry_whichever_lands_first(callback_first: bool) {
    let fake = Fake::new("api-key", "secret").expect("fake");
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let server = ready().await;
        plant(&server).await;
        let owner = server.owner().await;
        let (status, away) = ask_with(&server, &owner, "workspace.buy", agreed()).await;
        assert_eq!(status, 200, "{away}");
        let link = away["secretLink"].as_str().expect("a page");
        let token = link.rsplit('/').next().expect("a token").to_string();
        let conversation_id = fake
            .conversation_of(&token)
            .expect("the fake saw this checkout");
        assert!(card_entries(&server).await.is_empty());

        for callback in [callback_first, !callback_first] {
            if callback {
                assert_eq!(call_back(&server, &token).await, 303, "callback");
            } else {
                assert_eq!(hook(&server, &fake, &conversation_id).await, 200, "webhook");
            }
            one_card_entry(&server, &conversation_id, &token).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_card_payment_leaves_one_entry_in_the_workspace_chain_callback_first() {
    one_entry_whichever_lands_first(true).await;
}

#[tokio::test]
async fn a_card_payment_leaves_one_entry_in_the_workspace_chain_webhook_first() {
    one_entry_whichever_lands_first(false).await;
}

/// 21:30 UTC on 1 June is the morning of 2 June in this workspace. The
/// paid-through day is that morning plus a month, not the wall clock's day.
#[tokio::test]
async fn a_card_payment_is_dated_on_the_database_clock_in_the_workspace_zone() {
    let fake = Fake::new("api-key", "secret").expect("fake");
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let server = ready().await;
        let zone = xlarge_platform::tenant::get(&server.db, "acme")
            .await
            .expect("the workspace")
            .timezone;
        assert_eq!(zone, "Europe/Istanbul");
        plant(&server).await;
        let owner = server.owner().await;
        let (status, away) = ask_with(&server, &owner, "workspace.buy", agreed()).await;
        assert_eq!(status, 200, "{away}");
        let link = away["secretLink"].as_str().expect("a page");
        let token = link.rsplit('/').next().expect("a token");
        server.db.set_clock(
            xlarge_platform::clock::Clock::fixed("2026-06-01T21:30:00Z").expect("a clock"),
        );

        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/pay/iyzico/callback")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(axum::body::Body::from(format!("token={token}")))
            .expect("a request");
        let response = server.router().oneshot(request).await.expect("a response");
        assert_eq!(response.status().as_u16(), 303, "callback");

        let after = prices::billing_of(&server.db.platform().await.expect("platform"), "acme")
            .await
            .expect("read")
            .expect("billing");
        assert_eq!(after.paid_until.as_deref(), Some("2026-07-02"));
    })
    .await;
}

#[tokio::test]
async fn the_owner_asks_for_a_quarter_by_transfer() {
    pay::serve_iban("TR330006100519786457841326");
    pay::serve_holder("Yerly Tech");
    let server = ready().await;
    plant(&server).await;
    let owner = server.owner().await;
    let (status, before) = ask(&server, &owner, "workspace.subscription").await;
    assert_eq!(status, 200, "{before}");
    assert!(before["transfer"].is_null(), "{before}");
    let (status, asked) = ask_with(&server, &owner, "workspace.ask_quarter", agreed()).await;
    assert_eq!(status, 200, "{asked}");
    assert_eq!(asked["iban"], "TR330006100519786457841326");
    assert_eq!(asked["holder"], "Yerly Tech");
    assert_eq!(asked["vat"], "pay.vat_excluded");
    assert!(
        asked["reference"]
            .as_str()
            .expect("a code")
            .starts_with("XL")
    );
    assert_eq!(asked["period"], "workspace.period.quarter");
    let amount = asked["amount"].as_str().expect("an amount");
    assert!(amount.ends_with(" TRY"), "{amount}");
    let total = asked["total"].as_str().expect("a total");
    assert!(total.ends_with(" TRY"), "{total}");
    assert_ne!(total, amount, "the total carries KDV");
    let (status, shown) = ask(&server, &owner, "workspace.subscription").await;
    assert_eq!(status, 200, "{shown}");
    let waiting = &shown["transfer"];
    assert_eq!(waiting["reference"], asked["reference"]);
    assert_eq!(waiting["iban"], asked["iban"]);
    assert_eq!(waiting["holder"], "Yerly Tech");
    assert_eq!(waiting["amount"], asked["amount"]);
    assert_eq!(waiting["vat"], "pay.vat_excluded");
    assert_eq!(waiting["total"], asked["total"]);
    let (status, still) = ask(&server, &owner, "workspace.subscription").await;
    assert_eq!(status, 200, "{still}");
    assert_eq!(still["transfer"]["reference"], asked["reference"]);
}

/// iyzico is asked in lira. A month priced in dollars or euros is not offered
/// by card, and asking for it opens nothing and names what a transfer costs,
/// which goes on as it does in lira.
#[tokio::test]
async fn a_month_in_dollars_or_euros_is_paid_by_transfer_and_not_by_card() {
    pay::serve_iban("TR330006100519786457841326");
    let fake = Fake::new("api-key", "secret").expect("fake");
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        for currency in ["USD", "EUR"] {
            let server = ready().await;
            plant_in(&server, currency).await;
            let owner = server.owner().await;
            let (status, shown) = ask(&server, &owner, "workspace.subscription").await;
            assert_eq!(status, 200, "{shown}");
            assert_eq!(shown["currency"], currency, "{shown}");

            let (status, refused) = ask_with(&server, &owner, "workspace.buy", agreed()).await;
            assert_eq!(status, 400, "{currency}: {refused}");
            assert_eq!(refused["code"], "workspace.text.prepaid", "{refused}");
            assert_eq!(refused["params"]["quarter"], shown["quarter"], "{refused}");
            assert_eq!(refused["params"]["year"], shown["year"], "{refused}");
            let platform = server.db.platform().await.expect("platform");
            let mut opened = platform
                .conn()
                .query("SELECT VALUE conversation_id FROM hosted_payment")
                .await
                .expect("a question");
            let opened: Vec<String> = opened.take(0).expect("rows");
            assert!(opened.is_empty(), "{currency}: {opened:?}");
            assert_eq!(shown["mayPay"], true, "{shown}");
            assert_eq!(shown["mayPayCard"], false, "{shown}");

            for action in ["workspace.ask_quarter", "workspace.ask_year"] {
                let (status, asked) = ask_with(&server, &owner, action, agreed()).await;
                assert_eq!(status, 200, "{action}: {asked}");
                let amount = asked["amount"].as_str().expect("an amount");
                assert!(amount.ends_with(currency), "{amount}");
            }
        }
    })
    .await;
}

#[tokio::test]
async fn a_checkout_or_a_transfer_without_both_consents_is_refused() {
    pay::serve_iban("TR330006100519786457841326");
    let fake = Fake::new("api-key", "secret").expect("fake");
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let server = ready().await;
        plant(&server).await;
        let owner = server.owner().await;
        let bodies = [
            json!({}),
            json!({ "preInformation": true, "distanceContract": false, "noWithdrawal": true }),
            json!({ "preInformation": false, "distanceContract": true, "noWithdrawal": true }),
            json!({ "preInformation": true, "distanceContract": true, "noWithdrawal": false }),
            json!({ "preInformation": false, "noWithdrawal": true }),
        ];
        for action in [
            "workspace.buy",
            "workspace.ask_quarter",
            "workspace.ask_year",
        ] {
            for context in &bodies {
                let (status, refused) = ask_with(&server, &owner, action, context.clone()).await;
                assert_eq!(status, 400, "{action}: {refused}");
                assert_eq!(
                    refused["code"], "pay.consent_required",
                    "{action}: {refused}"
                );
            }
        }
    })
    .await;
}

#[tokio::test]
async fn a_waiting_transfer_keeps_its_quoted_currency() {
    pay::serve_iban("TR330006100519786457841326");
    pay::serve_holder("Yerly Tech");
    let server = ready().await;
    plant_in(&server, "USD").await;
    let owner = server.owner().await;
    let (status, asked) = ask_with(&server, &owner, "workspace.ask_quarter", agreed()).await;
    assert_eq!(status, 200, "{asked}");
    let platform = server.db.platform().await.expect("platform");
    let mut billing = prices::billing_of(&platform, "acme")
        .await
        .expect("read")
        .expect("billing");
    billing.currency = Some("EUR".into());
    prices::keep_billing(&platform, "acme", billing, "test")
        .await
        .expect("currency changed");
    let (status, shown) = ask(&server, &owner, "workspace.subscription").await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["currency"], "EUR");
    let (status, again) = ask_with(&server, &owner, "workspace.ask_year", agreed()).await;
    assert_eq!(status, 200, "{again}");
    for key in ["reference", "amount", "kdv", "total"] {
        assert_eq!(shown["transfer"][key], asked[key]);
        assert_eq!(again[key], asked[key]);
    }
}

#[tokio::test]
async fn an_older_transfer_has_no_known_currency() {
    let server = ready().await;
    plant_in(&server, "EUR").await;
    let platform = server.db.platform().await.expect("platform");
    platform
        .conn()
        .query(
            "CREATE transfer_request SET tenant = 'acme', reference = 'XLLEGACY', period = 'quarter',
                 amount_kurus = 10000, state = 'asked', asked_on = '2026-05-01', expires_on = '2026-05-08',
                 iban = 'TR330006100519786457841326', holder = 'Example'",
        )
        .await
        .expect("query")
        .check()
        .expect("older request");
    let (status, shown) = ask(&server, &server.owner().await, "workspace.subscription").await;
    assert_eq!(status, 200, "{shown}");
    let transfer = &shown["transfer"];
    assert_eq!(transfer["reference"], "XLLEGACY");
    assert_eq!(pay::waiting(&platform).await.unwrap()[0].currency, None);
    for key in ["amount", "kdv", "total"] {
        assert!(
            transfer[key].as_str().expect("money").ends_with(" —"),
            "{transfer}"
        );
    }
}
