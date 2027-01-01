//! Nothing is paid for that a read-only module will not let finish, and what
//! was paid is finished once, when the module is open again.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_module_payment::engine;
use xlarge_module_payment::paytr_fake as fake;
use xlarge_module_website::cart::{self, PayAsk, ShopSetup};
use xlarge_module_website::model::{
    DeliveryBand, DeliveryChange, ListingChange, NewDelivery, NewListing, NewPage, PageChange,
};
use xlarge_module_website::{actions as pages, delivery, shop};
use xlarge_platform::context::Ctx;
use xlarge_platform::entitlement;
use xlarge_platform::plan::{self, Draft};

use super::terms::{call, counted, done, read_only};
use crate::walk_helpers::*;

pub(crate) async fn machine(server: &Fixture) -> Ctx {
    Ctx::system(&server.db, &server.files, "acme")
        .await
        .expect("the machine")
}

pub(crate) async fn rows(server: &Fixture, sql: &str) -> Vec<Value> {
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut found = handle.conn().query(sql).await.expect("a question");
    found.take(0).expect("rows")
}

/// Refused as read-only, by the module's name.
fn says(refused: &(u16, Value), module: &str) {
    assert_eq!(refused.0, 403, "{}", refused.1);
    assert_eq!(refused.1["code"], "entitlement.read_only", "{}", refused.1);
    assert_eq!(refused.1["params"]["module"], module, "{}", refused.1);
}

/// A workspace that sells paper, with a till, and whose payments are a demo's.
pub(crate) async fn selling() -> (Fixture, String) {
    let server = ready().await;
    entitlement::grant(&server.db, "acme", "pos", None, None)
        .await
        .expect("a till");
    plan::keep(
        &server.db,
        "acme",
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
        },
    )
    .await
    .expect("a trial");
    let owner = server.owner().await;
    provider(&server, &owner, json!({ "kind": "demo" })).await;
    let paper = done(
        &server,
        &owner,
        "products.create",
        json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" }),
    )
    .await;
    let id = format!("product:{}", paper["id"].as_str().expect("an id"));
    done(
        &server,
        &owner,
        "sales.set_price",
        json!({ "id": id, "price": "100", "vat": "KDV20" }),
    )
    .await;
    done(
        &server,
        &owner,
        "stock.receive",
        json!({ "sku": "PAPER", "from": "SUPPLIER", "to": "STOCK", "qty": "9", "value": "360" }),
    )
    .await;
    (server, owner)
}

pub(crate) async fn provider(server: &Fixture, owner: &str, with: Value) {
    let mut asked = json!({ "enabled": true, "live": false, "version": 0 });
    for (key, value) in with.as_object().expect("an object") {
        asked[key] = value.clone();
    }
    done(server, owner, "payment.save", asked).await;
}

// ─────────────────────────────── approvals ───────────────────────────────

/// A person leaves by a second person's yes. While employees are read-only the
/// yes is refused naming them, nothing is decided and nothing is written; the
/// same yes goes through once they are open.
#[tokio::test]
async fn an_approval_waits_for_a_read_only_module() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    done(
        &server,
        &owner,
        "employees.set_settings",
        json!({ "version": 0, "leavingNeedsTwo": true }),
    )
    .await;
    let card = done(
        &server,
        &owner,
        "employees.create",
        json!({ "name": "Ada Glass" }),
    )
    .await;
    let asked = done(
        &server,
        &owner,
        "employees.leave",
        json!({ "id": card["id"], "version": card["version"], "leftAt": "2026-10-13" }),
    )
    .await;
    assert_eq!(asked["waiting"], true, "{asked}");
    let step =
        rows(&server, "SELECT record::id(id) AS id FROM approval_step").await[0]["id"].clone();
    let yes = json!({ "step": step, "decision": "approved" });
    let kept = "SELECT archived, left_at, version FROM employees";
    let before = rows(&server, kept).await;

    read_only(&server, "employees", true).await;
    says(
        &call(&server, &manager, "approvals.decide", yes.clone()).await,
        "employees",
    );
    assert_eq!(rows(&server, kept).await, before, "written while read-only");
    let waiting = done(&server, &manager, "approvals.inbox", json!({})).await;
    assert_eq!(
        waiting["rows"].as_array().map(Vec::len),
        Some(1),
        "{waiting}"
    );
    assert_eq!(
        rows(&server, "SELECT state FROM approval_request").await,
        [json!({ "state": "pending" })]
    );

    read_only(&server, "employees", false).await;
    let said = done(&server, &manager, "approvals.decide", yes).await;
    assert_eq!(said["outcome"], "approved", "{said}");
    assert_eq!(rows(&server, kept).await[0]["archived"], true);
}

/// A role is the platform's own record: whatever is read-only beside it, a
/// second person's yes changes it.
#[tokio::test]
async fn an_approved_role_is_given_while_another_module_is_read_only() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    server.joins(Role::Operator).await;
    done(
        &server,
        &owner,
        "approvals.add_policy",
        json!({ "subject": "identity.role_change", "firstStep": "owner" }),
    )
    .await;
    done(
        &server,
        &manager,
        "identity.set_role",
        json!({ "email": "operator@example.com", "role": "accountant" }),
    )
    .await;
    let step =
        rows(&server, "SELECT record::id(id) AS id FROM approval_step").await[0]["id"].clone();
    for module in ["employees", "stock"] {
        read_only(&server, module, true).await;
    }
    let yes = json!({ "step": step, "decision": "approved" });
    done(&server, &owner, "approvals.decide", yes).await;
    let role = "SELECT role FROM app_user WHERE email = 'operator@example.com'";
    assert_eq!(rows(&server, role).await, [json!({ "role": "accountant" })]);
}

/// A write put behind a yes as itself is held to its module the same way, and
/// one that finds another module read-only when it runs is asked again, so the
/// yes is not spent on nothing.
#[tokio::test]
async fn a_gated_write_that_meets_a_read_only_module_can_still_be_approved() {
    let (server, owner) = selling().await;
    let manager = server.joins(Role::Manager).await;
    let (sale, _) = a_sale(&server, &owner).await;
    done(
        &server,
        &owner,
        "approvals.add_policy",
        json!({ "subject": "action:pos.complete", "firstStep": "manager" }),
    )
    .await;
    let asked = done(
        &server,
        &owner,
        "pos.complete",
        json!({ "id": sale["id"], "version": sale["version"], "cash": "120" }),
    )
    .await;
    assert_eq!(asked["waiting"], true, "{asked}");
    let open = "SELECT record::id(id) AS id FROM approval_step WHERE decision = NONE";
    let yes = async || {
        let step = rows(&server, open).await[0]["id"].clone();
        json!({ "step": step, "decision": "approved" })
    };

    read_only(&server, "pos", true).await;
    says(
        &call(&server, &manager, "approvals.decide", yes().await).await,
        "pos",
    );
    read_only(&server, "pos", false).await;

    read_only(&server, "stock", true).await;
    let said = done(&server, &manager, "approvals.decide", yes().await).await;
    assert_eq!(said["ran"], "waiting", "{said}");
    assert_eq!(
        said["said"]["code"], "approvals.write_waits_for_module",
        "{said}"
    );
    assert_eq!(said["said"]["params"]["app"], "stock.module_name", "{said}");
    assert_eq!(
        counted(&server, "SELECT id FROM pos_sale WHERE state = 'completed'").await,
        0
    );
    read_only(&server, "stock", false).await;

    done(&server, &manager, "approvals.decide", yes().await).await;
    assert_eq!(
        counted(&server, "SELECT id FROM pos_sale WHERE state = 'completed'").await,
        1
    );
    assert!(
        rows(&server, open).await.is_empty(),
        "nothing left to decide"
    );
}

// ──────────────────────────────── the till ────────────────────────────────

/// A draft of one paper, 120.00, in a session just opened.
async fn a_sale(server: &Fixture, owner: &str) -> (Value, Value) {
    let till = done(
        server,
        owner,
        "pos.add_till",
        json!({ "name": "Front counter", "shelf": "STOCK" }),
    )
    .await;
    let session = opened(server, owner, &till["id"]).await;
    let sale = done(
        server,
        owner,
        "pos.open_sale",
        json!({ "till": till["id"] }),
    )
    .await;
    let sale = done(
        server,
        owner,
        "pos.add_line",
        json!({ "id": sale["id"], "version": sale["version"], "product": "PAPER", "qty": "1" }),
    )
    .await;
    (sale, session)
}

async fn opened(server: &Fixture, owner: &str, till: &Value) -> Value {
    done(
        server,
        owner,
        "pos.open_session",
        json!({ "till": till, "openingCash": "0" }),
    )
    .await
}

async fn closed(server: &Fixture, owner: &str, session: &Value) -> Value {
    let now = done(server, owner, "pos.session", json!({ "id": session["id"] })).await;
    done(
        server,
        owner,
        "pos.close_session",
        json!({ "id": now["id"], "version": now["version"], "countedCash": "0" }),
    )
    .await
}

/// The Z report in an answer.
fn report(answer: &Value) -> Value {
    match &answer["z"] {
        Value::Null => answer.clone(),
        z => z.clone(),
    }
}

/// The till asks its provider, and a demo's answer is the money itself: while
/// stock is read-only it is not asked.
#[tokio::test]
async fn a_pay_link_takes_no_money_while_stock_is_read_only() {
    let (server, owner) = selling().await;
    let (sale, _) = a_sale(&server, &owner).await;
    let linked = done(
        &server,
        &owner,
        "pos.open_pay_link",
        json!({ "id": sale["id"] }),
    )
    .await;
    let settle = json!({ "id": sale["id"], "version": linked["version"] });
    read_only(&server, "stock", true).await;
    says(
        &call(&server, &owner, "pos.settle_pay", settle).await,
        "stock",
    );
    let state = "SELECT state FROM payment_transaction";
    assert_eq!(rows(&server, state).await, [json!({ "state": "pending" })]);
}

/// The customer paid the link while stock was read-only, and the session was
/// closed. The sale is finished once stock is open, by one press, and its
/// receipt and its money are in the report of the session that was open then:
/// the report already written stays as it is, and no report counts it twice.
#[tokio::test]
async fn a_sale_paid_while_stock_is_read_only_is_finished_after_its_session_closed() {
    let (server, owner) = selling().await;
    let (sale, session) = a_sale(&server, &owner).await;
    let linked = done(
        &server,
        &owner,
        "pos.open_pay_link",
        json!({ "id": sale["id"] }),
    )
    .await;
    let settle = json!({ "id": sale["id"], "version": linked["version"] });

    read_only(&server, "stock", true).await;
    // The provider's word.
    rows(
        &server,
        "UPDATE payment_transaction SET state = 'done', version = version + 1 RETURN NONE",
    )
    .await;
    says(
        &call(&server, &owner, "pos.settle_pay", settle).await,
        "stock",
    );
    let first = report(&closed(&server, &owner, &session).await);
    assert_eq!(first["receipts"], 0, "{first}");

    read_only(&server, "stock", false).await;
    let second = opened(&server, &owner, &sale["till"]).await;
    // What was paid is still offered to be finished, and still as it was sold.
    let waits = done(&server, &owner, "pos.sale", json!({ "id": sale["id"] })).await;
    let settle = json!({ "id": sale["id"], "version": waits["version"] });
    let sold = done(&server, &owner, "pos.settle_pay", settle).await;
    assert_eq!(sold["state"], "completed", "{sold}");
    let again = json!({ "id": sale["id"], "version": sold["version"] });
    call(&server, &owner, "pos.settle_pay", again).await;
    let off_the_shelf = "SELECT id FROM stock_move WHERE qty < 0 AND location.code = 'STOCK'";
    assert_eq!(counted(&server, off_the_shelf).await, 1);
    let asked = "SELECT id FROM payment_transaction";
    assert_eq!(counted(&server, asked).await, 1, "asked for once");

    let late = report(&closed(&server, &owner, &second).await);
    assert_eq!(late["receipts"], 1, "{late}");
    let card = json!({ "method": "card", "amount": "120" });
    let methods = late["methods"].as_array().expect("methods");
    assert!(methods.contains(&card), "{late}");
    let third = opened(&server, &owner, &sale["till"]).await;
    let after = report(&closed(&server, &owner, &third).await);
    assert_eq!(after["receipts"], 0, "counted again: {after}");
    let kept = done(&server, &owner, "pos.z", json!({ "id": session["id"] })).await;
    assert_eq!(
        report(&kept)["receipts"],
        0,
        "the first report moved: {kept}"
    );
}

/// While it waits, a sale that is paid is offered to be finished and takes no
/// other line.
#[tokio::test]
async fn a_paid_sale_is_held_as_it_was_sold_while_stock_is_read_only() {
    let (server, owner) = selling().await;
    let (sale, _) = a_sale(&server, &owner).await;
    let linked = done(
        &server,
        &owner,
        "pos.open_pay_link",
        json!({ "id": sale["id"] }),
    )
    .await;
    read_only(&server, "stock", true).await;
    rows(
        &server,
        "UPDATE payment_transaction SET state = 'done', version = version + 1 RETURN NONE",
    )
    .await;
    let settle = json!({ "id": sale["id"], "version": linked["version"] });
    says(
        &call(&server, &owner, "pos.settle_pay", settle).await,
        "stock",
    );
    let waits = done(&server, &owner, "pos.sale", json!({ "id": sale["id"] })).await;
    assert_eq!(waits["payOpen"], true, "{waits}");
    let more =
        json!({ "id": sale["id"], "version": waits["version"], "product": "PAPER", "qty": "1" });
    let (status, held) = call(&server, &owner, "pos.add_line", more).await;
    assert_ne!(status, 200, "a paid sale took another line: {held}");
}

// ──────────────────────────────── the shop ────────────────────────────────

/// What a visitor's cart needs: a listing, a way to deliver it, the two pages
/// the consent boxes name.
pub(crate) async fn shop_front(ctx: &Ctx) -> (String, String) {
    let handle = ctx.handle();
    let made = shop::create_listing(
        handle,
        NewListing {
            sku: "PAPER".into(),
            slug: "paper".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(2500),
        },
    )
    .await
    .expect("a listing");
    let listing = shop::update_listing(
        handle,
        &made.id,
        ListingChange {
            version: made.version,
            published: Some(true),
            ..ListingChange::default()
        },
    )
    .await
    .expect("published");
    let made = delivery::create(
        handle,
        NewDelivery {
            name: "Courier".into(),
            region: None,
            bands: vec![DeliveryBand {
                kind: "flat".into(),
                from_value: 0,
                fee_kurus: 1500,
            }],
        },
    )
    .await
    .expect("a method");
    let method = delivery::update(
        handle,
        &made.id,
        DeliveryChange {
            version: made.version,
            published: Some(true),
            ..DeliveryChange::default()
        },
    )
    .await
    .expect("published");
    for slug in ["distance-sales", "preliminary-info"] {
        let page = pages::create(
            handle,
            NewPage {
                slug: slug.into(),
                title: slug.into(),
            },
        )
        .await
        .expect("a page");
        pages::update(
            handle,
            &page.id,
            PageChange {
                version: page.version,
                published: Some(true),
                ..PageChange::default()
            },
        )
        .await
        .expect("published");
    }
    cart::save_settings(
        handle,
        ShopSetup {
            distance_slug: Some("distance-sales".into()),
            preliminary_slug: Some("preliminary-info".into()),
            remind_hours: Some(4),
            terms: None,
            version: 0,
        },
    )
    .await
    .expect("the shop's pages");
    (listing.id, method.id)
}

pub(crate) async fn a_cart(
    ctx: &Ctx,
    (listing, method): &(String, String),
    code: Option<&str>,
) -> String {
    let (handle, now) = (ctx.handle(), ctx.now());
    let id = cart::for_visitor(handle, &xlarge_platform::ids::new_id(), now)
        .await
        .expect("a cart");
    cart::add(handle, &id, listing, 1, now)
        .await
        .expect("a line");
    let address = cart::Address {
        name: "Ada Glass",
        line: "1 Bench Street",
        city: "Ankara",
        country: "TR",
        zip: "06000",
    };
    cart::set_address(handle, &id, address, now)
        .await
        .expect("an address");
    cart::set_method(handle, &id, method, now)
        .await
        .expect("a method");
    if let Some(code) = code {
        cart::set_code(ctx, &id, code, 2, now)
            .await
            .expect("a code");
    }
    id
}

pub(crate) fn paying(provider: &str) -> PayAsk {
    PayAsk {
        provider: provider.into(),
        distance: true,
        preliminary: true,
        terms: false,
        payer: None,
        callback: None,
    }
}

pub(crate) async fn a_code(server: &Fixture, owner: &str) {
    entitlement::grant(&server.db, "acme", "loyalty", None, None)
        .await
        .expect("loyalty");
    let program = done(
        server,
        owner,
        "loyalty.add_program",
        json!({ "code": "TEN", "name": "Ten per cent", "kind": "discount", "percent": "10" }),
    )
    .await;
    done(
        server,
        owner,
        "loyalty.issue_code",
        json!({ "code": "WELCOME10", "program": program["id"] }),
    )
    .await;
}

/// A cart with no code goes through while loyalty is read-only: loyalty has
/// nothing to write for it. One with a code is refused before a payment
/// exists, in words for the visitor, and so is any cart of a read-only site.
#[tokio::test]
async fn a_checkout_asks_what_is_read_only_before_the_payment() {
    let (server, owner) = selling().await;
    a_code(&server, &owner).await;
    let ctx = machine(&server).await;
    let front = shop_front(&ctx).await;
    let plain = a_cart(&ctx, &front, None).await;
    let coded = a_cart(&ctx, &front, Some("WELCOME10")).await;
    let late = a_cart(&ctx, &front, None).await;

    read_only(&server, "loyalty", true).await;
    let ctx = machine(&server).await;
    let refused = cart::pay(&ctx, &coded, paying("demo"))
        .await
        .expect_err("the code cannot be spent");
    assert_eq!(refused.code, "website.coupon.unavailable");
    assert_eq!(
        counted(&server, "SELECT id FROM payment_transaction").await,
        0
    );
    let paid = cart::pay(&ctx, &plain, paying("demo"))
        .await
        .expect("loyalty is not needed");
    assert!(paid.order.is_some(), "{paid:?}");
    assert_eq!(
        counted(&server, "SELECT id FROM payment_transaction").await,
        1
    );

    read_only(&server, "loyalty", false).await;
    read_only(&server, "website", true).await;
    let ctx = machine(&server).await;
    let refused = cart::pay(&ctx, &late, paying("demo"))
        .await
        .expect_err("no order can be written");
    assert_eq!(refused.code, "entitlement.read_only");
    assert_eq!(refused.params["module"], "website");
    assert_eq!(
        counted(&server, "SELECT id FROM payment_transaction").await,
        1
    );
    assert_eq!(counted(&server, "SELECT id FROM shop_order").await, 1);
}

/// A cart whose card page was paid while what its order writes in was
/// read-only: the order is written once, by the site's own pass, when that is
/// open. Nobody has to come back to the page for it.
#[tokio::test]
async fn a_cart_paid_while_loyalty_is_read_only_gets_its_order_once() {
    let (server, owner) = selling().await;
    a_code(&server, &owner).await;
    provider(
        &server,
        &owner,
        json!({ "kind": "iyzico", "apiKey": "key", "secret": "secret" }),
    )
    .await;
    let ctx = machine(&server).await;
    let front = shop_front(&ctx).await;
    let coded = a_cart(&ctx, &front, Some("WELCOME10")).await;
    let waits = cart::pay(&ctx, &coded, paying("iyzico"))
        .await
        .expect("a payment");
    assert_eq!(waits.state, "pending");
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    handle
        .conn()
        .query("UPDATE payment_transaction SET state = 'done', version = version + 1")
        .await
        .and_then(|response| response.check())
        .expect("the provider's word");
    let registry = crate::modules::registry().expect("a registry");
    let pass = async |ctx: &Ctx| {
        registry
            .call(ctx, "website.release_event_seats", json!({}))
            .await
    };

    // The pass says why the order still waits, and its job runs again.
    read_only(&server, "loyalty", true).await;
    let refused = pass(&machine(&server).await)
        .await
        .expect_err("the code cannot be spent yet");
    assert_eq!(refused.code, "entitlement.read_only");
    assert_eq!(refused.params["module"], "loyalty");
    assert_eq!(counted(&server, "SELECT id FROM shop_order").await, 0);
    read_only(&server, "loyalty", false).await;
    for _ in 0..2 {
        pass(&machine(&server).await).await.expect("the pass");
        assert_eq!(counted(&server, "SELECT id FROM shop_order").await, 1);
    }
    assert_eq!(counted(&server, "SELECT id FROM loyalty_history").await, 1);
    let paid = cart::pay(&machine(&server).await, &coded, paying("iyzico"))
        .await
        .expect("the same order");
    assert!(paid.order.is_some(), "{paid:?}");
    assert_eq!(
        counted(&server, "SELECT id FROM payment_transaction").await,
        1
    );
}

// ─────────────────────────────── the kiosk ───────────────────────────────

/// A kiosk order opens no payment while the till, or the stock its sale will
/// take the goods from, is read-only.
#[tokio::test]
async fn a_kiosk_opens_no_payment_while_the_till_is_read_only() {
    let (server, owner) = selling().await;
    let (sale, _) = a_sale(&server, &owner).await;
    let kiosk = done(
        &server,
        &owner,
        "pos.open_kiosk",
        json!({ "id": sale["till"] }),
    )
    .await;
    let code = kiosk["code"].as_str().expect("a code").to_string();
    let order = async || {
        server
            .router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/kiosk/{code}"))
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(Body::from("basket=PAPER*1&service=eat_in&pay=link"))
                    .expect("a request"),
            )
            .await
            .expect("a response")
            .status()
    };
    for module in ["pos", "stock", "payment"] {
        read_only(&server, module, true).await;
        assert!(!order().await.is_success(), "{module}");
        assert_eq!(
            counted(&server, "SELECT id FROM payment_transaction").await,
            0,
            "{module}"
        );
        assert_eq!(counted(&server, "SELECT id FROM pos_guest_order").await, 0);
        read_only(&server, module, false).await;
    }
    assert!(order().await.is_success());
    assert_eq!(
        counted(&server, "SELECT id FROM payment_transaction").await,
        1
    );
    assert_eq!(counted(&server, "SELECT id FROM pos_guest_order").await, 1);
}

// ────────────────────────────── prepayments ──────────────────────────────

/// An order's prepayment arrives while sales, or invoices, are read-only. It
/// is kept with what it waits for, neither half is written, and PayTR's own
/// pass finishes both once, whether or not PayTR says it again.
#[tokio::test]
async fn a_prepayment_that_meets_a_read_only_module_is_finished_once() {
    for (module, said_again) in [("sales", false), ("invoice", false), ("sales", true)] {
        let server = ready().await;
        server.sells().await;
        let owner = server.owner().await;
        provider(
            &server,
            &owner,
            json!({ "kind": "paytr", "storeNumber": fake::STORE, "apiKey": fake::KEY,
                    "merchantSalt": fake::SALT }),
        )
        .await;
        let order = an_order_with_a_prepayment(&server, &owner).await;
        let ctx = machine(&server).await;
        engine::begin_keyed(&ctx, "paytr", "order", &order, 3600, "TRY", "ORDER1")
            .await
            .expect("a payment");

        read_only(&server, module, true).await;
        for _ in 0..2 {
            engine::paytr_told(&machine(&server).await, &fake::paid("ORDER1", 3600))
                .await
                .expect("taken");
        }
        let kept = "SELECT state, unrecorded FROM payment_transaction";
        let waits = json!({ "state": "done", "unrecorded": "entitlement.read_only" });
        assert_eq!(rows(&server, kept).await, [waits], "{module}");
        assert_eq!(
            counted(&server, "SELECT id FROM invoice").await,
            0,
            "{module}"
        );
        let stands = "SELECT state FROM sales_order";
        assert_eq!(rows(&server, stands).await, [json!({ "state": "draft" })]);

        read_only(&server, module, false).await;
        let registry = crate::modules::registry().expect("a registry");
        for _ in 0..2 {
            if said_again {
                engine::paytr_told(&machine(&server).await, &fake::paid("ORDER1", 3600))
                    .await
                    .expect("heard before");
            }
            registry
                .call(&machine(&server).await, "payment.ask_paytr", json!({}))
                .await
                .expect("the pass");
        }
        let now = rows(&server, kept).await;
        assert!(now[0]["unrecorded"].is_null(), "{module}: {now:?}");
        assert_eq!(
            rows(&server, stands).await,
            [json!({ "state": "confirmed" })],
            "{module}"
        );
        let issued = "SELECT id FROM invoice WHERE state = 'issued'";
        assert_eq!(counted(&server, issued).await, 1, "{module}");
        assert_eq!(
            counted(&server, "SELECT id FROM invoice_down_payment").await,
            1
        );
    }
}

/// An order of 120.00 whose quote asks for 30 per cent first, not asked for
/// yet: no provider takes it by itself here.
async fn sent_with_advance(server: &Fixture, owner: &str) -> Value {
    let partner = done(
        server,
        owner,
        "partners.create",
        json!({ "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890" }),
    )
    .await;
    let quote = done(
        server,
        owner,
        "sales.create_quote",
        json!({ "partner": partner["id"], "prepaymentPercent": 30 }),
    )
    .await;
    done(
        server,
        owner,
        "sales.add_line",
        json!({ "id": quote["id"], "description": "Analysis", "qty": "1", "unitPrice": "100",
                "vatCode": "KDV20" }),
    )
    .await;
    let quote = done(server, owner, "sales.quote", json!({ "id": quote["id"] })).await;
    done(
        server,
        owner,
        "sales.send",
        json!({ "id": quote["id"], "version": quote["version"] }),
    )
    .await
}

async fn an_order_with_a_prepayment(server: &Fixture, owner: &str) -> String {
    let sent = sent_with_advance(server, owner).await;
    done(
        server,
        owner,
        "sales.accept",
        json!({ "id": sent["id"], "version": sent["version"] }),
    )
    .await;
    let orders = rows(server, "SELECT record::id(id) AS id FROM sales_order").await;
    orders[0]["id"].as_str().expect("an order").to_string()
}

#[tokio::test]
async fn an_empty_order_still_opens_while_its_advance_is_due() {
    let s = ready().await;
    s.sells().await;
    let o = s.owner().await;
    let id = an_order_with_a_prepayment(&s, &o).await;
    let line = rows(&s, "SELECT record::id(id) AS id FROM sales_order_line").await;
    done(&s, &o, "sales.remove_order_line", line[0].clone()).await;
    let order = done(&s, &o, "sales.order", json!({"id":id})).await;
    assert!(order["lines"].as_array().unwrap().is_empty());
}

async fn waiting_advance() -> (Fixture, String, String) {
    let s = ready().await;
    s.sells().await;
    let o = s.owner().await;
    done(&s,&o,"bank.add_account",json!({"name":"Main","bank":"Bank","iban":"TR420001000000000000000001","ledgerAccount":"102"})).await;
    provider(
        &s,
        &o,
        json!({"kind":"transfer","currency":"TRY","iban":"TR420001000000000000000001"}),
    )
    .await;
    let id = an_order_with_a_prepayment(&s, &o).await;
    (s, o, id)
}

#[tokio::test]
async fn a_refused_request_does_not_fail_a_saved_line() {
    let (s, o, id) = waiting_advance().await;
    read_only(&s, "invoice", true).await;
    done(
        &s,
        &o,
        "sales.add_order_line",
        json!({"id":id,"description":"More","qty":"1","unitPrice":"100","vatCode":"KDV20"}),
    )
    .await;
    assert_eq!(counted(&s, "SELECT id FROM sales_order_line").await, 2);
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM payment_transaction WHERE state='pending'"
        )
        .await,
        1
    );
    let order = done(&s, &o, "sales.order", json!({"id":id})).await;
    let message = order["instructions"]
        .as_str()
        .expect("why the request was not replaced");
    assert_eq!(
        message,
        xlarge_platform::i18n::say_from(
            xlarge_module_payment::dictionary,
            "en",
            "payment.advance_read_only",
            &[],
        )
    );
    assert!(!message.is_empty() && !message.contains("36 TRY") && !message.contains("TR42"));
}

#[tokio::test]
async fn currency_changes_retire_the_old_transfer() {
    let (s, o, id) = waiting_advance().await;
    let order = done(&s, &o, "sales.order", json!({"id":id})).await;
    let old = rows(
        &s,
        "SELECT record::id(id) AS id FROM payment_transaction WHERE state='pending'",
    )
    .await;
    let changed = done(
        &s,
        &o,
        "sales.update_order",
        json!({"id":id,"version":order["version"],"currency":"EUR"}),
    )
    .await;
    assert!(
        !changed["instructions"]
            .as_str()
            .unwrap_or_default()
            .contains("TRY")
    );
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM payment_transaction WHERE currency='TRY' AND state='pending'"
        )
        .await,
        0
    );
    let owner = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    engine::confirm(&owner, old[0]["id"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(engine::look_at(&owner).await.unwrap().len(), 1);
}

#[tokio::test]
async fn loyalty_reprices_an_open_advance() {
    let (s, o, id) = waiting_advance().await;
    a_code(&s, &o).await;
    done(
        &s,
        &o,
        "loyalty.apply",
        json!({"code":"WELCOME10","documentKind":"order","document":id}),
    )
    .await;
    assert_eq!(
        rows(
            &s,
            "SELECT amount_kurus FROM payment_transaction WHERE state='pending'"
        )
        .await,
        [json!({"amount_kurus":3240})]
    );
}

#[tokio::test]
async fn edited_lines_keep_the_current_advance_instructions() {
    let (s, o, id) = waiting_advance().await;
    let order = done(&s, &o, "sales.order", json!({"id":id})).await;
    let line = &order["lines"][0];
    let edited = done(
        &s,
        &o,
        "sales.update_order_line",
        json!({"id":line["id"],"version":line["version"],"qty":"2"}),
    )
    .await;
    let text = edited["instructions"]
        .as_str()
        .expect("advance instructions");
    assert!(
        text.starts_with("72") && text.contains("TR420001000000000000000001"),
        "{text}"
    );
    let again = done(&s, &o, "sales.order", json!({"id":id})).await;
    assert_eq!(again["instructions"], text);
    assert_eq!(
        rows(
            &s,
            "SELECT amount_kurus FROM payment_transaction WHERE state='pending'"
        )
        .await,
        [json!({"amount_kurus":7200})]
    );
}

#[tokio::test]
async fn a_quote_link_gives_way_to_the_advance_on_acceptance() {
    let s = ready().await;
    s.sells().await;
    let o = s.owner().await;
    provider(
        &s,
        &o,
        json!({
            "kind":"paytr", "storeNumber":fake::STORE, "apiKey":fake::KEY,
            "merchantSalt":fake::SALT
        }),
    )
    .await;
    done(
        &s,
        &o,
        "bank.add_account",
        json!({
            "name":"Main","bank":"Bank","iban":"TR420001000000000000000001",
            "ledgerAccount":"102"
        }),
    )
    .await;
    provider(
        &s,
        &o,
        json!({"kind":"transfer","currency":"TRY","iban":"TR420001000000000000000001"}),
    )
    .await;
    let sent = sent_with_advance(&s, &o).await;
    let c = machine(&s).await;
    let payment = engine::open_paytr_link(&c, sent["id"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(payment.amount_kurus, 12000);
    let owner = Ctx::open(&s.db, &s.files, "acme", &o).await.unwrap();
    let at = xlarge_module_sales::model::At {
        id: sent["id"].as_str().unwrap().into(),
        version: sent["version"].as_i64().unwrap(),
    };
    assert!(
        xlarge_platform::db::stopped_after(
            |sql| sql.contains("SET state = 'failed'"),
            xlarge_module_sales::actions::accept(&owner, at)
        )
        .await
        .is_none()
    );
    assert_eq!(
        counted(
            &s,
            "SELECT id FROM payment_transaction WHERE state='pending'"
        )
        .await,
        0
    );
    done(
        &s,
        &o,
        "sales.accept",
        json!({"id":sent["id"],"version":sent["version"]}),
    )
    .await;
    assert_eq!(
        engine::opened(&c, &payment.id).await.unwrap().state,
        "failed"
    );
    assert_eq!(
        rows(
            &s,
            "SELECT provider,amount_kurus FROM payment_transaction WHERE state='pending'"
        )
        .await,
        [json!({"provider":"transfer","amount_kurus":3600})]
    );
}

mod interruptions;
mod recovery;
pub(crate) use recovery::tickets_on;

#[tokio::test]
async fn till_skips_providers_without_a_payer_page() {
    let (server, owner) = selling().await;
    let (sale, _) = a_sale(&server, &owner).await;
    rows(&server,"UPDATE payment_provider SET enabled=false,version+=1 RETURN NONE; CREATE payment_provider:iyzico SET kind='iyzico',enabled=true,live=false RETURN NONE").await;
    let (_, why) = call(
        &server,
        &owner,
        "pos.open_pay_link",
        json!({"id":sale["id"]}),
    )
    .await;
    assert_eq!(why["code"], "pos.pay_off", "{why}");
    assert!(
        rows(&server, "SELECT id FROM payment_transaction")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn only_confirming_the_draft_retries_after_a_note_edit() {
    let (s, o, id) = waiting_advance().await;
    read_only(&s, "payment", true).await;
    done(
        &s,
        &o,
        "sales.add_order_line",
        json!({"id":id,"description":"More","qty":"1","unitPrice":"100","vatCode":"KDV20"}),
    )
    .await;
    let order = done(&s, &o, "sales.order", json!({"id":id})).await;
    let pending = "SELECT amount_kurus FROM payment_transaction WHERE state='pending'";
    let confirm = "sales.confirm_order";
    let refused = call(&s, &o, confirm, json!({"id":id,"version":order["version"]})).await;
    says(&refused, "payment");
    assert_eq!(rows(&s, pending).await, [json!({"amount_kurus":3600})]);
    read_only(&s, "payment", false).await;
    let saved = done(
        &s,
        &o,
        "sales.update_order",
        json!({"id":id,"version":order["version"],"note":"Call first"}),
    )
    .await;
    assert_eq!(rows(&s, pending).await, [json!({"amount_kurus":3600})]);
    let retry = call(&s, &o, confirm, json!({"id":id,"version":saved["version"]})).await;
    assert_eq!(retry.1["code"], "sales.prepayment_due", "{retry:?}");
    assert_eq!(rows(&s, pending).await, [json!({"amount_kurus":7200})]);
    assert_eq!(
        order["instructions"],
        "Payments are read-only. You can't send a new payment request right now."
    );
    assert_eq!(
        saved["instructions"],
        "Confirm the draft order to try again. Changing only the note won't send a new payment request."
    );
}
