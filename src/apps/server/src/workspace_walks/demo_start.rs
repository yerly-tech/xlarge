//! The public site's start link: a prepared day claimed and replenished, and bad choices refused before anything is allocated.
#![cfg(test)]

use crate::walk_helpers::*;

/// The public site's link bypasses the front page. An unclaimed day is
/// invisible, even after a restart, and a claim gives the full visitor clock.
#[tokio::test]
async fn demo_start_takes_a_ready_day_and_replenishes_its_kind() {
    use xlarge_platform::{clock::Clock, entitlement, tenant};
    let db = Db::in_memory().await.expect("database");
    tenant::migrate(&db).await.expect("platform");
    let files = xlarge_platform::files::Store::in_memory();
    let demo = crate::demo::Demo::new(2);
    let router = router(Api {
        db: db.clone(),
        files: files.clone(),
        registry: modules::registry().expect("registry"),
        served: crate::workspaces::Served::ByHost {
            domain: "lab.test".into(),
        },
        turns: Default::default(),
        demo: Some(demo.clone()),
        sign_up: None,
        client_header: None,
        legal: None,
        site_domain: None,
    });
    // An older server released this address without clearing its grants.
    entitlement::grant(&db, "demo_1", "project", None, None)
        .await
        .expect("legacy grant");
    let old = TenantId::parse("demo_2").expect("key");
    tenant::reserve_demo(&db, &old, "Interrupted".into())
        .await
        .expect("unfinished build");
    db.set_clock(Clock::fixed("2026-12-14T09:00:00Z").expect("first"));
    let (_stop, stopping) = crate::serve::stopping();
    demo.start_pool(&db, &files, stopping)
        .await
        .expect("start producer");
    let first = demo.wait_ready("general", "tr").await;
    assert_eq!(first.as_str(), "demo_1");
    assert!(
        tenant::lifetime_of(&db, first.as_str())
            .await
            .expect("clock")
            .is_none()
    );
    let host = "demo-1.lab.test";
    let (status, _) = at(&router, host, "partners.list", serde_json::json!({}), None).await;
    assert_eq!(status, 404);
    db.set_clock(Clock::fixed("2026-12-14T11:00:00Z").expect("later"));
    let request = |path: &str| {
        Request::builder()
            .uri(path)
            .header("host", "lab.test")
            .body(Body::empty())
            .expect("request")
    };
    let response = router
        .clone()
        .oneshot(request("/start?kind=general&apps=crm&modules=bank"))
        .await
        .expect("redirect");
    assert_eq!(response.status(), 303);
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    let session = response.headers()["location"]
        .to_str()
        .expect("redirect")
        .strip_prefix("https://demo-1.lab.test/#session=")
        .expect("fragment");
    let (status, rows) = at(
        &router,
        host,
        "partners.list",
        serde_json::json!({}),
        Some(session),
    )
    .await;
    assert_eq!(status, 200, "{rows}");
    assert!(!rows["rows"].as_array().expect("sample data").is_empty());
    let (start, end) = tenant::lifetime_of(&db, first.as_str())
        .await
        .expect("clock")
        .expect("claimed");
    assert_eq!(start, db.clock().now());
    assert_eq!(end - start, chrono::Duration::minutes(10));
    assert!(tenant::start_demo(&db, &first, start, end).await.is_err());
    tenant::release_sandbox(&db, first.as_str())
        .await
        .expect("live address is protected");
    let enabled = entitlement::live(&db, first.as_str())
        .await
        .expect("grants");
    assert!(
        !enabled.contains("project"),
        "the previous sector leaked into this one"
    );
    for key in ["crm", "campaigns", "bank", "accounting", "sales"] {
        assert!(enabled.contains(key), "{key}");
    }
    // The other slot can already hold English. A Turkish visitor can
    // still use it without sharing the first visitor's selection or data.
    let response = router
        .clone()
        .oneshot(request("/start?kind=general"))
        .await
        .expect("next");
    assert_eq!(response.status(), 303);
    let second = response.headers()["location"]
        .to_str()
        .expect("redirect")
        .strip_prefix("https://demo-2.lab.test/#session=")
        .expect("second address");
    assert_ne!(session, second);
    assert!(
        !entitlement::live(&db, "demo_2")
            .await
            .expect("grants")
            .contains("bank")
    );
    let (status, _) = at(
        &router,
        host,
        "partners.list",
        serde_json::json!({}),
        Some(second),
    )
    .await;
    assert_eq!(status, 401);
    let response = router
        .clone()
        .oneshot(request("/start"))
        .await
        .expect("full");
    assert_eq!(response.status(), 429);
    let response = router
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/demo/end")
                .header("host", host)
                .header("authorization", format!("Bearer {session}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("ended");
    assert_eq!(response.status(), 200);
    let again = demo.wait_ready("general", "tr").await;
    assert_eq!(again, first);
    assert!(
        !entitlement::live(&db, again.as_str())
            .await
            .expect("grants")
            .contains("bank")
    );
}

/// A consulting firm's day opens, alone and with loyalty beside it, whether or
/// not this server holds back the counter sale loyalty needs.
#[tokio::test]
async fn demo_start_opens_a_consulting_day_and_loyalty_beside_it() {
    a_consulting_day_opens().await;
}

#[tokio::test]
async fn demo_start_opens_a_consulting_day_where_the_till_is_held_back() {
    if holding_the_till(
        "workspace_walks::demo_start::demo_start_opens_a_consulting_day_where_the_till_is_held_back",
    ) {
        a_consulting_day_opens().await;
    }
}

async fn a_consulting_day_opens() {
    let log = xlarge_platform::test_support::log::read(tracing::Level::ERROR);
    let (router, db, _) = many_at(Some(2)).await;
    for (slot, path) in [
        ("demo_1", "/start?kind=consulting"),
        ("demo_2", "/start?kind=consulting&modules=loyalty"),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("host", "lab.test")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        let said = String::from_utf8_lossy(&body);
        assert_eq!(status, 303, "{path}: {said} {}", log.text());
        let live = xlarge_platform::entitlement::live(&db, slot)
            .await
            .expect("grants");
        let loyalty = path.ends_with("loyalty");
        assert_eq!(live.contains("loyalty"), loyalty, "{path}: {live:?}");
        let till = loyalty && !xlarge_platform::entitlement::is_held_back("pos");
        assert_eq!(live.contains("pos"), till, "{path}: {live:?}");
    }
}

#[tokio::test]
async fn demo_start_rejects_bad_choices_and_previews_before_allocating() {
    let (router, db, _) = many_at(Some(1)).await;
    for (method, host, path, purpose, expected) in [
        ("GET", "acme.lab.test", "/start", "", 404),
        ("HEAD", "lab.test", "/start", "", 405),
        ("GET", "lab.test", "/start", "prefetch", 400),
        ("GET", "lab.test", "/start?kind=missing", "", 400),
        ("GET", "lab.test", "/start?apps=missing", "", 400),
        ("GET", "lab.test", "/start?modules=missing", "", 404),
        ("GET", "lab.test", "/start?modules=platform", "", 404),
    ] {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("host", host)
                    .header("sec-purpose", purpose)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status().as_u16(), expected, "{method} {path}");
        assert!(response.headers().get("location").is_none());
    }
    assert!(
        xlarge_platform::tenant::sandboxes(&db)
            .await
            .expect("slots")
            .is_empty()
    );
}
