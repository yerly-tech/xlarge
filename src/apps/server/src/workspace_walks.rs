//! The walks of one server and many workspaces, the demo's sandboxes, signing up (they lived in `http.rs` until spec 087).
#![cfg(test)]

use crate::walk_helpers::*;

/// The phase-3 audit: strangers with no session — slow bodies at the
/// sign-in door — held every turn a workspace had, so its own people
/// waited and were told the workspace was busy. Strangers have their own
/// few now: with every one of them held, a signed-in person is answered
/// at once.
#[tokio::test]
async fn strangers_holding_every_turn_they_have_do_not_keep_a_workspace_s_people_waiting() {
    let turns = crate::workspaces::Turns::default();
    let (router, _db, _files) = many_at_with(None, turns.clone()).await;
    let (status, grant) = at(
        &router,
        "acme.lab.test",
        "auth.sign_in",
        serde_json::json!({ "email": "owner@example.com", "password": "a long enough password" }),
        None,
    )
    .await;
    assert_eq!(status, 200, "{grant}");
    let token = grant["token"].as_str().expect("a session").to_string();
    let acme = TenantId::parse("acme").expect("a key");
    let strangers = turns.of(&acme, false);
    let _held = strangers
        .clone()
        .try_acquire_many_owned(u32::try_from(crate::workspaces::STRANGERS).expect("a few"))
        .expect("every stranger's turn");
    // Waiting behind the strangers, who never let go, ends as
    // `workspace.busy`: the answer is the proof, not how long it took.
    let (status, answer) = at(
        &router,
        "acme.lab.test",
        "partners.list",
        serde_json::json!({}),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{answer}");
}

/// A workspace that is not open answers at its address as one that never
/// was: a stranger there learns neither that it exists nor how its
/// account stands (the phase-3 audit).
#[tokio::test]
async fn a_closed_workspace_answers_as_one_that_never_was() {
    let (router, db, _files) = many_at(None).await;
    let sign_in = serde_json::json!({ "email": "owner@example.com",
                                      "password": "a long enough password" });
    let (_, nobody) = at(
        &router,
        "nobody.lab.test",
        "auth.sign_in",
        sign_in.clone(),
        None,
    )
    .await;
    xlarge_platform::tenant::set_state(&db, "acme", xlarge_platform::tenant::State::Suspended)
        .await
        .expect("suspended");
    let (status, closed) = at(&router, "acme.lab.test", "auth.sign_in", sign_in, None).await;
    assert_eq!(status, 404, "{closed}");
    assert_eq!(
        closed, nobody,
        "a closed workspace answered differently from none"
    );
}

/// Spec 004 §3: one server answers for two workspaces at once, each
/// request reaching its own by the address it arrived at, and a request for
/// a workspace that does not exist is refused by code.
// invariant 18
#[tokio::test]
async fn one_server_answers_for_each_workspace_at_its_own_address() {
    let (router, _db, _files) = many_at(None).await;
    let sign_in = serde_json::json!({ "email": "owner@example.com",
                                      "password": "a long enough password" });
    let mut tokens = std::collections::BTreeMap::new();
    for (host, name) in [
        ("acme.lab.test", "Acme's customer"),
        ("globex.lab.test:3001", "Globex's customer"),
    ] {
        let (status, grant) = at(&router, host, "auth.sign_in", sign_in.clone(), None).await;
        assert_eq!(status, 200, "{host}: {grant}");
        let token = grant["token"].as_str().expect("a token").to_string();
        let (status, made) = at(
            &router,
            host,
            "partners.create",
            serde_json::json!({ "name": name }),
            Some(&token),
        )
        .await;
        assert_eq!(status, 200, "{host}: {made}");
        tokens.insert(host, token);
    }
    // Each reads its own rows and nobody else's.
    for (host, own, other) in [
        ("acme.lab.test", "Acme's customer", "Globex's customer"),
        (
            "globex.lab.test:3001",
            "Globex's customer",
            "Acme's customer",
        ),
    ] {
        let (status, listed) = at(
            &router,
            host,
            "partners.list",
            serde_json::json!({}),
            Some(&tokens[host]),
        )
        .await;
        assert_eq!(status, 200, "{host}: {listed}");
        let names: Vec<&str> = listed["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .filter_map(|row| row["name"].as_str())
            .collect();
        assert!(names.contains(&own), "{host}: {names:?}");
        assert!(!names.contains(&other), "{host} sees {other}: {names:?}");
    }
    // A session is its workspace's: carried to the other address it opens
    // nothing, because it is not in that workspace's database at all.
    let (status, refused) = at(
        &router,
        "globex.lab.test",
        "partners.list",
        serde_json::json!({}),
        Some(&tokens["acme.lab.test"]),
    )
    .await;
    assert_eq!(status, 401, "{refused}");
    // A workspace nobody has, a host outside the domain and the bare
    // domain itself are all the same refusal, and none of them reaches a
    // workspace's door.
    for host in [
        "nobody.lab.test",
        "acme.other.test",
        "lab.test",
        "a.b.lab.test",
    ] {
        let (status, refused) = at(&router, host, "auth.sign_in", sign_in.clone(), None).await;
        assert_eq!(status, 404, "{host}: {refused}");
        assert_eq!(refused["code"], "workspace.unknown", "{host}");
    }
}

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

/// **Signing up with a personal address** (spec 084): the bare domain of
/// a server with a free list and the terms says what its form needs, and
/// nothing anywhere else; an unreachable or throwaway address, terms not
/// accepted, a name taken or the service's own are refused before any
/// code is sent; the code brought back makes the workspace as its kind
/// with only the free modules, its owner the address, signed in at its own
/// address, the terms' version in its own chain; the edge is told yes for
/// its name and no for any other; and the address, then the day, are
/// full.
#[tokio::test]
async fn a_company_address_signs_up_and_opens_its_workspace_with_the_free_modules() {
    no_network();
    let db = Db::in_memory().await.expect("a database");
    let files = xlarge_platform::files::Store::in_memory();
    let free: Vec<String> = [
        "partners",
        "products",
        "uom",
        "tax",
        "currency",
        "sales",
        "stock",
        "purchase",
        "invoice",
        "documents",
        "employees",
        "departments",
    ]
    .map(String::from)
    .to_vec();
    xlarge_platform::tenant::migrate(&db)
        .await
        .expect("migrated");
    xlarge_platform::entitlement::keep_free(&db, Some(&free))
        .await
        .expect("kept");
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
    .expect("a workspace");
    let router = router(Api {
        db: db.clone(),
        files: files.clone(),
        registry: modules::registry().expect("a registry"),
        served: crate::workspaces::Served::ByHost {
            domain: "xl.test".into(),
        },
        turns: crate::workspaces::Turns::default(),
        demo: None,
        sign_up: Some(
            crate::sign_up::SignUp::new("2026-10-12".into(), "https://legal.test/xl/".into(), 2)
                .with_mail_lookup(std::sync::Arc::new(|domain| {
                    Box::pin(async move { domain != "missing.test" })
                })),
        ),
        client_header: None,
        legal: None,
        site_domain: None,
    });
    let send = |method: &str, host: &str, path: &str, body: Option<serde_json::Value>| {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("host", host)
            .header("content-type", "application/json")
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
    // turkish-on-purpose: a Turkish company's name and its person's, as they write them.
    let asking = |email: &str, workspace: &str, terms: &str| {
        serde_json::json!({
            "email": email, "name": "Ayşe Kaya", "company": "Beta Kimya A.Ş.",
            "workspace": workspace, "kind": "retail", "country": "tr", "taxNumber": "1234567890", "terms": terms,
        })
    };
    let code_for = |email: &str| {
        crate::sign_up::SENT
            .lock()
            .expect("the codes")
            .iter()
            .rev()
            .find(|(to, _)| to == email)
            .map(|(_, code)| code.clone())
    };

    // Only at the bare domain.
    let (status, _) = send("GET", "acme.xl.test", "/api/v1/sign-up", None).await;
    assert_eq!(status, 404);
    let (status, about) = send("GET", "xl.test", "/api/v1/sign-up", None).await;
    assert_eq!(status, 200, "{about}");
    assert_eq!(about["terms"], "2026-10-12");
    assert_eq!(about["legal"], "https://legal.test/xl");
    assert_eq!(about["domain"], "xl.test");
    assert_eq!(about["full"], false);
    assert!(about["kinds"].to_string().contains("\"retail\""), "{about}");

    // Refused before a code.
    for (email, workspace, terms, refused) in [
        (
            "ayse@missing.test",
            "beta-lab",
            "2026-10-12",
            "sign_up.no_mail",
        ),
        (
            "ayse@mailinator.com",
            "beta-lab",
            "2026-10-12",
            "sign_up.disposable",
        ),
        ("ayse@beta-kimya.com.tr", "beta-lab", "", "sign_up.terms"),
        (
            "ayse@beta-kimya.com.tr",
            "beta-lab",
            "2026-01-01",
            "sign_up.terms",
        ),
        (
            "ayse@beta-kimya.com.tr",
            "acme",
            "2026-10-12",
            "sign_up.name_taken",
        ),
        (
            "ayse@beta-kimya.com.tr",
            "www",
            "2026-10-12",
            "sign_up.name_taken",
        ),
        (
            "ayse@beta-kimya.com.tr",
            "beta_lab",
            "2026-10-12",
            "sign_up.bad_name",
        ),
    ] {
        let (status, body) = send(
            "POST",
            "xl.test",
            "/api/v1/sign-up/code",
            Some(asking(email, workspace, terms)),
        )
        .await;
        assert!(status >= 400, "{email} {workspace}: {body}");
        assert_eq!(body["code"], refused, "{email} {workspace}: {body}");
        assert_eq!(code_for(email), None, "no code went to {email}");
    }

    // The code, a wrong one, the right one.
    let (status, sent) = send(
        "POST",
        "xl.test",
        "/api/v1/sign-up/code",
        Some(asking("Ayse@Beta-Kimya.com.tr", "Beta-Lab", "2026-10-12")),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    let code = code_for("ayse@beta-kimya.com.tr").expect("a code");
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let (status, body) = send(
        "POST",
        "xl.test",
        "/api/v1/sign-up",
        Some(serde_json::json!({ "email": "ayse@beta-kimya.com.tr", "code": wrong })),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "sign_up.wrong_code");
    let (status, made) = send(
        "POST",
        "xl.test",
        "/api/v1/sign-up",
        Some(serde_json::json!({ "email": "ayse@beta-kimya.com.tr", "code": code })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    assert_eq!(made["host"], "beta-lab.xl.test");
    let session = made["session"].as_str().expect("a session").to_string();

    // Its owner is in, at its own address: the free part of a shop, its
    // till paid.
    let (status, modules) = at(
        &router,
        "beta-lab.xl.test",
        "workspace.modules",
        serde_json::json!({}),
        Some(&session),
    )
    .await;
    assert_eq!(status, 200, "{modules}");
    let state = |key: &str| {
        modules["modules"]
            .as_array()
            .expect("modules")
            .iter()
            .find(|row| row["id"] == key)
            .unwrap_or_else(|| panic!("{key}"))["state"]
            .clone()
    };
    assert_eq!(state("pos"), "paid");
    assert_eq!(state("partners"), "on");
    let live = xlarge_platform::entitlement::live(&db, "beta_lab")
        .await
        .expect("live");
    assert!(live.iter().all(|key| free.contains(key)), "{live:?}");
    let handle = db
        .tenant(&TenantId::parse("beta_lab").expect("a key"))
        .await
        .expect("a handle");
    let owner = identity::get_user(&handle, "ayse@beta-kimya.com.tr")
        .await
        .expect("its owner");
    assert_eq!(owner.role, "owner");
    // turkish-on-purpose: the name as the person wrote it.
    assert_eq!(owner.name, "Ayşe Kaya");
    let tenant = xlarge_platform::tenant::get(&db, "beta_lab")
        .await
        .expect("its record");
    // turkish-on-purpose: the company's name as it was written.
    assert_eq!(tenant.name, "Beta Kimya A.Ş.");
    assert_eq!(tenant.state, "active");
    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    let signed = entries
        .iter()
        .find(|entry| entry.action == "workspace.signed_up")
        .expect("the terms in its chain");
    assert_eq!(signed.input.as_ref().expect("input")["terms"], "2026-10-12");

    // The edge: yes for its name, no for anything else.
    for (asked, answer) in [
        ("beta-lab.xl.test", 200),
        ("BETA-LAB.xl.test.", 200),
        ("nobody.xl.test", 404),
        ("beta-lab.evil.test", 404),
        ("xl.test", 404),
        ("a.beta-lab.xl.test", 404),
    ] {
        let (status, _) = send(
            "GET",
            "edge.internal",
            &format!("/edge/ask?domain={asked}"),
            None,
        )
        .await;
        assert_eq!(status, answer, "{asked}");
    }

    // The same address again, then a personal address, then the
    // day is full.
    let (_, body) = send(
        "POST",
        "xl.test",
        "/api/v1/sign-up/code",
        Some(asking("ayse@beta-kimya.com.tr", "beta-two", "2026-10-12")),
    )
    .await;
    assert_eq!(body["code"], "sign_up.address_taken", "{body}");
    let (status, sent) = send(
        "POST",
        "xl.test",
        "/api/v1/sign-up/code",
        Some(asking("mehmet@gmail.com", "beta-two", "2026-10-12")),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    let code = code_for("mehmet@gmail.com").expect("a code");
    let (status, made) = send(
        "POST",
        "xl.test",
        "/api/v1/sign-up",
        Some(serde_json::json!({ "email": "mehmet@gmail.com", "code": code })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let (_, body) = send(
        "POST",
        "xl.test",
        "/api/v1/sign-up/code",
        Some(asking("zeynep@gamma.com", "gamma", "2026-10-12")),
    )
    .await;
    assert_eq!(body["code"], "sign_up.day_full", "{body}");
    let (_, about) = send("GET", "xl.test", "/api/v1/sign-up", None).await;
    assert_eq!(about["full"], true);
}

/// A café's sandbox, then switching roles in it and ending it (spec 132):
/// the café's modules and its menu, the front door's sectors, the owner's
/// menu and staff's in one sandbox, and, ended, the workspace gone and its
/// token opening nothing.
#[tokio::test]
async fn a_cafe_s_sandbox_switches_roles_and_ends_at_once() {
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
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 22)
                .await
                .expect("a body");
            (
                status,
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap_or_default(),
            )
        }
    };
    // The front door says which sectors a sandbox can be: every kind the
    // build knows, the ones it brings with its own code first (spec 207
    // step 1.2), then the fifteen the presets declare.
    let (_, front) = send("GET", "lab.test", "/api/v1/demo", None, None).await;
    let sectors: Vec<&str> = front["sectors"]
        .as_array()
        .expect("sectors")
        .iter()
        .filter_map(|one| one.as_str())
        .collect();
    let known: Vec<String> = crate::workspace::kinds()
        .expect("the kinds")
        .into_iter()
        .map(|kind| kind.key)
        .collect();
    assert_eq!(sectors, known, "{sectors:?}");
    let own = crate::kinds::all();
    assert_eq!(sectors.len(), own.len() + 15, "{sectors:?}");
    let app_keys = |offer: &serde_json::Value| -> Vec<String> {
        offer["apps"]
            .as_array()
            .expect("apps")
            .iter()
            .filter_map(|row| row["key"].as_str().map(str::to_string))
            .collect()
    };
    // Each kind's list and button come from the door, not from the page.
    // The kind's own app is what the list shows first.
    let offers = front["offers"].as_array().expect("offers");
    assert_eq!(offers.len(), sectors.len(), "{offers:?}");
    for (at, kind) in own.iter().enumerate() {
        let key = kind.preset().expect("its preset").key;
        assert_eq!(offers[at]["key"], key.as_str());
        assert_eq!(offers[at]["button"], kind.button().as_str());
        let apps = app_keys(&offers[at]);
        assert_eq!(
            apps.first().map(String::as_str),
            Some(kind.group()),
            "{key}'s list: {apps:?}"
        );
    }
    let cafe = offers
        .iter()
        .find(|offer| offer["key"] == "cafe")
        .expect("a café");
    assert_eq!(cafe["button"], "demo.action.open.cafe");
    let cafe_apps = app_keys(cafe);
    assert_eq!(cafe_apps.first().map(String::as_str), Some("pos"));
    assert!(
        cafe_apps
            .iter()
            .all(|key| !crate::kinds::in_an_own_group(key)),
        "the café's list: {cafe_apps:?}"
    );
    let workshop = offers
        .iter()
        .find(|offer| offer["key"] == "workshop")
        .expect("a workshop");
    assert_eq!(workshop["button"], "demo.action.open.workshop");
    assert_ne!(app_keys(workshop), cafe_apps);
    let (status, refused) = send(
        "POST",
        "lab.test",
        "/api/v1/demo",
        None,
        Some(serde_json::json!({ "kind": "spaceport" })),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("demo.no_such_sector"))
    );

    // A café, its menu in Turkish.
    let (status, made) = send(
        "POST",
        "lab.test",
        "/api/v1/demo",
        None,
        Some(serde_json::json!({ "kind": "cafe", "language": "tr" })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let host = made["host"].as_str().expect("a host").to_string();
    let owner = made["session"].as_str().expect("a session").to_string();
    let key = host.trim_end_matches(".lab.test").replace('-', "_");
    let action = |token: &str, name: &str, context: serde_json::Value| {
        let host = host.clone();
        let token = token.to_string();
        let name = name.to_string();
        let send = &send;
        async move {
            send(
                "POST",
                &host,
                "/api/v1/action",
                Some(&token),
                Some(serde_json::json!({ "surfaceId": "", "action": name, "context": context })),
            )
            .await
        }
    };
    let (status, menu) = action(&owner, "products.list", serde_json::json!({})).await;
    assert_eq!(status, 200, "{menu}");
    let names: Vec<&str> = menu["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    // turkish-on-purpose: the café's menu in the language it was asked in.
    assert!(
        names.contains(&"Türk kahvesi") && names.contains(&"Simit"),
        "{names:?}"
    );
    let (_, shell) = action(&owner, "shell.describe", serde_json::json!({})).await;
    let screens = shell["nav"].to_string();
    assert!(screens.contains("partners.list"), "{screens}");
    // Not a screen of a module a vertical keeps to its own kind.
    for manifest in modules::manifests().expect("the manifests") {
        if crate::kinds::in_an_own_group(&manifest.group) {
            assert!(
                !screens.contains(&format!("{}.", manifest.key)),
                "{}: {screens}",
                manifest.key
            );
        }
    }
    assert_eq!(shell["person"]["role"], "owner");
    let owner_menu = shell["nav"].as_array().map_or(0, Vec::len);

    // A ticket for listening is no session: it switches nobody and ends no
    // sandbox, and the owner's session goes on.
    let (status, ticket) = action(&owner, "notify.ticket", serde_json::json!({})).await;
    assert_eq!(status, 200, "{ticket}");
    let ticket = ticket["ticket"].as_str().expect("a ticket").to_string();
    for (path, body) in [
        (
            "/api/v1/demo/switch",
            Some(serde_json::json!({ "role": "staff" })),
        ),
        ("/api/v1/demo/end", None),
    ] {
        let (status, refused) = send("POST", &host, path, Some(&ticket), body).await;
        assert_eq!(
            (status, refused["code"].as_str()),
            (403, Some("identity.not_a_session")),
            "{path}"
        );
    }
    assert!(xlarge_platform::tenant::get(&db, &key).await.is_ok());
    let (status, _) = action(&owner, "shell.describe", serde_json::json!({})).await;
    assert_eq!(status, 200, "the owner's session goes on");

    // Switched to staff in the same sandbox: staff's menu, and the owner's
    // session ended.
    let (status, switched) = send(
        "POST",
        &host,
        "/api/v1/demo/switch",
        Some(&owner),
        Some(serde_json::json!({ "role": "staff" })),
    )
    .await;
    assert_eq!(status, 200, "{switched}");
    let staff = switched["session"].as_str().expect("a session").to_string();
    let (_, shell) = action(&staff, "shell.describe", serde_json::json!({})).await;
    assert_eq!(shell["person"]["role"], "staff");
    assert!(shell["nav"].as_array().map_or(0, Vec::len) < owner_menu);
    let (status, _) = action(&owner, "shell.describe", serde_json::json!({})).await;
    assert_eq!(status, 401, "the owner's session ended");
    // And back to the owner; no such role is refused.
    let (status, refused) = send(
        "POST",
        &host,
        "/api/v1/demo/switch",
        Some(&staff),
        Some(serde_json::json!({ "role": "emperor" })),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("demo.no_such_role"))
    );
    let (_, back) = send(
        "POST",
        &host,
        "/api/v1/demo/switch",
        Some(&staff),
        Some(serde_json::json!({ "role": "owner" })),
    )
    .await;
    let owner = back["session"].as_str().expect("a session").to_string();

    // Ended: the workspace is gone, its token opens nothing, and its
    // address is free again.
    let (status, ended) = send("POST", &host, "/api/v1/demo/end", Some(&owner), None).await;
    assert_eq!(status, 200, "{ended}");
    assert!(xlarge_platform::tenant::get(&db, &key).await.is_err());
    let (status, _) = action(&owner, "shell.describe", serde_json::json!({})).await;
    assert_ne!(status, 200);
    let (status, again) = send("POST", "lab.test", "/api/v1/demo", None, None).await;
    assert_eq!(status, 200, "{again}");
}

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
    demo.start_pool(&db, &files).await.expect("start producer");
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
