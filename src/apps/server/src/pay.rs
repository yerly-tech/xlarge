//! The hosted checkout's callback and webhook (spec 171). No session: iyzico
//! posts here. The token is retrieved before anything is paid.
//!
//! The door's flood guard counts `/api/` and `/xmlrpc/` only (spec 169), so
//! these paths count themselves, with that guard's ordinary number, before
//! a retrieve. A burst past the minute is refused and does not call iyzico.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{LazyLock, Mutex};

use axum::Router;
use axum::extract::{ConnectInfo, Form, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::post;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

use crate::http::Api;
use xlarge_platform::error::AppError;
use xlarge_platform::iyzico;
use xlarge_platform::pay;

#[derive(Debug, Deserialize)]
pub struct Callback {
    #[serde(default)]
    pub token: String,
}

#[derive(Debug, Deserialize)]
pub struct Webhook {
    #[serde(default, rename = "iyziEventType")]
    pub event_type: String,
    #[serde(
        default,
        rename = "iyziPaymentId",
        deserialize_with = "iyzico::id_text"
    )]
    pub payment_id: String,
    #[serde(default)]
    pub token: String,
    #[serde(default, rename = "paymentConversationId")]
    pub conversation_id: String,
    #[serde(default)]
    pub status: String,
}

pub fn router(api: Api) -> Router {
    Router::new()
        .route(pay::CALLBACK_PATH, post(callback))
        .route(pay::WEBHOOK_PATH, post(webhook))
        .with_state(api)
}

/// The door's ordinary allowance (spec 169). A card callback is one of those
/// requests; the shared guard does not see this path.
fn per_minute() -> usize {
    xlarge_door::Limits::default().ordinary_per_minute as usize
}

/// The moments of the recent callbacks, by the address they came from.
static TRIES: LazyLock<Mutex<HashMap<String, Vec<DateTime<Utc>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Whether one more callback from `key` still fits this minute.
fn fits(key: String, now: DateTime<Utc>) -> bool {
    let mut tries = TRIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    note(&mut tries, key, now, per_minute())
}

/// Count `key` when it still fits. A key whose minute has passed is dropped,
/// the way the dealer door drops an address that has gone quiet.
fn note(
    tries: &mut HashMap<String, Vec<DateTime<Utc>>>,
    key: String,
    now: DateTime<Utc>,
    most: usize,
) -> bool {
    let cutoff = now - chrono::Duration::minutes(1);
    tries.retain(|_, times| {
        times.retain(|at| *at > cutoff);
        !times.is_empty()
    });
    let seen = tries.entry(key).or_default();
    seen.retain(|at| *at > cutoff);
    if seen.len() >= most {
        return false;
    }
    seen.push(now);
    true
}

/// Refuse a burst before any retrieve. The address is logged as its digest.
pub(crate) async fn admit(
    api: &Api,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
) -> Result<(), AppError> {
    let caller = xlarge_door::http::caller(api.client_header.as_ref(), headers, peer).await;
    let now = api.db.clock().now();
    if fits(caller.clone(), now) {
        return Ok(());
    }
    let wait = (60 - now.timestamp().rem_euclid(60)).max(1);
    tracing::warn!(
        caller = %xlarge_platform::identity::digest_of(&caller),
        "a card callback was refused for asking too often"
    );
    Err(AppError::too_many("door.too_many_requests").with("seconds", wait))
}

pub(crate) fn limited(err: AppError) -> Response {
    let wait = err
        .params
        .get("seconds")
        .cloned()
        .unwrap_or_else(|| "1".to_string());
    let mut response = (StatusCode::TOO_MANY_REQUESTS, axum::Json(err)).into_response();
    if let Ok(header) = axum::http::HeaderValue::from_str(&wait) {
        response
            .headers_mut()
            .insert(axum::http::header::RETRY_AFTER, header);
    }
    response
}

pub(crate) fn peer_of(
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
) -> Option<SocketAddr> {
    peer.map(|axum::Extension(ConnectInfo(at))| at)
}

/// The day the payment lands on: the database clock, in the paying
/// workspace's zone. A rehearsal that has moved the clock, or a payment
/// just after midnight there, must not be dated in UTC on the wall.
async fn today(
    api: &Api,
    platform: &xlarge_platform::db::Handle,
    by_token: bool,
    value: &str,
) -> Result<String, AppError> {
    let zone = match tenant_paying(platform, by_token, value).await? {
        Some(tenant) => {
            xlarge_platform::tenant::get(&api.db, &tenant)
                .await?
                .timezone
        }
        None => "UTC".to_string(),
    };
    Ok(api.db.clock().today(&zone).to_string())
}

async fn tenant_paying(
    platform: &xlarge_platform::db::Handle,
    by_token: bool,
    value: &str,
) -> Result<Option<String>, AppError> {
    // Two literals, not one variable: the tenant scan only treats a query
    // argument as this code's own words when the argument is the literal.
    let mut response = if by_token {
        platform
            .conn()
            .query("SELECT tenant FROM hosted_payment WHERE checkout_token = $value ORDER BY id LIMIT 1")
            .bind(("value", value.to_string()))
            .await
    } else {
        platform
            .conn()
            .query("SELECT tenant FROM hosted_payment WHERE conversation_id = $value LIMIT 1")
            .bind(("value", value.to_string()))
            .await
    }
    .map_err(AppError::from)?;
    let rows: Vec<Value> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().and_then(|row| {
        row.get("tenant")
            .and_then(Value::as_str)
            .map(str::to_string)
    }))
}

/// After a payment is confirmed the first time, write to the owner when a
/// mail server is set. A missing server, or a mail that does not go, leaves
/// the payment as it is. The address is not written to the log.
pub(crate) async fn tell_the_buyer(handle: &xlarge_platform::db::Handle) {
    if !xlarge_platform::mail::configured() {
        return;
    }
    let owners = match buyer_addresses(handle).await {
        Ok(owners) => owners,
        Err(err) => {
            tracing::error!(code = %err.code, "the buyer could not be written to");
            return;
        }
    };
    let (subject, body) = pay::confirmation_mail();
    for address in owners {
        xlarge_platform::mail::send_later(address, subject.clone(), body.clone());
    }
}

async fn buyer_addresses(
    handle: &xlarge_platform::db::Handle,
) -> xlarge_platform::error::Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE email FROM app_user
             WHERE role = 'owner' AND state = 'active'",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The month a card paid, in the paying workspace's own chain (ADR 0011).
/// Written once, by the machine, when this call is the one that applied it:
/// the order's id and the new paid-through day, nothing of the card, the
/// token or the keys. Not through `Registry::call`: a workspace closed for
/// writes must still be able to pay, so the handle is opened without asking
/// whether the workspace is served. The money has already moved in
/// `apply_row`; a chain that cannot be written is said loudly, not refused.
async fn note_paid(api: &Api, applied: &pay::Applied) {
    if applied.already {
        return;
    }
    let input = serde_json::json!({
        "conversationId": applied.conversation_id,
        "paidUntil": applied.paid_until,
    });
    let written = match xlarge_platform::db::TenantId::parse(&applied.tenant) {
        Ok(id) => match api.db.tenant(&id).await {
            Ok(handle) => {
                crate::note_in_the_chain_by_the_machine(
                    &handle,
                    &applied.tenant,
                    "workspace.card_paid",
                    input.clone(),
                )
                .await
            }
            Err(err) => Err(err),
        },
        Err(err) => Err(err),
    };
    if let Err(err) = written {
        tracing::error!(
            action = "workspace.card_paid",
            tenant = %applied.tenant,
            error = %err,
            input = %input,
            "AUDIT NOT WRITTEN: a change was made and the chain does not say so"
        );
    }
}

async fn confirm_by_mail(api: &Api, applied: &pay::Applied) {
    if applied.already {
        return;
    }
    match xlarge_platform::context::door(&api.db, &applied.tenant).await {
        Ok(handle) => tell_the_buyer(&handle).await,
        Err(err) => {
            tracing::error!(code = %err.code, "the buyer could not be written to");
        }
    }
}

fn refused(err: AppError) -> Response {
    tracing::info!(code = err.code, "a card payment was refused");
    (StatusCode::BAD_REQUEST, axum::Json(err)).into_response()
}

async fn callback(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    Form(asked): Form<Callback>,
) -> Response {
    if let Err(err) = admit(&api, &headers, peer_of(peer)).await {
        return limited(err);
    }
    let platform = match api.db.platform().await {
        Ok(platform) => platform,
        Err(err) => return refused(err),
    };
    let today = match today(&api, &platform, true, &asked.token).await {
        Ok(today) => today,
        Err(err) => return refused(err),
    };
    match pay::apply_token(&platform, &asked.token, &today).await {
        Ok(applied) => {
            note_paid(&api, &applied).await;
            confirm_by_mail(&api, &applied).await;
            Redirect::to("/").into_response()
        }
        Err(err) => refused(err),
    }
}

async fn webhook(
    State(api): State<Api>,
    headers: HeaderMap,
    peer: Option<axum::Extension<ConnectInfo<SocketAddr>>>,
    axum::Json(body): axum::Json<Webhook>,
) -> Response {
    if let Err(err) = admit(&api, &headers, peer_of(peer)).await {
        return limited(err);
    }
    let header = headers
        .get("x-iyz-signature-v3")
        .and_then(|value| value.to_str().ok());
    let keys = match pay::client() {
        Ok((keys, _, _)) => keys,
        Err(err) => return refused(err),
    };
    if !iyzico::webhook_ok(
        keys.secret(),
        header,
        &body.event_type,
        &body.payment_id,
        &body.token,
        &body.conversation_id,
        &body.status,
    ) {
        tracing::info!("an iyzico webhook signature was refused");
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(AppError::new("pay.bad_signature")),
        )
            .into_response();
    }
    let platform = match api.db.platform().await {
        Ok(platform) => platform,
        Err(err) => return refused(err),
    };
    let today = match today(&api, &platform, false, &body.conversation_id).await {
        Ok(today) => today,
        Err(err) => return refused(err),
    };
    match pay::apply_webhook(&platform, &body.conversation_id, &today).await {
        Ok(applied) => {
            note_paid(&api, &applied).await;
            confirm_by_mail(&api, &applied).await;
            (StatusCode::OK, axum::Json(Value::Null)).into_response()
        }
        Err(err) if err.code == "pay.no_such" => {
            // A webhook for a payment we never started: acknowledged so
            // iyzico does not retry, and nothing is paid.
            (StatusCode::OK, axum::Json(Value::Null)).into_response()
        }
        Err(err) => refused(err),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::net::SocketAddr;

    use axum::body::to_bytes;
    use axum::extract::ConnectInfo;
    use axum::http::{Request, StatusCode};
    use chrono::{DateTime, Utc};
    use tower::ServiceExt;

    use super::{note, per_minute};
    use crate::http::Api;
    use crate::pay::router;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().expect("an instant")
    }

    #[test]
    fn a_quiet_address_is_dropped_and_the_next_call_past_the_minute_is_refused() {
        let mut tries = HashMap::new();
        let first = at("2026-06-01T12:00:00Z");
        assert!(note(&mut tries, "203.0.113.5".into(), first, per_minute()));
        let later = at("2026-06-01T12:01:01Z");
        for _ in 0..per_minute() {
            assert!(note(&mut tries, "203.0.113.9".into(), later, per_minute()));
        }
        assert!(
            !tries.contains_key("203.0.113.5"),
            "an address past the minute stays in the map"
        );
        assert!(!note(&mut tries, "203.0.113.9".into(), later, per_minute()));
    }

    fn bare_api() -> Api {
        Api {
            db: xlarge_platform::db::Db::nowhere(),
            files: xlarge_platform::files::Store::in_memory(),
            registry: xlarge_platform::registry::Registry::new(),
            served: crate::workspaces::Served::One(
                xlarge_platform::db::TenantId::parse("acme").expect("a tenant"),
            ),
            turns: crate::workspaces::Turns::default(),
            demo: None,
            sign_up: None,
            client_header: None,
            legal: None,
            site_domain: None,
        }
    }

    /// The minute is already full for this address, so the callback is
    /// refused before the door opens a database or retrieves the payment.
    #[tokio::test]
    async fn a_burst_of_callbacks_is_refused_before_a_retrieve() {
        let api = bare_api();
        let now = api.db.clock().now();
        let address = "203.0.113.77";
        for _ in 0..per_minute() {
            assert!(super::fits(address.to_string(), now));
        }
        let response = router(api)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(xlarge_platform::pay::CALLBACK_PATH)
                    .header("content-type", "application/x-www-form-urlencoded")
                    .extension(ConnectInfo(SocketAddr::from(([203, 0, 113, 77], 9))))
                    .body(axum::body::Body::from("token=not-a-real-token"))
                    .expect("a request"),
            )
            .await
            .expect("a response");
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(
            response
                .headers()
                .get(axum::http::header::RETRY_AFTER)
                .is_some(),
            "the caller is told how long to wait"
        );
        let body = to_bytes(response.into_body(), 64 * 1024)
            .await
            .expect("a body");
        let said: serde_json::Value = serde_json::from_slice(&body).expect("json");
        assert_eq!(said["code"], "door.too_many_requests");
    }
}
