//! The demo's sandboxes: the front door's cap, a kept workspace with a day's work, a sandbox's day and sweep, and a visitor extending it with a code.
#![cfg(test)]

use crate::walk_helpers::*;

/// Spec 004 §3: a sandbox is made at the demo's front door, is the
/// visitor's with a session handed over once, and is removed by the sweep
/// when its last day has passed.
/// Visitors arriving together make no more sandboxes than the server keeps:
/// counting what is open and making one more are one step (the phase-3
/// audit).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crowd_at_the_front_door_makes_no_more_sandboxes_than_the_cap() {
    let (router, db, _files) = many_at(Some(1)).await;
    let mut asked = Vec::new();
    for _ in 0..crate::demo::PER_CALLER_PER_HOUR {
        let router = router.clone();
        asked.push(tokio::spawn(async move {
            let response = router
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/v1/demo")
                        .header("host", "lab.test")
                        .body(Body::empty())
                        .expect("a request"),
                )
                .await
                .expect("a response");
            response.status().as_u16()
        }));
    }
    let mut made = 0;
    for one in asked {
        if one.await.expect("an answer") == 200 {
            made += 1;
        }
    }
    assert_eq!(
        made, 1,
        "the crowd made {made} sandboxes on a server that keeps one"
    );
    assert_eq!(
        xlarge_platform::tenant::sandboxes_open(&db)
            .await
            .expect("counted"),
        1
    );
}

/// **A workspace with a day's work on one's own machine** (spec 036): made
/// as the demo makes one of the front door's kind, kept in use, owned by the
/// address given, with its customers and its orders; asked again, it is left
/// as it is and nothing is made twice.
#[tokio::test]
async fn a_demo_workspace_is_made_once_with_a_day_s_work() {
    no_network();
    let db = Db::in_memory().await.expect("a database");
    let store = xlarge_platform::files::Store::in_memory();
    let key = TenantId::parse("demo").expect("a key");
    let counted = |handle: xlarge_platform::db::Handle| async move {
        let mut response = handle
            .conn()
            .query(
                "RETURN [count(SELECT id FROM partner), count(SELECT id FROM sales_order),
                         count(SELECT id FROM app_user)]",
            )
            .await
            .expect("counted");
        let counts: Vec<i64> = response.take(0).expect("counts");
        counts
    };
    let made = crate::demo::kept(
        &db,
        &store,
        &key,
        "owner@xlarge.local",
        crate::demo::FRONT_DOOR,
    )
    .await
    .expect("a workspace");
    let first = counted(made.clone()).await;
    // Two customers and a supplier, beside the workspace's own company card.
    assert!(first[0] >= 3, "the day's customers and supplier: {first:?}");
    assert!(first[1] > 0, "the day's orders: {first:?}");
    let record = xlarge_platform::tenant::get(&db, "demo")
        .await
        .expect("its record");
    assert_eq!(record.state, "active");
    let owner = identity::get_user(&made, "owner@xlarge.local")
        .await
        .expect("its owner");
    assert_eq!(owner.role, "owner");
    let again = crate::demo::kept(
        &db,
        &store,
        &key,
        "owner@xlarge.local",
        crate::demo::FRONT_DOOR,
    )
    .await
    .expect("the same workspace");
    assert_eq!(counted(again).await, first, "nothing is made twice");
}

#[tokio::test]
async fn a_sandbox_is_made_at_the_front_door_and_gone_after_its_day() {
    let (router, db, files) = many_at(Some(1)).await;
    let door = |method: &str, host: &str| {
        Request::builder()
            .method(method)
            .uri("/api/v1/demo")
            .header("host", host)
            .body(Body::empty())
            .expect("a request")
    };
    let send = |request: Request<Body>| {
        let router = router.clone();
        async move {
            let response = router.oneshot(request).await.expect("a response");
            let status = response.status().as_u16();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .expect("a body");
            (
                status,
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default(),
            )
        }
    };
    // The bare domain is the front door; a workspace's address is not.
    let (_, here) = send(door("GET", "lab.test")).await;
    assert_eq!(here["frontDoor"], true, "{here}");
    let (_, there) = send(door("GET", "acme.lab.test")).await;
    assert_eq!(there["frontDoor"], false, "{there}");
    let (status, refused) = send(door("POST", "acme.lab.test")).await;
    assert_eq!(status, 404, "{refused}");
    assert_eq!(refused["code"], "demo.not_here");

    let (status, made) = send(door("POST", "lab.test")).await;
    assert_eq!(status, 200, "{made}");
    let host = made["host"].as_str().expect("a host").to_string();
    // The first of the addresses known in advance (spec 011).
    assert_eq!(host, "demo-1.lab.test");
    let session = made["session"].as_str().expect("a session").to_string();
    // The visitor is in, at their workspace's own address, as its owner,
    // and it is the front door's kind: a general business (spec 207,
    // Decisions), with its customers and its supplier.
    let (status, partners) = at(
        &router,
        &host,
        "partners.list",
        serde_json::json!({}),
        Some(&session),
    )
    .await;
    assert_eq!(status, 200, "{partners}");
    let kinds: Vec<&str> = partners["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["kind"].as_str())
        .collect();
    let customers = kinds.iter().filter(|kind| **kind == "customer").count();
    let suppliers = kinds.iter().filter(|kind| **kind == "supplier").count();
    assert!(
        (25..=40).contains(&(customers + suppliers)),
        "the day has {customers} customers and {suppliers} suppliers: {partners}"
    );
    assert!(customers >= 10 && suppliers >= 5, "{partners}");
    // With a day's work in it (spec 011, spec 148): orders confirmed and
    // invoices issued, one of them paid.
    let (_, orders) = at(
        &router,
        &host,
        "sales.orders",
        serde_json::json!({}),
        Some(&session),
    )
    .await;
    let confirmed = orders["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["state"] == "confirmed")
        .count();
    assert!(confirmed >= 1, "{orders}");
    let (_, invoices) = at(
        &router,
        &host,
        "invoice.invoices",
        serde_json::json!({}),
        Some(&session),
    )
    .await;
    assert!(
        invoices["rows"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()),
        "{invoices}"
    );

    // One at a time on this server: the second is refused, not queued.
    let (status, full) = send(door("POST", "lab.test")).await;
    assert_eq!(status, 429, "{full}");
    assert_eq!(full["code"], "demo.full");

    // Its day, passed: the sweep removes it — with every file kept in
    // it (the company, spec 021) — and its address answers
    // nothing afterwards.
    let key = host.trim_end_matches(".lab.test").replace('-', "_");
    let sandbox = xlarge_platform::db::TenantId::parse(&key).expect("a workspace");
    let inside = db.tenant(&sandbox).await.expect("its database");
    xlarge_platform::files::attach(
        &inside,
        &files,
        &sandbox,
        "visitor",
        xlarge_platform::files::NewAttachment {
            name: "visitor.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.7 a visitor's file".to_vec(),
            about: None,
            retention: xlarge_platform::files::Retention::Ordinary,
        },
    )
    .await
    .expect("a file in the sandbox");
    let prefix = xlarge_platform::files::prefix_of(&sandbox);
    // The visitor's file is there, beside whatever the day wrote, and the
    // sweep takes them all.
    let keys = files.keys(&prefix).await.expect("keys").len();
    assert!(keys >= 1, "the visitor's file, got {keys}");
    xlarge_platform::tenant::expire_at(
        &db,
        &key,
        chrono::Utc::now() - chrono::Duration::minutes(1),
    )
    .await
    .expect("a last day");
    assert_eq!(crate::demo::sweep(&db, &files).await.expect("swept"), 1);
    assert!(
        files.keys(&prefix).await.expect("keys").is_empty(),
        "a swept sandbox's files went with it"
    );
    // A sandbox's record goes with it, so its address can be made again
    // (spec 011); a business's deleted workspace keeps its record.
    let record = xlarge_platform::tenant::get(&db, &key).await;
    assert!(record.is_err(), "the sandbox's record is still here");
    let (status, gone) = at(
        &router,
        &host,
        "partners.list",
        serde_json::json!({}),
        Some(&session),
    )
    .await;
    assert_eq!(status, 404, "{gone}");
    assert_eq!(gone["code"], "workspace.unknown");
    // The address is free again: the next visitor gets it, and a new
    // workspace, not the last one's.
    let (status, again) = send(door("POST", "lab.test")).await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["host"], "demo-1.lab.test");
    let (status, _) = at(
        &router,
        &host,
        "partners.list",
        serde_json::json!({}),
        Some(&session),
    )
    .await;
    assert_eq!(
        status, 401,
        "the last visitor's session opens the new workspace"
    );
    let fresh = again["host"]
        .as_str()
        .expect("a host")
        .trim_end_matches(".lab.test")
        .replace('-', "_");
    xlarge_platform::tenant::expire_at(
        &db,
        &fresh,
        chrono::Utc::now() - chrono::Duration::minutes(1),
    )
    .await
    .expect("a last moment");
    assert_eq!(crate::demo::sweep(&db, &files).await.expect("swept"), 1);
    // And the workspaces a business keeps have no last day to reach.
    assert_eq!(crate::demo::sweep(&db, &files).await.expect("swept"), 0);
    assert_eq!(
        xlarge_platform::tenant::get(&db, "acme")
            .await
            .expect("acme")
            .state,
        "active"
    );
}

/// Ten minutes, then an hour with a code (spec 011): the clock the client
/// is told, the code sent to the address a visitor gives, a wrong one
/// refused, the right one keeping the sandbox for an hour from when it
/// was made, and the address kept as the privacy page says and forgotten
/// when asked.
#[tokio::test]
async fn a_visitor_keeps_their_sandbox_an_hour_with_the_code_sent_to_them() {
    let (router, db, _files) = many_at(Some(2)).await;
    let send = |method: &str,
                host: &str,
                path: &str,
                token: Option<&str>,
                body: Option<serde_json::Value>| {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", host)
            .header("content-type", "application/json");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let request = request
            .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
            .expect("a request");
        let router = router.clone();
        async move {
            let response = router.oneshot(request).await.expect("a response");
            let status = response.status().as_u16();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .expect("a body");
            (
                status,
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default(),
            )
        }
    };
    let (status, made) = send("POST", "lab.test", "/api/v1/demo", None, None).await;
    assert_eq!(status, 200, "{made}");
    let host = made["host"].as_str().expect("a host").to_string();
    let session = made["session"].as_str().expect("a session").to_string();
    let key = host.trim_end_matches(".lab.test").replace('-', "_");
    let (created, ends) = xlarge_platform::tenant::lifetime_of(&db, &key)
        .await
        .expect("read")
        .expect("a sandbox");
    // Ten minutes: the moment the record was written and the one the
    // server counted from are a few milliseconds apart.
    assert!(
        ((ends - created) - chrono::Duration::minutes(10))
            .num_seconds()
            .abs()
            <= 2,
        "{created} to {ends}"
    );

    // The clock the sandbox's own address is told, and the front
    // page's lifetimes.
    let (_, door) = send("GET", &host, "/api/v1/demo", None, None).await;
    assert_eq!(door["sandbox"]["extended"], false, "{door}");
    assert!(door["sandbox"]["askAt"].is_string(), "{door}");
    let (_, front) = send("GET", "lab.test", "/api/v1/demo", None, None).await;
    assert_eq!(front["minutes"], serde_json::json!([10, 60]), "{front}");
    assert!(front.get("sandbox").is_none(), "{front}");

    let email = format!("visitor-{}@example.com", key);
    // Only the visitor asks, only in a sandbox, only for an address.
    let (status, _) = send(
        "POST",
        &host,
        "/api/v1/demo/code",
        None,
        Some(serde_json::json!({ "email": email })),
    )
    .await;
    assert_eq!(status, 401);
    let (status, body) = send(
        "POST",
        &host,
        "/api/v1/demo/code",
        Some(&session),
        Some(serde_json::json!({ "email": "not an address" })),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "field.not_an_email");
    let (status, body) = send(
        "POST",
        "acme.lab.test",
        "/api/v1/demo/code",
        Some(&session),
        Some(serde_json::json!({ "email": email })),
    )
    .await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(body["code"], "demo.not_a_sandbox");

    let (status, body) = send(
        "POST",
        &host,
        "/api/v1/demo/code",
        Some(&session),
        Some(serde_json::json!({ "email": email.to_uppercase(), "news": true })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["minutes"], 10);
    let code = crate::demo::SENT
        .lock()
        .expect("the codes sent")
        .iter()
        .rev()
        .find(|(to, _)| *to == email)
        .map(|(_, code)| code.clone())
        .expect("a code went to the address, lower case");

    let wrong = if code == "000000" { "111111" } else { "000000" };
    let (status, body) = send(
        "POST",
        &host,
        "/api/v1/demo/extend",
        Some(&session),
        Some(serde_json::json!({ "code": wrong })),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "demo.wrong_code");
    let (status, body) = send(
        "POST",
        &host,
        "/api/v1/demo/extend",
        Some(&session),
        Some(serde_json::json!({ "code": code })),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let (_, ends) = xlarge_platform::tenant::lifetime_of(&db, &key)
        .await
        .expect("read")
        .expect("still a sandbox");
    assert_eq!(
        ends - created,
        chrono::Duration::minutes(60),
        "an hour from when it was made"
    );
    let (_, door) = send("GET", &host, "/api/v1/demo", None, None).await;
    assert_eq!(door["sandbox"]["extended"], true, "{door}");
    assert!(door["sandbox"]["askAt"].is_null(), "{door}");
    // A code is used once.
    let (status, body) = send(
        "POST",
        &host,
        "/api/v1/demo/extend",
        Some(&session),
        Some(serde_json::json!({ "code": code })),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "demo.no_code");

    // Five wrong codes end a code, and a sandbox asks for three at most.
    for _ in 0..2 {
        let (status, body) = send(
            "POST",
            &host,
            "/api/v1/demo/code",
            Some(&session),
            Some(serde_json::json!({ "email": email })),
        )
        .await;
        assert_eq!(status, 200, "{body}");
    }
    let fresh = crate::demo::SENT
        .lock()
        .expect("the codes sent")
        .iter()
        .rev()
        .find(|(to, _)| *to == email)
        .map(|(_, code)| code.clone())
        .expect("a code");
    let wrong = if fresh == "000000" {
        "111111"
    } else {
        "000000"
    };
    let mut last = serde_json::Value::Null;
    for _ in 0..crate::demo::CODE_TRIES {
        last = send(
            "POST",
            &host,
            "/api/v1/demo/extend",
            Some(&session),
            Some(serde_json::json!({ "code": wrong })),
        )
        .await
        .1;
    }
    assert_eq!(last["code"], "demo.code_used_up", "{last}");
    let (status, body) = send(
        "POST",
        &host,
        "/api/v1/demo/extend",
        Some(&session),
        Some(serde_json::json!({ "code": fresh })),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(
        body["code"], "demo.no_code",
        "the right code, after the fifth wrong one"
    );
    let (status, body) = send(
        "POST",
        &host,
        "/api/v1/demo/code",
        Some(&session),
        Some(serde_json::json!({ "email": email })),
    )
    .await;
    assert_eq!(status, 429, "{body}");
    assert_eq!(body["code"], "demo.too_many_codes");

    // The address, with the news the visitor asked for; forgotten when
    // asked, and a year on.
    assert_eq!(
        xlarge_platform::leads::counted(&db).await.expect("counted"),
        (1, 1)
    );
    assert_eq!(
        xlarge_platform::leads::forget(&db, &email)
            .await
            .expect("forgotten"),
        1
    );
    assert_eq!(
        xlarge_platform::leads::counted(&db).await.expect("counted"),
        (0, 0)
    );
    xlarge_platform::leads::keep(&db, &email, false)
        .await
        .expect("kept");
    assert_eq!(
        xlarge_platform::leads::sweep(&db, chrono::Utc::now() + chrono::Duration::days(364))
            .await
            .expect("swept"),
        0
    );
    assert_eq!(
        xlarge_platform::leads::sweep(&db, chrono::Utc::now() + chrono::Duration::days(366))
            .await
            .expect("swept"),
        1
    );
}
