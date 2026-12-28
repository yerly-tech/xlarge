//! What every walk of this crate shares (spec 087): a server with one
//! workspace and its owner (`ready`), the console's knock at the company
//! door, servers for many workspaces, uploads, and the little readers the
//! walks use. The walks themselves are in the `*_walks.rs` files beside this
//! one, by subject; they lived in `http.rs` until spec 087.
#![cfg(test)]
#![allow(dead_code, unused_imports)]

// What the walks reach by the names they always had, when they lived in
// http.rs beside the door.
#[allow(unused_imports)]
pub(crate) use {
    crate::{auth, modules},
    axum::Json,
    axum::Router,
    axum::extract::{ConnectInfo, Path, State},
    axum::http::{HeaderMap, StatusCode},
    axum::response::{IntoResponse, Response},
    std::net::SocketAddr,
    xlarge_catalog::{ClientAction, Envelope, Incoming, ServerMessage, SurfaceDef},
    xlarge_door::http::{BEFORE_A_SESSION, MOST_BYTES, columns_of, footer},
    xlarge_platform::context::Ctx,
    xlarge_platform::db::Db,
    xlarge_platform::error::AppError,
    xlarge_platform::registry::Registry,
};

/// The smallest real picture there is: one transparent pixel. Tests that
/// need a file that is honestly an image use these bytes.
pub(crate) const ONE_PIXEL_PNG: [u8; 67] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

pub(crate) use crate::http::*;

/// The door with no built client behind it: what the walks that are not about
/// `--web` build, under the name they always used before the client could be
/// attached inside it.
pub(crate) fn router(api: crate::http::Api) -> axum::Router {
    crate::http::router(api, None)
}

pub(crate) use axum::body::Body;

pub(crate) use axum::http::HeaderName;

pub(crate) use axum::http::Request;

pub(crate) use tower::ServiceExt;

pub(crate) use xlarge_door::http::client_of;

pub(crate) use xlarge_platform::db::TenantId;

pub(crate) use xlarge_platform::identity::{self, NewUser, Role};

pub(crate) use xlarge_platform::tenant::NewTenant;

/// A server with one tenant and one owner who knows their own password.
/// The crate's other test files use it too (`erasure_walks.rs`).
pub(crate) struct Fixture {
    pub(crate) router: Router,
    pub(crate) db: Db,
    pub(crate) files: xlarge_platform::files::Store,
    pub(crate) tenant: TenantId,
    pub(crate) password: String,
}

/// The network a test build reaches: every name is a public documentation
/// address and every call is answered 204, so no test leaves this machine.
/// What every test of this crate's server allows its agents (spec 033):
/// one model in the building and a sealing key, said once for the whole
/// process so that no test's settings depend on which ran first.
pub(crate) fn agents_for_tests() {
    xlarge_platform::agents::configure(xlarge_platform::agents::Settings {
        sealing: Some(std::sync::Arc::new(
            xlarge_platform::second_step::Key::generate(),
        )),
        cloud_closed: false,
        local: vec![xlarge_platform::agents::LocalModel {
            name: "in-the-building".into(),
            base_url: "http://ollama.internal:11434/v1".into(),
            shape: xlarge_platform::agents::Shape::Openai,
        }],
        company: None,
    });
}

pub(crate) fn no_network() {
    agents_for_tests();
    xlarge_platform::egress::stand_in_for_this_process(xlarge_platform::egress::Egress::stand_in(
        std::sync::Arc::new(|_| {
            Box::pin(async { Ok(vec!["93.184.216.34".parse().expect("an address")]) })
        }),
        std::sync::Arc::new(|outgoing| {
            Box::pin(async move {
                // A single sign-on provider of the tests' answers as
                // one does (spec 074); everything else, 204.
                if let Some(answer) = crate::sso_walks::answered(&outgoing) {
                    return Ok(answer);
                }
                Ok(xlarge_platform::egress::Answer {
                    status: 204,
                    body: Vec::new(),
                })
            })
        }),
    ));
}

pub(crate) async fn ready() -> Fixture {
    ready_noting(None).await
}

/// The same server as `ready`, with the operator's legal pages set, so a
/// public form can link the privacy notice.
pub(crate) async fn ready_noting(legal: Option<String>) -> Fixture {
    ready_with_modules(legal, None).await
}

pub(crate) async fn ready_with_modules(legal: Option<String>, free: Option<&[String]>) -> Fixture {
    xlarge_scripts::set_offered(true);
    no_network();
    let db = Db::in_memory().await.expect("a database");
    let files = xlarge_platform::files::Store::in_memory();
    let tenant = TenantId::parse("acme").expect("a key");
    if free.is_some() {
        xlarge_platform::tenant::migrate(&db)
            .await
            .expect("platform schema");
        xlarge_platform::entitlement::keep_free(&db, free)
            .await
            .expect("free modules");
    }
    // The same path an operator's command takes, so the fixture cannot be
    // set up in a way production never is. Grant the community modules
    // the operator offers, with no workspace kind (spec 207 step 2.4).
    crate::provision_as(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
        None,
        None,
    )
    .await
    .expect("a tenant");
    // A vertical's own modules too, while the build carries them: the
    // core's rules that read every module of the build — who may read a
    // record's history, the tables an erasure clears, the marks a printed
    // page asks for — are walked on the whole build, as they were. The
    // walks of the core's menu take them out (`without_verticals`).
    let manifests = modules::manifests().expect("the manifests");
    let server_handle = db.tenant_as_server(&tenant).await.expect("a handle");
    let extra = if free.is_none() { verticals() } else { vec![] };
    for key in crate::workspace::given(&manifests, &extra) {
        xlarge_platform::entitlement::grant(
            &db,
            "acme",
            &key,
            Some("community edition".into()),
            None,
        )
        .await
        .expect("granted");
        modules::enable(&server_handle, &key)
            .await
            .expect("enabled");
    }
    let handle = db.tenant(&tenant).await.expect("a handle");
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("an owner");

    let router = router(Api {
        db: db.clone(),
        files: files.clone(),
        registry: modules::registry().expect("a registry"),
        served: crate::workspaces::Served::One(tenant.clone()),
        turns: crate::workspaces::Turns::default(),
        demo: None,
        sign_up: None,
        client_header: None,
        legal,
        site_domain: None,
    });
    Fixture {
        router,
        db,
        files,
        tenant,
        password: "a long enough password".into(),
    }
}

/// The modules of the build that belong to a vertical's own group: none in
/// a build of the core alone (spec 207).
pub(crate) fn verticals() -> Vec<String> {
    modules::manifests()
        .expect("the manifests")
        .into_iter()
        .filter(|manifest| crate::kinds::in_an_own_group(&manifest.group))
        .map(|manifest| manifest.key)
        .collect()
}

impl Fixture {
    /// The server, for a test that needs an answer's headers.
    pub(crate) fn router(&self) -> Router {
        self.router.clone()
    }

    /// The workspace without any vertical's own modules: the core's menu,
    /// its home screens and its tour, as a workspace of no kind has them.
    pub(crate) async fn without_verticals(&self) {
        for key in verticals() {
            xlarge_platform::entitlement::revoke(&self.db, self.tenant.as_str(), &key)
                .await
                .expect("revoked");
        }
    }

    /// The company as every invoice's file names it. A walk that issues one
    /// and is about something else starts here.
    pub(crate) async fn sells(&self) {
        let ctx =
            xlarge_platform::context::Ctx::system(&self.db, &self.files, self.tenant.as_str())
                .await
                .expect("a context");
        xlarge_module_invoice::identity::set(
            &ctx,
            serde_json::from_value(serde_json::json!({
                "legalName": "Acme", "taxNumber": "1234567890",
            }))
            .expect("an identity"),
        )
        .await
        .expect("the seller");
    }

    pub(crate) async fn owner(&self) -> String {
        self.sign_in("owner@example.com", &self.password.clone())
            .await
    }

    pub(crate) async fn sign_in(&self, email: &str, password: &str) -> String {
        let (status, body) = self
            .post(
                serde_json::json!({
                    "surfaceId": "auth.sign-in",
                    "action": "auth.sign_in",
                    "context": { "email": email, "password": password }
                }),
                None,
            )
            .await;
        assert_eq!(status, 200, "{body}");
        body["token"].as_str().expect("a token").to_string()
    }

    /// Invite somebody with a role and sign in as them. The invitation goes
    /// through the product's own action, so the permission on it is
    /// exercised too. The password is set directly, because a test that
    /// waits for an inbox is a test nobody runs.
    pub(crate) async fn joins(&self, role: Role) -> String {
        self.joins_as(&format!("{role}@example.com"), role).await
    }

    /// Somebody with a role, under an address of the test's choosing.
    pub(crate) async fn joins_as(&self, email: &str, role: Role) -> String {
        let email = email.to_string();
        let password = "a long enough password for anyone";
        let owner = self.owner().await;
        let (status, body) = self
            .post(
                serde_json::json!({
                    "surfaceId": "",
                    "action": "identity.invite",
                    "context": { "email": email, "name": role.as_str(), "role": role.as_str() }
                }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{body}");

        let handle = self.db.tenant(&self.tenant).await.expect("a handle");
        identity::set_password(&handle, &email, password)
            .await
            .expect("a password");
        self.sign_in(&email, password).await
    }

    pub(crate) async fn post(
        &self,
        body: serde_json::Value,
        token: Option<&str>,
    ) -> (u16, serde_json::Value) {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/v1/action")
            .header("content-type", "application/json");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        self.send_json(
            request
                .body(Body::from(body.to_string()))
                .expect("a request"),
        )
        .await
    }

    /// An action from a caller at this address, arriving the way `serve`
    /// hands one over: with the connection's own address on the request.
    pub(crate) async fn post_from(
        &self,
        at: &str,
        body: serde_json::Value,
    ) -> (u16, serde_json::Value) {
        let peer: SocketAddr = format!("{at}:50000").parse().expect("an address");
        self.send_json(
            Request::builder()
                .method("POST")
                .uri("/api/v1/action")
                .header("content-type", "application/json")
                .extension(ConnectInfo(peer))
                .body(Body::from(body.to_string()))
                .expect("a request"),
        )
        .await
    }

    pub(crate) async fn get(&self, uri: &str, token: Option<&str>) -> (u16, serde_json::Value) {
        let mut request = Request::builder().uri(uri);
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        self.send_json(request.body(Body::empty()).expect("a request"))
            .await
    }

    /// A file, as bytes rather than as text: a PDF is not a string.
    pub(crate) async fn bytes(&self, uri: &str, token: &str) -> Vec<u8> {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("a response");
        assert_eq!(response.status().as_u16(), 200, "{uri}");
        axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .expect("a body")
            .to_vec()
    }

    /// A page opened without signing in, as a link in a mail is: its
    /// status, its headers and its bytes.
    pub(crate) async fn opened(&self, uri: &str) -> (u16, axum::http::HeaderMap, Vec<u8>) {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("a response");
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .expect("a body")
            .to_vec();
        (status, headers, bytes)
    }

    /// A request whose answer is not JSON: a file, usually.
    pub(crate) async fn send(&self, request: Request<Body>) -> (u16, String) {
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("a response");
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
            .await
            .expect("a body");
        (status, String::from_utf8_lossy(&bytes).to_string())
    }

    pub(crate) async fn send_json(&self, request: Request<Body>) -> (u16, serde_json::Value) {
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            .expect("a response");
        let status = response.status().as_u16();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, value)
    }

    pub(crate) fn action(&self, name: &str) -> serde_json::Value {
        serde_json::json!({ "surfaceId": "", "action": name, "context": {} })
    }
}

/// The console's key in a test, and an account of the console's: a ULID.
pub(crate) const CONSOLE_KEY: &str =
    "3c9a7d0e41b25f86a0d4e7c13b98f2a65e0c7d14b3a96f28e5d1c0b7a4f39e62";

pub(crate) const CONSOLE_ACCOUNT: &str = "01M49S2PS95KNXM04Y0S5J8QFB";

/// One request to the company door, from an address, with a key, naming
/// an account and carrying a retry key, as the console sends it.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn knock(
    door: &axum::Router,
    method: &str,
    path: &str,
    key: Option<&str>,
    from: &str,
    account: Option<&str>,
    retry: Option<&str>,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    knock_role(door, method, path, key, from, account, None, retry, body).await
}

/// [`knock`], and the console's role (`X-Console-Role`), which the price
/// routes check (spec 146).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn knock_role(
    door: &axum::Router,
    method: &str,
    path: &str,
    key: Option<&str>,
    from: &str,
    account: Option<&str>,
    role: Option<&str>,
    retry: Option<&str>,
    body: Option<serde_json::Value>,
) -> (u16, serde_json::Value) {
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method(method).uri(path);
    if let Some(key) = key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    if let Some(account) = account {
        request = request.header("x-console-account", account);
    }
    if let Some(role) = role {
        request = request.header("x-console-role", role);
    }
    if let Some(retry) = retry {
        request = request.header("idempotency-key", retry);
    }
    let mut request = match body {
        Some(body) => request
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string())),
        None => request.body(axum::body::Body::empty()),
    }
    .expect("a request");
    let at: std::net::IpAddr = from.parse().expect("an address");
    request
        .extensions_mut()
        .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(
            at, 40000,
        )));
    let response = door.clone().oneshot(request).await.expect("an answer");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// Every field of every line written while something runs. A test that says
/// a credential does not reach the log has to read the log.
#[derive(Default)]
pub(crate) struct Fields(pub(crate) Vec<(String, String)>);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0
            .push((field.name().to_string(), format!("{value:?}")));
    }
}

pub(crate) struct Written(pub(crate) std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Written {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        let mut fields = Fields::default();
        event.record(&mut fields);
        if let Ok(mut written) = self.0.lock() {
            written.extend(fields.0);
        }
    }
}

/// A server for many workspaces, under `lab.test`, with two of them and an
/// owner in each. The demo's front door is open when `sandboxes` is.
pub(crate) async fn many_at(
    sandboxes: Option<usize>,
) -> (Router, Db, xlarge_platform::files::Store) {
    many_at_with(sandboxes, crate::workspaces::Turns::default()).await
}

/// The same, with turns the test can hold from outside.
pub(crate) async fn many_at_with(
    sandboxes: Option<usize>,
    turns: crate::workspaces::Turns,
) -> (Router, Db, xlarge_platform::files::Store) {
    let db = Db::in_memory().await.expect("a database");
    let files = xlarge_platform::files::Store::in_memory();
    for key in ["acme", "globex"] {
        crate::provision_as(
            &db,
            NewTenant {
                key: key.into(),
                name: key.into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
            None,
            None,
        )
        .await
        .expect("a workspace");
        let handle = db
            .tenant(&TenantId::parse(key).expect("a key"))
            .await
            .expect("a handle");
        identity::create_user(
            &handle,
            NewUser {
                email: "owner@example.com".into(),
                name: "Owner".into(),
                role: Role::Owner,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("an owner");
    }
    let router = router(Api {
        db: db.clone(),
        files: files.clone(),
        registry: modules::registry().expect("a registry"),
        served: crate::workspaces::Served::ByHost {
            domain: "lab.test".into(),
        },
        turns,
        demo: sandboxes.map(crate::demo::Demo::new),
        sign_up: None,
        client_header: None,
        legal: None,
        site_domain: None,
    });
    (router, db, files)
}

/// An action sent to one host, as a browser at that address sends it.
pub(crate) async fn at(
    router: &Router,
    host: &str,
    action: &str,
    context: serde_json::Value,
    token: Option<&str>,
) -> (u16, serde_json::Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/v1/action")
        .header("host", host)
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = router
        .clone()
        .oneshot(
            request
                .body(Body::from(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context })
                        .to_string(),
                ))
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
        .await
        .expect("a body");
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

/// A spreadsheet, uploaded through the door a browser uses.
pub(crate) fn a_sheet(token: &str, name: &str, text: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/api/v1/files")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "text/csv")
        .header("x-file-name", name)
        .header("x-file-retention", "scratch")
        .body(Body::from(text.to_string()))
        .expect("a request")
}

/// Check a file, then carry it on until nothing is waiting, through the
/// real door. Answers the job as it ends.
pub(crate) async fn loaded(
    server: &Fixture,
    token: &str,
    name: &str,
    action: &str,
    text: &str,
) -> serde_json::Value {
    let (status, file) = server.send_json(a_sheet(token, name, text)).await;
    assert_eq!(status, 200, "{name}: {file}");
    let (status, started) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "imports.start",
                "context": { "file": file["id"], "action": action } }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{name}: {started}");
    let mut job = started;
    for _ in 0..100 {
        // A few dozen rows stay inside the door's test time limit while the
        // rest of the suite is running. The job is carried on until nothing
        // is waiting, so a long file is several steps.
        let (status, now) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "imports.commit",
                    "context": { "id": job["id"], "limit": 25 } }),
                Some(token),
            )
            .await;
        assert_eq!(status, 200, "{name}: {now}");
        job = now;
        if job["waiting"] == 0 {
            break;
        }
    }
    job
}

pub(crate) fn an_upload(token: &str, name: &str, extra: Option<(&str, &str)>) -> Request<Body> {
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/v1/files")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/pdf")
        .header("x-file-name", name);
    if let Some((header, value)) = extra {
        request = request.header(header, value);
    }
    request
        .body(Body::from("%PDF-1.7\nthe signed report"))
        .expect("a request")
}

/// The cells of one line of CSV, quotes taken off: enough of the format to
/// read back what `report::to_csv` wrote.
pub(crate) fn csv_cells(line: &str) -> Vec<String> {
    let mut cells = vec![String::new()];
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                chars.next();
                cells.last_mut().expect("a cell").push('"');
            }
            ('"', _) => quoted = !quoted,
            (',', false) => cells.push(String::new()),
            (c, _) => cells.last_mut().expect("a cell").push(c),
        }
    }
    cells
}

/// The digest a drawn screen carries of what it follows (spec 140), wherever
/// in its messages the data puts it.
pub(crate) fn seen_on(screen: &serde_json::Value) -> Option<String> {
    match screen {
        serde_json::Value::Object(map) => map
            .get(xlarge_catalog::FOLLOW)
            .and_then(|follow| follow.get("seen"))
            .and_then(|seen| seen.as_str())
            .map(str::to_string)
            .or_else(|| map.values().find_map(seen_on)),
        serde_json::Value::Array(items) => items.iter().find_map(seen_on),
        _ => None,
    }
}

/// The real till is one name for the whole process, and other tests here sell
/// with it: a walk that holds it back runs in a process whose only test is
/// that walk, named by its whole path. True in that process.
pub(crate) fn holding_the_till(walk: &str) -> bool {
    const ALONE: &str = "XLARGE_TEST_HOLDS_THE_TILL";
    if std::env::var_os(ALONE).is_some() {
        xlarge_platform::entitlement::hold_back("pos", true);
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .arg(walk)
        .arg("--exact")
        .env(ALONE, "1")
        .output()
        .expect("the walk's own process");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    false
}
