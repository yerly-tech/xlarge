//! PayTR's notice and a workspace's pay page through the door (spec 185).
//! PayTR is a stand-in in this process: no request leaves.
#![cfg(test)]

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;
use xlarge_module_payment::engine;
use xlarge_module_payment::paytr_fake::{self as fake, Fake};
use xlarge_platform::context::Ctx;
use xlarge_platform::egress::stand_in_for_this_task;

use crate::walk_helpers::{Fixture, ready};

const NOTICE: &str = "/pay/paytr/notice";

async fn machine(server: &Fixture) -> Ctx {
    Ctx::system(&server.db, &server.files, "acme")
        .await
        .expect("the machine")
}

async fn paytr_on(server: &Fixture, live: bool) {
    let owner = server.owner().await;
    let (status, shown) = server
        .post(
            json!({ "surfaceId": "", "action": "payment.save", "context": {
                "kind": "paytr", "enabled": true, "live": live, "version": 0,
                "storeNumber": fake::STORE, "apiKey": fake::KEY, "merchantSalt": fake::SALT } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{shown}");
}

async fn told(server: &Fixture, body: Vec<u8>) -> (StatusCode, String) {
    let response = server
        .router()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(NOTICE)
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(Body::from(body))
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status();
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("a body");
    (status, String::from_utf8(body.to_vec()).expect("text"))
}

async fn rows(ctx: &Ctx, sql: &str) -> Vec<Value> {
    ctx.handle()
        .conn()
        .query(sql)
        .await
        .expect("a query")
        .take(0)
        .expect("rows")
}

async fn state(ctx: &Ctx) -> (String, i64) {
    let found = rows(ctx, "SELECT state, version FROM payment_transaction").await;
    (
        found[0]["state"].as_str().expect("a state").to_string(),
        found[0]["version"].as_i64().expect("a version"),
    )
}

#[tokio::test]
async fn a_notice_is_answered_ok_only_once_it_is_checked_and_stored() {
    let server = ready().await;
    paytr_on(&server, false).await;
    let ctx = machine(&server).await;
    engine::begin_keyed(&ctx, "paytr", "cart", "cart-1", 1234, "TRY", "ORDER1")
        .await
        .expect("a payment");
    let pending = state(&ctx).await;
    assert_eq!(pending.0, "pending");

    let success = "&payment_amount=1234&currency=TL&test_mode=1";
    let heavy = format!("{success}&failed_reason_msg={}", "x".repeat(9_000));
    for (what, body) in [
        (
            "forged",
            fake::notice_by(
                "another key",
                fake::SALT,
                "ORDER1",
                "success",
                1234,
                success,
            ),
        ),
        (
            "another store's salt",
            fake::notice_by(
                fake::KEY,
                "another salt",
                "ORDER1",
                "success",
                1234,
                success,
            ),
        ),
        ("another shop's order", fake::paid("ORDER2", 1234)),
        ("another amount", fake::paid("ORDER1", 1)),
        ("no form", b"\x00\xff not a form".to_vec()),
        ("nothing", Vec::new()),
        ("too heavy", fake::notice("ORDER1", "success", 1234, &heavy)),
    ] {
        let (status, said) = told(&server, body).await;
        assert!(status.is_client_error(), "{what}: {status}");
        assert!(said.is_empty(), "nothing of why, {what}: {said}");
        assert_eq!(state(&ctx).await, pending, "{what}");
        assert!(
            rows(&ctx, "SELECT * FROM payment_try").await.is_empty(),
            "{what}"
        );
    }

    // A refusal is stored, and the payment still waits.
    let refused = fake::refused("ORDER1", 1234);
    assert_eq!(
        told(&server, refused.clone()).await,
        (StatusCode::OK, "OK".into())
    );
    assert_eq!(state(&ctx).await, pending);
    let kept = rows(&ctx, "SELECT state, reason FROM payment_try").await;
    assert_eq!(kept, [json!({ "state": "refused", "reason": "6" })]);

    let paid = fake::paid("ORDER1", 1234);
    assert_eq!(
        told(&server, paid.clone()).await,
        (StatusCode::OK, "OK".into())
    );
    let done = state(&ctx).await;
    assert_eq!(done, ("done".to_string(), pending.1 + 1));
    // Repeated, and a refusal that comes late: OK, and nothing moves.
    for again in [paid, refused] {
        assert_eq!(told(&server, again).await, (StatusCode::OK, "OK".into()));
        assert_eq!(state(&ctx).await, done);
    }

    // The chain has each move once, and nothing of the store or the hash.
    let chain = rows(
        &ctx,
        "SELECT * FROM audit WHERE action = 'payment.paytr_notice' ORDER BY id",
    )
    .await;
    let said: Vec<&Value> = chain.iter().map(|entry| &entry["input"]["said"]).collect();
    assert_eq!(said, [&json!("refused"), &json!("paid")], "{chain:?}");
    for (entry, said) in chain.iter().zip(["refused", "paid"]) {
        assert_eq!(
            entry["input"],
            json!({ "id": "ORDER1", "order": "ORDER1", "said": said })
        );
    }
}

/// A workspace that does not take payments, and one whose PayTR is not set
/// up, answer no OK.
#[tokio::test]
async fn a_workspace_with_no_paytr_takes_no_notice() {
    let server = ready().await;
    let (status, said) = told(&server, fake::paid("ORDER1", 1234)).await;
    assert_eq!((status, said.as_str()), (StatusCode::BAD_REQUEST, ""));
    xlarge_platform::entitlement::revoke(&server.db, "acme", "payment")
        .await
        .expect("revoked");
    let (status, said) = told(&server, fake::paid("ORDER1", 1234)).await;
    assert_eq!((status, said.as_str()), (StatusCode::NOT_FOUND, ""));
}

/// A payment of 12.34 lira for a made-up document, and its public address.
async fn payable(server: &Fixture) -> (Ctx, String) {
    let ctx = machine(server).await;
    let opened = engine::begin(&ctx, "paytr", "cart", "cart-1", 1234, "TRY")
        .await
        .expect("a payment");
    let link = engine::opened(&ctx, &opened.id).await.expect("opened").link;
    (ctx, format!("/pay/{link}"))
}

struct Seen {
    status: StatusCode,
    policy: String,
    page: String,
}

async fn see(server: &Fixture, request: Request<Body>) -> Seen {
    let response = server.router().oneshot(request).await.expect("a response");
    let status = response.status();
    let policy = response
        .headers()
        .get("content-security-policy")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("a body");
    Seen {
        status,
        policy,
        page: String::from_utf8(body.to_vec()).expect("text"),
    }
}

async fn open(server: &Fixture, uri: &str, lang: &str) -> Seen {
    see(
        server,
        Request::builder()
            .uri(uri)
            .header(header::HOST, HERE)
            .header(header::ACCEPT_LANGUAGE, lang)
            .body(Body::empty())
            .expect("a request"),
    )
    .await
}

/// This server was told no address of its own, so the only host it takes for
/// one is its own machine's.
const HERE: &str = "acme.localhost:3000";

async fn send(server: &Fixture, uri: &str, form: &str) -> Seen {
    send_at(server, HERE, uri, form).await
}

async fn send_at(server: &Fixture, host: &str, uri: &str, form: &str) -> Seen {
    see(
        server,
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::HOST, host)
            .header(header::ACCEPT_LANGUAGE, "en")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(form.to_string()))
            .expect("a request"),
    )
    .await
}

const PAYER: &str =
    "name=Ayse+Payer&email=payer%40example.test&phone=05550001122&address=Payer+Street+7";

/// The payer's whole road: the form, PayTR's page, back before the notice,
/// refused, tried again, paid. The page is told by the books at every step.
#[tokio::test]
async fn a_payer_walks_the_page_to_paid() {
    let paytr = Fake::new();
    stand_in_for_this_task(paytr.egress(), async {
        let server = ready().await;
        paytr_on(&server, false).await;
        let (_, uri) = payable(&server).await;

        for (lang, test, ready) in [
            (
                "en",
                "Test store",
                "PayTR takes the payment on its own page",
            ),
            // turkish-on-purpose: the payer's page in Turkish
            ("tr", "Test mağazası", "Ödemeyi PayTR kendi sayfasında alır"),
            (
                "de",
                "Testgeschäft",
                "PayTR nimmt die Zahlung auf seiner eigenen Seite an",
            ),
        ] {
            let seen = open(&server, &uri, lang).await;
            assert_eq!(seen.status, StatusCode::OK);
            assert!(seen.page.contains(&format!("<html lang=\"{lang}\">")));
            assert!(
                seen.page.contains(test) && seen.page.contains(ready),
                "{}",
                seen.page
            );
            assert!(seen.page.contains("12"), "the amount: {}", seen.page);
            assert!(!seen.page.contains("<script"));
        }

        // What the payer must put right is said, and what was typed stays.
        let short = send(
            &server,
            &uri,
            "name=A%22%3E%3Cb%3E&email=&phone=1&address=x",
        )
        .await;
        assert!(short.page.contains("aria-invalid"), "{}", short.page);
        assert!(
            short.page.contains("A&quot;&gt;&lt;b&gt;"),
            "{}",
            short.page
        );
        assert!(paytr.sent().is_empty());

        let going = send(&server, &uri, PAYER).await;
        let order = paytr.opened().last().cloned().expect("an order");
        let there = format!("https://www.paytr.com/odeme/guvenli/page{order}");
        assert!(
            going.page.contains(&format!("content=\"0;url={there}\"")),
            "{}",
            going.page
        );
        // A visit: nothing of the policy is opened for PayTR.
        assert!(
            !going.policy.is_empty() && !going.policy.contains("paytr"),
            "{}",
            going.policy
        );
        assert!(going.policy.contains("form-action 'self'"));
        let sent = paytr.sent().last().cloned().expect("a call").1;
        let back = format!(
            "merchant_ok_url=http%3A%2F%2Facme.localhost%3A3000{}",
            uri.replace('/', "%2F")
        );
        assert!(sent.contains(&back), "{sent}");

        // Back from PayTR, whose page said success: we wait, whatever the
        // address carries.
        for asked in [uri.clone(), format!("{uri}?status=success&paid=1")] {
            let waiting = open(&server, &asked, "en").await.page;
            assert!(waiting.contains("We are waiting for PayTR"), "{waiting}");
            assert!(
                waiting.contains(&there) && !waiting.contains("Thank you"),
                "{waiting}"
            );
        }

        assert_eq!(told(&server, fake::refused(&order, 1234)).await.1, "OK");
        let refused = open(&server, &uri, "en").await.page;
        assert!(
            refused.contains("PayTR did not take the payment"),
            "{refused}"
        );
        assert!(refused.contains("<form"), "another try: {refused}");

        send(&server, &uri, PAYER).await;
        let again = paytr.opened().last().cloned().expect("an order");
        assert_ne!(order, again);
        assert_eq!(told(&server, fake::paid(&again, 1234)).await.1, "OK");
        let paid = open(&server, &uri, "en").await.page;
        assert!(paid.contains("The test payment went through"), "{paid}");
        assert!(!paid.contains("<form"), "{paid}");
        // Pressed once more: still paid, and PayTR is not asked.
        let calls = paytr.sent().len();
        assert!(
            send(&server, &uri, PAYER)
                .await
                .page
                .contains("The test payment went through")
        );
        assert_eq!(paytr.sent().len(), calls);
    })
    .await;
}

/// The page is everybody's who has the link. The host one of them names is not
/// where the next one is sent back to: PayTR's page is not opened, and the
/// seller reads what is missing.
#[tokio::test]
async fn a_host_a_visitor_names_opens_no_page() {
    let paytr = Fake::new();
    stand_in_for_this_task(paytr.egress(), async {
        let server = ready().await;
        paytr_on(&server, false).await;
        let (_, uri) = payable(&server).await;
        for host in [
            "acme.example.test",
            "evil.example",
            "evil.example:80",
            "evil.example/.localhost",
            "evil.example#.localhost",
            "evil.example?.localhost",
            "evil.example\\.localhost",
            "me@evil.example",
            "localhost@evil.example:80",
            "",
        ] {
            let seen = send_at(&server, host, &uri, PAYER).await;
            assert_eq!(seen.status, StatusCode::OK, "{host}");
            assert!(
                seen.page.contains("This payment cannot be opened yet"),
                "{host}: {}",
                seen.page
            );
            assert!(!seen.page.contains("<form"), "{host}: {}", seen.page);
        }
        assert!(paytr.sent().is_empty(), "PayTR heard nothing");

        let owner = server.owner().await;
        let (status, shown) = server
            .post(
                json!({ "surfaceId": "", "action": "payment.settings", "context": {} }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{shown}");
        for lang in ["en", "tr", "de"] {
            let missing = xlarge_module_payment::dictionary(lang)
                .lines()
                .find(|line| line.starts_with("\"payment.text.paytr_no_address\""))
                .unwrap_or_default();
            assert!(missing.contains("XLARGE_PUBLIC_URL"), "{lang}: {missing}");
        }

        send(&server, &uri, PAYER).await;
        assert_eq!(paytr.opened().len(), 1, "this machine is its own address");
    })
    .await;
}

/// The money was stored and the chain could not be written. PayTR is not
/// answered OK, says it again, and the line is there once.
#[tokio::test]
async fn a_line_the_chain_lost_is_written_once_by_the_next_notice() {
    let server = ready().await;
    paytr_on(&server, false).await;
    let ctx = machine(&server).await;
    engine::begin_keyed(&ctx, "paytr", "cart", "cart-1", 1234, "TRY", "ORDER1")
        .await
        .expect("a payment");
    ctx.handle()
        .conn()
        .query(
            "DEFINE EVENT chain_is_lost ON TABLE audit
                 WHEN $event = 'CREATE' AND $after.action = 'payment.paytr_notice'
                 THEN { THROW 'lost' }",
        )
        .await
        .expect("a query")
        .check()
        .expect("an event");
    let paid = fake::paid("ORDER1", 1234);
    let lost = told(&server, paid.clone()).await;
    assert_eq!(state(&ctx).await.0, "done", "the money is in the books");
    assert_eq!(lost, (StatusCode::SERVICE_UNAVAILABLE, String::new()));
    let lines = || {
        rows(
            &ctx,
            "SELECT * FROM audit WHERE action = 'payment.paytr_notice'",
        )
    };
    assert!(lines().await.is_empty());

    ctx.handle()
        .conn()
        .query("REMOVE EVENT chain_is_lost ON TABLE audit")
        .await
        .expect("a query")
        .check()
        .expect("no event");
    let (left, right) = tokio::join!(told(&server, paid.clone()), told(&server, paid.clone()));
    for again in [left, right, told(&server, paid).await] {
        assert_eq!(again, (StatusCode::OK, "OK".into()));
    }
    let kept = lines().await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(
        kept[0]["input"],
        json!({ "id": "ORDER1", "order": "ORDER1", "said": "paid" })
    );
    assert_eq!(state(&ctx).await.0, "done");
}

/// A link that names nothing, and one of another provider's, say the same.
#[tokio::test]
async fn a_link_that_is_not_paytr_s_has_no_page() {
    let server = ready().await;
    let ctx = machine(&server).await;
    ctx.handle()
        .conn()
        .query(
            "CREATE payment_transaction SET amount_kurus = 100, currency = 'TRY',
                 provider = 'transfer', document_kind = 'cart', document_id = 'c', link = 'other'",
        )
        .await
        .expect("a query")
        .check()
        .expect("a transfer");
    for uri in ["/pay/nothing", "/pay/other"] {
        let seen = open(&server, uri, "en").await;
        assert_eq!(seen.status, StatusCode::NOT_FOUND, "{uri}");
        assert!(
            seen.page.contains("This link names no payment here"),
            "{}",
            seen.page
        );
    }
}

/// The job reaches PayTR through the registry, and a pass with nothing open
/// leaves the chain alone.
#[tokio::test]
async fn the_job_asks_paytr_and_an_empty_pass_is_not_in_the_chain() {
    let paytr = Fake::new();
    stand_in_for_this_task(paytr.egress(), async {
        let server = ready().await;
        paytr_on(&server, false).await;
        let (ctx, uri) = payable(&server).await;
        let registry = crate::modules::registry().expect("a registry");
        let ask = || registry.call(&ctx, "payment.ask_paytr", json!({}));
        let count = || rows(&ctx, "SELECT id FROM audit WHERE action = 'payment.ask_paytr'");
        assert_eq!(ask().await.expect("asked")["asked"], 0);
        assert!(count().await.is_empty());

        send(&server, &uri, PAYER).await;
        let order = paytr.opened().last().cloned().expect("an order");
        paytr.knows(
            &order,
            r#"{"status":"success","payment_amount":"12,34","payment_total":"12,34","currency":"TL","test_mode":"1"}"#,
        );
        rows(&ctx, "UPDATE payment_try SET next_ask_at = time::now() - 1m").await;
        assert_eq!(ask().await.expect("asked")["paid"], 1);
        assert_eq!(count().await.len(), 1);
        assert_eq!(state(&ctx).await.0, "done");
        let jobs = rows(&ctx, "SELECT action FROM job WHERE action = 'payment.ask_paytr'").await;
        assert_eq!(jobs.len(), 1, "the workspace runs it by itself");
    })
    .await;
}

async fn call(server: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = server
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// A real issued invoice of 120.00 and the page its payer is sent to.
async fn issued(server: &Fixture, owner: &str) -> (Value, String) {
    issued_for(server, owner, "100").await
}

/// The same at this price without its 20% of tax.
async fn issued_for(server: &Fixture, owner: &str, price: &str) -> (Value, String) {
    server.sells().await;
    let partner = call(
        server,
        owner,
        "partners.create",
        json!({ "name": "Deniz Su", "kind": "customer", "firstName": "Deniz", "familyName": "Su" }),
    )
    .await["id"]
        .clone();
    let id = call(
        server,
        owner,
        "invoice.create",
        json!({ "partner": partner }),
    )
    .await["id"]
        .clone();
    call(
        server,
        owner,
        "invoice.add_line",
        json!({ "id": id, "description": "Analysis", "qty": "1",
                "unitPrice": price, "vatCode": "KDV20" }),
    )
    .await;
    let now = call(server, owner, "invoice.invoice", json!({ "id": id })).await;
    call(
        server,
        owner,
        "invoice.issue",
        json!({ "id": id, "version": now["version"] }),
    )
    .await;
    call(
        server,
        owner,
        "payment.open_paytr_link",
        json!({ "id": id }),
    )
    .await;
    let shown = pay_link(server, owner, &id).await;
    let uri = format!("/pay/{}", shown["link"].as_str().expect("a link"));
    (id, uri)
}

async fn pay_link(server: &Fixture, owner: &str, invoice: &Value) -> Value {
    call(
        server,
        owner,
        "payment.for_document",
        json!({ "documentKind": "invoice", "documentId": invoice }),
    )
    .await[0]
        .clone()
}

/// How PayTR's word reaches the workspace in a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    Notice,
    Job,
}

/// The whole road on a real invoice, as the machine brings it: PayTR's word
/// comes by its notice or by the job, with the server stopping where `stop`
/// says. Then everything the seller and the payer open is opened.
async fn a_real_invoice_is_paid(by: By, stop: Option<engine::Stop>) {
    let paytr = Fake::new();
    stand_in_for_this_task(paytr.egress(), async {
        let server = ready().await;
        paytr_on(&server, false).await;
        let owner = server.owner().await;
        let ctx = machine(&server).await;
        let (id, uri) = issued(&server, &owner).await;
        send(&server, &uri, PAYER).await;
        let order = paytr.opened().last().cloned().expect("an order");
        let what = format!("{by:?} {stop:?}");
        if let Some(stop) = stop {
            let payment = rows(&ctx, "SELECT record::id(id) AS id FROM payment_transaction").await;
            engine::stop_once_for_test(payment[0]["id"].as_str().expect("an id"), stop);
        }
        match by {
            By::Notice => {
                let body = fake::paid(&order, 12_000);
                let first = told(&server, body.clone()).await;
                assert_eq!(first.0.is_success(), stop.is_none(), "{what}");
                // PayTR says it until it is answered.
                assert_eq!(told(&server, body).await, (StatusCode::OK, "OK".into()), "{what}");
            }
            By::Job => {
                paytr.knows(
                    &order,
                    r#"{"status":"success","payment_amount":"120","payment_total":"120","currency":"TL","test_mode":"1"}"#,
                );
                rows(&ctx, "UPDATE payment_try SET next_ask_at = time::now() - 1m").await;
                let registry = crate::modules::registry().expect("a registry");
                for _ in 0..2 {
                    registry
                        .call(&ctx, "payment.ask_paytr", json!({}))
                        .await
                        .expect("asked");
                }
            }
        }

        let invoice = call(&server, &owner, "invoice.invoice", json!({ "id": id })).await;
        let payments = invoice["payments"].as_array().expect("payments");
        assert_eq!(payments.len(), 1, "{what}: {invoice}");
        assert_eq!(payments[0]["recordedBy"], "identity.the_machine", "{what}");
        assert_eq!(invoice["paymentState"], "paid", "{what}: {invoice}");

        let page = open(&server, &uri, "en").await;
        assert_eq!(page.status, StatusCode::OK, "{what}");
        assert!(page.page.contains("The test payment went through"), "{what}: {}", page.page);
        assert_eq!(pay_link(&server, &owner, &id).await["state"], "done", "{what}");
        let settings = call(&server, &owner, "payment.settings", json!({})).await;
        assert_eq!(settings["lookAt"], json!([]), "{what}");

        let ran = call(&server, &owner, "accounting.post", json!({})).await;
        assert_eq!(ran["refused"], json!([]), "{what}: {ran}");
        assert_eq!(ran["posted"], 2, "the invoice and its payment, {what}: {ran}");

        let paid = call(
            &server,
            &owner,
            "invoice.payment",
            json!({ "id": payments[0]["id"] }),
        )
        .await;
        call(
            &server,
            &owner,
            "invoice.void_payment",
            json!({ "id": paid["id"], "version": paid["version"], "voidReason": "a test" }),
        )
        .await;
        let owed = call(&server, &owner, "invoice.invoice", json!({ "id": id })).await;
        assert_eq!(owed["paymentState"], "open", "{what}: {owed}");
        assert_eq!(owed["payments"][0]["voidedBy"], "owner@example.com", "{what}");
    })
    .await;
}

#[tokio::test]
async fn a_real_invoice_is_paid_by_the_notice_and_opens_everywhere() {
    a_real_invoice_is_paid(By::Notice, None).await;
    a_real_invoice_is_paid(By::Notice, Some(engine::Stop::AfterFee)).await;
    a_real_invoice_is_paid(By::Notice, Some(engine::Stop::AfterPayment)).await;
}

#[tokio::test]
async fn a_real_invoice_is_paid_by_the_job_and_opens_everywhere() {
    a_real_invoice_is_paid(By::Job, None).await;
    a_real_invoice_is_paid(By::Job, Some(engine::Stop::AfterFee)).await;
    a_real_invoice_is_paid(By::Job, Some(engine::Stop::AfterPayment)).await;
}

async fn read_only(server: &Fixture, modules: &[&str], on: bool) {
    let platform = server.db.platform().await.expect("the platform");
    let modules: Vec<String> = modules.iter().map(ToString::to_string).collect();
    if on {
        xlarge_platform::entitlement::mark_read_only(&platform, "acme", &modules).await
    } else {
        xlarge_platform::entitlement::clear_read_only_in(&platform, "acme", &modules).await
    }
    .expect("the mark");
}

/// What PayTR's job does in a workspace, twice.
async fn the_job_asks(ctx: &Ctx) {
    let registry = crate::modules::registry().expect("a registry");
    for _ in 0..2 {
        registry
            .call(ctx, "payment.ask_paytr", json!({}))
            .await
            .expect("asked");
    }
}

/// The customer has paid: PayTR's notice is taken whatever is read-only here.
/// The invoice is not written in while it is read-only; the payment stays
/// done and says what it waits for, and is recorded once when it is open.
#[tokio::test]
async fn a_notice_is_taken_while_what_it_pays_is_read_only() {
    for closed in [&["invoice"][..], &["invoice", "payment"][..]] {
        let paytr = Fake::new();
        stand_in_for_this_task(paytr.egress(), async {
            let server = ready().await;
            paytr_on(&server, false).await;
            let owner = server.owner().await;
            let (id, uri) = issued(&server, &owner).await;
            send(&server, &uri, PAYER).await;
            let order = paytr.opened().last().cloned().expect("an order");

            read_only(&server, closed, true).await;
            for _ in 0..2 {
                let said = told(&server, fake::paid(&order, 12_000)).await;
                assert_eq!(said, (StatusCode::OK, "OK".into()), "{closed:?}");
            }
            let ctx = machine(&server).await;
            let kept = "SELECT state, unrecorded, invoice_payment ?? '' AS paid
                 FROM payment_transaction";
            assert_eq!(
                rows(&ctx, kept).await,
                [json!({ "state": "done", "unrecorded": "entitlement.read_only", "paid": "" })],
                "{closed:?}"
            );
            assert!(rows(&ctx, "SELECT * FROM invoice_payment").await.is_empty());

            read_only(&server, closed, false).await;
            let ctx = machine(&server).await;
            the_job_asks(&ctx).await;
            let said = told(&server, fake::paid(&order, 12_000)).await;
            assert_eq!(said, (StatusCode::OK, "OK".into()), "{closed:?}");
            let now = rows(&ctx, kept).await;
            assert!(now[0]["unrecorded"].is_null(), "{closed:?}: {now:?}");
            let recorded = rows(&ctx, "SELECT * FROM invoice_payment").await;
            assert_eq!(recorded.len(), 1, "{closed:?}");
            let invoice = call(&server, &owner, "invoice.invoice", json!({ "id": id })).await;
            assert_eq!(invoice["paymentState"], "paid", "{closed:?}: {invoice}");
        })
        .await;
    }
}

/// The same for credits: they are given once the partners' wallet is open.
#[tokio::test]
async fn credits_that_were_paid_for_wait_for_a_read_only_wallet() {
    use xlarge_module_partners::published;
    let server = ready().await;
    paytr_on(&server, false).await;
    let ctx = machine(&server).await;
    let package = published::PACKAGES.into_iter().next().expect("a package");
    let (minor, currency) = (package.amount_kurus, package.currency);
    let bought = published::payment::open_purchase(ctx.handle(), package.credits, minor, currency)
        .await
        .expect("a purchase");
    engine::begin_keyed(
        &ctx, "paytr", "credit", &bought.id, minor, currency, "ORDER1",
    )
    .await
    .expect("a payment");
    let before = published::wallet(ctx.handle())
        .await
        .expect("a wallet")
        .left;

    read_only(&server, &["partners"], true).await;
    for _ in 0..2 {
        let said = told(&server, fake::paid("ORDER1", minor)).await;
        assert_eq!(said, (StatusCode::OK, "OK".into()));
    }
    assert_eq!(state(&ctx).await.0, "done");
    let now = published::wallet(ctx.handle())
        .await
        .expect("a wallet")
        .left;
    assert_eq!(now, before, "written while read-only");

    read_only(&server, &["partners"], false).await;
    the_job_asks(&machine(&server).await).await;
    let now = published::wallet(ctx.handle())
        .await
        .expect("a wallet")
        .left;
    assert_eq!(now, before + package.credits, "given once");
}

/// The refusal's line could not be written and the money came next: both are
/// in the chain, once each and in their order.
#[tokio::test]
async fn a_refusal_the_chain_lost_is_written_after_a_success() {
    let server = ready().await;
    paytr_on(&server, false).await;
    let ctx = machine(&server).await;
    engine::begin_keyed(&ctx, "paytr", "cart", "cart-1", 1234, "TRY", "ORDER1")
        .await
        .expect("a payment");
    rows(
        &ctx,
        "DEFINE EVENT chain_is_lost ON TABLE audit
             WHEN $event = 'CREATE' AND $after.action = 'payment.paytr_notice'
             THEN { THROW 'lost' }",
    )
    .await;
    let lost = told(&server, fake::refused("ORDER1", 1234)).await;
    assert_eq!(lost.0, StatusCode::SERVICE_UNAVAILABLE);
    let lost = told(&server, fake::paid("ORDER1", 1234)).await;
    assert_eq!(lost.0, StatusCode::SERVICE_UNAVAILABLE);
    rows(&ctx, "REMOVE EVENT chain_is_lost ON TABLE audit").await;
    for _ in 0..2 {
        let again = told(&server, fake::paid("ORDER1", 1234)).await;
        assert_eq!(again, (StatusCode::OK, "OK".into()));
    }
    let chain = rows(
        &ctx,
        "SELECT * FROM audit WHERE action = 'payment.paytr_notice' ORDER BY id",
    )
    .await;
    let said: Vec<&Value> = chain.iter().map(|entry| &entry["input"]["said"]).collect();
    assert_eq!(said, [&json!("refused"), &json!("paid")], "{chain:?}");
}

/// The payer reads who issued the invoice, not whose workspace it is.
#[tokio::test]
async fn the_payer_reads_the_company_that_issued_the_invoice() {
    let server = ready().await;
    paytr_on(&server, false).await;
    let owner = server.owner().await;
    call(
        &server,
        &owner,
        "identity.add_company",
        json!({ "id": "north", "name": "North & Sons" }),
    )
    .await;
    let (_, first) = issued(&server, &owner).await;
    call(
        &server,
        &owner,
        "shell.set_company",
        json!({ "company": "north" }),
    )
    .await;
    let (_, second) = issued(&server, &owner).await;
    let theirs = open(&server, &second, "en").await;
    assert_eq!(theirs.status, StatusCode::OK);
    assert!(theirs.page.contains("North &amp; Sons"), "{}", theirs.page);
    let ours = open(&server, &first, "en").await;
    assert!(!ours.page.contains("North"), "{}", ours.page);
}

/// A live store's invoice of 1200.00 with its page open, and a fee on the
/// payment.
struct Live {
    server: Fixture,
    owner: String,
    ctx: Ctx,
    invoice: Value,
    uri: String,
    order: String,
}

const GIVEN_BACK: &str = "payment.paytr_given_back";

impl Live {
    async fn open(paytr: &Fake) -> Self {
        let server = ready().await;
        paytr_on(&server, true).await;
        let owner = server.owner().await;
        let ctx = machine(&server).await;
        let (invoice, uri) = issued_for(&server, &owner, "1000").await;
        rows(
            &ctx,
            "UPDATE payment_transaction SET fee_kurus = 37, fee_profile = 'payment.fee',
                 version = version + 1;
             UPSERT type::record('posting_profile', 'payment.fee') SET lines = [
                 { side: 'debit', amount: 'fee', account: '100', partner: false },
                 { side: 'credit', amount: 'fee', account: '102', partner: false }]",
        )
        .await;
        send(&server, &uri, PAYER).await;
        let order = paytr.opened().last().cloned().expect("an order");
        Self {
            server,
            owner,
            ctx,
            invoice,
            uri,
            order,
        }
    }

    async fn job(&self) {
        rows(
            &self.ctx,
            "UPDATE payment_try SET next_ask_at = time::now() - 1m WHERE state = 'open'",
        )
        .await;
        crate::modules::registry()
            .expect("a registry")
            .call(&self.ctx, "payment.ask_paytr", json!({}))
            .await
            .expect("asked");
    }

    /// PayTR's signed success of a live store.
    async fn paid(&self) {
        let body = fake::notice(
            &self.order,
            "success",
            120_000,
            "&payment_amount=120000&currency=TL",
        );
        assert_eq!(
            told(&self.server, body).await,
            (StatusCode::OK, "OK".into())
        );
    }

    /// Why each payment is in the settings list.
    async fn listed(&self) -> Vec<String> {
        let shown = call(&self.server, &self.owner, "payment.settings", json!({})).await;
        shown["lookAt"]
            .as_array()
            .expect("a list")
            .iter()
            .map(|row| row["why"].as_str().expect("why").to_string())
            .collect()
    }

    /// How many payments the invoice has, whether it is paid, and whether a
    /// fee was posted.
    async fn stands(&self) -> (usize, Value, Value) {
        let invoice = call(
            &self.server,
            &self.owner,
            "invoice.invoice",
            json!({ "id": self.invoice }),
        )
        .await;
        let payment = rows(&self.ctx, "SELECT fee_posted FROM payment_transaction").await;
        (
            invoice["payments"].as_array().expect("payments").len(),
            invoice["paymentState"].clone(),
            payment[0]["fee_posted"].clone(),
        )
    }

    async fn deal_with(&self) {
        call(
            &self.server,
            &self.owner,
            "payment.dealt_with",
            json!({ "order": self.order }),
        )
        .await;
    }
}

/// Rings when the status page was asked, and lets it answer.
#[derive(Clone, Default)]
struct Held {
    asked: std::sync::Arc<tokio::sync::Notify>,
    answer: std::sync::Arc<tokio::sync::Notify>,
}

fn held(paytr: &Fake) -> Held {
    let held = Held::default();
    let of = held.clone();
    paytr.answers_after(async move {
        of.asked.notify_one();
        of.answer.notified().await;
    });
    held
}

fn returned(amount: &str) -> String {
    format!(
        r#"{{"status":"success","payment_amount":"1200","payment_total":"1200","currency":"TL","test_mode":"0","returns":[{{"return_amount":"{amount}"}}]}}"#
    )
}

/// PayTR said that money was given back, and then it could not be reached, or
/// refused another try of the same order. The success it says late does not
/// put the money on the invoice, and only a person takes it off the list.
async fn a_known_return_stays(amount: &str, outage: bool) {
    let paytr = Fake::new();
    stand_in_for_this_task(paytr.egress(), async {
        let what = format!("{amount} outage {outage}");
        let live = Live::open(&paytr).await;
        paytr.knows(&live.order, &returned(amount));
        live.job().await;
        assert_eq!(live.listed().await, [GIVEN_BACK], "{what}");
        let page = open(&live.server, &live.uri, "en").await;
        assert!(!page.page.contains("paytr.com"), "{what}: {}", page.page);
        if outage {
            paytr.is_down(true);
            live.job().await;
        } else {
            let body = fake::notice(
                &live.order,
                "failed",
                120_000,
                "&failed_reason_code=6&failed_reason_msg=made+up",
            );
            assert_eq!(told(&live.server, body).await.0, StatusCode::OK, "{what}");
        }
        assert_eq!(live.listed().await, [GIVEN_BACK], "{what}");
        let open_yet = (0, json!("open"), json!(false));
        for _ in 0..2 {
            live.paid().await;
            assert_eq!(live.stands().await, open_yet, "{what}");
            assert_eq!(live.listed().await, [GIVEN_BACK], "{what}");
            live.job().await;
        }
        live.deal_with().await;
        live.paid().await;
        live.job().await;
        assert_eq!(live.stands().await, open_yet, "{what}");
        assert!(live.listed().await.is_empty(), "{what}");
    })
    .await;
}

#[tokio::test]
async fn a_known_return_outlives_an_outage() {
    a_known_return_stays("1200", true).await;
    a_known_return_stays("45", true).await;
}

#[tokio::test]
async fn a_known_return_outlives_a_refusal() {
    a_known_return_stays("1200", false).await;
    a_known_return_stays("45", false).await;
}

/// A person dealt with the return before the success came: it is not listed
/// again, and the money is not put on the invoice.
#[tokio::test]
async fn a_return_dealt_with_early_stays_dealt_with() {
    let paytr = Fake::new();
    stand_in_for_this_task(paytr.egress(), async {
        let live = Live::open(&paytr).await;
        paytr.knows(&live.order, &returned("1200"));
        live.job().await;
        live.deal_with().await;
        assert!(live.listed().await.is_empty());
        live.job().await;
        live.paid().await;
        live.job().await;
        assert!(live.listed().await.is_empty());
        assert_eq!(live.stands().await, (0, json!("open"), json!(false)));
    })
    .await;
}

/// The job asked, the notice settled the invoice, and then PayTR's answer came
/// with a return in it: the order is listed, and the invoice's payment is left
/// for a person.
#[tokio::test]
async fn a_return_that_comes_after_the_notice_is_listed() {
    for amount in ["1200", "45"] {
        let paytr = Fake::new();
        stand_in_for_this_task(paytr.egress(), async {
            let live = Live::open(&paytr).await;
            paytr.knows(&live.order, &returned(amount));
            let held = held(&paytr);
            tokio::join!(live.job(), async {
                held.asked.notified().await;
                live.paid().await;
                held.answer.notify_one();
            });
            for _ in 0..2 {
                assert_eq!(live.listed().await, [GIVEN_BACK], "{amount}");
                assert_eq!(
                    live.stands().await,
                    (1, json!("paid"), json!(true)),
                    "{amount}"
                );
                live.job().await;
                live.paid().await;
            }
            live.deal_with().await;
            live.paid().await;
            live.job().await;
            assert!(live.listed().await.is_empty(), "{amount}");
        })
        .await;
    }
}

/// PayTR gave back 45 of the first order's 1200 while the payer had a second
/// page open. Neither the link nor the button sends anybody to that page until
/// a person has seen to the return.
#[tokio::test]
async fn no_page_is_handed_out_while_a_return_waits_for_a_person() {
    let paytr = Fake::new();
    stand_in_for_this_task(paytr.egress(), async {
        let live = Live::open(&paytr).await;
        paytr.knows(&live.order, &returned("45"));
        let held = held(&paytr);
        tokio::join!(live.job(), async {
            held.asked.notified().await;
            let refusal = fake::notice(
                &live.order,
                "failed",
                120_000,
                "&failed_reason_code=6&failed_reason_msg=made+up",
            );
            assert_eq!(told(&live.server, refusal).await.0, StatusCode::OK);
            send(&live.server, &live.uri, PAYER).await;
            held.answer.notify_one();
        });
        let second = paytr.opened().last().cloned().expect("an order");
        assert_ne!(second, live.order);
        live.paid().await;
        assert_eq!(live.listed().await, [GIVEN_BACK]);
        for seen in [
            open(&live.server, &live.uri, "en").await,
            send(&live.server, &live.uri, PAYER).await,
        ] {
            assert_eq!(seen.status, StatusCode::OK);
            assert!(!seen.page.contains("paytr.com"), "{}", seen.page);
        }
        assert_eq!(paytr.opened().last(), Some(&second), "no third order");
        live.deal_with().await;
        let link = format!("paytr.com/odeme/guvenli/page{second}");
        for seen in [
            open(&live.server, &live.uri, "en").await,
            send(&live.server, &live.uri, PAYER).await,
        ] {
            assert!(seen.page.contains(&link), "{}", seen.page);
        }
    })
    .await;
}
