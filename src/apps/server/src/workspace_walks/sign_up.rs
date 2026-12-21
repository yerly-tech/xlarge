//! Signing up at the bare domain: the form's needs, the code, the workspace with its free modules, the edge, and the address and day filled.
#![cfg(test)]

use crate::walk_helpers::*;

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
