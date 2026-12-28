use super::*;

/// The menu count is one map in this process, and the test that fills it to
/// its ten-thousand bound forgets entries. Tests about a minute for one table
/// take this in turn, so the filler cannot forget theirs.
static MENU_ASKS_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));

/// What this page answered for each `Accept-Language` before the
/// platform's `negotiate` (spec 210 step 1); the move keeps every answer.
#[test]
fn a_site_s_language_answers_what_it_answered_before() {
    let cases: [(Option<&str>, &str); 14] = [
        (None, "en"),
        (Some(""), "en"),
        (Some("tr"), "tr"),
        (Some("TR"), "tr"),
        (Some(" de "), "de"),
        (Some("tr-TR,tr;q=0.9,en-US;q=0.8,en;q=0.7"), "tr"),
        (Some("de-DE,de;q=0.9,en;q=0.8"), "de"),
        (Some("de-CH"), "de"),
        (Some("en-GB,en;q=0.9"), "en"),
        (Some("fr-FR,fr;q=0.9,de;q=0.8"), "de"),
        (Some("fr"), "en"),
        (Some("pt-BR,pt;q=0.9"), "en"),
        (Some("*"), "en"),
        (Some("zz, tr"), "tr"),
    ];
    for (asked, answered) in cases {
        let mut headers = HeaderMap::new();
        if let Some(asked) = asked {
            headers.insert(
                axum::http::header::ACCEPT_LANGUAGE,
                asked.parse().expect("a header value"),
            );
        }
        assert_eq!(language_of(&headers), answered, "{asked:?}");
    }
}

/// One `a` is one choice. Two are two. Axum's query extractor refused the
/// one, which is the link a single size uses (spec 187).
#[test]
fn one_attribute_in_the_address_is_one_choice() {
    assert_eq!(
        chosen_attributes("a=01M7GW4BNJRDA94B14RVMBRZAD"),
        vec!["01M7GW4BNJRDA94B14RVMBRZAD".to_string()]
    );
    assert_eq!(
        chosen_attributes("a=SIZE&a=COLOUR"),
        vec!["SIZE".to_string(), "COLOUR".to_string()]
    );
    assert!(chosen_attributes("").is_empty());
    assert!(chosen_attributes("slug=flask").is_empty());
}

use crate::http::router as door_router;

/// The door with no built client behind it, as these site tests use it.
fn app_router(api: Api) -> Router {
    door_router(api, None)
}

use axum::body::Body;

use axum::http::Request;

#[test]
fn a_partner_website_is_a_link_only_when_it_is_http() {
    assert_eq!(
        public_href("https://acme.example/about"),
        Some("https://acme.example/about".to_string())
    );
    assert_eq!(
        public_href("  http://acme.example  "),
        Some("http://acme.example".to_string())
    );
    assert_eq!(public_href("javascript:alert(1)"), None);
    assert_eq!(public_href("data:text/html,hi"), None);
    assert_eq!(public_href("//evil.example"), None);
    assert_eq!(public_href("https://acme.example/a b"), None);
    assert_eq!(
        public_href("https://acme.example/a?q=\"x\""),
        Some("https://acme.example/a?q=&quot;x&quot;".to_string())
    );
}

/// Spec 179 pins maud 0.27 and ammonia 4.2 in the workspace, and names both
/// in the upstream watch. Nothing uses them until the website module draws
/// a page, so this reads the two files rather than the lock.
#[test]
fn maud_and_ammonia_are_pinned() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).expect("Cargo.toml");
    assert!(
        manifest.contains("maud = { version = \"=0.27.0\" }"),
        "maud 0.27 is pinned exactly in the workspace (spec 179)"
    );
    assert!(
        manifest.contains("ammonia = { version = \"=4.2.7\" }"),
        "ammonia 4.2 is pinned exactly in the workspace (spec 179)"
    );
    let upstream = std::fs::read_to_string(root.join("docs/upstream.toml")).expect("upstream.toml");
    let watched: toml::Value = toml::from_str(&upstream).expect("upstream.toml parses");
    let watch = watched["watch"].as_array().expect("watches");
    for (name, pin) in [("maud", "0.27.0"), ("ammonia", "4.2.7")] {
        let row = watch
            .iter()
            .find(|entry| entry["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("{name} is watched"));
        assert_eq!(row["pin"].as_str(), Some(pin), "{name} pin");
        let source = format!("crates:{name}");
        assert_eq!(
            row["source"].as_str(),
            Some(source.as_str()),
            "{name} source"
        );
        assert_eq!(
            row["pinned_in"].as_str(),
            Some("Cargo.lock"),
            "{name} pinned_in"
        );
    }
}

fn headers_of(host: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(axum::http::header::HOST, host.parse().expect("a host"));
    headers
}

async fn named(api: &Api, host: &str) -> Option<String> {
    tenant_of(api, &headers_of(host))
        .await
        .map(|tenant| tenant.as_str().to_string())
}

fn api_for(db: xlarge_platform::db::Db, served: Served, site_domain: Option<&str>) -> Api {
    Api {
        db,
        files: xlarge_platform::files::Store::in_memory(),
        registry: crate::modules::registry().expect("a registry"),
        served,
        turns: crate::workspaces::Turns::default(),
        demo: None,
        sign_up: None,
        client_header: None,
        legal: None,
        site_domain: site_domain.map(str::to_string),
    }
}

async fn ask_edge(app: &Router, domain: &str) -> u16 {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(format!("/edge/ask?domain={domain}"))
                .header("host", "edge.internal")
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .expect("a body");
    assert!(bytes.is_empty(), "{domain}");
    status
}

async fn send(
    app: &Router,
    method: &str,
    host: &str,
    path: &str,
    language: &str,
) -> (u16, String, String) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", host)
                .header("accept-language", language)
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let body = String::from_utf8_lossy(&bytes).to_string();
    (status, content_type, body)
}

async fn post_form(
    app: &Router,
    host: &str,
    path: &str,
    language: &str,
    form: &str,
) -> (u16, String, String) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("host", host)
                .header("accept-language", language)
                .header("content-type", "application/x-www-form-urlencoded")
                .body(Body::from(form.to_string()))
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let body = String::from_utf8_lossy(&bytes).to_string();
    (status, content_type, body)
}

fn site_page(body: &str, content_type: &str) {
    assert!(content_type.starts_with("text/html"), "{content_type}");
    assert!(!body.contains("<script"), "{body}");
    assert!(!body.contains("\"apps\""), "{body}");
    assert!(!body.contains("\"code\""), "{body}");
}

#[test]
fn a_local_site_host_is_http_and_any_other_host_is_https() {
    let mut headers = HeaderMap::new();
    headers.insert("host", "walk.localhost:3001".parse().expect("host"));
    assert_eq!(
        feed_origin(&headers).as_deref(),
        Some("http://walk.localhost:3001")
    );
    headers.insert("host", "127.0.0.1:3001".parse().expect("host"));
    assert_eq!(
        feed_origin(&headers).as_deref(),
        Some("http://127.0.0.1:3001")
    );
    headers.insert("host", "acme.sites.test".parse().expect("host"));
    assert_eq!(
        feed_origin(&headers).as_deref(),
        Some("https://acme.sites.test")
    );
}

/// The typeface a theme names is the file this server holds. A site host
/// answers it; the body is that file, and nothing points at a font service.
#[tokio::test]
async fn the_site_font_is_the_file_we_host() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/fonts/site.woff2")
                .header("host", "acme.sites.test")
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    assert_eq!(response.status().as_u16(), 200);
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    assert_eq!(content_type, "font/woff2");
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    assert!(bytes.starts_with(b"wOF2"), "a woff2 starts with wOF2");
    assert_eq!(&bytes[..], FONT);
}

async fn located(app: &Router, host: &str, path: &str) -> (u16, String) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri(path)
                .header("host", host)
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(axum::http::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    (status, location)
}

fn form_escape(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

async fn grant_with_needs(db: &xlarge_platform::db::Db, module: &str) {
    let manifests = crate::modules::manifests().expect("the manifests");
    let mut wanted = vec![module.to_string()];
    while let Some(key) = wanted.pop() {
        xlarge_platform::entitlement::grant(db, "acme", &key, None, None)
            .await
            .expect("a grant");
        let needs = manifests.iter().find(|manifest| manifest.key == key);
        wanted.extend(needs.into_iter().flat_map(|one| one.depends_on.clone()));
    }
}

async fn session_for(
    handle: &xlarge_platform::db::Handle,
    email: &str,
    role: xlarge_platform::identity::Role,
) -> String {
    let user = xlarge_platform::identity::create_user(
        handle,
        xlarge_platform::identity::NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: None,
        },
    )
    .await
    .expect("a user");
    match xlarge_platform::identity::sign_in_vouched_for(handle, &user)
        .await
        .expect("a session")
    {
        xlarge_platform::identity::Opened::Session(grant) => grant.token,
        xlarge_platform::identity::Opened::Waiting(_) => panic!("no second step is asked"),
    }
}

async fn send_editor(
    app: &Router,
    method: &str,
    path: &str,
    token: Option<&str>,
    form: Option<&str>,
) -> (u16, String, String) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "acme.sites.test")
        .header("accept-language", "en");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    let body = if let Some(form) = form {
        builder = builder.header("content-type", "application/x-www-form-urlencoded");
        Body::from(form.to_string())
    } else {
        Body::empty()
    };
    let response = app
        .clone()
        .oneshot(builder.body(body).expect("a request"))
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    let body = String::from_utf8_lossy(&bytes).to_string();
    (status, content_type, body)
}

/// A multipart application, as the browser sends one. The boundary is
/// this test's own, so the body is written rather than built by a crate.
fn multipart(
    fields: &[(&str, &str)],
    file: Option<(&str, &str, &str, &[u8])>,
) -> (String, Vec<u8>) {
    let boundary = "test-boundary-178";
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    if let Some((name, filename, content_type, bytes)) = file {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

async fn send_multipart(
    app: &Router,
    path: &str,
    content_type: &str,
    body: Vec<u8>,
) -> (u16, String, String) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(path)
                .header("host", "acme.sites.test")
                .header("accept-language", "en")
                .header("content-type", content_type)
                .body(Body::from(body))
                .expect("a request"),
        )
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (
        status,
        content_type,
        String::from_utf8_lossy(&bytes).to_string(),
    )
}

mod account;
mod chat;
mod community;
mod editor;
mod host;
mod jobs;
mod learn;
mod limits;
mod menu;
mod pages;
mod shop;
