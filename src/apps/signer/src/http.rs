//! Localhost HTTP to the browser. Origin checks, then pairing, then the
//! certificate, then confirm.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;

use crate::confirm::Confirm;
use crate::origin::{host_is_local, origin_allowed};
use crate::pkcs11::Card;
use crate::session::Session;
use crate::{Digest, Error};

/// The helper: listen address, allowed origins, the session, the window, the card.
pub struct Helper {
    port: u16,
    origins: Vec<String>,
    session: Arc<Session>,
    confirm: Arc<dyn Confirm>,
    card: Arc<dyn Card>,
}

/// A helper that is listening.
pub struct Started {
    /// 127.0.0.1 and the port that was bound.
    pub addr: SocketAddr,
    /// The pairing code the window shows, until a page spends it.
    pub session: Arc<Session>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Started {
    /// Stop listening and wait until the card is released.
    ///
    /// The PKCS#11 module is finalized as this returns. A throwaway token's
    /// folder can be removed after that, not before: SoftHSM faults if its
    /// files disappear while the module is still loaded.
    pub async fn stop(mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Helper {
    /// A helper that will bind 127.0.0.1. `port` 0 asks the kernel for one.
    pub fn new(origins: Vec<String>, confirm: Arc<dyn Confirm>, card: Arc<dyn Card>) -> Self {
        Self {
            port: 0,
            origins,
            session: Arc::new(Session::new()),
            confirm,
            card,
        }
    }

    /// Bind this TCP port on 127.0.0.1 instead of an ephemeral one.
    pub fn on_port(mut self, port: u16) -> Self {
        self.port = port;
        self
    }

    /// The pairing code this process shows.
    pub fn session(&self) -> Arc<Session> {
        Arc::clone(&self.session)
    }

    /// Listen on 127.0.0.1 only. [`Started::stop`] releases the card.
    pub async fn start(self) -> Result<Started, Error> {
        let listener =
            TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, self.port))).await?;
        let addr = listener.local_addr()?;
        if addr.ip() != Ipv4Addr::LOCALHOST {
            return Err(Error::Refused("the helper binds 127.0.0.1 only"));
        }
        let session = Arc::clone(&self.session);
        let app = router(self);
        let (shutdown, shutdown_rx) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.await;
                })
                .await;
        });
        Ok(Started {
            addr,
            session,
            shutdown: Some(shutdown),
            task: Some(task),
        })
    }
}

#[derive(Clone)]
struct AppState {
    origins: Arc<Vec<String>>,
    session: Arc<Session>,
    confirm: Arc<dyn Confirm>,
    card: Arc<dyn Card>,
}

fn router(helper: Helper) -> Router {
    let state = AppState {
        origins: Arc::new(helper.origins),
        session: helper.session,
        confirm: helper.confirm,
        card: helper.card,
    };
    Router::new()
        .route("/pair", post(pair).options(preflight))
        .route("/certificate", get(certificate).options(preflight))
        .route("/sign", post(sign).options(preflight))
        .route("/health", get(health))
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}

const ACCESS_CONTROL_REQUEST_PRIVATE_NETWORK: &str = "access-control-request-private-network";
const ACCESS_CONTROL_ALLOW_PRIVATE_NETWORK: &str = "access-control-allow-private-network";

async fn preflight(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if !host_is_local(&headers) || !origin_allowed(&headers, &state.origins) {
        return refused(
            StatusCode::FORBIDDEN,
            "this page is not allowed to use the signer",
        );
    }
    let origin = headers
        .get(header::ORIGIN)
        .cloned()
        .unwrap_or_else(|| HeaderValue::from_static(""));
    let mut response = cors(StatusCode::NO_CONTENT, origin, axum::body::Body::empty());
    if asks_private_network(&headers) {
        response.headers_mut().insert(
            ACCESS_CONTROL_ALLOW_PRIVATE_NETWORK,
            HeaderValue::from_static("true"),
        );
    }
    response
}

fn asks_private_network(headers: &HeaderMap) -> bool {
    headers
        .get(ACCESS_CONTROL_REQUEST_PRIVATE_NETWORK)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("true"))
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
}

async fn pair(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<PairBody>,
) -> Response {
    if let Some(response) = gate(&headers, &state.origins) {
        return response;
    }
    let origin = origin_value(&headers);
    match state.session.pair(body.code.trim()) {
        Ok(token) => json_cors(StatusCode::OK, origin, json!({ "token": token })),
        Err(message) => refused(StatusCode::FORBIDDEN, message),
    }
}

async fn certificate(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(response) = gate(&headers, &state.origins) {
        return response;
    }
    let origin = origin_value(&headers);
    let Some(token) = bearer(&headers) else {
        return refused(StatusCode::FORBIDDEN, "this session is not paired");
    };
    if !state.session.token_matches(token) {
        return refused(StatusCode::FORBIDDEN, "this session is not paired");
    }
    let card = Arc::clone(&state.card);
    match tokio::task::spawn_blocking(move || card.certificate()).await {
        Ok(Ok(bytes)) => json_cors(
            StatusCode::OK,
            origin,
            json!({ "certificate": hex::encode(bytes) }),
        ),
        Ok(Err(_)) | Err(_) => refused(
            StatusCode::BAD_GATEWAY,
            "the card did not give its certificate",
        ),
    }
}

#[derive(Deserialize)]
struct SignBody {
    document_name: String,
    digest: String,
}

async fn sign(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SignBody>,
) -> Response {
    if let Some(response) = gate(&headers, &state.origins) {
        return response;
    }
    let origin = origin_value(&headers);
    let Some(token) = bearer(&headers) else {
        return refused(StatusCode::FORBIDDEN, "this session is not paired");
    };
    if !state.session.token_matches(token) {
        return refused(StatusCode::FORBIDDEN, "this session is not paired");
    }
    let name = body.document_name.trim().to_string();
    if name.is_empty() {
        return refused(StatusCode::BAD_REQUEST, "the document has no name");
    }
    let digest = match Digest::from_hex(&body.digest) {
        Ok(digest) => digest,
        Err(Error::Refused(message)) => return refused(StatusCode::BAD_REQUEST, message),
        Err(_) => return refused(StatusCode::BAD_REQUEST, "the digest is not SHA-256"),
    };
    let confirm = Arc::clone(&state.confirm);
    let shown = name.clone();
    let yes = tokio::task::spawn_blocking(move || confirm.confirm(&shown))
        .await
        .unwrap_or(false);
    if !yes {
        return refused(StatusCode::FORBIDDEN, "the person did not confirm");
    }
    let card = Arc::clone(&state.card);
    match tokio::task::spawn_blocking(move || card.sign_digest(&digest)).await {
        Ok(Ok(signature)) => json_cors(
            StatusCode::OK,
            origin,
            json!({ "signature": hex::encode(signature) }),
        ),
        Ok(Err(_)) | Err(_) => refused(StatusCode::BAD_GATEWAY, "the card did not sign"),
    }
}

fn gate(headers: &HeaderMap, origins: &[String]) -> Option<Response> {
    if !host_is_local(headers) {
        return Some(refused(
            StatusCode::FORBIDDEN,
            "the helper answers on localhost only",
        ));
    }
    if !origin_allowed(headers, origins) {
        return Some(refused(
            StatusCode::FORBIDDEN,
            "this page is not allowed to use the signer",
        ));
    }
    None
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
}

fn origin_value(headers: &HeaderMap) -> HeaderValue {
    headers
        .get(header::ORIGIN)
        .cloned()
        .unwrap_or_else(|| HeaderValue::from_static(""))
}

fn refused(status: StatusCode, message: &'static str) -> Response {
    let mut response = (status, Json(json!({ "error": message }))).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn json_cors(status: StatusCode, origin: HeaderValue, body: Value) -> Response {
    let mut response = Json(body).into_response();
    *response.status_mut() = status;
    attach_cors(response.headers_mut(), origin);
    response
}

fn cors(status: StatusCode, origin: HeaderValue, body: axum::body::Body) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    attach_cors(response.headers_mut(), origin);
    response
}

fn attach_cors(headers: &mut HeaderMap, origin: HeaderValue) {
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("content-type, authorization"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

#[cfg(test)]
#[path = "../../../http_settings.rs"]
mod http_settings;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confirm::{Recording, Refuse};
    use crate::pkcs11::FakeCard;

    const ORIGIN: &str = "https://xl.example.test";
    const DIGEST: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    async fn running(confirm: Arc<dyn Confirm>, card: Arc<dyn Card>) -> Started {
        Helper::new(vec![ORIGIN.into()], confirm, card)
            .start()
            .await
            .expect("listen")
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .no_gzip()
            .build()
            .expect("a client")
    }

    async fn get_json(url: String, extra: &[(&str, String)]) -> (StatusCode, Value) {
        let mut request = client().get(url);
        for (name, value) in extra {
            request = request.header(*name, value);
        }
        let response = request.send().await.expect("get");
        let status = response.status();
        let text = response.text().await.expect("text");
        let body = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
        (status, body)
    }

    async fn post_json(url: String, extra: &[(&str, String)], body: Value) -> (StatusCode, Value) {
        let payload = body.to_string();
        let mut request = client()
            .post(url)
            .header(header::CONTENT_TYPE, "application/json")
            .body(payload);
        for (name, value) in extra {
            request = request.header(*name, value);
        }
        let response = request.send().await.expect("post");
        let status = response.status();
        let text = response.text().await.expect("text");
        let body = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
        (status, body)
    }

    fn local_headers(addr: SocketAddr, origin: &str) -> Vec<(&'static str, String)> {
        vec![
            ("origin", origin.into()),
            ("host", format!("127.0.0.1:{}", addr.port())),
        ]
    }

    async fn pair_ok(addr: SocketAddr, session: &Session) -> String {
        let code = session.code().expect("a code");
        let (status, body) = post_json(
            format!("http://{addr}/pair"),
            &local_headers(addr, ORIGIN),
            json!({ "code": code }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        body["token"].as_str().expect("token").to_string()
    }

    #[tokio::test]
    async fn binds_127_0_0_1_only() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        assert_eq!(started.addr.ip(), Ipv4Addr::LOCALHOST);
        let body = client()
            .get(format!("http://{}/health", started.addr))
            .send()
            .await
            .expect("health")
            .text()
            .await
            .expect("text");
        assert_eq!(body, "ok");
    }

    async fn preflight_headers(
        addr: SocketAddr,
        extra: &[(&str, String)],
    ) -> (StatusCode, HeaderMap) {
        let mut request = client().request(reqwest::Method::OPTIONS, format!("http://{addr}/pair"));
        for (name, value) in extra {
            request = request.header(*name, value);
        }
        let response = request.send().await.expect("options");
        (response.status(), response.headers().clone())
    }

    fn allow_private_network(headers: &HeaderMap) -> Option<&str> {
        headers
            .get(ACCESS_CONTROL_ALLOW_PRIVATE_NETWORK)
            .and_then(|value| value.to_str().ok())
    }

    #[tokio::test]
    async fn an_allowed_private_network_preflight_is_granted() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let mut headers = local_headers(started.addr, ORIGIN);
        headers.push((ACCESS_CONTROL_REQUEST_PRIVATE_NETWORK, "true".into()));
        let (status, response) = preflight_headers(started.addr, &headers).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(allow_private_network(&response), Some("true"));
    }

    #[tokio::test]
    async fn a_preflight_without_the_private_network_ask_is_not_granted() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let (status, response) =
            preflight_headers(started.addr, &local_headers(started.addr, ORIGIN)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(allow_private_network(&response), None);
    }

    #[tokio::test]
    async fn a_private_network_preflight_from_another_origin_is_not_granted() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let mut headers = local_headers(started.addr, "https://evil.example");
        headers.push((ACCESS_CONTROL_REQUEST_PRIVATE_NETWORK, "true".into()));
        let (status, response) = preflight_headers(started.addr, &headers).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(allow_private_network(&response), None);
    }

    #[tokio::test]
    async fn a_post_does_not_grant_private_network() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let mut headers = local_headers(started.addr, ORIGIN);
        headers.push((ACCESS_CONTROL_REQUEST_PRIVATE_NETWORK, "true".into()));
        let payload = json!({ "code": "00" }).to_string();
        let mut request = client()
            .post(format!("http://{}/pair", started.addr))
            .header(header::CONTENT_TYPE, "application/json")
            .body(payload);
        for (name, value) in &headers {
            request = request.header(*name, value);
        }
        let response = request.send().await.expect("post");
        assert_eq!(allow_private_network(response.headers()), None);
    }

    #[tokio::test]
    async fn a_request_from_another_origin_is_refused() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let (status, body) = post_json(
            format!("http://{}/pair", started.addr),
            &local_headers(started.addr, "https://evil.example"),
            json!({ "code": "00" }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            body["error"].as_str(),
            Some("this page is not allowed to use the signer")
        );
    }

    #[tokio::test]
    async fn a_request_with_no_origin_is_refused() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let (status, _) = post_json(
            format!("http://{}/pair", started.addr),
            &[("host", format!("127.0.0.1:{}", started.addr.port()))],
            json!({ "code": "00" }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn a_foreign_host_is_refused() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        // reqwest would overwrite Host from the URL; a raw request keeps it.
        let raw = tokio::task::spawn_blocking(move || {
            use std::io::{Read, Write};
            let mut stream =
                std::net::TcpStream::connect(started.addr).expect("connect");
            let body = r#"{"code":"00"}"#;
            let req = format!(
                "POST /pair HTTP/1.1\r\nHost: example.com\r\nOrigin: {ORIGIN}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(req.as_bytes()).expect("write");
            let mut out = String::new();
            stream.read_to_string(&mut out).expect("read");
            out
        })
        .await
        .expect("join");
        assert!(raw.contains("403"), "{raw}");
        assert!(
            raw.contains("the helper answers on localhost only"),
            "{raw}"
        );
    }

    #[tokio::test]
    async fn pairing_then_confirm_then_digest() {
        let recording = Recording::new(true);
        let card = Arc::new(FakeCard::new());
        let started = running(Arc::new(recording.clone()), Arc::clone(&card) as _).await;
        let token = pair_ok(started.addr, &started.session).await;
        let mut headers = local_headers(started.addr, ORIGIN);
        headers.push(("authorization", format!("Bearer {token}")));
        let (status, body) = post_json(
            format!("http://{}/sign", started.addr),
            &headers,
            json!({
                "document_name": "Report R-0001",
                "digest": DIGEST,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let signature = body["signature"].as_str().expect("signature");
        assert!(signature.starts_with(&hex::encode(b"fake-sig:")));
        assert_eq!(recording.seen(), ["Report R-0001"]);
        assert_eq!(
            card.signed(),
            vec![Digest::from_hex(DIGEST).expect("digest").0]
        );
        assert!(body.get("private_key").is_none());
        assert!(body.get("pin").is_none());
    }

    #[tokio::test]
    async fn a_paired_page_reads_the_certificate_and_an_unpaired_get_does_not() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let (status, _) = get_json(
            format!("http://{}/certificate", started.addr),
            &local_headers(started.addr, ORIGIN),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let token = pair_ok(started.addr, &started.session).await;
        let mut headers = local_headers(started.addr, ORIGIN);
        headers.push(("authorization", format!("Bearer {token}")));
        let (status, body) =
            get_json(format!("http://{}/certificate", started.addr), &headers).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            body["certificate"].as_str(),
            Some(hex::encode(b"fake-certificate").as_str())
        );
        assert!(body.get("private_key").is_none());
        assert!(body.get("pin").is_none());
    }

    #[tokio::test]
    async fn a_refusal_on_the_window_does_not_sign() {
        let recording = Recording::new(false);
        let card = Arc::new(FakeCard::new());
        let started = running(Arc::new(recording.clone()), Arc::clone(&card) as _).await;
        let token = pair_ok(started.addr, &started.session).await;
        let mut headers = local_headers(started.addr, ORIGIN);
        headers.push(("authorization", format!("Bearer {token}")));
        let (status, body) = post_json(
            format!("http://{}/sign", started.addr),
            &headers,
            json!({
                "document_name": "Certificate C-0001",
                "digest": DIGEST,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"].as_str(), Some("the person did not confirm"));
        assert_eq!(recording.seen(), ["Certificate C-0001"]);
        assert!(card.signed().is_empty());
    }

    #[tokio::test]
    async fn sign_without_pairing_is_refused() {
        let card = Arc::new(FakeCard::new());
        let started = running(Arc::new(crate::Always), Arc::clone(&card) as _).await;
        let (status, _) = post_json(
            format!("http://{}/sign", started.addr),
            &local_headers(started.addr, ORIGIN),
            json!({
                "document_name": "Report R-0001",
                "digest": DIGEST,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(card.signed().is_empty());
    }

    #[tokio::test]
    async fn a_wrong_pairing_code_is_refused() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let (status, _) = post_json(
            format!("http://{}/pair", started.addr),
            &local_headers(started.addr, ORIGIN),
            json!({ "code": "deadbeef" }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(started.session.code().is_some());
    }

    #[tokio::test]
    async fn five_wrong_codes_replace_the_code() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let first = started.session.code().expect("a code");
        for _ in 0..4 {
            let (status, body) = post_json(
                format!("http://{}/pair", started.addr),
                &local_headers(started.addr, ORIGIN),
                json!({ "code": "deadbeef" }),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN);
            assert_eq!(body["error"].as_str(), Some("the pairing code is wrong"));
        }
        let (status, body) = post_json(
            format!("http://{}/pair", started.addr),
            &local_headers(started.addr, ORIGIN),
            json!({ "code": "deadbeef" }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            body["error"].as_str(),
            Some(crate::session::CODE_REPLACED_PAGE)
        );
        let second = started.session.code().expect("a new code");
        assert_ne!(second, first);
        assert_eq!(
            started.session.notice(),
            Some(crate::session::CODE_REPLACED)
        );
    }

    #[tokio::test]
    async fn pairing_cannot_be_spent_twice() {
        let started = running(Arc::new(crate::Always), Arc::new(FakeCard::new())).await;
        let _ = pair_ok(started.addr, &started.session).await;
        let (status, body) = post_json(
            format!("http://{}/pair", started.addr),
            &local_headers(started.addr, ORIGIN),
            json!({ "code": "anything" }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            body["error"].as_str(),
            Some("this session is already paired")
        );
    }

    #[tokio::test]
    async fn refuse_does_not_reach_the_card() {
        let card = Arc::new(FakeCard::new());
        let started = running(Arc::new(Refuse), Arc::clone(&card) as _).await;
        let token = pair_ok(started.addr, &started.session).await;
        let mut headers = local_headers(started.addr, ORIGIN);
        headers.push(("authorization", format!("Bearer {token}")));
        let _ = post_json(
            format!("http://{}/sign", started.addr),
            &headers,
            json!({
                "document_name": "Report R-0001",
                "digest": DIGEST,
            }),
        )
        .await;
        assert!(card.signed().is_empty());
    }

    #[tokio::test]
    async fn http_settings_are_explicit() {
        super::http_settings::check(async |url| {
            let _ = client().get(url).send().await;
        })
        .await;
    }
}
