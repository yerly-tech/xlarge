//! Campaigns walked through the server (spec 123): a campaign sent to an
//! address that consented, the mail's link opened (nothing recorded) and its
//! button pressed (the withdrawal recorded, from today), a link that names
//! nothing, and what a campaign cost against the lead it brought. Sending
//! at its time, the share of the day and two workspaces are
//! `campaigns/tests/rules.rs`.

#![cfg(test)]

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};

use crate::walk_helpers::{Fixture, ready_with_modules};

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

async fn ready() -> Fixture {
    let modules = ["partners".into(), "crm".into(), "campaigns".into()];
    ready_with_modules(None, Some(&modules)).await
}

/// One request to the withdrawal page, as a browser sends it.
async fn page(fixture: &Fixture, method: &str, uri: &str, body: Option<String>) -> (u16, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("accept-language", "en-GB,en;q=0.9");
    let request = match body {
        Some(body) => request
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body)),
        None => request.body(Body::empty()),
    }
    .expect("a request");
    fixture.send(request).await
}

fn number(value: &Value) -> f64 {
    value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string())
        .parse()
        .expect("a number")
}

async fn withdrawn(fixture: &Fixture, owner: &str) -> usize {
    let listed = call(fixture, owner, "campaigns.consents", json!({})).await;
    listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| !row["withdrawnOn"].is_null())
        .count()
}

/// Thirty days from today, as a person types a moment. A campaign kept until
/// a day written down here is refused once that day is past.
fn a_day_to_come() -> String {
    let day = chrono::Utc::now().date_naive() + chrono::Days::new(30);
    format!("{day}T00:00")
}

#[tokio::test]
async fn a_campaign_s_link_withdraws_consent_only_when_pressed() {
    let server = ready().await;
    let owner = server.owner().await;
    call(
        &server,
        &owner,
        "campaigns.record_consent",
        json!({ "address": "reader@example.com", "givenOn": "2026-01-02", "how": "Ticked on the order form" }),
    )
    .await;
    let settings = call(&server, &owner, "campaigns.settings", json!({})).await;
    call(
        &server,
        &owner,
        "campaigns.set_settings",
        json!({ "version": settings["version"], "sendingOn": true }),
    )
    .await;
    let made = call(
        &server,
        &owner,
        "campaigns.create",
        json!({ "title": "Spring", "subject": "Our new prices", "body": "Our new prices are out.", "cost": "100", "purpose": "Product news", "retentionUntil": a_day_to_come() }),
    )
    .await;
    let id = made["id"].as_str().expect("an id").to_string();
    let added = call(
        &server,
        &owner,
        "campaigns.add_recipients",
        json!({ "id": id, "addresses": "reader@example.com" }),
    )
    .await;
    call(
        &server,
        &owner,
        "campaigns.schedule",
        json!({ "id": id, "version": added["version"], "sendAt": "2026-01-03T09:00" }),
    )
    .await;
    let sent = call(&server, &owner, "campaigns.send_due", json!({})).await;
    assert_eq!(sent["queued"], 1, "{sent}");

    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut found = handle
        .conn()
        .query("SELECT VALUE body FROM mail WHERE kind = 'campaign'")
        .await
        .expect("read");
    let bodies: Vec<String> = found.take(0).expect("bodies");
    let token = bodies
        .iter()
        .find_map(|body| body.split("/mail/unsubscribe?t=").nth(1))
        .and_then(|rest| rest.split_whitespace().next())
        .expect("a link in the mail")
        .to_string();

    // Opened, as a mail program opens a link to look at it: nothing recorded.
    let (status, shown) = page(
        &server,
        "GET",
        &format!("/mail/unsubscribe?t={token}"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{shown}");
    assert!(shown.contains("method=\"post\""), "{shown}");
    assert!(!shown.contains("<script"), "no script");
    assert!(
        !shown.contains("reader@example.com"),
        "the page names nobody"
    );
    assert_eq!(withdrawn(&server, &owner).await, 0);

    // Pressed: withdrawn from today.
    let (status, done) = page(
        &server,
        "POST",
        "/mail/unsubscribe",
        Some(format!("t={token}")),
    )
    .await;
    assert_eq!(status, 200, "{done}");
    assert!(done.contains("Done"), "{done}");
    assert_eq!(withdrawn(&server, &owner).await, 1);

    // The action exposes the withdrawal evidence, not the consent's internal
    // id or digest. Erasure itself is covered by the module's privacy test.
    let consents = call(&server, &owner, "campaigns.consents", json!({})).await;
    assert!(consents["rows"][0]["withdrawnOn"].is_string());
    assert!(consents["rows"][0]["id"].is_null());
    assert!(consents["rows"][0]["addressHash"].is_null());

    // A link that names nothing says so.
    let (status, unknown) = page(
        &server,
        "POST",
        "/mail/unsubscribe",
        Some("t=nothing".into()),
    )
    .await;
    assert_eq!(status, 404);
    assert!(unknown.contains("names nothing"), "{unknown}");
}

#[tokio::test]
async fn a_campaign_s_return_is_what_it_brought_against_what_it_cost() {
    let server = ready().await;
    let owner = server.owner().await;
    let made = call(
        &server,
        &owner,
        "campaigns.create",
        json!({ "title": "Autumn", "subject": "Visit us", "body": "Come and see.", "cost": "100", "purpose": "Product news", "retentionUntil": a_day_to_come() }),
    )
    .await;
    let id = made["id"].as_str().expect("an id").to_string();
    let lead = call(
        &server,
        &owner,
        "crm.create",
        json!({ "title": "Delta Labs, a new lab", "worth": "300" }),
    )
    .await;
    let lead_id = lead["id"].as_str().expect("a lead").to_string();
    let quiet = call(
        &server,
        &owner,
        "crm.create",
        json!({ "title": "Echo, nothing written" }),
    )
    .await;
    let brought = call(
        &server,
        &owner,
        "campaigns.attribute",
        json!({ "id": id, "kind": "lead", "ref": lead_id }),
    )
    .await;
    assert_eq!(brought["brought"], 1, "{brought}");
    assert_eq!(number(&brought["value"]), 300.0);
    assert_eq!(number(&brought["roi"]), 2.0, "(300 - 100) / 100");
    // A lead nobody priced counts as brought, worth nothing.
    let both = call(
        &server,
        &owner,
        "campaigns.attribute",
        json!({ "id": id, "kind": "lead", "ref": quiet["id"] }),
    )
    .await;
    assert_eq!(
        (both["brought"].clone(), number(&both["value"])),
        (json!(2), 300.0)
    );
    // A lead is brought by one campaign at most.
    let other = call(
        &server,
        &owner,
        "campaigns.create",
        json!({ "title": "Winter", "subject": "Again", "body": "Again.", "purpose": "Product news", "retentionUntil": a_day_to_come() }),
    )
    .await;
    let (status, answer) = server
        .post(
            json!({ "surfaceId": "", "action": "campaigns.attribute",
                    "context": { "id": other["id"], "kind": "lead", "ref": lead_id } }),
            Some(&owner),
        )
        .await;
    assert_ne!(status, 200, "{answer}");
}
