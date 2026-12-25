//! Leads walked through the server (spec 091): a won lead made a customer on
//! the person's yes and given a quote draft; a lead's contact erased with its
//! title kept; and the website's form through its own door, posted as a
//! plain HTML page posts it: a lead and the managers told, the eleventh post
//! of an hour from one caller and a post with the unseen field filled keeping
//! nothing, and the address answering nobody while the form is off.
#![cfg(test)]

mod deals;
mod erasure;
mod meetings;
mod website;
mod whatsapp;

use axum::body::Body;
use axum::http::Request;
use serde_json::{Value, json};
use tower::ServiceExt;
use xlarge_platform::context::Ctx;
use xlarge_platform::entitlement;
use xlarge_platform::identity::Role;
use xlarge_scripts::Ended;

use crate::walk_helpers::{Fixture, ready, ready_noting};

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

pub(crate) async fn granted(fixture: &Fixture) {
    for module in ["crm", "sales"] {
        entitlement::grant(&fixture.db, fixture.tenant.as_str(), module, None, None)
            .await
            .expect("granted");
    }
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    xlarge_module_crm::seed(&handle).await.expect("sown");
}

/// One request to the form, from one caller, as a browser sends it.
async fn form(fixture: &Fixture, method: &str, body: Option<&str>, from: u8) -> (u16, String) {
    form_in(fixture, method, body, from, "en-GB,en;q=0.9", "").await
}

/// The same page, asked for in the language a browser names.
async fn form_in(
    fixture: &Fixture,
    method: &str,
    body: Option<&str>,
    from: u8,
    language: &str,
    path: &str,
) -> (u16, String) {
    let request = Request::builder()
        .method(method)
        .uri(format!("/form/inquiry{path}"))
        .header("accept-language", language);
    // A post that does not already carry a sum gets a fresh one. A body that
    // names its own token is left as the test wrote it.
    let body = body.map(|raw| {
        if method == "POST" && !raw.contains("captcha_token=") {
            let puzzle = xlarge_module_website::captcha::issue();
            let answer = puzzle.left + puzzle.right;
            format!("{raw}&captcha={answer}&captcha_token={}", puzzle.token)
        } else {
            raw.to_string()
        }
    });
    let mut request = match body {
        Some(body) => request
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body)),
        None => request.body(Body::empty()),
    }
    .expect("a request");
    // As the server's own listener puts it there: the connection's address.
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::from((
            [203, 0, 113, from],
            40000,
        ))));
    let response = fixture.router().oneshot(request).await.expect("an answer");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// A list the action returns as itself, or as `rows` when it is a page.
fn rows_of(value: &Value) -> Vec<Value> {
    if let Some(rows) = value.as_array() {
        return rows.clone();
    }
    value["rows"].as_array().cloned().unwrap_or_default()
}

async fn website_leads(fixture: &Fixture, owner: &str) -> usize {
    let listed = call(fixture, owner, "crm.leads", json!({ "limit": 100 })).await;
    listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["source"] == "website")
        .count()
}
