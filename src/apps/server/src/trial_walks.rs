//! A sign-up with plans on is a thirty-day trial (spec 145): standard, or
//! enterprise for a kind that asks for it on a build that has it; ten apps at
//! the start;
//! the days-left line on every page; one mail on day 23 and one on day 28;
//! the free plan on day 30, one app kept and the others read-only; a write
//! refused and the takeout downloaded, carrying the till, and restored; those
//! apps switched off on day 120, and nothing deleted. The clock moves. Nobody
//! sleeps.
#![cfg(test)]

mod door;
mod sign_up;
mod trial;

use serde_json::{Value, json};
use xlarge_platform::clock::Clock;
use xlarge_platform::db::Db;
use xlarge_platform::entitlement;
use xlarge_platform::plan;
use xlarge_platform::tenant::{self, State};

use crate::http::Api;
use crate::modules;
use crate::walk_helpers::{at, no_network, router};

const TERMS: &str = "2026-10-12";
const STARTED: &str = "2026-10-23T09:00:00Z";

fn eleven() -> Vec<&'static str> {
    vec![
        "sales",
        "purchase",
        "stock",
        "pos",
        "quality",
        "vehicles",
        "visitors",
        "weighbridge",
        "emergency",
        "manufacturing",
        "instruments",
    ]
}

async fn send(
    router: &axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", "xl.test")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            body.map(|body| body.to_string()).unwrap_or_default(),
        ))
        .expect("a request");
    let response = tower::ServiceExt::oneshot(router.clone(), request)
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn code_for(email: &str) -> Option<String> {
    crate::sign_up::SENT
        .lock()
        .expect("the codes")
        .iter()
        .rev()
        .find(|(to, _)| to == email)
        .map(|(_, code)| code.clone())
}

async fn ask_for(
    router: &axum::Router,
    email: &str,
    workspace: &str,
    extra: Value,
) -> (u16, Value) {
    let mut asked = extra;
    let object = asked.as_object_mut().expect("an object");
    object.insert("email".into(), json!(email));
    object.insert("company".into(), json!("Beta Kimya"));
    object.insert("workspace".into(), json!(workspace));
    object.insert("terms".into(), json!(TERMS));
    object.insert("country".into(), json!("tr"));
    object.entry("taxNumber").or_insert(json!("1234567890"));
    send(router, "POST", "/api/v1/sign-up/code", Some(asked)).await
}

async fn sign_up(
    router: &axum::Router,
    email: &str,
    workspace: &str,
    kind: &str,
    language: &str,
    tax: &str,
) -> (String, String) {
    let (status, sent) = send(
        router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": email,
            "name": "Ayse Kaya",
            "company": "Beta Kimya",
            "workspace": workspace,
            "kind": kind,
            "language": language,
            "country": "tr", "taxNumber": tax,
            "terms": TERMS,
        })),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    let code = code_for(&email.to_lowercase()).expect("a code");
    let (status, made) = send(
        router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({ "email": email, "code": code })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    (
        made["host"].as_str().expect("a host").to_string(),
        made["session"].as_str().expect("a session").to_string(),
    )
}

#[derive(Debug)]
struct Letter {
    about: String,
    subject: String,
}

async fn download(router: &axum::Router, host: &str, token: &str, id: &str) -> (u16, String) {
    let request = axum::http::Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/export/workspace.takeout_file?shape=file&about={id}"
        ))
        .header("host", host)
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::empty())
        .expect("a request");
    let response = tower::ServiceExt::oneshot(router.clone(), request)
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 24)
        .await
        .expect("a body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// The trial's clock has moved thirty days; a sensitive act asks a person to
/// prove themselves again when their password or code was not entered in the
/// last ten minutes (spec 178, task 3). The test's owner signed in by a mailed
/// code and has no password to retype, so the proof is written as that sign-in
/// would have.
async fn prove_again(db: &Db, tenant: &str, token: &str) {
    let id = xlarge_platform::db::TenantId::parse(tenant).expect("a key");
    let handle = db.tenant(&id).await.expect("a handle");
    let principal = xlarge_platform::identity::authenticate(&handle, token)
        .await
        .expect("the session");
    xlarge_platform::identity::prove(
        &handle,
        principal.session.as_deref().expect("a session"),
        db.clock().now(),
    )
    .await
    .expect("proved");
}

async fn till_names(db: &Db, tenant: &str) -> Vec<String> {
    let id = xlarge_platform::db::TenantId::parse(tenant).expect("a key");
    let handle = db.tenant(&id).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT VALUE name FROM pos_till")
        .await
        .expect("the tills");
    response.take(0).expect("names")
}

async fn letters(db: &Db, tenant: &str) -> Vec<Letter> {
    let id = xlarge_platform::db::TenantId::parse(tenant).expect("a key");
    let handle = db.tenant(&id).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT about, subject FROM mail WHERE kind = 'trial.reminder'")
        .await
        .expect("the mail");
    let rows: Vec<Value> = response.take(0).expect("the rows");
    rows.into_iter()
        .map(|row| Letter {
            about: row["about"].as_str().unwrap_or_default().to_string(),
            subject: row["subject"].as_str().unwrap_or_default().to_string(),
        })
        .collect()
}
