//! A flood from one caller, and a request that may not run forever (spec
//! 169, from the company's spec).
//!
//! One address may make 300 ordinary requests a minute and 30 costly ones,
//! and a signed-in caller is counted by its session instead: a team behind
//! one office address would otherwise use up the address's allowance
//! together, and one account could hide in it. A session counts on its own
//! only once the door has opened it from its token and answered with a
//! success; before that a bearer token is any string, and is counted by its
//! address. A success alone is not enough: a route anybody may read answers a
//! made-up token with one too. Both allowances carry a
//! burst of twice the minute, so a person opening a screen with several lists
//! does not meet the limit at the first click. Past either, the answer is
//! `door.too_many_requests` with a `Retry-After` in seconds, and one log line
//! carrying the address hashed and never its account.
//!
//! The counts are in memory and bounded: an entry idle for two minutes has
//! refilled anyway and is swept, and above ten thousand callers the oldest
//! goes, so a flood of addresses cannot make the count itself the thing that
//! runs the process out of memory.
//!
//! An ordinary request and an export have 30 seconds. The live streams are the
//! named exceptions and are not cut: the bell and a followed record stay open
//! for as long as their tab does. An export of up to fifty thousand rows is
//! answered within its limit too, or told it took too long.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderValue, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::Mutex;
use tokio::time::Instant;
use xlarge_platform::error::AppError;

use crate::Limits;
use crate::http::{ApiError, ClientHeader};

/// Above this many callers counted at once, the oldest entry is forgotten.
const MOST_CALLERS: usize = 10_000;
/// An entry idle this long has refilled whatever it asked for, so it can go.
const IDLE: Duration = Duration::from_secs(120);
/// How long a session answered with a success stays counted on its own
/// without another success.
const PROVEN: Duration = Duration::from_secs(30 * 60);
/// How often old entries are swept while traffic keeps coming.
const SWEEP: Duration = Duration::from_secs(60);
/// An action's body is read only to find its name; a body larger than this
/// is refused before the guard looks at it.
const MOST_ACTION_BYTES: usize = 2 << 20;

/// The list reads that page a whole table instead of a page of it, and the
/// reports that read every row behind a figure, and the help question and
/// assistant turn that read the workspace's name index: each one's cost grows
/// with every row the workspace keeps. A record's own read, and a list that
/// pages by cursor, is ordinary.
const COSTLY_ACTIONS: &[&str] = &[
    // A help question and an assistant turn read the workspace's name index,
    // every row of every table: their cost grows with what the workspace keeps.
    "agents.ask",
    "help.ask",
    "shell.search",
    "shell.ask",
    "series.list",
    "branding.words",
    "reports.schedules",
    "invoice.withholding_codes",
    "standards.transitions",
    "qc.materials",
    "qc.trends",
    "qc.validations",
    "readiness.board",
    "readiness.files",
    "stock.value",
    "stock.value_total",
    "stock.overview",
    "stock.levels",
    "accounting.trial_balance",
    "accounting.statutory_trial_balance",
    "accounting.consolidated_trial_balance",
    "accounting.balance_sheet",
    "accounting.income_statement",
    "accounting.partner_statement",
    "accounting.partner_balance",
    "accounting.receivables",
    "accounting.payables",
];

/// What one caller has left of each bucket.
struct Buckets {
    ordinary: Tokens,
    costly: Tokens,
    seen: Instant,
}

impl Buckets {
    fn new(ordinary: u32, costly: u32, burst: u32, now: Instant) -> Self {
        Self {
            ordinary: Tokens::full(ordinary, burst, now),
            costly: Tokens::full(costly, burst, now),
            seen: now,
        }
    }
}

/// A token bucket: `per_minute` tokens come back each minute, up to `burst`
/// times the minute in hand. Held in millionths of a token so the arithmetic
/// stays whole: a count is not money, but it is a number, and this repository
/// does not keep a quantity in a float.
struct Tokens {
    left: u128,
    at: Instant,
}

/// One token, in the units `Tokens::left` counts.
const TOKEN: u128 = 1_000_000;

impl Tokens {
    fn full(per_minute: u32, burst: u32, now: Instant) -> Self {
        Self {
            left: u128::from(per_minute) * u128::from(burst) * TOKEN,
            at: now,
        }
    }

    /// Take one, or say how many seconds until there is one.
    fn take(&mut self, per_minute: u32, burst: u32, now: Instant) -> Option<u64> {
        let per_minute = u128::from(per_minute);
        let rate = per_minute * TOKEN;
        let capacity = rate * u128::from(burst);
        let elapsed = now.saturating_duration_since(self.at).as_nanos();
        self.left = (self.left + elapsed * rate / 60_000_000_000).min(capacity);
        self.at = now;
        if self.left >= TOKEN {
            self.left -= TOKEN;
            None
        } else {
            // Seconds to the next whole token: the rate is tokens a minute,
            // so the missing millionths times sixty and one more turn of the
            // division is the wait, rounded up.
            let missing = TOKEN - self.left;
            let seconds = (missing * 60).div_ceil(rate);
            Some(u64::try_from(seconds).unwrap_or(u64::MAX).max(1))
        }
    }
}

/// The counts, shared by every request one router answers.
struct Counts {
    buckets: HashMap<String, Buckets>,
    /// Sessions the door opened and answered with a success, by digest. Only these
    /// are counted apart from their address: a token nobody checked is any
    /// string, and a fresh one per request would otherwise be a fresh bucket.
    proven: HashMap<String, Instant>,
    swept: Instant,
}

/// The door's guard: one per process, given the address's header when the
/// door is behind its proxy, and the numbers a test build turns down.
#[derive(Clone)]
pub struct Guard {
    header: Option<ClientHeader>,
    ordinary: u32,
    costly: u32,
    burst: u32,
    timeout: Duration,
    counts: Arc<Mutex<Counts>>,
}

impl Guard {
    pub fn new(header: Option<ClientHeader>, limits: &Limits) -> Self {
        Self {
            header,
            ordinary: limits.ordinary_per_minute.max(1),
            costly: limits.costly_per_minute.max(1),
            burst: limits.burst.max(1),
            timeout: limits.timeout,
            counts: Arc::new(Mutex::new(Counts {
                buckets: HashMap::new(),
                proven: HashMap::new(),
                swept: Instant::now(),
            })),
        }
    }

    /// Whether this session has been answered with a success before.
    async fn is_proven(&self, session: &str) -> bool {
        self.counts.lock().await.proven.contains_key(session)
    }

    /// A session the door answered with a success is counted on its own
    /// from its next request. Bounded as the buckets are.
    async fn prove(&self, session: String, now: Instant) {
        let mut counts = self.counts.lock().await;
        if !counts.proven.contains_key(&session)
            && counts.proven.len() >= MOST_CALLERS
            && let Some(oldest) = counts
                .proven
                .iter()
                .min_by_key(|(_, seen)| **seen)
                .map(|(session, _)| session.clone())
        {
            counts.proven.remove(&oldest);
        }
        counts.proven.insert(session, now);
    }

    /// Count this caller's request. `Some(seconds)` is the refusal.
    async fn over(&self, caller: String, costly: bool, now: Instant) -> Option<u64> {
        let mut counts = self.counts.lock().await;
        if now.saturating_duration_since(counts.swept) >= SWEEP {
            counts
                .buckets
                .retain(|_, buckets| now.saturating_duration_since(buckets.seen) < IDLE);
            counts
                .proven
                .retain(|_, seen| now.saturating_duration_since(*seen) < PROVEN);
            counts.swept = now;
        }
        if !counts.buckets.contains_key(&caller)
            && counts.buckets.len() >= MOST_CALLERS
            && let Some(oldest) = counts
                .buckets
                .iter()
                .min_by_key(|(_, buckets)| buckets.seen)
                .map(|(caller, _)| caller.clone())
        {
            counts.buckets.remove(&oldest);
        }
        let (ordinary, costly_per_minute, burst) = (self.ordinary, self.costly, self.burst);
        let buckets = counts
            .buckets
            .entry(caller)
            .or_insert_with(|| Buckets::new(ordinary, costly_per_minute, burst, now));
        buckets.seen = now;
        if costly {
            buckets.costly.take(costly_per_minute, burst, now)
        } else {
            buckets.ordinary.take(ordinary, burst, now)
        }
    }
}

tokio::task_local! {
    /// Whether the door opened a session from this request's bearer token.
    /// Set inside the guard's scope only; read once the answer is made.
    static SIGNED_IN: std::cell::Cell<bool>;
}

/// The door opened a session from this request's bearer token
/// (`http::context_of`): from its next request, the guard may count that
/// session on its own. A success alone proves nothing, because a route anybody
/// may read answers a made-up token with a success too. Outside the guard's
/// scope this does nothing.
pub fn signed_in() {
    let _ = SIGNED_IN.try_with(|signed| signed.set(true));
}

/// The one layer: the limit, then the time a request may take.
pub fn around(app: axum::Router, guard: Guard) -> axum::Router {
    app.layer(axum::middleware::from_fn_with_state(guard, check))
}

/// What the guard answers and times: the API and the XML-RPC door, less the
/// words of a page, the language registry and the API document. The client's own files never reach
/// here, and behind a proxy that writes no address every visitor of the
/// sign-in page is one caller, so a page's words must not be what runs out.
fn counted(path: &str) -> bool {
    (path.starts_with("/api/") || path.starts_with("/xmlrpc/"))
        && !path.starts_with("/api/v1/i18n/")
        && path != "/api/v1/languages"
        && path != "/api/v1/openapi.json"
}

/// A live stream is not cut at `Limits::timeout`: it is open for as long as
/// its tab is. An export is not a stream, and is given the same limit as any
/// other request.
fn has_no_time_limit(path: &str) -> bool {
    path == "/api/v1/events" || path == "/api/v1/follow"
}

/// Whether this request is one of the costly kind. An export and an upload
/// say so by their address; an action by its name, which is why its body is
/// read here and put back for the door.
async fn costly(request: Request) -> Option<(Request, bool)> {
    let path = request.uri().path();
    if path.starts_with("/api/v1/export/")
        || (path == "/api/v1/files" && request.method() == Method::POST)
        || (path == "/api/v1/media" && request.method() == Method::POST)
    {
        return Some((request, true));
    }
    if path != "/api/v1/action" || request.method() != Method::POST {
        return Some((request, false));
    }
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, MOST_ACTION_BYTES).await.ok()?;
    let costly = serde_json::from_slice::<xlarge_catalog::Incoming>(&bytes)
        .ok()
        .map(xlarge_catalog::ClientAction::from)
        .map(|asked| {
            let query = asked
                .context
                .get("query")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|query| !query.trim().is_empty());
            query
                || asked.name.ends_with(".search")
                || COSTLY_ACTIONS.contains(&asked.name.as_str())
        })
        .unwrap_or(false);
    Some((Request::from_parts(parts, Body::from(bytes)), costly))
}

/// The refusal: `door.too_many_requests` with a `Retry-After`, and one log
/// line with the address hashed and never an account.
fn refused(address: &str, costly: bool, wait: u64) -> Response {
    let refused = AppError::too_many("door.too_many_requests").with("seconds", wait);
    let hashed = xlarge_platform::identity::digest_of(address);
    tracing::warn!(
        caller = %hashed,
        costly,
        wait,
        "a caller was refused for asking too often"
    );
    let mut response = ApiError::from(refused).into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(wait));
    response
}

/// The guard around a public site. A site opens no session, so
/// every request is a stranger's, counted by the address the door trusts and
/// never by a token. Every request is ordinary: a restaurant's guests ordering
/// behind one address are held to the ordinary minute, not the costly one.
/// The paths in `uncounted` are the same file for every visitor and are not
/// counted, as a page's words are not at the door. Nothing is cut at the time
/// limit, which the site did not have before.
pub fn around_a_site(
    app: axum::Router,
    guard: Guard,
    uncounted: &'static [&'static str],
) -> axum::Router {
    app.layer(axum::middleware::from_fn_with_state(
        (guard, uncounted),
        check_a_site,
    ))
}

async fn check_a_site(
    State((guard, uncounted)): State<(Guard, &'static [&'static str])>,
    request: Request,
    next: Next,
) -> Response {
    if uncounted.contains(&request.uri().path()) {
        return next.run(request).await;
    }
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(at)| *at);
    let address = crate::http::caller(guard.header.as_ref(), request.headers(), peer).await;
    if let Some(wait) = guard
        .over(format!("address:{address}"), false, Instant::now())
        .await
    {
        return refused(&address, false, wait);
    }
    next.run(request).await
}

/// Every request: counted against its caller, refused when the bucket is
/// empty, and given its time limit unless it is a live stream.
pub async fn check(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    let path = request.uri().path().to_string();
    if !counted(&path) {
        return next.run(request).await;
    }
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(at)| *at);
    let address = crate::http::caller(guard.header.as_ref(), request.headers(), peer).await;
    let session = crate::http::bearer(request.headers()).map(xlarge_platform::identity::digest_of);
    // A signed-in caller is counted by its session's digest, never by its
    // token and never by the address its team shares, once the door has
    // answered that session with a success. Until then it is any string, so it
    // is counted by its address: a new token per request buys nothing.
    let caller = match &session {
        Some(session) if guard.is_proven(session).await => format!("session:{session}"),
        _ => format!("address:{address}"),
    };
    let Some((request, costly)) = costly(request).await else {
        return axum::http::StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    if let Some(wait) = guard.over(caller, costly, Instant::now()).await {
        return refused(&address, costly, wait);
    }
    let timeout = guard.timeout;
    let (response, signed_in) = SIGNED_IN
        .scope(std::cell::Cell::new(false), async move {
            let response = if has_no_time_limit(&path) {
                next.run(request).await
            } else {
                match tokio::time::timeout(timeout, next.run(request)).await {
                    Ok(response) => response,
                    Err(_) => ApiError::from(
                        AppError::took_too_long("door.timed_out")
                            .with("seconds", timeout.as_secs()),
                    )
                    .into_response(),
                }
            };
            (response, SIGNED_IN.with(std::cell::Cell::get))
        })
        .await;
    if let Some(session) = session
        && signed_in
        && response.status().is_success()
    {
        guard.prove(session, Instant::now()).await;
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use axum::http::{HeaderMap, HeaderName, Request, StatusCode};
    use axum::routing::get;
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    use crate::http::TrustedProxy;

    fn header() -> ClientHeader {
        ClientHeader {
            name: HeaderName::from_static("x-forwarded-for"),
            proxy: TrustedProxy::named("10.0.0.2"),
            port: None,
        }
    }

    /// The numbers a test about a count uses: the suite's own `testing()`
    /// leaves the counts off, because it asks hundreds of things from one
    /// address; a flood is four costly requests here, not sixty.
    fn limits() -> Limits {
        Limits {
            ordinary_per_minute: 20,
            costly_per_minute: 2,
            ..Limits::testing()
        }
    }

    /// The guard over a router that answers at once, with no database and no
    /// door: a flood can be counted without fifty thousand rows behind it.
    fn guarded_for_tests(limits: &Limits) -> axum::Router {
        around(
            axum::Router::new()
                .route("/api/v1/answered", get(|| async { "ok" }))
                // A route that opened a session from the token, as
                // `http::context_of` does.
                .route(
                    "/api/v1/signed-in",
                    get(|| async {
                        signed_in();
                        "yours"
                    }),
                )
                .route("/api/v1/export/{surface}", get(|| async { "rows" }))
                .route("/api/v1/action", axum::routing::post(|| async { "acted" })),
            Guard::new(Some(header()), limits),
        )
    }

    /// One request through the guard, from the proxy the door trusts, with the
    /// address it wrote.
    async fn ask(
        app: &axum::Router,
        path: &str,
        address: &str,
        token: Option<&str>,
    ) -> (StatusCode, HeaderMap, serde_json::Value) {
        let mut request = Request::builder()
            .uri(path)
            .header("x-forwarded-for", address);
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let proxy: std::net::SocketAddr = "10.0.0.2:5000".parse().expect("the proxy");
        let request = request
            .extension(ConnectInfo(proxy))
            .body(Body::empty())
            .expect("a request");
        let response = app.clone().oneshot(request).await.expect("an answer");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        (
            status,
            headers,
            serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
        )
    }

    #[tokio::test]
    async fn one_address_over_the_costly_limit_is_refused_while_another_is_served() {
        let app = guarded_for_tests(&limits());
        let limit = limits().costly_per_minute * limits().burst;
        for _ in 0..limit {
            let (status, _, said) =
                ask(&app, "/api/v1/export/businesses", "203.0.113.5", None).await;
            assert_eq!(status, 200, "{said}");
        }
        let (status, headers, said) =
            ask(&app, "/api/v1/export/businesses", "203.0.113.5", None).await;
        assert_eq!(status, 429, "{said}");
        assert_eq!(said["code"], "door.too_many_requests");
        let wait: u64 = headers
            .get("retry-after")
            .expect("a Retry-After")
            .to_str()
            .expect("seconds")
            .parse()
            .expect("seconds");
        assert!(wait >= 1, "{wait}");
        let (status, _, said) = ask(&app, "/api/v1/export/businesses", "198.51.100.9", None).await;
        assert_eq!(status, 200, "the other address: {said}");
    }

    #[tokio::test]
    async fn one_accounts_flood_does_not_take_the_address_its_team_shares() {
        let app = guarded_for_tests(&limits());
        let shared = "203.0.113.5";
        let limit = limits().costly_per_minute * limits().burst;
        // The first answer proves the session; it is the address's to count.
        let (status, _, said) = ask(&app, "/api/v1/signed-in", shared, Some("account-a")).await;
        assert_eq!(status, 200, "{said}");
        for _ in 0..limit {
            let (status, _, said) =
                ask(&app, "/api/v1/export/businesses", shared, Some("account-a")).await;
            assert_eq!(status, 200, "{said}");
        }
        let (status, _, said) =
            ask(&app, "/api/v1/export/businesses", shared, Some("account-a")).await;
        assert_eq!(status, 429, "{said}");
        let (status, _, said) =
            ask(&app, "/api/v1/export/businesses", shared, Some("account-b")).await;
        assert_eq!(status, 200, "the other account behind it: {said}");
        let (status, _, said) = ask(&app, "/api/v1/export/businesses", shared, None).await;
        assert_eq!(status, 200, "a stranger at the same address: {said}");
    }

    #[tokio::test]
    async fn a_new_token_per_request_is_counted_by_its_address() {
        let app = guarded_for_tests(&limits());
        let address = "203.0.113.77";
        let limit = limits().costly_per_minute * limits().burst;
        for n in 0..limit {
            let token = format!("made-up-{n}");
            let (status, _, said) =
                ask(&app, "/api/v1/export/businesses", address, Some(&token)).await;
            assert_eq!(status, 200, "{said}");
        }
        let (status, _, said) = ask(
            &app,
            "/api/v1/export/businesses",
            address,
            Some("made-up-again"),
        )
        .await;
        assert_eq!(status, 429, "a fresh token got a fresh allowance: {said}");

        let refusing = around(
            axum::Router::new().route(
                "/api/v1/export/{surface}",
                get(|| async { StatusCode::UNAUTHORIZED }),
            ),
            Guard::new(Some(header()), &limits()),
        );
        for _ in 0..limit {
            let _ = ask(
                &refusing,
                "/api/v1/export/businesses",
                address,
                Some("stolen"),
            )
            .await;
        }
        let (status, _, said) = ask(&refusing, "/api/v1/export/businesses", address, None).await;
        assert_eq!(status, 429, "a refused token was counted apart: {said}");
    }

    /// A route anybody may read answers a made-up token with a success too:
    /// only a session the door opened is counted on its own.
    #[tokio::test]
    async fn a_made_up_token_an_open_route_answered_is_still_counted_by_its_address() {
        let app = guarded_for_tests(&limits());
        let address = "203.0.113.88";
        let limit = limits().costly_per_minute * limits().burst;
        let (status, _, said) = ask(&app, "/api/v1/answered", address, Some("made-up")).await;
        assert_eq!(status, 200, "{said}");
        for _ in 0..limit {
            let (status, _, said) =
                ask(&app, "/api/v1/export/businesses", address, Some("made-up")).await;
            assert_eq!(status, 200, "{said}");
        }
        let (status, _, said) = ask(&app, "/api/v1/export/businesses", address, None).await;
        assert_eq!(
            status, 429,
            "a made-up token got an allowance of its own: {said}"
        );
    }

    struct Written(Arc<Mutex<Vec<u8>>>);

    impl Written {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().expect("the log")).into_owned()
        }
    }

    impl std::io::Write for Written {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("the log").extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Written {
        type Writer = Written;
        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl Clone for Written {
        fn clone(&self) -> Self {
            Self(Arc::clone(&self.0))
        }
    }

    impl Default for Written {
        fn default() -> Self {
            Self(Arc::new(Mutex::new(Vec::new())))
        }
    }

    /// Everything this test process logs from the first call on, down to the
    /// trace, every test's. Set for the whole process, as a per-thread
    /// subscriber misses what the tests on other threads registered first.
    fn the_log() -> &'static Written {
        static LOG: std::sync::OnceLock<Written> = std::sync::OnceLock::new();
        LOG.get_or_init(|| {
            let written = Written::default();
            tracing::subscriber::set_global_default(
                tracing_subscriber::fmt()
                    .with_writer(written.clone())
                    .with_ansi(false)
                    .with_env_filter(tracing_subscriber::EnvFilter::new("trace"))
                    .finish(),
            )
            .expect("no other subscriber in the tests");
            written
        })
    }

    #[tokio::test]
    async fn a_refusals_log_line_has_the_address_hashed_and_no_account() {
        let written = the_log();
        let before = written.text().len();
        let app = guarded_for_tests(&limits());
        let address = "192.0.2.44";
        let token = "the-account-token";
        let _ = ask(&app, "/api/v1/signed-in", address, Some(token)).await;
        for _ in 0..(limits().costly_per_minute * limits().burst) {
            let _ = ask(&app, "/api/v1/export/businesses", address, Some(token)).await;
        }
        let (status, _, _) = ask(&app, "/api/v1/export/businesses", address, Some(token)).await;
        assert_eq!(status, 429);
        let text = written.text();
        let refused = &text[before..];
        assert!(
            refused.contains("a caller was refused for asking too often"),
            "{refused}"
        );
        assert!(
            refused.contains(&xlarge_platform::identity::digest_of(address)),
            "{refused}"
        );
        assert!(!refused.contains(address), "a raw address: {refused}");
        assert!(!refused.contains(token), "an account: {refused}");
    }

    #[tokio::test]
    async fn a_request_past_the_time_limit_is_answered_rather_than_left_hanging() {
        let limits = Limits {
            timeout: Duration::from_millis(30),
            ..limits()
        };
        let guard = Guard::new(None, &limits);
        let app = around(
            axum::Router::new()
                .route(
                    "/api/v1/slow",
                    get(|| async {
                        std::future::pending::<()>().await;
                        "late"
                    }),
                )
                .route(
                    "/api/v1/export/slow",
                    get(|| async {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        "rows"
                    }),
                )
                .route(
                    "/api/v1/events",
                    get(|| async {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        "ticks"
                    }),
                ),
            guard,
        );
        let answered = |path: &'static str| {
            let app = app.clone();
            async move {
                let request = Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .expect("a request");
                let response = app.oneshot(request).await.expect("an answer");
                let status = response.status();
                let bytes = to_bytes(response.into_body(), 1 << 20)
                    .await
                    .expect("a body");
                (
                    status,
                    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default(),
                )
            }
        };
        let (status, said) = answered("/api/v1/slow").await;
        assert_eq!(status, 503, "{said}");
        assert_eq!(said["code"], "door.timed_out");
        let (status, said) = answered("/api/v1/export/slow").await;
        assert_eq!(status, 503, "an export is cut at the limit");
        assert_eq!(said["code"], "door.timed_out");
        let (status, _) = answered("/api/v1/events").await;
        assert_eq!(status, 200, "the stream is not cut");
    }

    #[test]
    fn xmlrpc_is_counted_with_the_door() {
        assert!(counted("/xmlrpc/2/common"));
        assert!(counted("/xmlrpc/2/object"));
        assert!(!counted("/health"));
        assert!(!counted("/api/v1/i18n/en"));
        assert!(!counted("/api/v1/languages"));
        assert!(!counted("/api/v1/openapi.json"));
    }
}

#[cfg(test)]
mod costly_actions {
    use super::costly;
    use axum::body::Body;
    use axum::http::Request;

    /// A statement reads every journal row behind its figure, and a stock
    /// level reads every shelf row, so each one belongs on the costly minute
    /// rather than the ordinary one.
    #[tokio::test]
    async fn statements_and_a_stock_level_are_counted_as_costly() {
        for name in [
            "stock.levels",
            "accounting.trial_balance",
            "accounting.statutory_trial_balance",
            "accounting.consolidated_trial_balance",
            "accounting.balance_sheet",
            "accounting.income_statement",
            "accounting.partner_statement",
            "accounting.partner_balance",
            "accounting.receivables",
            "accounting.payables",
        ] {
            let body = format!("{{\"name\":\"{name}\"}}");
            let request = Request::builder()
                .method("POST")
                .uri("/api/v1/action")
                .body(Body::from(body))
                .expect("a request");
            let (_, is_costly) = costly(request).await.expect("an action body");
            assert!(
                is_costly,
                "{name} reads a whole table and was counted ordinary"
            );
        }
    }
}
