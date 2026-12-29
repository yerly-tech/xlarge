//! A café's sandbox: the front door's sectors and offers, the café's menu, switching roles and ending it.
#![cfg(test)]

use crate::walk_helpers::*;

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

    // A leave asked for in the sandbox lends the visitor's approvals.
    xlarge_platform::entitlement::grant(&db, &key, "attendance", None, None)
        .await
        .expect("attendance is on");
    // The café does not come with it, so its tables are made too.
    let sandbox = xlarge_platform::db::TenantId::parse(&key).expect("a workspace");
    let handle = db.tenant(&sandbox).await.expect("the sandbox");
    xlarge_module_attendance::migrate(&handle)
        .await
        .expect("its tables");
    let asking = serde_json::json!({ "kind": "sick", "from": "2099-06-15", "to": "2099-06-19",
        "delegate": "manager.demo@example.com" });
    let (status, asked) = action(&owner, "attendance.ask_leave", asking).await;
    assert_eq!(
        (status, &asked["lends"]),
        (200, &serde_json::json!(true)),
        "{asked}"
    );
    let at = serde_json::json!({ "id": asked["id"], "version": asked["version"] });
    let (status, approved) = action(&owner, "attendance.approve", at).await;
    assert_eq!(
        (status, approved["state"].as_str()),
        (200, Some("approved"))
    );
    assert_eq!(approved["lendsNothing"], false, "{approved}");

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
