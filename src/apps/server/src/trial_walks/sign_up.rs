use super::*;

/// A price, a currency or a list version sent with the code is not kept and
/// is not answered. The apps are. Any other unknown field is still refused.
#[tokio::test]
async fn a_price_sent_with_the_code_is_ignored() {
    no_network();
    let db = Db::in_memory().await.expect("a database");
    tenant::migrate(&db).await.expect("migrated");
    let sign_up = crate::sign_up::SignUp::new(TERMS.into(), "https://legal.test/xl/".into(), 10)
        .with_mail_lookup(std::sync::Arc::new(|_| Box::pin(async { true })))
        .with_plans(true);
    let router = router(Api {
        db: db.clone(),
        files: xlarge_platform::files::Store::in_memory(),
        registry: modules::registry().expect("a registry"),
        served: crate::workspaces::Served::ByHost {
            domain: "xl.test".into(),
        },
        turns: crate::workspaces::Turns::default(),
        demo: None,
        sign_up: Some(sign_up.clone()),
        client_header: None,
        legal: None,
        site_domain: None,
    });
    let (status, sent) = send(
        &router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": "price@beta-kimya.com.tr",
            "name": "Ayse Kaya",
            "company": "Beta Kimya",
            "workspace": "no-price",
            "apps": ["sales", "pos"],
            "country": "tr", "taxNumber": "1234567890",
            "terms": TERMS,
            "price": { "month": 1 },
            "currency": "EUR",
            "version": 99,
            "priceVersion": 99,
        })),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    assert_eq!(sent["sent"], true);
    assert!(sent.get("price").is_none(), "{sent}");
    assert!(sent.get("currency").is_none(), "{sent}");
    assert!(sent.get("version").is_none(), "{sent}");
    assert_eq!(
        sign_up.apps_waiting("price@beta-kimya.com.tr").as_deref(),
        Some(["sales".to_string(), "pos".to_string()].as_slice())
    );

    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": "noted@beta-kimya.com.tr",
            "company": "Beta Kimya",
            "workspace": "noted-one",
            "apps": ["sales"],
            "terms": TERMS,
            "note": "a price in disguise",
        })),
    )
    .await;
    assert!(status >= 400, "{refused}");
    assert_eq!(refused["code"], "action.bad_input", "{refused}");
    assert_eq!(sign_up.apps_waiting("noted@beta-kimya.com.tr"), None);

    // A foreign registration still requires a tax number.
    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": "de@beta-kimya.com.tr",
            "company": "Beta Kimya",
            "workspace": "german",
            "country": "de",
            "terms": TERMS,
        })),
    )
    .await;
    assert!(status >= 400, "{refused}");
    assert_eq!(refused["code"], "sign_up.bad_tax", "{refused}");
    assert_eq!(refused["field"], "taxNumber", "{refused}");
    assert_eq!(code_for("de@beta-kimya.com.tr"), None);
    assert!(tenant::get(&db, "german").await.is_err());
}

/// The picked apps stay with the code (spec 173). A wrong code leaves them.
/// Asking again replaces them. An empty list is the core only, and an
/// omitted list keeps the kind. An unknown app, or one the plan does not
/// include, is refused before a code is sent. The code step sends only the
/// address and the code. The trial that opens has exactly that list on, and
/// Abonelik shows those apps, their published month, and nothing due.
#[tokio::test]
async fn the_list_rides_with_the_code_and_the_trial_opens_on_it() {
    no_network();
    let db = Db::in_memory()
        .await
        .expect("a database")
        .with_clock(Clock::fixed(STARTED).expect("a clock"));
    tenant::migrate(&db).await.expect("migrated");
    let platform = db.platform().await.expect("platform");
    let catalog = xlarge_catalog::apps::catalog();
    let known = xlarge_platform::prices::Known {
        apps: catalog.apps.iter().map(|app| app.key.clone()).collect(),
        bundles: xlarge_catalog::apps::declared_bundles()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    };
    xlarge_platform::prices::save_draft(
        &platform,
        xlarge_platform::prices::ListDraft {
            currency_source: "USD".into(),
            cap_usd: 100_000,
            cap_lira: 100_000,
            cap_eur: 100_000,
            proposed_by: "agent".into(),
            sources: None,
            note: None,
            lines: vec![xlarge_platform::prices::LineDraft {
                app: Some("visitors".into()),
                bundle: None,
                usd: 700,
                lira: 34_900,
                eur: 650,
                outside_cap: false,
            }],
        },
        &known,
        "test",
    )
    .await
    .expect("a draft");
    xlarge_platform::prices::publish(&platform, 1, "seed")
        .await
        .expect("published");

    let sign_up = crate::sign_up::SignUp::new(TERMS.into(), "https://legal.test/xl/".into(), 10)
        .with_mail_lookup(std::sync::Arc::new(|_| Box::pin(async { true })))
        .with_plans(true);
    let router = router(Api {
        db: db.clone(),
        files: xlarge_platform::files::Store::in_memory(),
        registry: modules::registry().expect("a registry"),
        served: crate::workspaces::Served::ByHost {
            domain: "xl.test".into(),
        },
        turns: crate::workspaces::Turns::default(),
        demo: None,
        sign_up: Some(sign_up.clone()),
        client_header: None,
        legal: None,
        site_domain: None,
    });
    let (status, about) = send(&router, "GET", "/api/v1/sign-up", None).await;
    assert_eq!(status, 200, "{about}");
    let cafe: Vec<String> = about["kindApps"]["cafe"]
        .as_array()
        .expect("the cafe")
        .iter()
        .map(|app| app.as_str().expect("a key").to_string())
        .collect();
    assert!(cafe.iter().any(|app| app == "pos"), "{cafe:?}");

    let (status, refused) = ask_for(
        &router,
        "none@beta-kimya.com.tr",
        "no-such",
        json!({ "apps": ["not-an-app"] }),
    )
    .await;
    assert!(status >= 400, "{refused}");
    assert_eq!(refused["code"], "sign_up.no_such_app", "{refused}");
    assert_eq!(code_for("none@beta-kimya.com.tr"), None);
    assert_eq!(sign_up.apps_waiting("none@beta-kimya.com.tr"), None);
    assert!(tenant::get(&db, "no_such").await.is_err());

    let (status, refused) = ask_for(
        &router,
        "plan@beta-kimya.com.tr",
        "not-plan",
        json!({ "kind": "cafe", "apps": ["accreditation"] }),
    )
    .await;
    assert!(status >= 400, "{refused}");
    assert_eq!(refused["code"], "sign_up.not_in_this_plan", "{refused}");
    assert_eq!(code_for("plan@beta-kimya.com.tr"), None);
    assert_eq!(sign_up.apps_waiting("plan@beta-kimya.com.tr"), None);
    assert!(tenant::get(&db, "not_plan").await.is_err());

    let (status, sent) = ask_for(
        &router,
        "pick@beta-kimya.com.tr",
        "picked-one",
        json!({ "apps": ["sales", "quality"], "language": "en" }),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    assert!(sent.get("apps").is_none(), "{sent}");
    assert!(sent.get("price").is_none(), "{sent}");
    assert_eq!(
        sign_up.apps_waiting("pick@beta-kimya.com.tr").as_deref(),
        Some(["sales".to_string(), "quality".to_string()].as_slice())
    );
    let first = code_for("pick@beta-kimya.com.tr").expect("the first code");
    let wrong = if first == "000000" {
        "111111"
    } else {
        "000000"
    };

    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({
            "email": "pick@beta-kimya.com.tr",
            "code": wrong,
            "apps": ["pos"],
        })),
    )
    .await;
    assert!(status >= 400, "{refused}");
    assert_eq!(refused["code"], "action.bad_input", "{refused}");
    assert_eq!(
        sign_up.apps_waiting("pick@beta-kimya.com.tr").as_deref(),
        Some(["sales".to_string(), "quality".to_string()].as_slice())
    );

    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({ "email": "pick@beta-kimya.com.tr", "code": wrong })),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "sign_up.wrong_code", "{refused}");
    assert_eq!(
        sign_up.apps_waiting("pick@beta-kimya.com.tr").as_deref(),
        Some(["sales".to_string(), "quality".to_string()].as_slice())
    );

    let (status, sent) = ask_for(
        &router,
        "pick@beta-kimya.com.tr",
        "picked-desk",
        json!({ "apps": ["visitors"], "language": "en" }),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    assert_eq!(
        sign_up.apps_waiting("pick@beta-kimya.com.tr").as_deref(),
        Some(["visitors".to_string()].as_slice())
    );
    let second = code_for("pick@beta-kimya.com.tr").expect("the new code");
    assert_ne!(first, second);

    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({ "email": "pick@beta-kimya.com.tr", "code": first })),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "sign_up.wrong_code", "{refused}");
    assert_eq!(
        sign_up.apps_waiting("pick@beta-kimya.com.tr").as_deref(),
        Some(["visitors".to_string()].as_slice())
    );

    let (status, made) = send(
        &router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({ "email": "pick@beta-kimya.com.tr", "code": second })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    assert_eq!(sign_up.apps_waiting("pick@beta-kimya.com.tr"), None);
    let host = made["host"].as_str().expect("a host");
    assert!(host.contains("picked-desk"), "{host}");
    let token = made["session"].as_str().expect("a session");
    let opened = tenant::get(&db, "picked_desk")
        .await
        .expect("the workspace");
    assert_eq!(opened.state().expect("a state"), State::Trial);
    let plan = plan::of(&platform, "picked_desk")
        .await
        .expect("read")
        .expect("a plan");
    assert_eq!(plan.plan, "standart");
    assert_eq!(plan.trial_ends.as_deref(), Some("2026-11-22"));
    let live = entitlement::live(&db, "picked_desk").await.expect("live");
    assert!(live.contains("visitors"), "{live:?}");
    assert!(live.contains("partners"), "{live:?}");
    assert!(!live.contains("sales"), "{live:?}");
    assert!(!live.contains("quality"), "{live:?}");
    let billing = xlarge_platform::prices::billing_of(&platform, "picked_desk")
        .await
        .expect("read")
        .expect("billing");
    assert_eq!(billing.apps, vec!["visitors".to_string()]);
    assert_eq!(billing.currency.as_deref(), Some("USD"));
    assert_eq!(billing.country.as_deref(), Some("US"));
    assert_eq!(billing.price_version, Some(1));

    let (status, modules) = at(&router, host, "workspace.modules", json!({}), Some(token)).await;
    assert_eq!(status, 200, "{modules}");
    let app_state = |key: &str| {
        modules["apps"]
            .as_array()
            .and_then(|apps| apps.iter().find(|app| app["id"] == key))
            .and_then(|app| app["state"].as_str())
            .unwrap_or("")
            .to_string()
    };
    assert_eq!(app_state("visitors"), "on");
    assert_eq!(app_state("sales"), "off");
    assert_eq!(app_state("quality"), "off");
    let partners = modules["modules"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == "partners"))
        .expect("the core");
    assert_eq!(partners["state"], "on");
    assert!(
        modules["apps"]
            .as_array()
            .is_some_and(|apps| apps.iter().all(|app| app["id"] != "partners")),
        "{modules}"
    );

    let (status, shown) = at(
        &router,
        host,
        "workspace.subscription",
        json!({}),
        Some(token),
    )
    .await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["billed"], true, "{shown}");
    assert_eq!(shown["currency"], "USD");
    assert_eq!(shown["monthly"], "0.00 USD");
    assert_eq!(shown["monthVat"], "0.00 USD");
    assert_eq!(shown["monthTotal"], "0.00 USD");
    assert_eq!(shown["vatPercent"], "20");
    let lines = shown["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 1, "{shown}");
    assert_eq!(lines[0]["name"], "app.visitors.name");
    assert_eq!(lines[0]["kind"], "trial");
    assert_eq!(lines[0]["price"], "7.00 USD");
    assert_eq!(lines[0]["days"], "30");

    let (status, sent) = ask_for(
        &router,
        "empty@gmail.com",
        "core-only",
        json!({ "taxNumber": "0010000009", "kind": "cafe", "apps": [], "language": "tr" }),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    assert_eq!(
        sign_up.apps_waiting("empty@gmail.com").as_deref(),
        Some([].as_slice())
    );
    let code = code_for("empty@gmail.com").expect("a code");
    let (status, made) = send(
        &router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({ "email": "empty@gmail.com", "code": code })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    assert_eq!(sign_up.apps_waiting("empty@gmail.com"), None);
    let host = made["host"].as_str().expect("a host");
    let token = made["session"].as_str().expect("a session");
    let live = entitlement::live(&db, "core_only").await.expect("live");
    assert!(live.contains("partners"), "{live:?}");
    assert!(!live.contains("pos"), "{live:?}");
    let billing = xlarge_platform::prices::billing_of(&platform, "core_only")
        .await
        .expect("read")
        .expect("billing");
    assert!(billing.apps.is_empty(), "{billing:?}");
    assert_eq!(billing.currency.as_deref(), Some("TRY"));
    assert_eq!(billing.country.as_deref(), Some("TR"));
    let (status, modules) = at(&router, host, "workspace.modules", json!({}), Some(token)).await;
    assert_eq!(status, 200, "{modules}");
    assert_eq!(
        modules["apps"]
            .as_array()
            .and_then(|apps| apps.iter().find(|app| app["id"] == "pos"))
            .and_then(|app| app["state"].as_str()),
        Some("off"),
        "{modules}"
    );
    let (status, shown) = at(
        &router,
        host,
        "workspace.subscription",
        json!({}),
        Some(token),
    )
    .await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["billed"], true, "{shown}");
    assert_eq!(shown["currency"], "TRY");
    assert_eq!(shown["monthly"], "0.00 TRY");
    assert_eq!(shown["monthTotal"], "0.00 TRY");
    assert_eq!(shown["lines"].as_array().map(Vec::len), Some(0));

    let (status, sent) = ask_for(
        &router,
        "kind@gmail.com",
        "kind-kept",
        json!({ "kind": "cafe", "taxNumber": "10000000146" }),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    assert_eq!(
        sign_up.apps_waiting("kind@gmail.com").as_deref(),
        Some(cafe.as_slice())
    );
}
