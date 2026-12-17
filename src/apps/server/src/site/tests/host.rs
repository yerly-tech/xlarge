//! Which host is the site, and custom domains.

use super::*;

/// A host whose proof this server saw.
async fn proved(db: &xlarge_platform::db::Db, host: &str, tenant: &str) {
    let tenant = TenantId::parse(tenant).expect("a key");
    xlarge_platform::site_host::claim(db, host, &tenant)
        .await
        .expect("proved");
}

/// A host kept as verified on a caller's word, before the server asked DNS.
async fn word_only(db: &xlarge_platform::db::Db, host: &str, tenant: &str) {
    db.platform()
        .await
        .expect("the platform")
        .conn()
        .query("CREATE type::record('site_host', $host) SET tenant = $tenant, verified = true")
        .bind(("host", host.to_string()))
        .bind(("tenant", tenant.to_string()))
        .await
        .expect("asked")
        .check()
        .expect("written");
}

#[tokio::test]
async fn a_site_subdomain_names_the_workspace_and_the_app_domain_does_not() {
    let db = xlarge_platform::db::Db::nowhere();
    let api = api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    );
    assert_eq!(
        named(&api, "acme.sites.test").await.as_deref(),
        Some("acme")
    );
    assert_eq!(
        named(&api, "acme-back.sites.test").await.as_deref(),
        Some("acme_back")
    );
    assert_eq!(
        named(&api, "ACME.sites.test:443").await.as_deref(),
        Some("acme")
    );
    assert_eq!(named(&api, "sites.test").await, None, "the bare site base");
    assert_eq!(named(&api, "acme.lab.test").await, None, "an app host");
    assert_eq!(named(&api, "lab.test").await, None, "the bare app domain");
}

#[tokio::test]
async fn a_proved_custom_domain_is_a_site_and_an_unproved_one_is_not() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::migrate(&db)
        .await
        .expect("the platform schema");
    proved(&db, "shop.customer.test", "acme").await;
    word_only(&db, "soon.customer.test", "acme").await;
    let api = api_for(
        db.clone(),
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    );
    assert_eq!(
        named(&api, "shop.customer.test").await.as_deref(),
        Some("acme")
    );
    assert_eq!(named(&api, "soon.customer.test").await, None);
    assert_eq!(named(&api, "other.customer.test").await, None);
    // The app's own host wins, even with a proved row.
    proved(&db, "acme.lab.test", "globex").await;
    assert_eq!(named(&api, "acme.lab.test").await, None);
    xlarge_platform::site_host::forget(
        &db,
        "shop.customer.test",
        &TenantId::parse("acme").expect("a key"),
    )
    .await
    .expect("forgotten");
    assert_eq!(named(&api, "shop.customer.test").await, None);
}

/// Caddy's on-demand TLS asks before it takes a certificate (spec 179).
/// Yes only for a proved domain whose workspace still serves requests.
/// A name under this server's own domain is not part of that cap.
#[tokio::test]
async fn the_edge_asks_and_hears_yes_only_for_a_proved_active_domain() {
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
    .expect("acme");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "quiet".into(),
            name: "Quiet".into(),
            timezone: None,
            base_currency: None,
            state: Some(xlarge_platform::tenant::State::Suspended),
        },
    )
    .await
    .expect("quiet");
    proved(&db, "shop.customer.test", "acme").await;
    word_only(&db, "soon.customer.test", "acme").await;
    proved(&db, "closed.customer.test", "quiet").await;
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    crate::sign_up::tighten_custom_asks(4);
    assert_eq!(ask_edge(&app, "shop.customer.test").await, 200);
    assert_eq!(ask_edge(&app, "soon.customer.test").await, 404);
    assert_eq!(ask_edge(&app, "closed.customer.test").await, 404);
    assert_eq!(ask_edge(&app, "other.customer.test").await, 404);
    assert_eq!(ask_edge(&app, "shop.customer.test").await, 429);
    assert_eq!(ask_edge(&app, "acme.lab.test").await, 200);
    crate::sign_up::tighten_custom_asks(0);
}

#[tokio::test]
async fn a_site_host_is_html_and_never_the_signed_in_app() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::migrate(&db)
        .await
        .expect("the platform schema");
    proved(&db, "shop.customer.test", "acme").await;
    word_only(&db, "soon.customer.test", "acme").await;
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", "/", "en").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);
    assert!(body.contains("Page not found"), "{body}");
    assert!(body.contains("This page is not published."), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/api/v1/apps", "tr").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);
    // turkish-on-purpose: the site's 404 in the Turkish reader's own words, the thing being measured.
    assert!(body.contains("Sayfa bulunamadı"), "{body}");

    let (status, content_type, body) =
        send(&app, "POST", "acme.sites.test", "/api/v1/action", "de").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);
    assert!(body.contains("Seite nicht gefunden"), "{body}");

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", "/health", "en").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);

    let (status, content_type, body) =
        send(&app, "GET", "shop.customer.test", "/api/v1/apps", "en").await;
    assert_eq!(status, 404, "a proved custom domain is a site");
    site_page(&body, &content_type);

    let (status, content_type, body) =
        send(&app, "GET", "soon.customer.test", "/api/v1/apps", "en").await;
    assert_eq!(status, 200, "an unproved domain stays on the app");
    assert!(content_type.contains("json"), "{content_type}");
    assert!(body.contains("\"apps\""), "{body}");

    let (status, content_type, _) =
        send(&app, "GET", "other.customer.test", "/api/v1/apps", "en").await;
    assert_eq!(status, 200, "an unknown domain stays on the app");
    assert!(content_type.contains("json"), "{content_type}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.lab.test", "/api/v1/apps", "en").await;
    assert_eq!(status, 200, "an app host stays on the app");
    assert!(content_type.contains("json"), "{content_type}");
    assert!(body.contains("\"apps\""), "{body}");

    let (status, content_type, _) = send(&app, "GET", "sites.test", "/api/v1/apps", "en").await;
    assert_eq!(status, 200, "the bare site base is not a site");
    assert!(content_type.contains("json"), "{content_type}");
}

/// The built client `--web` serves is attached before the site gate, not
/// after it: a fallback added afterwards would answer a site host with the
/// app's page, and the site would never be seen (found 2026-11-15, served
/// mode). A site host is the site's, and the app's own host is the client's.
#[tokio::test]
async fn a_site_host_is_still_the_site_when_the_server_serves_the_client() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::migrate(&db)
        .await
        .expect("the platform schema");
    proved(&db, "walk.localhost", "acme").await;
    let api = api_for(
        db,
        Served::One(TenantId::parse("acme".to_string()).expect("a tenant")),
        None,
    );
    let folder = std::env::temp_dir().join(format!(
        "xlarge-site-web-{}",
        xlarge_platform::ids::new_id()
    ));
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(
        folder.join("index.html"),
        "<!doctype html><div id=\"root\"></div>",
    )
    .expect("a page");
    let app = crate::http::router(api, Some(&folder));

    let (status, content_type, body) = send(&app, "GET", "walk.localhost", "/", "en").await;
    assert_eq!(status, 404, "the site's own not-found page");
    site_page(&body, &content_type);
    assert!(
        !body.contains("id=\"root\""),
        "never the app's page: {body}"
    );

    let (status, content_type, body) = send(&app, "GET", "walk.localhost", "/shop", "en").await;
    assert_eq!(status, 404, "this workspace published no site: {}", body);
    site_page(&body, &content_type);
    assert!(
        !body.contains("id=\"root\""),
        "never the app's page: {body}"
    );

    let (_, content_type, body) = send(&app, "GET", "127.0.0.1", "/shop", "en").await;
    // The client's fallback answers a screen's address with its page (and
    // this tower-http keeps the 404 status, which a browser still draws).
    assert!(content_type.starts_with("text/html"), "{content_type}");
    assert!(body.contains("id=\"root\""), "the client's page: {body}");

    std::fs::remove_dir_all(&folder).ok();
}

/// A subdomain that names no workspace is the site 404, and the workspace
/// database is never opened for it.
#[tokio::test]
async fn an_unknown_site_subdomain_answers_the_404_and_opens_nothing() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::migrate(&db)
        .await
        .expect("the platform schema");
    let app = app_router(api_for(
        db.clone(),
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    let before = db.pooled().await;

    for path in ["/", "/sitemap.xml"] {
        let (status, content_type, body) = send(&app, "GET", "nobody.sites.test", path, "en").await;
        assert_eq!(status, 404, "{path}");
        site_page(&body, &content_type);
        assert!(body.contains("Page not found"), "{path}: {body}");
        assert!(
            !db.pooled_has("t_nobody").await,
            "{path} opened the workspace database"
        );
        assert_eq!(db.pooled().await, before, "{path} grew the pool");
    }
}

/// A workspace whose record says it is deleted is no more a site than an
/// unknown name, even a custom domain its old row still points at.
#[tokio::test]
async fn a_deleted_workspace_s_site_answers_the_404_and_opens_nothing() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "gone".into(),
            name: "Gone".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("gone");
    xlarge_platform::tenant::delete(&db, &xlarge_platform::files::Store::in_memory(), "gone")
        .await
        .expect("deleted");
    // A row left from before the deletion names the workspace that is gone.
    proved(&db, "gone.customer.test", "gone").await;
    let app = app_router(api_for(
        db.clone(),
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    let before = db.pooled().await;

    for host in ["gone.sites.test", "gone.customer.test"] {
        for path in ["/", "/sitemap.xml"] {
            let (status, content_type, body) = send(&app, "GET", host, path, "en").await;
            assert_eq!(status, 404, "{host}{path}");
            site_page(&body, &content_type);
            assert!(body.contains("Page not found"), "{host}{path}: {body}");
            assert!(
                !db.pooled_has("t_gone").await,
                "{host}{path} opened the deleted workspace database"
            );
            assert_eq!(db.pooled().await, before, "{host}{path} grew the pool");
        }
    }
}

/// A workspace that exists but published no site still answers as it did:
/// the site 404, through the workspace database.
#[tokio::test]
async fn an_existing_workspace_with_no_site_still_answers_as_before() {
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
    .expect("acme");
    db.forget("t_acme").await;
    let app = app_router(api_for(
        db.clone(),
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    for path in ["/", "/sitemap.xml"] {
        let (status, content_type, body) = send(&app, "GET", "acme.sites.test", path, "en").await;
        assert_eq!(status, 404, "{path}");
        site_page(&body, &content_type);
        assert!(body.contains("Page not found"), "{path}: {body}");
        assert!(
            db.pooled_has("t_acme").await,
            "{path} still opens the existing workspace"
        );
    }
}

/// The site gate over an app, with the site guarded by these numbers, as
/// `http::router` builds it.
fn gated(api: Api, limits: &xlarge_door::Limits) -> Router {
    let site = limited(api.clone(), limits);
    Router::new()
        .fallback(|| async { "the app" })
        .layer(axum::middleware::from_fn_with_state(
            Gate { api, site },
            only_the_site,
        ))
}

/// One request for the site root from this address, straight from the
/// visitor: no proxy stands in front in these tests.
async fn asks(app: &Router, host: &str, from: &str) -> u16 {
    use axum::extract::ConnectInfo;

    let peer: std::net::SocketAddr = format!("{from}:40000").parse().expect("an address");
    let request = Request::builder()
        .method("GET")
        .uri("/")
        .header("host", host)
        .extension(ConnectInfo(peer))
        .body(Body::empty())
        .expect("a request");
    app.clone()
        .oneshot(request)
        .await
        .expect("a response")
        .status()
        .as_u16()
}

/// A name nobody has is still the site request: the 404 goes out behind the
/// same per-address minute as every other site page, and is refused at it.
#[tokio::test]
async fn unknown_names_are_counted_under_the_site_s_limit() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::migrate(&db)
        .await
        .expect("the platform schema");
    let limits = xlarge_door::Limits {
        ordinary_per_minute: 3,
        burst: 2,
        ..xlarge_door::Limits::testing()
    };
    let app = gated(
        api_for(
            db,
            Served::ByHost {
                domain: "lab.test".into(),
            },
            Some("sites.test"),
        ),
        &limits,
    );
    let flooding = "203.0.113.9";
    let inside = limits.ordinary_per_minute * limits.burst;
    for at in 0..inside {
        let status = asks(&app, &format!("nobody-{at}.sites.test"), flooding).await;
        assert_eq!(status, 404, "ask {at} is the site 404, inside the minute");
    }
    assert_eq!(
        asks(&app, &format!("nobody-{inside}.sites.test"), flooding).await,
        429,
        "unknown names are counted and refused with the site pages"
    );
    assert_ne!(
        asks(&app, "nobody-else.sites.test", "198.51.100.7").await,
        429,
        "another visitor has a minute of their own"
    );
}
