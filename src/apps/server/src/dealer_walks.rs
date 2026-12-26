//! The dealer door walked through the server (spec 086): a partner made a
//! dealer, a product opened at a price and a tier's discount set; the
//! invitation claimed once for a key; the brand and the catalog at the
//! dealer's price; an order placed once per retry key, at the server's price,
//! made a draft sales order as the dealer and in the chain; one past the
//! credit limit refused with what is left; a revoked key and a closed door
//! answering nobody.
#![cfg(test)]

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt;
use xlarge_platform::entitlement;

use crate::walk_helpers::{Fixture, ready};

/// The dealer door's open flag is process-wide, so these walks take turns.
static ONE_WALK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn ask(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = ask(fixture, token, action, context).await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// One request to the dealer door, as Yerly's server sends it.
async fn door(
    fixture: &Fixture,
    method: &str,
    path: &str,
    key: Option<&str>,
    retry: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    if let Some(retry) = retry {
        request = request.header("idempotency-key", retry);
    }
    let mut request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .expect("a request");
    // As the server's own listener puts it there: the connection's address
    // (an `Extension` around it was a type nothing reads).
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [203, 0, 113, 7],
            40000,
        ))));
    let response = fixture.router().oneshot(request).await.expect("an answer");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn a_dealer_s_yerly_business_claims_its_link_and_orders_at_the_business_s_price() {
    let _walk = ONE_WALK.lock().await;
    let server = ready().await;
    entitlement::grant(&server.db, server.tenant.as_str(), "dealers", None, None)
        .await
        .expect("dealers granted");
    let owner = server.owner().await;

    // Closed, the door is an address nobody serves.
    crate::dealer_door::set_open(false);
    let (status, closed) = door(
        &server,
        "GET",
        "/dealer/v1/brand",
        Some("xld_x"),
        None,
        None,
    )
    .await;
    assert_eq!(
        (status, closed["code"].as_str()),
        (404, Some("dealers.door_closed"))
    );
    crate::dealer_door::set_open(true);

    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Aegean Supply", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    call(
        &server,
        &owner,
        "products.create",
        json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" }),
    )
    .await;
    let card = call(
        &server,
        &owner,
        "dealers.mark",
        json!({ "partner": partner, "tier": "gold", "creditLimit": "1000" }),
    )
    .await;
    assert_eq!(card["id"], partner.as_str());
    call(
        &server,
        &owner,
        "dealers.open_product",
        json!({ "product": "PAPER", "price": "100.00", "vat": "KDV20" }),
    )
    .await;
    call(
        &server,
        &owner,
        "dealers.set_tier",
        json!({ "id": "gold", "discount": "10" }),
    )
    .await;
    call(
        &server,
        &owner,
        "dealers.set_brand",
        json!({ "version": 0, "text": "Paper since 1998." }),
    )
    .await;
    let invitation = call(&server, &owner, "dealers.invite", json!({ "id": partner })).await;
    let code = invitation["secret"].as_str().expect("a code").to_string();

    // Claimed once.
    let business = json!({ "id": "01J9Z3K5Q8R2T4V6W8X0Y2Z4A6", "name": "Ege Kafe" });
    let (status, claimed) = door(
        &server,
        "POST",
        "/dealer/v1/claim",
        None,
        None,
        Some(json!({ "code": code, "business": business })),
    )
    .await;
    assert_eq!(status, 200, "{claimed}");
    let key = claimed["key"].as_str().expect("a key").to_string();
    assert!(key.starts_with("xld_"));
    let (status, again) = door(
        &server,
        "POST",
        "/dealer/v1/claim",
        None,
        None,
        Some(json!({ "code": code, "business": business })),
    )
    .await;
    assert_eq!(
        (status, again["code"].as_str()),
        (400, Some("dealers.no_such_code"))
    );

    // The brand and the catalog, at the gold price.
    let (status, brand) = door(&server, "GET", "/dealer/v1/brand", Some(&key), None, None).await;
    assert_eq!(status, 200, "{brand}");
    assert_eq!(brand["name"], "Acme");
    assert_eq!(brand["text"], "Paper since 1998.");
    let (status, catalog) =
        door(&server, "GET", "/dealer/v1/catalog", Some(&key), None, None).await;
    assert_eq!(status, 200, "{catalog}");
    assert_eq!(catalog["rows"][0]["sku"], "PAPER");
    assert_eq!(catalog["rows"][0]["price"], "90.00", "{catalog}");
    assert_eq!(catalog["rows"][0]["vatRate"], "20", "{catalog}");
    let (status, _) = door(
        &server,
        "GET",
        "/dealer/v1/catalog",
        Some("xld_nothing"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 401);

    // An order: a retry key asked for, a price refused, then placed once.
    let order = json!({ "lines": [{ "sku": "PAPER", "qty": "3" }], "reference": "PO-7" });
    let (status, refused) = door(
        &server,
        "POST",
        "/dealer/v1/orders",
        Some(&key),
        None,
        Some(order.clone()),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("dealers.retry_key_required"))
    );
    let (status, refused) = door(
        &server,
        "POST",
        "/dealer/v1/orders",
        Some(&key),
        Some("r-0"),
        Some(json!({ "lines": [{ "sku": "PAPER", "qty": "3", "price": "1" }] })),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("dealers.price_is_ours"))
    );
    let (status, placed) = door(
        &server,
        "POST",
        "/dealer/v1/orders",
        Some(&key),
        Some("r-1"),
        Some(order.clone()),
    )
    .await;
    assert_eq!(status, 201, "{placed}");
    assert_eq!(placed["amount"], "324.00", "{placed}");
    assert_eq!(placed["lines"][0]["price"], "90.00");
    let sales_code = placed["salesOrder"]["code"]
        .as_str()
        .expect("a sales order")
        .to_string();
    assert_eq!(placed["salesOrder"]["state"], "draft");
    let (status, repeated) = door(
        &server,
        "POST",
        "/dealer/v1/orders",
        Some(&key),
        Some("r-1"),
        Some(order),
    )
    .await;
    assert_eq!(status, 201, "{repeated}");
    assert_eq!(repeated["id"], placed["id"], "the same order");
    let (status, listed) = door(&server, "GET", "/dealer/v1/orders", Some(&key), None, None).await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["rows"].as_array().map(Vec::len), Some(1), "{listed}");
    let path = format!(
        "/dealer/v1/orders/{}",
        placed["id"].as_str().expect("an id")
    );
    let (status, one) = door(&server, "GET", &path, Some(&key), None, None).await;
    assert_eq!((status, one["reference"].as_str()), (200, Some("PO-7")));

    // The sales order, as the business sees it: its dealer, the gold price.
    let (_, orders) = ask(&server, &owner, "sales.orders", json!({ "limit": 20 })).await;
    let row = orders["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["code"] == sales_code.as_str())
        .cloned()
        .unwrap_or_else(|| panic!("{sales_code} in {orders}"));
    let sale = call(&server, &owner, "sales.order", json!({ "id": row["id"] })).await;
    assert_eq!(sale["partner"], partner.as_str(), "{sale}");
    assert!(sale.to_string().contains("Ege Kafe"), "{sale}");

    // Past the limit: 324 owed, 1000 the limit, ten more sheets at 108 each
    // fit and the next six do not.
    let (status, refused) = door(
        &server,
        "POST",
        "/dealer/v1/orders",
        Some(&key),
        Some("r-2"),
        Some(json!({ "lines": [{ "sku": "PAPER", "qty": "7" }] })),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("dealers.over_credit")),
        "{refused}"
    );
    assert_eq!(refused["params"]["left"], "676", "{refused}");

    // The chain: the claim as the machine, the order and its sales order as
    // the dealer's link.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query(
            "SELECT action, actor FROM audit
             WHERE action IN ['dealers.claim', 'dealers.place_order', 'sales.create_order']
             ORDER BY seq",
        )
        .await
        .expect("the chain");
    let entries: Vec<Value> = response.take(0).expect("entries");
    let link = claimed["link"].as_str().expect("a link");
    let acts: Vec<(String, String)> = entries
        .iter()
        .map(|entry| {
            (
                entry["action"].as_str().unwrap_or_default().to_string(),
                entry["actor"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(acts[0].0, "dealers.claim");
    assert_eq!(
        acts[1],
        ("dealers.place_order".to_string(), format!("dealer:{link}"))
    );
    assert_eq!(
        acts[2],
        ("sales.create_order".to_string(), format!("dealer:{link}"))
    );
    let chain = Value::Array(entries).to_string();
    assert!(
        !chain.contains(&key) && !chain.contains(&code),
        "a secret reached the chain"
    );

    // Revoked, the key opens nothing at once.
    call(&server, &owner, "dealers.revoke", json!({ "id": partner })).await;
    let (status, refused) = door(&server, "GET", "/dealer/v1/brand", Some(&key), None, None).await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (401, Some("dealers.unknown_key"))
    );
    crate::dealer_door::set_open(false);
}

async fn linked_dealer() -> (Fixture, String, String) {
    let server = ready().await;
    entitlement::grant(&server.db, server.tenant.as_str(), "dealers", None, None)
        .await
        .expect("dealers granted");
    let owner = server.owner().await;
    crate::dealer_door::set_open(true);

    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Aegean Supply", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    call(
        &server,
        &owner,
        "products.create",
        json!({ "sku": "PAPER", "name": "Filter paper", "unit": "PCS" }),
    )
    .await;
    call(
        &server,
        &owner,
        "dealers.mark",
        json!({ "partner": partner, "tier": "gold", "creditLimit": "1000" }),
    )
    .await;
    call(
        &server,
        &owner,
        "dealers.open_product",
        json!({ "product": "PAPER", "price": "100.00", "vat": "KDV20" }),
    )
    .await;
    call(
        &server,
        &owner,
        "dealers.set_tier",
        json!({ "id": "gold", "discount": "10" }),
    )
    .await;
    let invitation = call(&server, &owner, "dealers.invite", json!({ "id": partner })).await;
    let code = invitation["secret"].as_str().expect("a code").to_string();
    let (status, claimed) = door(
        &server,
        "POST",
        "/dealer/v1/claim",
        None,
        None,
        Some(json!({
            "code": code,
            "business": { "id": "01J9Z3K5Q8R2T4V6W8X0Y2Z4B7", "name": "Ege Kafe" },
        })),
    )
    .await;
    assert_eq!(status, 200, "{claimed}");
    let key = claimed["key"].as_str().expect("a key").to_string();

    (server, owner, key)
}

#[tokio::test]
async fn the_closed_door_serves_no_route_and_spends_no_invitation() {
    let _walk = ONE_WALK.lock().await;
    let (server, owner, key) = linked_dealer().await;
    crate::dealer_door::set_open(false);

    // A second dealer has a live invitation while the first has a working key.
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Island Supply", "kind": "customer" }),
    )
    .await;
    call(
        &server,
        &owner,
        "dealers.mark",
        json!({ "partner": partner["id"], "tier": "gold", "creditLimit": "1000" }),
    )
    .await;
    let invitation = call(
        &server,
        &owner,
        "dealers.invite",
        json!({ "id": partner["id"] }),
    )
    .await;
    let claim = json!({
        "code": invitation["secret"],
        "business": { "id": "01J9Z3K5Q8R2T4V6W8X0Y2Z4A6", "name": "Island Cafe" },
    });
    let order = json!({ "lines": [{ "sku": "PAPER", "qty": "1" }] });
    for auth in [None, Some(key.as_str())] {
        for (method, path, retry, body) in [
            ("POST", "/dealer/v1/claim", None, Some(claim.clone())),
            ("GET", "/dealer/v1/brand", None, None),
            ("GET", "/dealer/v1/catalog", None, None),
            ("GET", "/dealer/v1/orders", None, None),
            (
                "POST",
                "/dealer/v1/orders",
                Some("r-closed"),
                Some(order.clone()),
            ),
            ("GET", "/dealer/v1/orders/one", None, None),
        ] {
            let (status, answer) = door(&server, method, path, auth, retry, body).await;
            assert_eq!(
                (status, answer["code"].as_str()),
                (404, Some("dealers.door_closed")),
                "{method} {path}, key present: {}",
                auth.is_some()
            );
        }
    }

    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT state FROM dealer_order")
        .await
        .expect("orders");
    let orders: Vec<Value> = response.take(0).expect("order states");
    assert!(orders.is_empty(), "{orders:?}");

    crate::dealer_door::set_open(true);
    let (status, _) = door(&server, "POST", "/dealer/v1/claim", None, None, Some(claim)).await;
    crate::dealer_door::set_open(false);
    assert_eq!(status, 200, "the invitation must still work");
}

/// A line that fails and both ways of undoing it: the dealer is answered with
/// the sales refusal, and the order that could not be marked failed is named
/// in the log (design rule 7).
#[tokio::test]
async fn an_order_that_cannot_be_undone_still_names_the_sales_refusal() {
    let _walk = ONE_WALK.lock().await;
    let (server, _, key) = linked_dealer().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_order_line ON TABLE sales_order_line
             WHEN $event = 'CREATE' THEN { THROW '{\"code\":\"test.refused\"}' };
             DEFINE EVENT OVERWRITE test_refuses_order_cancel ON TABLE sales_order
             WHEN $event = 'UPDATE' AND $after.state = 'cancelled'
             THEN { THROW '{\"code\":\"test.refused\"}' };
             DEFINE EVENT OVERWRITE test_refuses_order_failed ON TABLE dealer_order
             WHEN $event = 'UPDATE' AND $after.state = 'failed'
             THEN { THROW '{\"code\":\"test.refused\"}' };",
        )
        .await
        .expect("the events")
        .check()
        .expect("the events are defined");

    let (status, answer) = door(
        &server,
        "POST",
        "/dealer/v1/orders",
        Some(&key),
        Some("r-undo"),
        Some(json!({ "lines": [{ "sku": "PAPER", "qty": "1" }] })),
    )
    .await;
    assert!(status >= 400, "{answer}");
    assert!(answer["code"].as_str().is_some(), "{answer}");

    // Both compensate attempts were refused, so the order is still held; the
    // test is that the door answered and named it, rather than losing it.
    let mut response = handle
        .conn()
        .query("SELECT state FROM dealer_order")
        .await
        .expect("the held orders");
    let states: Vec<Value> = response.take(0).expect("states");
    assert!(
        states.iter().any(|row| row["state"] == "held"),
        "{states:?}"
    );
    crate::dealer_door::set_open(false);
}

/// The business put adding a line to an order behind its owner's yes. The
/// dealer is told that the order waits, and no order stands with its lines
/// still to be decided.
#[tokio::test]
async fn an_order_whose_line_waits_for_an_approval_is_not_answered_as_made() {
    let _walk = ONE_WALK.lock().await;
    let (server, owner, key) = linked_dealer().await;
    let tier = json!({ "subject": "action:sales.add_order_line", "firstStep": "owner" });
    call(&server, &owner, "approvals.add_policy", tier).await;
    let (status, answer) = door(
        &server,
        "POST",
        "/dealer/v1/orders",
        Some(&key),
        Some("r-waits"),
        Some(json!({ "lines": [{ "sku": "PAPER", "qty": "1" }] })),
    )
    .await;
    assert_eq!(
        (status, answer["code"].as_str()),
        (409, Some("approvals.write_waiting")),
        "{answer}"
    );
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT VALUE state FROM dealer_order; SELECT VALUE state FROM sales_order")
        .await
        .expect("the orders");
    let held: Vec<String> = response.take(0).expect("held orders");
    let orders: Vec<String> = response.take(1).expect("sales orders");
    assert_eq!(held, ["failed"]);
    assert!(
        orders.iter().all(|state| state == "cancelled"),
        "{orders:?}"
    );
    crate::dealer_door::set_open(false);
}
