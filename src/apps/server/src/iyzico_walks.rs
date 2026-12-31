//! iyzico's notice, the way back from its page, and the pass that asks about a
//! page nobody came back from. iyzico is a stand-in in this process: no request
//! leaves.
#![cfg(test)]

use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;
use xlarge_module_company_events::booths;
use xlarge_module_company_events::model::BookAsk;
use xlarge_module_payment::engine::{self, Payer, Stop};
use xlarge_module_website::{cart, tickets};
use xlarge_platform::context::Ctx;
use xlarge_platform::egress::stand_in_for_this_task;
use xlarge_platform::entitlement;
use xlarge_platform::iyzico::fake::Fake;
use xlarge_platform::iyzico::webhook_signature;

use crate::module_walks::paid::{
    a_cart, machine, paying, provider, rows, selling, shop_front, tickets_on,
};
use crate::walk_helpers::{Fixture, ready};

const NOTICE: &str = "/pay/iyzico/notice";
const SECRET: &str = "secret";
const EVENT: &str = "CHECKOUT_FORM_AUTH";
const CALLBACK: &str = "https://acme.example.test/pay/iyzico/back/shop/cart";

/// A workspace that sells booths, seats, courses and paper, paid with iyzico.
struct Shop {
    server: Fixture,
    ctx: Ctx,
    /// The owner, signed in.
    seller: Ctx,
    ticket: String,
    spot: String,
    course: String,
    front: (String, String),
}

/// The four kinds of thing a visitor pays for here.
const KINDS: [&str; 4] = ["event_booth", "event", "course", "cart"];

/// Run a walk with iyzico standing in.
async fn with_iyzico(walk: impl AsyncFnOnce(&Fake, &Shop)) {
    let fake = Fake::new("key", SECRET).expect("a pair of keys");
    stand_in_for_this_task(fake.egress(), async {
        let shop = shop().await;
        walk(&fake, &shop).await;
    })
    .await;
}

async fn shop() -> Shop {
    let (server, owner) = selling().await;
    entitlement::grant(&server.db, "acme", "trainings", None, None)
        .await
        .expect("courses");
    provider(
        &server,
        &owner,
        json!({ "kind": "iyzico", "apiKey": "key", "secret": SECRET }),
    )
    .await;
    let (_, ticket, spot) = tickets_on(&server, &owner).await;
    let signed_in = Ctx::open(&server.db, &server.files, "acme", &owner)
        .await
        .expect("the owner");
    let course = a_course(&signed_in).await;
    let ctx = machine(&server).await;
    let front = shop_front(&ctx).await;
    Shop {
        server,
        ctx,
        seller: signed_in,
        ticket,
        spot,
        course,
        front,
    }
}

/// A course open to the public for 25.00.
async fn a_course(ctx: &Ctx) -> String {
    use xlarge_module_trainings::learning;
    use xlarge_module_trainings::model::{CourseAt, LessonSave, NewCourse, QuestionSave};
    use xlarge_module_trainings::outside::{self, OutsideOffer};
    let id = learning::draft(
        ctx,
        NewCourse {
            code: "fire-1".into(),
            title: "Fire safety".into(),
            summary: None,
            training: None,
            method: None,
            iso: None,
            pass_mark: Some(80),
        },
    )
    .await
    .expect("a draft")
    .into_iter()
    .find(|row| row.code == "FIRE-1")
    .expect("the course")
    .id;
    learning::save_lesson(
        ctx,
        LessonSave {
            course: id.clone(),
            id: None,
            title: "Leave the building".into(),
            kind: "text".into(),
            body: Some("Walk to the door.".into()),
            file: None,
        },
    )
    .await
    .expect("a lesson");
    for n in 1..=5 {
        learning::save_question(
            ctx,
            QuestionSave {
                course: id.clone(),
                id: None,
                prompt: format!("Question {n}"),
                choices: "Yes\nNo".into(),
                correct: 0,
            },
        )
        .await
        .expect("a question");
    }
    learning::publish(
        ctx,
        CourseAt {
            id: id.clone(),
            version: Some(1),
        },
    )
    .await
    .expect("published");
    outside::offer(
        ctx,
        OutsideOffer {
            course: id.clone(),
            price_kurus: Some(2500),
        },
    )
    .await
    .expect("offered");
    id
}

fn payer() -> Payer {
    let buyer = Fake::buyer();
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

impl Shop {
    /// The visitor takes one of these and is sent to iyzico's page. The payment.
    async fn sends_to_iyzico(&self, kind: &str) -> String {
        match kind {
            "event_booth" => {
                let ask = BookAsk {
                    name: "Ada".into(),
                    email: "ada@example.com".into(),
                    provider: "iyzico".into(),
                    payer: Some(payer()),
                    callback: Some(CALLBACK.into()),
                };
                booths::book(&self.ctx, &self.spot, ask)
                    .await
                    .expect("held");
            }
            // The form takes only what is paid at once; a seat held by an
            // earlier form is still paid on iyzico's page.
            "event" => {
                use xlarge_module_company_events::{model::Registering, tickets};
                let who = Registering {
                    ticket: self.ticket.clone(),
                    name: "Ada".into(),
                    email: "ada@example.com".into(),
                };
                let seat = tickets::register(self.ctx.handle(), who)
                    .await
                    .expect("held");
                let opened = engine::begin(&self.ctx, "iyzico", "event", &seat.id, 1500, "TRY")
                    .await
                    .expect("a payment");
                tickets::remember_payment(self.ctx.handle(), &seat.id, &opened.id)
                    .await
                    .expect("kept");
                engine::checkout(&self.ctx, &opened.id, payer(), CALLBACK)
                    .await
                    .expect("a page");
            }
            "course" => {
                use xlarge_module_trainings::outside;
                let learner = outside::sign_up(&self.ctx, "ada@example.com")
                    .await
                    .expect("a learner");
                let ask = outside::PayAsk {
                    provider: "iyzico".into(),
                    payer: Some(payer()),
                    callback: Some(CALLBACK.into()),
                };
                outside::pay(&self.ctx, &learner.id, &self.course, ask)
                    .await
                    .expect("a page");
            }
            _ => {
                let id = a_cart(&self.ctx, &self.front, None).await;
                let ask = cart::PayAsk {
                    payer: Some(payer()),
                    callback: Some(CALLBACK.into()),
                    ..paying("iyzico")
                };
                cart::pay(&self.ctx, &id, ask).await.expect("a page");
            }
        }
        let found = self
            .rows(&format!(
                "SELECT record::id(id) AS id FROM payment_transaction
                 WHERE document_kind = '{kind}'"
            ))
            .await;
        assert_eq!(found.len(), 1, "one payment for the {kind}");
        found[0]["id"].as_str().expect("an id").to_string()
    }

    async fn rows(&self, sql: &str) -> Vec<Value> {
        rows(&self.server, sql).await
    }

    /// How many were given, for good.
    async fn given(&self, kind: &str) -> usize {
        let sql = match kind {
            "event_booth" => "SELECT state FROM event_booth_booking WHERE state = 'booked'",
            "event" => "SELECT state FROM event_registration WHERE state = 'confirmed'",
            "course" => "SELECT VALUE record::id(id) FROM course_payment WHERE admitted = true",
            _ => "SELECT VALUE record::id(id) FROM shop_order",
        };
        self.rows(sql).await.len()
    }

    async fn payment(&self, id: &str) -> Value {
        self.rows(&format!(
            "SELECT state, version, unrecorded, provider_ref, amount_kurus, pages
             FROM payment_transaction:⟨{id}⟩"
        ))
        .await
        .remove(0)
    }

    /// Everything the books keep of payments, to see that nothing moved.
    async fn payments(&self) -> Vec<Value> {
        self.rows("SELECT record::id(id) AS id, state, version, unrecorded FROM payment_transaction ORDER BY id")
            .await
    }

    async fn settled_lines(&self) -> usize {
        self.rows("SELECT VALUE seq FROM audit WHERE action = 'payment.iyzico_settled'")
            .await
            .len()
    }

    /// What the seller's list says, by amount and reason.
    async fn listed(&self) -> Vec<Value> {
        let listed = engine::look_at(&self.ctx).await.expect("the list");
        listed
            .iter()
            .map(|row| serde_json::to_value(row).expect("a row"))
            .collect()
    }

    /// Time goes by until every page that is still asked about is due.
    async fn time_goes_by(&self) {
        self.rows(
            "UPDATE payment_transaction SET version = version + 1,
                 pages = pages.map(|$page| IF $page.next = NONE { $page }
                                           ELSE { object::extend($page, { next: 1 }) })
             WHERE pages != NONE RETURN NONE",
        )
        .await;
    }

    async fn asks(&self) -> Value {
        crate::modules::registry()
            .expect("the modules")
            .call(
                &machine(&self.server).await,
                "payment.ask_iyzico",
                json!({}),
            )
            .await
            .expect("the pass")
    }

    /// Every question iyzico is asked by itself is spent.
    async fn runs_out(&self) {
        for _ in 0..30 {
            self.time_goes_by().await;
            if self.asks().await["asked"] == 0 {
                break;
            }
        }
    }

    /// The seller closes every line, of which there are this many.
    async fn see_to_all(&self, lines: usize) {
        let listed = self.listed().await;
        assert_eq!(listed.len(), lines, "{listed:?}");
        for row in listed {
            let order = row["order"].as_str().expect("an order");
            engine::dealt_with(&self.seller, order)
                .await
                .expect("seen to");
        }
    }

    async fn notice(&self, fake: &Fake, payment: &str) -> (StatusCode, String) {
        self.notice_of(fake, payment, &fake.token_for(payment))
            .await
    }

    async fn notice_of(&self, fake: &Fake, payment: &str, token: &str) -> (StatusCode, String) {
        let number = fake.payment_id(token);
        told(
            &self.server,
            body(&number, token, payment, "SUCCESS"),
            &signed(SECRET, &number, token, payment, "SUCCESS"),
        )
        .await
    }
}

fn signed(secret: &str, number: &str, token: &str, payment: &str, status: &str) -> String {
    webhook_signature(secret.as_bytes(), EVENT, number, token, payment, status)
}

/// The notice as iyzico words it: its payment number is a number.
fn body(number: &str, token: &str, payment: &str, status: &str) -> Vec<u8> {
    json!({
        "paymentConversationId": payment,
        "merchantId": 100_001,
        "token": token,
        "status": status,
        "iyziReferenceCode": "reference-1",
        "iyziEventType": EVENT,
        "iyziEventTime": 1_798_632_000_000_i64,
        "iyziPaymentId": number.parse::<u64>().expect("a number"),
    })
    .to_string()
    .into_bytes()
}

async fn told(server: &Fixture, body: Vec<u8>, signature: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method("POST")
        .uri(NOTICE)
        .header(header::CONTENT_TYPE, "application/json")
        .header("X-IYZ-SIGNATURE-V3", signature)
        .body(Body::from(body))
        .expect("a request");
    let (status, _, said) = answered(server, request).await;
    (status, said)
}

/// The browser comes back from iyzico's page with the page's token.
async fn back(server: &Fixture, page: &str, token: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method("POST")
        .uri(format!("/pay/iyzico/back{page}"))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(format!("token={token}")))
        .expect("a request");
    let (status, on_to, _) = answered(server, request).await;
    (status, on_to)
}

async fn answered(server: &Fixture, request: Request<Body>) -> (StatusCode, String, String) {
    let response = server.router().oneshot(request).await.expect("a response");
    let status = response.status();
    let on_to = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let body = to_bytes(response.into_body(), 64 * 1024)
        .await
        .expect("a body");
    (
        status,
        on_to,
        String::from_utf8(body.to_vec()).expect("text"),
    )
}

const OK: (StatusCode, String) = (StatusCode::OK, String::new());

// ─────────────────────────────── the notice ───────────────────────────────

/// Nobody comes back from iyzico's page and nobody passes the notice in. The
/// notice alone books, seats, admits and orders, and said again it moves
/// nothing.
#[tokio::test]
async fn a_notice_alone_gives_what_was_paid_for() {
    with_iyzico(async |fake, shop| {
        let mut payments = Vec::new();
        for kind in KINDS {
            let payment = shop.sends_to_iyzico(kind).await;
            assert_eq!(shop.given(kind).await, 0, "{kind} is not paid yet");
            assert_eq!(shop.notice(fake, &payment).await, OK, "{kind}");
            let row = shop.payment(&payment).await;
            assert_eq!(row["state"], "done", "{kind}: {row}");
            assert_eq!(row["unrecorded"], Value::Null, "{kind}: {row}");
            assert_eq!(shop.given(kind).await, 1, "{kind}: {row}");
            payments.push(payment);
        }
        assert!(shop.listed().await.is_empty(), "nothing waits for a person");
        assert_eq!(shop.settled_lines().await, 4);

        let books = shop.payments().await;
        let asked: Vec<usize> = payments
            .iter()
            .map(|payment| fake.asked(&fake.token_for(payment)))
            .collect();
        for payment in &payments {
            assert_eq!(shop.notice(fake, payment).await, OK);
        }
        assert_eq!(shop.payments().await, books, "nothing moved");
        for (payment, asked) in payments.iter().zip(asked) {
            assert_eq!(fake.asked(&fake.token_for(payment)), asked, "asked once");
        }
        for kind in KINDS {
            assert_eq!(shop.given(kind).await, 1, "{kind} was given twice");
        }
        assert_eq!(shop.settled_lines().await, 4);
    })
    .await;
}

/// A notice is looked at only once this workspace's own secret signed it, and
/// one it did not sign is told no more than a workspace without iyzico says.
#[tokio::test]
async fn a_notice_this_workspace_did_not_sign_is_not_looked_at() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("event_booth").await;
        let token = fake.token_for(&payment);
        let number = fake.payment_id(&token);
        let books = shop.payments().await;
        let good = signed(SECRET, &number, &token, &payment, "SUCCESS");
        let told_as = |status: &str| body(&number, &token, &payment, status);
        let heavy = format!(
            "{}{}",
            " ".repeat(9_000),
            String::from_utf8(told_as("SUCCESS")).expect("text")
        );
        for (what, body, signature) in [
            ("no signature", told_as("SUCCESS"), String::new()),
            ("a wrong one", told_as("SUCCESS"), "0".repeat(64)),
            (
                "another workspace's secret",
                told_as("SUCCESS"),
                signed("another secret", &number, &token, &payment, "SUCCESS"),
            ),
            ("changed on the way", told_as("FAILURE"), good.clone()),
            ("no notice", b"\x00\xff not a notice".to_vec(), good.clone()),
            ("nothing", Vec::new(), good.clone()),
            ("too heavy", heavy.into_bytes(), good.clone()),
        ] {
            let (status, said) = told(&shop.server, body, &signature).await;
            let expected = if what == "too heavy" { 413 } else { 400 };
            assert_eq!(status, expected, "{what}");
            assert!(said.is_empty(), "nothing of why, {what}: {said}");
            assert_eq!(shop.payments().await, books, "{what}");
        }
        assert_eq!(fake.asked(&token), 0, "iyzico was not troubled");

        // Signed, and of no payment here: the owner's other shop.
        let other = told(
            &shop.server,
            body("7", "tok-other", "another-shops", "SUCCESS"),
            &signed(SECRET, "7", "tok-other", "another-shops", "SUCCESS"),
        )
        .await;
        assert_eq!(other, OK, "iyzico need not say it again");
        assert_eq!(shop.payments().await, books);
    })
    .await;

    let server = ready().await;
    let none = told(
        &server,
        body("7", "tok-1", "pay", "SUCCESS"),
        &signed(SECRET, "7", "tok-1", "pay", "SUCCESS"),
    )
    .await;
    assert_eq!(none, (StatusCode::BAD_REQUEST, String::new()));
    entitlement::revoke(&server.db, "acme", "payment")
        .await
        .expect("revoked");
    let none = told(&server, Vec::new(), "").await;
    assert_eq!(none, (StatusCode::NOT_FOUND, String::new()));
}

/// The notice says paid and iyzico, asked, says otherwise; then the notice says
/// failed, and iyzico says paid. iyzico's answer is the one that counts.
#[tokio::test]
async fn the_answer_decides_and_not_the_notice() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("event_booth").await;
        let token = fake.token_for(&payment);
        let number = fake.payment_id(&token);
        fake.set_status(&token, "FAILURE");
        assert_eq!(shop.notice(fake, &payment).await, OK);
        assert_eq!(shop.payment(&payment).await["state"], "pending");
        assert_eq!(shop.given("event_booth").await, 0);

        fake.set_status(&token, "SUCCESS");
        let turned_down = told(
            &shop.server,
            body(&number, &token, &payment, "FAILURE"),
            &signed(SECRET, &number, &token, &payment, "FAILURE"),
        )
        .await;
        assert_eq!(turned_down, OK);
        assert_eq!(shop.payment(&payment).await["state"], "done");
        assert_eq!(shop.given("event_booth").await, 1);
    })
    .await;
}

/// iyzico opened its page and the server stopped before the page was written
/// down. The notice knows it, and so does the browser that comes back.
#[tokio::test]
async fn a_page_that_was_never_written_down_is_still_paid() {
    with_iyzico(async |fake, shop| {
        let booth = shop.sends_to_iyzico("event_booth").await;
        let seat = shop.sends_to_iyzico("event").await;
        shop.rows(
            "UPDATE payment_transaction SET pages = NONE, provider_ref = NONE,
                 version = version + 1 RETURN NONE",
        )
        .await;
        assert_eq!(shop.notice(fake, &booth).await, OK);
        assert_eq!(shop.payment(&booth).await["state"], "done");
        assert_eq!(shop.given("event_booth").await, 1);

        back(&shop.server, "/events/fair", &fake.token_for(&seat)).await;
        assert_eq!(shop.payment(&seat).await["state"], "done");
        assert_eq!(shop.given("event").await, 1);
    })
    .await;
}

/// The money is written and the server stops before the booth is booked.
/// iyzico is not answered 2xx; the pass books it, and the notice iyzico sends
/// again writes the line the chain is owed.
#[tokio::test]
async fn a_stop_between_the_money_and_the_booth_is_taken_up_again() {
    with_iyzico(async |fake, shop| {
        for (kind, by_the_pass) in [("event_booth", true), ("cart", false)] {
            let payment = shop.sends_to_iyzico(kind).await;
            engine::stop_once_for_test(&payment, Stop::AfterPayment);
            let stopped = shop.notice(fake, &payment).await;
            assert_eq!(stopped.0, StatusCode::SERVICE_UNAVAILABLE, "{kind}");
            assert_eq!(shop.payment(&payment).await["state"], "done", "{kind}");
            assert_eq!(shop.given(kind).await, 0, "{kind}");
            let lines = shop.settled_lines().await;
            if by_the_pass {
                shop.asks().await;
                assert_eq!(shop.given(kind).await, 1, "{kind}");
            }
            assert_eq!(shop.notice(fake, &payment).await, OK, "{kind}");
            assert_eq!(shop.given(kind).await, 1, "{kind}");
            assert_eq!(shop.settled_lines().await, lines + 1, "{kind}");
            let token = fake.token_for(&payment);
            assert_eq!(fake.asked(&token), 1, "{kind}: iyzico had said it");
        }
    })
    .await;
}

/// The visitor, two notices and the pass come at the same moment.
#[tokio::test]
async fn answers_that_come_together_settle_once() {
    with_iyzico(async |fake, shop| {
        for kind in KINDS {
            let payment = shop.sends_to_iyzico(kind).await;
            let token = fake.token_for(&payment);
            shop.time_goes_by().await;
            let came = tokio::join!(
                shop.notice(fake, &payment),
                shop.notice(fake, &payment),
                back(&shop.server, "/shop/cart", &token),
                shop.asks(),
            );
            // One that met the others at every try is said again by iyzico.
            for (status, _) in [came.0, came.1] {
                assert!(
                    status == StatusCode::OK || status == StatusCode::SERVICE_UNAVAILABLE,
                    "{kind}: {status}"
                );
            }
            assert_eq!(shop.notice(fake, &payment).await, OK, "{kind}");
            let row = shop.payment(&payment).await;
            assert_eq!(row["state"], "done", "{kind}: {row}");
            assert_eq!(row["unrecorded"], Value::Null, "{kind}: {row}");
            assert_eq!(shop.given(kind).await, 1, "{kind}");
        }
        assert_eq!(shop.payments().await.len(), 4, "no money was counted twice");
        assert!(shop.settled_lines().await <= 4);
        assert!(shop.listed().await.is_empty());
    })
    .await;
}

// ────────────────────────────── the way back ──────────────────────────────

/// Whoever comes back is sent on to the page they came from, by a GET, and
/// what they paid for is given. The address leads nowhere else.
#[tokio::test]
async fn who_comes_back_is_sent_on_to_their_own_page() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("cart").await;
        let token = fake.token_for(&payment);
        let came = back(&shop.server, "/shop/cart", &token).await;
        assert_eq!(came, (StatusCode::SEE_OTHER, "/shop/cart".into()));
        assert_eq!(shop.given("cart").await, 1);
        assert_eq!(shop.settled_lines().await, 1);

        let books = shop.payments().await;
        for page in ["/shop/cart", "/events/fair/booths", "/learn/fire-1"] {
            let came = back(&shop.server, page, "a-token-nobody-gave").await;
            assert_eq!(came, (StatusCode::SEE_OTHER, page.to_string()));
        }
        for page in [
            "//evil.example",
            "/events//evil.example",
            "/learn/..",
            "/settings",
        ] {
            let came = back(&shop.server, page, "").await;
            assert_eq!(came, (StatusCode::NOT_FOUND, String::new()), "{page}");
        }
        assert_eq!(shop.payments().await, books);
    })
    .await;
}

// ──────────────────────────────── the pass ────────────────────────────────

/// Nobody comes back and no notice comes. The pass leaves a new page alone,
/// then asks about each and gives what was paid for, and is done with it.
#[tokio::test]
async fn a_page_nobody_came_back_from_is_asked_about() {
    with_iyzico(async |fake, shop| {
        let mut payments = Vec::new();
        for kind in KINDS {
            payments.push(shop.sends_to_iyzico(kind).await);
        }
        assert_eq!(shop.asks().await["asked"], 0, "the visitor is on the page");
        shop.time_goes_by().await;
        let came_to = shop.asks().await;
        assert_eq!(came_to["asked"], 4, "{came_to}");
        assert_eq!(came_to["paid"], 4, "{came_to}");
        for (kind, payment) in KINDS.iter().zip(&payments) {
            let row = shop.payment(payment).await;
            assert_eq!(row["state"], "done", "{kind}: {row}");
            assert_eq!(shop.given(kind).await, 1, "{kind}: {row}");
        }
        shop.time_goes_by().await;
        assert_eq!(shop.asks().await["asked"], 0, "it is over");
        for payment in &payments {
            assert_eq!(fake.asked(&fake.token_for(payment)), 1);
        }
        let jobs = shop
            .rows("SELECT action FROM job WHERE action = 'payment.ask_iyzico'")
            .await;
        assert_eq!(jobs.len(), 1, "the workspace runs it by itself");
        let lines = shop
            .rows("SELECT VALUE seq FROM audit WHERE action = 'payment.ask_iyzico'")
            .await;
        assert_eq!(lines.len(), 1, "a pass with nothing to ask writes no line");
    })
    .await;
}

/// A page is asked about a few times and no more. One nobody paid on ends with
/// its time and troubles no one; one iyzico will not speak of is listed for a
/// person. Neither stops the page beside it.
#[tokio::test]
async fn a_page_is_asked_about_a_few_times_and_stops_no_other() {
    with_iyzico(async |fake, shop| {
        let booth = shop.sends_to_iyzico("event_booth").await;
        let seat = shop.sends_to_iyzico("event").await;
        let course = shop.sends_to_iyzico("course").await;
        // iyzico answers that it knows no such page.
        shop.rows(&format!(
            "UPDATE payment_transaction:⟨{booth}⟩ SET version = version + 1,
                 provider_ref = 'gone', pages[0].token = 'gone' RETURN NONE"
        ))
        .await;
        // A page nobody pays on, whose time is over.
        let unpaid = fake.token_for(&seat);
        fake.set_status(&unpaid, "INIT_THREEDS");
        shop.rows(&format!(
            "UPDATE payment_transaction:⟨{seat}⟩ SET version = version + 1,
                 pages[0].until = 1 RETURN NONE"
        ))
        .await;
        shop.time_goes_by().await;
        let first = shop.asks().await;
        assert_eq!(first["asked"], 3, "{first}");
        assert_eq!(first["paid"], 1, "{first}");
        assert_eq!(first["ended"], 1, "{first}");
        assert_eq!(shop.payment(&course).await["state"], "done");
        assert!(shop.listed().await.is_empty(), "too early to call a person");

        let mut asked = 1;
        for _ in 0..30 {
            shop.time_goes_by().await;
            match shop.asks().await["asked"].as_i64() {
                Some(0) => break,
                more => asked += more.expect("a number"),
            }
        }
        assert_eq!(asked, 11, "as often as the timetable has it");
        assert_eq!(fake.asked(&unpaid), 1);
        let listed = shop.listed().await;
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert!(
            listed[0].to_string().contains("payment.iyzico_not_said"),
            "{listed:?}"
        );
        assert_eq!(shop.payment(&seat).await["unrecorded"], Value::Null);
        assert_eq!(shop.payment(&booth).await["state"], "pending");
    })
    .await;
}

/// iyzico looks at a payment before it lets it through. Until it says, the
/// payment is neither paid nor failed.
#[tokio::test]
async fn a_payment_under_review_is_neither_paid_nor_failed() {
    with_iyzico(async |fake, shop| {
        for (kind, after) in [("event_booth", 2), ("event", -1)] {
            let payment = shop.sends_to_iyzico(kind).await;
            let token = fake.token_for(&payment);
            fake.set_fraud(&token, Some(0));
            assert_eq!(shop.notice(fake, &payment).await, OK, "{kind}");
            back(&shop.server, "/shop/cart", &token).await;
            shop.time_goes_by().await;
            assert_eq!(shop.asks().await["waiting"], 1, "{kind}");
            assert_eq!(shop.payment(&payment).await["state"], "pending", "{kind}");
            assert_eq!(shop.given(kind).await, 0, "{kind}");
            // No answer about the review is no approval.
            fake.set_fraud(&token, None);
            assert_eq!(shop.notice(fake, &payment).await, OK, "{kind}");
            assert_eq!(shop.payment(&payment).await["state"], "pending", "{kind}");

            fake.set_fraud(&token, Some(after));
            shop.time_goes_by().await;
            shop.asks().await;
            let (state, given) = if after == 2 {
                ("done", 1)
            } else {
                ("pending", 0)
            };
            assert_eq!(shop.payment(&payment).await["state"], state, "{kind}");
            assert_eq!(shop.given(kind).await, given, "{kind}");
        }
    })
    .await;
}

// ─────────────────────── money that does not fit any more ───────────────────────

/// The booth was let go while the visitor was on iyzico's page. The money is
/// on record, nobody gets a booth, and the seller reads why.
#[tokio::test]
async fn money_for_a_place_that_is_gone_waits_for_a_person() {
    with_iyzico(async |fake, shop| {
        for kind in ["event_booth", "event"] {
            let payment = shop.sends_to_iyzico(kind).await;
            let cutoff = shop.ctx.now() + chrono::Duration::days(1);
            if kind == "event" {
                tickets::release_before(&shop.ctx, cutoff)
                    .await
                    .expect("released");
            } else {
                booths::release_before(&shop.ctx, cutoff)
                    .await
                    .expect("released");
            }
            let listed = shop.listed().await.len();
            assert_eq!(shop.notice(fake, &payment).await, OK, "{kind}");
            assert_eq!(shop.notice(fake, &payment).await, OK, "{kind}");
            shop.time_goes_by().await;
            shop.asks().await;
            let row = shop.payment(&payment).await;
            assert_eq!(row["state"], "done", "{kind}: {row}");
            assert_eq!(row["unrecorded"], "payment.iyzico_no_place", "{kind}");
            assert_eq!(shop.given(kind).await, 0, "{kind}");
            let now = shop.listed().await;
            assert_eq!(now.len(), listed + 1, "{now:?}");
            assert!(
                now[0].to_string().contains("payment.iyzico_no_place"),
                "{now:?}"
            );
        }
    })
    .await;
}

/// Another amount than was asked for pays for nothing. It stands in a line of
/// its own, and the payment still waits for its own money.
#[tokio::test]
async fn another_amount_pays_for_nothing_and_is_listed() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("event_booth").await;
        fake.set_paid(&fake.token_for(&payment), 4_000);
        for _ in 0..2 {
            assert_eq!(shop.notice(fake, &payment).await, OK);
        }
        assert_eq!(shop.payment(&payment).await["state"], "pending");
        assert_eq!(shop.given("event_booth").await, 0);
        let apart = shop
            .rows(
                "SELECT amount_kurus, state FROM payment_transaction
                 WHERE unrecorded = 'payment.iyzico_amount'",
            )
            .await;
        assert_eq!(apart, [json!({ "amount_kurus": 4_000, "state": "done" })]);
        assert_eq!(shop.listed().await.len(), 1);
        assert_eq!(shop.settled_lines().await, 1);
    })
    .await;
}

/// A second page for the same payment stands beside the first. Whichever is
/// paid pays for the booth; when both are, the second is listed.
#[tokio::test]
async fn a_second_page_does_not_replace_the_first() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("event_booth").await;
        let first = fake.token_for(&payment);
        engine::checkout(&shop.ctx, &payment, payer(), CALLBACK)
            .await
            .expect("a second page");
        let second = fake.token_for(&payment);
        assert_ne!(first, second);
        let row = shop.payment(&payment).await;
        assert_eq!(row["provider_ref"], json!(first), "{row}");
        assert_eq!(row["pages"][0]["token"], json!(first), "{row}");
        assert_eq!(row["pages"][1]["token"], json!(second), "{row}");

        assert_eq!(shop.notice_of(fake, &payment, &first).await, OK);
        assert_eq!(shop.payment(&payment).await["state"], "done");
        assert_eq!(shop.given("event_booth").await, 1);
        assert!(shop.listed().await.is_empty());

        for _ in 0..2 {
            assert_eq!(shop.notice_of(fake, &payment, &second).await, OK);
        }
        let listed = shop.listed().await;
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert!(
            listed[0].to_string().contains("payment.iyzico_twice"),
            "{listed:?}"
        );
        assert_eq!(shop.payments().await.len(), 2);
        assert_eq!(shop.given("event_booth").await, 1);
    })
    .await;
}

/// iyzico looks at the first page for longer than it is asked, and the visitor
/// paid on another meanwhile. The seller is told of the first one, whichever of
/// the two came first, until iyzico says how it ended.
#[tokio::test]
async fn a_page_left_in_review_beside_a_paid_one_is_listed() {
    with_iyzico(async |fake, shop| {
        for (kind, paid_first) in [("event_booth", true), ("event", false)] {
            let payment = shop.sends_to_iyzico(kind).await;
            let first = fake.token_for(&payment);
            fake.set_fraud(&first, Some(0));
            let pays_again = async || {
                engine::checkout(&shop.ctx, &payment, payer(), CALLBACK)
                    .await
                    .expect("a second page");
                let second = fake.token_for(&payment);
                assert_ne!(first, second);
                assert_eq!(shop.notice_of(fake, &payment, &second).await, OK);
                assert_eq!(shop.payment(&payment).await["state"], "done", "{kind}");
                assert_eq!(shop.given(kind).await, 1, "{kind}");
            };
            if paid_first {
                pays_again().await;
                assert!(shop.listed().await.is_empty(), "too early to call a person");
            }
            shop.runs_out().await;
            if !paid_first {
                pays_again().await;
            }
            let listed = shop.listed().await;
            assert_eq!(listed.len(), 1, "{kind}: {listed:?}");
            let why = listed[0].to_string();
            assert!(why.contains("payment.iyzico_in_review"), "{kind}: {why}");
            let row = shop.payment(&payment).await;
            assert_eq!(row["unrecorded"], Value::Null, "{kind}: {row}");

            // Asked again by a person: let through, it is money paid twice;
            // refused, there is nothing left to look at.
            let after = if paid_first { 2 } else { -1 };
            fake.set_fraud(&first, Some(after));
            shop.rows(&format!(
                "UPDATE payment_transaction:⟨{payment}⟩ SET version = version + 1,
                     pages[0].until = 1 RETURN NONE"
            ))
            .await;
            engine::iyzico_ask(&shop.seller).await.expect("asked");
            let listed = shop.listed().await;
            assert_eq!(listed.len(), usize::from(paid_first), "{kind}: {listed:?}");
            if let Some(twice) = listed.first() {
                assert!(
                    twice.to_string().contains("payment.iyzico_twice"),
                    "{twice}"
                );
                let order = twice["order"].as_str().expect("an order");
                engine::dealt_with(&shop.seller, order)
                    .await
                    .expect("seen to");
            }
            assert_eq!(shop.given(kind).await, 1, "{kind}");
        }
    })
    .await;
}

/// Two pages of a payment run out one after the other. Closing the first does
/// not close the second, and the second does not bring the first one back.
#[tokio::test]
async fn a_page_that_runs_out_after_another_was_seen_to_is_listed() {
    with_iyzico(async |fake, shop| {
        for (kind, third_paid) in [("event_booth", false), ("event", true)] {
            let payment = shop.sends_to_iyzico(kind).await;
            let next_page = async || {
                engine::checkout(&shop.ctx, &payment, payer(), CALLBACK)
                    .await
                    .expect("a page");
                fake.token_for(&payment)
            };
            let first = fake.token_for(&payment);
            fake.set_fraud(&first, Some(0));
            shop.runs_out().await;
            let second = next_page().await;
            fake.set_fraud(&second, Some(0));
            shop.see_to_all(1).await;
            if third_paid {
                let third = next_page().await;
                assert_eq!(shop.notice_of(fake, &payment, &third).await, OK);
                for row in shop.listed().await {
                    let order = row["order"].as_str().expect("an order");
                    engine::dealt_with(&shop.seller, order)
                        .await
                        .expect("seen to");
                }
            }
            shop.runs_out().await;
            // The second page, once, and not the first again.
            shop.see_to_all(1).await;
        }
    })
    .await;
}

/// A person asks as often as they like while the page is open. None of that
/// takes a question from the page, so it is still listed when its own are spent.
#[tokio::test]
async fn asking_by_hand_takes_no_question_from_a_page() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("event_booth").await;
        let token = fake.token_for(&payment);
        fake.set_status(&token, "INIT_THREEDS");
        for _ in 0..15 {
            engine::iyzico_ask(&shop.seller).await.expect("asked");
        }
        let page = shop.payment(&payment).await["pages"][0].clone();
        assert_eq!(page["asks"], 0, "{page}");
        assert!(page["next"].is_i64(), "{page}");
        assert!(shop.listed().await.is_empty());

        fake.set_status(&token, "SUCCESS");
        fake.set_fraud(&token, Some(0));
        shop.runs_out().await;
        assert_eq!(shop.listed().await.len(), 1);
        // Asked again by hand, what is on the list stays one line.
        engine::iyzico_ask(&shop.seller).await.expect("asked");
        assert_eq!(shop.listed().await.len(), 1);
        // Once a person has closed it, asking does not bring it back.
        shop.see_to_all(1).await;
        engine::iyzico_ask(&shop.seller).await.expect("asked");
        assert!(shop.listed().await.is_empty());

        // Its money, when it comes, is a person's to look at.
        fake.set_fraud(&token, Some(2));
        engine::iyzico_ask(&shop.seller).await.expect("asked");
        assert_eq!(shop.payment(&payment).await["state"], "done");
        let listed = shop.listed().await;
        assert_eq!(listed.len(), 1, "{listed:?}");
        let why = listed[0].to_string();
        assert!(!why.contains("payment.iyzico_in_review"), "{why}");
    })
    .await;
}

/// Two pages of one payment run out together. Each has its line, closing one
/// leaves the other, and the one that is paid after all leaves the list.
#[tokio::test]
async fn two_pages_that_run_out_together_have_a_line_each() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("event_booth").await;
        let first = fake.token_for(&payment);
        fake.set_fraud(&first, Some(0));
        engine::checkout(&shop.ctx, &payment, payer(), CALLBACK)
            .await
            .expect("a second page");
        let second = fake.token_for(&payment);
        fake.set_fraud(&second, Some(0));
        shop.runs_out().await;
        let listed = shop.listed().await;
        assert_eq!(listed.len(), 2, "{listed:?}");
        let of_first = listed
            .iter()
            .find_map(|row| {
                let order = row["order"].as_str()?;
                order.to_lowercase().ends_with("q0").then_some(order)
            })
            .unwrap_or_else(|| panic!("a line for the first page: {listed:?}"));
        engine::dealt_with(&shop.seller, of_first)
            .await
            .expect("seen to");
        assert_eq!(shop.listed().await.len(), 1);

        fake.set_fraud(&second, Some(2));
        engine::iyzico_ask(&shop.seller).await.expect("asked");
        assert_eq!(shop.payment(&payment).await["state"], "done");
        assert_eq!(shop.given("event_booth").await, 1);
        let listed = shop.listed().await;
        assert!(listed.is_empty(), "{listed:?}");
    })
    .await;
}

// ─────────────────────────────── the settings ───────────────────────────────

/// Under the keys the screen gives the address to copy, or says what the server
/// was not told, and where in iyzico's panel it goes, in each language.
#[tokio::test]
async fn the_settings_say_which_address_iyzico_is_given() {
    let (server, owner) = selling().await;
    let asked = json!({ "surfaceId": "", "action": "payment.settings", "context": {} });
    let (status, shown) = server.post(asked, Some(&owner)).await;
    assert_eq!(status, 200, "{shown}");
    // The walks' server was told no address of its own.
    assert_eq!(shown["iyzicoNoticeAddress"], Value::Null, "{shown}");
    for (lang, menu) in [
        ("en", "Merchant Notifications"),
        // turkish-on-purpose: the menu's name in iyzico's Turkish panel
        ("tr", "İşyeri Bildirimleri"),
        ("de", "Merchant Notifications"),
    ] {
        let says = |key: &str| {
            xlarge_module_payment::dictionary(lang)
                .lines()
                .find(|line| line.starts_with(&format!("\"{key}\"")))
                .unwrap_or_else(|| panic!("{lang}: {key}"))
                .to_string()
        };
        let steps = says("payment.text.iyzico_notice");
        assert!(steps.contains(menu), "{lang}: {steps}");
        assert!(steps.contains("X-IYZ-SIGNATURE-V3"), "{lang}: {steps}");
        let missing = says("payment.text.iyzico_no_address");
        assert!(missing.contains("XLARGE_PUBLIC_URL"), "{lang}: {missing}");
        assert!(missing.contains(NOTICE), "{lang}: {missing}");
        says("payment.field.iyzico_notice_address");
    }
}

#[tokio::test]
async fn a_review_after_the_page_ended_is_followed() {
    with_iyzico(async |fake, shop| {
        let payment = shop.sends_to_iyzico("event_booth").await;
        let token = fake.token_for(&payment);
        shop.rows(&format!(
            "UPDATE payment_transaction:⟨{payment}⟩ SET version += 1,
             pages[0].said = 'ended', pages[0].until = 1, pages[0].next = NONE RETURN NONE"
        ))
        .await;
        fake.set_fraud(&token, Some(0));
        assert_eq!(shop.notice(fake, &payment).await, OK);
        let page = shop.payment(&payment).await["pages"][0].clone();
        assert_eq!(page["said"], "review");
        assert!(page["next"].is_i64());
        shop.runs_out().await;
        let listed = shop.listed().await;
        assert_eq!(listed.len(), 1);
        assert!(listed[0].to_string().contains("payment.iyzico_in_review"));
    })
    .await;
}
