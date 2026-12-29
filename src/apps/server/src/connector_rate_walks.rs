//! A connector held to its burst at `/mcp` (spec 211 §7): the eleventh call in
//! a second is refused 429 with `Retry-After` before anything is read, each
//! token has its own bucket, the per-lending hourly rate still holds behind
//! it, and the buckets stay bounded however many bearers are presented.
//!
//! Every walk here moves the limit's clock by hand: none sleeps, and none
//! depends on how long a call took on a loaded machine.
#![cfg(test)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{HeaderMap, Request};
use serde_json::{Value, json};
use tower::ServiceExt;
use xlarge_platform::identity::Role;

use crate::connector_burst::{Burst, Clock, MOST_TOKENS, PER_SECOND, TOO_MANY_CALLS};
use crate::walk_helpers::{Fixture, ready_with_modules};

const HOST: &str = "acme.localhost:3001";
const ORIGIN: &str = "http://acme.localhost:3001";
const CLAUDE: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "a-verifier-long-enough-to-be-one-of-forty-three-characters";

/// A clock that stands still until a walk moves it.
#[derive(Clone)]
struct Hand {
    start: Instant,
    millis: Arc<AtomicU64>,
}

impl Hand {
    fn new() -> Self {
        Self {
            start: Instant::now(),
            millis: Arc::new(AtomicU64::new(0)),
        }
    }

    fn clock(&self) -> Clock {
        let hand = self.clone();
        Clock::of(move || hand.start + Duration::from_millis(hand.millis.load(Ordering::SeqCst)))
    }

    fn moves(&self, by: Duration) {
        let millis = u64::try_from(by.as_millis()).expect("a short move");
        self.millis.fetch_add(millis, Ordering::SeqCst);
    }
}

// The only module action these rate checks call is partners.list.
async fn ready() -> Fixture {
    ready_with_modules(None, Some(&["partners".into()])).await
}

/// The connector's routes over the fixture's database, held to this burst.
/// The fixture's own router serves the sign-in and the person's actions.
fn door(fixture: &Fixture, burst: &Burst) -> axum::Router {
    crate::connector::router_with(
        xlarge_door::http::Api {
            db: fixture.db.clone(),
            files: fixture.files.clone(),
            registry: crate::modules::registry().expect("a registry"),
            served: crate::workspaces::Served::One(fixture.tenant.clone()),
            turns: crate::workspaces::Turns::default(),
            client_header: None,
            limits: xlarge_door::Limits::testing(),
        },
        burst.clone(),
    )
}

fn offered() {
    xlarge_platform::connector::configure(xlarge_platform::connector::Server {
        open: true,
        domain: None,
        port: 3001,
        hosted: false,
    });
}

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

async fn raw(router: &axum::Router, request: Request<Body>) -> (u16, HeaderMap, Value) {
    let response = router.clone().oneshot(request).await.expect("a response");
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("a body");
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

fn urlencode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The owner opens the workspace to connectors.
async fn open_it(fixture: &Fixture) -> String {
    let owner = fixture.owner().await;
    let (status, shown) = call(
        fixture,
        &owner,
        "agents.set_connector",
        json!({ "open": true, "version": 0 }),
    )
    .await;
    assert_eq!(status, 200, "{shown}");
    owner
}

/// A connector of this person's, as `connector_walks` makes one: the program
/// registers, the person agrees, the code is traded. Its id and access token.
async fn connect(fixture: &Fixture, person: &str) -> (String, String) {
    let router = fixture.router();
    let (status, _, client) = raw(
        &router,
        Request::builder()
            .method("POST")
            .uri("/oauth/register")
            .header("host", HOST)
            .header("content-type", "application/json")
            .body(Body::from(
                json!({ "client_name": "Claude", "redirect_uris": [CLAUDE],
                        "token_endpoint_auth_method": "none" })
                .to_string(),
            ))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 201, "{client}");
    let client = client["client_id"].as_str().expect("an id").to_string();
    let query = format!(
        "response_type=code&client_id={client}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state=xyz&resource={}",
        urlencode(CLAUDE),
        xlarge_platform::connector::challenge_of(VERIFIER),
        urlencode(&format!("{ORIGIN}/mcp")),
    );
    let (status, headers, _) = raw(
        &router,
        Request::builder()
            .uri(format!("/oauth/authorize?{query}"))
            .header("host", HOST)
            .body(Body::empty())
            .expect("a request"),
    )
    .await;
    assert!((300..400).contains(&status), "{status}");
    let asked = headers["location"]
        .to_str()
        .expect("an address")
        .strip_prefix("/#connect=")
        .expect("sent to the consent screen")
        .to_string();
    let (status, agreed) = call(fixture, person, "agents.connect", json!({ "id": asked })).await;
    assert_eq!(status, 200, "{agreed}");
    let link = agreed["secretLink"].as_str().expect("where to go next");
    let code = link
        .split_once('?')
        .and_then(|(_, query)| query.split('&').find_map(|pair| pair.strip_prefix("code=")))
        .expect("a code")
        .to_string();
    let (status, _, tokens) = raw(
        &router,
        Request::builder()
            .method("POST")
            .uri("/oauth/token")
            .header("host", HOST)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!(
                "grant_type=authorization_code&code={code}&redirect_uri={}&client_id={client}&code_verifier={VERIFIER}&resource={}",
                urlencode(CLAUDE),
                urlencode(&format!("{ORIGIN}/mcp"))
            )))
            .expect("a request"),
    )
    .await;
    assert_eq!(status, 200, "{tokens}");
    (
        agreed["connector"]["id"]
            .as_str()
            .expect("a connector")
            .to_string(),
        tokens["access_token"]
            .as_str()
            .expect("an access token")
            .to_string(),
    )
}

/// One MCP request in the newer revision's shape, with its mirrored headers.
async fn speak(
    router: &axum::Router,
    token: &str,
    method: &str,
    params: Value,
) -> (u16, HeaderMap, Value) {
    let mut params = params;
    params["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28" });
    let mut request = Request::builder()
        .method("POST")
        .uri("/mcp")
        .header("host", HOST)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", method)
        .header("authorization", format!("Bearer {token}"));
    if let Some(name) = params.get("name").and_then(Value::as_str) {
        request = request.header("mcp-name", name);
    }
    let body = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params });
    raw(
        router,
        request
            .body(Body::from(body.to_string()))
            .expect("a request"),
    )
    .await
}

async fn list(router: &axum::Router, token: &str) -> (u16, HeaderMap, Value) {
    speak(router, token, "tools/list", json!({})).await
}

/// The refusal's shape: 429, a `Retry-After` of at least one whole second,
/// and the JSON-RPC error carrying the door's `too_many` body.
fn assert_burst_refused(status: u16, headers: &HeaderMap, body: &Value) {
    assert_eq!(status, 429, "{body}");
    let wait: u64 = headers
        .get("retry-after")
        .expect("a Retry-After")
        .to_str()
        .expect("text")
        .parse()
        .expect("whole seconds");
    assert!(wait >= 1, "never zero: {wait}");
    assert_eq!(body["jsonrpc"], "2.0", "{body}");
    assert_eq!(body["error"]["code"], TOO_MANY_CALLS, "{body}");
    assert_eq!(
        body["error"]["data"]["code"], "connector.too_many_calls",
        "{body}"
    );
}

/// **The eleventh call inside one second is refused** with 429 and a
/// `Retry-After`, and once the clock has moved on the next is answered.
#[tokio::test]
async fn the_eleventh_call_in_one_second_gets_429_and_the_next_second_is_answered() {
    offered();
    let fixture = ready().await;
    let owner = open_it(&fixture).await;
    let (_, access) = connect(&fixture, &owner).await;
    let hand = Hand::new();
    let burst = Burst::new(PER_SECOND, MOST_TOKENS, hand.clock());
    let door = door(&fixture, &burst);
    for n in 1..=PER_SECOND {
        let (status, _, body) = list(&door, &access).await;
        assert_eq!(status, 200, "call {n}: {body}");
    }
    let (status, headers, body) = list(&door, &access).await;
    assert_burst_refused(status, &headers, &body);
    // Within the same second, still refused: a refusal spends nothing back.
    hand.moves(Duration::from_millis(50));
    let (status, headers, body) = list(&door, &access).await;
    assert_burst_refused(status, &headers, &body);
    hand.moves(Duration::from_secs(1));
    let (status, _, body) = list(&door, &access).await;
    assert_eq!(status, 200, "the next second: {body}");
    assert!(body["result"]["tools"].is_array(), "{body}");
}

/// **The 429 comes before the bearer is looked up.** A disconnected
/// connector's token is answered 401 by the lookup; its eleventh call in a
/// second is answered 429, which only a check before the lookup can say.
#[tokio::test]
async fn past_its_burst_a_disconnected_token_gets_429_not_the_lookups_401() {
    offered();
    let fixture = ready().await;
    open_it(&fixture).await;
    let staff = fixture.joins(Role::Staff).await;
    let (connector, access) = connect(&fixture, &staff).await;
    let (status, ended) = call(
        &fixture,
        &staff,
        "agents.disconnect",
        json!({ "id": connector }),
    )
    .await;
    assert_eq!(status, 200, "{ended}");
    let hand = Hand::new();
    let burst = Burst::new(PER_SECOND, MOST_TOKENS, hand.clock());
    let door = door(&fixture, &burst);
    for n in 1..=PER_SECOND {
        let (status, _, body) = list(&door, &access).await;
        assert_eq!(status, 401, "call {n}, refused by the lookup: {body}");
    }
    let (status, headers, body) = list(&door, &access).await;
    assert_burst_refused(status, &headers, &body);
    assert!(
        headers.get("www-authenticate").is_none(),
        "not the lookup's sign-in answer"
    );
}

/// **Two connectors do not share a bucket**: one spent to its burst leaves
/// the other's calls answered in the same instant.
#[tokio::test]
async fn two_connectors_do_not_share_a_bucket() {
    offered();
    let fixture = ready().await;
    let owner = open_it(&fixture).await;
    let staff = fixture.joins(Role::Staff).await;
    let (_, first) = connect(&fixture, &owner).await;
    let (_, second) = connect(&fixture, &staff).await;
    let hand = Hand::new();
    let burst = Burst::new(PER_SECOND, MOST_TOKENS, hand.clock());
    let door = door(&fixture, &burst);
    for _ in 0..PER_SECOND {
        let (status, _, body) = list(&door, &first).await;
        assert_eq!(status, 200, "{body}");
    }
    let (status, headers, body) = list(&door, &first).await;
    assert_burst_refused(status, &headers, &body);
    for n in 1..=PER_SECOND {
        let (status, _, body) = list(&door, &second).await;
        assert_eq!(status, 200, "the other connector's call {n}: {body}");
    }
}

/// **The per-lending hourly rate still holds behind the burst**: a lending
/// turned down to two calls an hour refuses the third with `agent.over_rate`,
/// a call the burst let through.
#[tokio::test]
async fn the_lendings_hourly_rate_still_refuses_when_the_burst_allows_the_call() {
    offered();
    let fixture = ready().await;
    let owner = open_it(&fixture).await;
    let (connector, access) = connect(&fixture, &owner).await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    handle
        .conn()
        .query("UPDATE lending SET rate = 2 WHERE taken_back_at IS NONE")
        .await
        .and_then(|response| response.check())
        .expect("the rate turned down");
    let hand = Hand::new();
    let burst = Burst::new(PER_SECOND, MOST_TOKENS, hand.clock());
    let door = door(&fixture, &burst);
    let read = || {
        speak(
            &door,
            &access,
            "tools/call",
            json!({ "name": "partners_list", "arguments": {} }),
        )
    };
    for n in 1..=2 {
        let (status, _, body) = read().await;
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["result"]["isError"], false, "call {n}: {body}");
    }
    // A second later, so the burst is plainly not what refuses.
    hand.moves(Duration::from_secs(1));
    let (status, _, body) = read().await;
    assert_eq!(status, 200, "the burst let it through: {body}");
    assert_eq!(body["result"]["isError"], true, "{body}");
    assert_eq!(
        body["result"]["structuredContent"]["code"], "agent.over_rate",
        "the lending's own rate, connector {connector}: {body}"
    );
}

/// **The buckets stay under their bound** while a caller presents bearer
/// after bearer, and a connector still calling is answered throughout.
#[tokio::test]
async fn the_buckets_stay_under_their_bound_when_many_bearers_are_presented() {
    offered();
    let fixture = ready().await;
    let owner = open_it(&fixture).await;
    let (_, access) = connect(&fixture, &owner).await;
    let hand = Hand::new();
    let most = 16;
    let burst = Burst::new(PER_SECOND, most, hand.clock());
    let door = door(&fixture, &burst);
    for n in 0..(most * 6) {
        let (status, _, body) = list(&door, &format!("garbage-bearer-{n}")).await;
        assert_eq!(status, 401, "a bearer nobody holds: {body}");
        assert!(
            burst.held() <= most,
            "{} buckets after {n} bearers",
            burst.held()
        );
        if n % 8 == 0 {
            hand.moves(Duration::from_millis(100));
            let (status, _, body) = list(&door, &access).await;
            assert_eq!(status, 200, "the real connector, after {n}: {body}");
        }
    }
    assert_eq!(burst.held(), most, "full, and no further");
}
