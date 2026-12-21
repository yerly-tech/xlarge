use super::*;

#[tokio::test]
async fn a_sign_up_with_plans_is_a_trial_and_the_days_move_it() {
    no_network();
    let db = Db::in_memory()
        .await
        .expect("a database")
        .with_clock(Clock::fixed(STARTED).expect("a clock"));
    let files = xlarge_platform::files::Store::in_memory();
    tenant::migrate(&db).await.expect("migrated");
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
            crate::sign_up::SignUp::new(TERMS.into(), "https://legal.test/xl/".into(), 10)
                .with_mail_lookup(std::sync::Arc::new(|_| Box::pin(async { true })))
                .with_plans(true),
        ),
        client_header: None,
        legal: None,
        site_domain: None,
    });

    let (status, about) = send(&router, "GET", "/api/v1/sign-up", None).await;
    assert_eq!(status, 200, "{about}");
    assert_eq!(about["plans"], true);
    assert_eq!(about["appLimit"], 10);
    let sales = about["apps"]
        .as_array()
        .and_then(|apps| apps.iter().find(|app| app["key"] == "sales"))
        .expect("sales");
    // turkish-on-purpose: the catalog's Turkish name is what the sign-up list is measured against
    assert_eq!(sales["name"]["tr"], "Satış");
    assert!(
        about["kindApps"]["cafe"]
            .as_array()
            .is_some_and(|apps| { apps.len() <= 10 && apps.iter().any(|app| app == "pos") }),
        "{about}"
    );

    let mut too_many = eleven();
    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": "too-many@beta-kimya.com.tr",
            "company": "Beta Kimya",
            "workspace": "too-many",
            "apps": too_many,
            "country": "tr", "taxNumber": "1234567890",
            "terms": TERMS,
        })),
    )
    .await;
    assert!(status >= 400, "{refused}");
    assert_eq!(refused["code"], "sign_up.too_many_apps", "{refused}");
    assert_eq!(code_for("too-many@beta-kimya.com.tr"), None);

    too_many = vec!["not-an-app"];
    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": "none@beta-kimya.com.tr",
            "company": "Beta Kimya",
            "workspace": "no-app",
            "apps": too_many,
            "country": "tr", "taxNumber": "1234567890",
            "terms": TERMS,
        })),
    )
    .await;
    assert_eq!(refused["code"], "sign_up.no_such_app", "{status} {refused}");

    let (status, refused) = send(
        &router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": "shop-only@beta-kimya.com.tr",
            "company": "Beta Kimya",
            "workspace": "not-enterprise",
            "kind": "retail",
            "apps": ["accreditation"],
            "country": "tr", "taxNumber": "1234567890",
            "terms": TERMS,
        })),
    )
    .await;
    assert_eq!(
        refused["code"], "sign_up.not_in_this_plan",
        "{status} {refused}"
    );
    assert!(status >= 400, "{refused}");
    assert_eq!(code_for("shop-only@beta-kimya.com.tr"), None);
    assert!(
        tenant::get(&db, "not_enterprise").await.is_err(),
        "a refused app opens no trial"
    );

    let (shop_host, shop_session) = sign_up(
        &router,
        "owner@beta-kimya.com.tr",
        "beta-shop",
        "retail",
        "tr",
        "0010000009",
    )
    .await;
    assert!(shop_host.contains("beta-shop"), "{shop_host}");
    let shop = tenant::get(&db, "beta_shop").await.expect("the shop");
    assert_eq!(shop.state().expect("a state"), State::Trial);
    let shop_plan = plan::of(&db.platform().await.expect("platform"), "beta_shop")
        .await
        .expect("read")
        .expect("a plan");
    assert_eq!(shop_plan.plan, "standart");
    assert_eq!(shop_plan.trial_ends.as_deref(), Some("2026-11-22"));
    let shop_live = entitlement::live(&db, "beta_shop").await.expect("live");
    assert!(shop_live.contains("pos"), "{shop_live:?}");
    assert!(!shop_live.contains("payroll"), "{shop_live:?}");
    assert!(!shop_live.contains("crm"), "{shop_live:?}");
    // The same business can still open a free workspace after seeing why.
    for (email, number) in [
        ("other@gmail.com", "001-000-0009"),
        ("another@beta-kimya.com.tr", "10000000146"),
    ] {
        let (_, refusal) = ask_for(&router, email, "repeat", json!({"taxNumber": number})).await;
        assert_eq!(refusal["code"], "sign_up.no_trial", "{refusal}");
        assert_eq!(code_for(email), None);
    }
    let email = "other@gmail.com";
    let (status, sent) = ask_for(
        &router,
        email,
        "repeat",
        json!({"taxNumber":"0010000009","acceptNoTrial":true}),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    let (status, made) = send(
        &router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({"email":email,"code":code_for(email).expect("code")})),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    let repeat = plan::of(&db.platform().await.expect("platform"), "repeat")
        .await
        .expect("read")
        .expect("plan");
    assert_eq!(repeat.plan, "ucretsiz");
    assert_eq!(repeat.trial_started, None);
    let _ = shop_session;

    let (host, token) = sign_up(
        &router,
        "owner@cafe-desk.com.tr",
        "cafe-desk",
        "cafe",
        "en",
        "1234567890",
    )
    .await;
    let cafe = tenant::get(&db, "cafe_desk").await.expect("the cafe");
    assert_eq!(cafe.state().expect("a state"), State::Trial);
    let cafe_plan = plan::of(&db.platform().await.expect("platform"), "cafe_desk")
        .await
        .expect("read")
        .expect("a plan");
    assert_eq!(cafe_plan.plan, "standart");
    assert_eq!(cafe_plan.language.as_deref(), Some("en"));
    assert_eq!(cafe_plan.trial_started.as_deref(), Some("2026-10-23"));
    assert_eq!(cafe_plan.trial_ends.as_deref(), Some("2026-11-22"));
    let live = entitlement::live(&db, "cafe_desk").await.expect("live");
    for module in ["stock", "purchase", "pos"] {
        assert!(live.contains(module), "{module} off: {live:?}");
    }

    // turkish-on-purpose: the banner's Turkish sentence is the one the spec names.
    assert_eq!(
        xlarge_platform::i18n::say("tr", "shell.text.trial", &[("days", "30")]),
        "Deneme: 30 gün kaldı"
    );
    for screen in ["screen:workspace.modules", "screen:partners.list"] {
        let (status, drawn) = at(&router, &host, screen, json!({}), Some(&token)).await;
        assert_eq!(status, 200, "{screen}: {drawn}");
        let text = drawn.to_string();
        assert!(text.contains("shell.text.trial"), "{screen}: {text}");
        assert!(text.contains("shell.action.buy"), "{screen}: {text}");
        assert!(text.contains("workspace.subscription"), "{screen}: {text}");
    }

    let (status, partner) = at(
        &router,
        &host,
        "partners.create",
        json!({ "name": "Mill", "kind": "supplier" }),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{partner}");
    let partner_id = partner["id"].as_str().expect("a partner").to_string();
    for _ in 0..2 {
        let (status, order) = at(
            &router,
            &host,
            "purchase.create_order",
            json!({ "partner": partner_id }),
            Some(&token),
        )
        .await;
        assert_eq!(status, 200, "{order}");
    }
    let (status, till) = at(
        &router,
        &host,
        "pos.add_till",
        json!({ "name": "Front", "shelf": "STOCK" }),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{till}");
    let (status, switched) = at(
        &router,
        &host,
        "workspace.switch_app",
        json!({ "id": "quality" }),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{switched}");
    assert!(
        entitlement::live(&db, "cafe_desk")
            .await
            .expect("live")
            .contains("quality")
    );

    db.advance_days(23);
    crate::trial::pass(&db, &files).await.expect("day 23");
    crate::trial::pass(&db, &files).await.expect("day 23 again");
    let mailed = letters(&db, "cafe_desk").await;
    let day23: Vec<_> = mailed
        .iter()
        .filter(|letter| letter.about == "day-23")
        .collect();
    assert_eq!(day23.len(), 1, "{mailed:?}");
    assert_eq!(
        day23[0].subject,
        xlarge_platform::i18n::say("en", "trial.mail.day23.subject", &[("days", "7")])
    );

    db.advance_days(5);
    crate::trial::pass(&db, &files).await.expect("day 28");
    crate::trial::pass(&db, &files).await.expect("day 28 again");
    let mailed = letters(&db, "cafe_desk").await;
    assert_eq!(
        mailed
            .iter()
            .filter(|letter| letter.about == "day-23")
            .count(),
        1
    );
    let day28: Vec<_> = mailed
        .iter()
        .filter(|letter| letter.about == "day-28")
        .collect();
    assert_eq!(day28.len(), 1, "{mailed:?}");
    assert_eq!(
        day28[0].subject,
        xlarge_platform::i18n::say("en", "trial.mail.day28.subject", &[("days", "2")])
    );

    db.advance_days(2);
    crate::trial::pass(&db, &files).await.expect("day 30");
    crate::trial::pass(&db, &files).await.expect("day 30 again");
    let fallen = plan::of(&db.platform().await.expect("platform"), "cafe_desk")
        .await
        .expect("read")
        .expect("a plan");
    assert_eq!(fallen.plan, "ucretsiz");
    assert_eq!(fallen.kept_app.as_deref(), Some("purchase"));
    assert_eq!(
        tenant::get(&db, "cafe_desk")
            .await
            .expect("the cafe")
            .state()
            .expect("a state"),
        State::Active
    );
    let rows = entitlement::list(&db, "cafe_desk").await.expect("rows");
    let pos = rows.iter().find(|row| row.module == "pos").expect("pos");
    assert!(pos.read_only && pos.enabled, "{pos:?}");
    let stock = rows
        .iter()
        .find(|row| row.module == "stock")
        .expect("stock");
    assert!(!stock.read_only && stock.is_live(), "{stock:?}");
    let purchase = rows
        .iter()
        .find(|row| row.module == "purchase")
        .expect("purchase");
    assert!(!purchase.read_only && purchase.is_live(), "{purchase:?}");

    let (status, refused) = at(
        &router,
        &host,
        "pos.add_till",
        json!({ "name": "Side", "shelf": "STOCK" }),
        Some(&token),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "entitlement.read_only", "{refused}");
    let sentence = xlarge_platform::i18n::say("tr", "entitlement.read_only", &[]);
    assert!(sentence.contains(' ') && sentence != "entitlement.read_only");
    let (status, tills) = at(&router, &host, "pos.tills", json!({}), Some(&token)).await;
    assert_eq!(status, 200, "{tills}");
    let (status, order) = at(
        &router,
        &host,
        "purchase.create_order",
        json!({ "partner": partner_id }),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{order}");
    let (status, place) = at(
        &router,
        &host,
        "stock.add_location",
        json!({ "code": "TRIAL", "name": "Trial", "kind": "internal" }),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{place}");
    // Thirty days later the takeout is a sensitive act: prove it is still the
    // owner before asking for everything.
    prove_again(&db, "cafe_desk", &token).await;
    let (status, asked) = at(
        &router,
        &host,
        "workspace.takeout_ask",
        json!({}),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{asked}");
    crate::takeout::round(&db, &files)
        .await
        .expect("the takeout");
    let (status, listed) = at(
        &router,
        &host,
        "workspace.takeouts",
        json!({}),
        Some(&token),
    )
    .await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["list"][0]["state"], "ready", "{listed}");
    let takeout_id = listed["list"][0]["id"].as_str().expect("an id");
    let (status, file) = download(&router, &host, &token, takeout_id).await;
    assert_eq!(status, 200, "{}", &file[..file.len().min(300)]);
    assert!(
        file.contains("xlarge-takeout/") && file.contains("Front"),
        "the takeout does not carry the till"
    );
    assert!(
        till_names(&db, "cafe_desk")
            .await
            .iter()
            .any(|name| name == "Front"),
        "day 30 deleted the till"
    );
    let folder = std::env::temp_dir().join(format!("xlarge-trial-takeout-{takeout_id}"));
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join("cafe-desk.xlarge");
    std::fs::write(&path, &file).expect("the file");
    crate::tenant_command(
        &db,
        &files,
        crate::TenantCommand::Import {
            tenant: "cafe_desk_back".into(),
            name: None,
            file: path,
            over_deleted: false,
        },
    )
    .await
    .expect("the takeout restores");
    assert!(
        till_names(&db, "cafe_desk_back")
            .await
            .iter()
            .any(|name| name == "Front"),
        "the restored workspace has no till"
    );
    assert!(
        till_names(&db, "cafe_desk")
            .await
            .iter()
            .any(|name| name == "Front"),
        "restoring deleted the till"
    );
    let _ = std::fs::remove_dir_all(&folder);
    let (status, refused) = at(
        &router,
        &host,
        "workspace.switch_app",
        json!({ "id": "vehicles" }),
        Some(&token),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "workspace.trial_over", "{refused}");

    db.advance_days(90);
    crate::trial::pass(&db, &files).await.expect("day 120");
    crate::trial::pass(&db, &files)
        .await
        .expect("day 120 again");
    let live = entitlement::live(&db, "cafe_desk").await.expect("live");
    assert!(!live.contains("pos"), "{live:?}");
    assert!(!live.contains("quality"), "{live:?}");
    assert!(live.contains("purchase"), "{live:?}");
    assert!(live.contains("stock"), "{live:?}");
    let names = till_names(&db, "cafe_desk").await;
    assert!(names.iter().any(|name| name == "Front"), "{names:?}");
    let _ = (shop_host, fallen.readonly_until);
}

/// The app a trial used most counts the import app's records written before
/// its rename. The audit chain keeps each action under the key it had then,
/// so a trial still open on the upgrade keeps the app it used most, whatever
/// key wrote its records.
#[tokio::test]
async fn the_most_used_app_counts_the_import_app_under_its_earlier_key() {
    no_network();
    let db = Db::in_memory()
        .await
        .expect("a database")
        .with_clock(Clock::fixed(STARTED).expect("a clock"));
    let files = xlarge_platform::files::Store::in_memory();
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: Some(State::Trial),
        },
    )
    .await
    .expect("the workspace");
    let platform = db.platform().await.expect("platform");
    plan::keep_on(
        &platform,
        "acme",
        plan::Draft {
            trial_started: Some("2026-10-23".into()),
            trial_ends: Some("2026-11-22".into()),
            language: Some("en".into()),
            ..plan::Draft::of("standart", None, None, false)
        },
    )
    .await
    .expect("the trial");
    let ctx = xlarge_platform::context::Ctx::system(&db, &files, "acme")
        .await
        .expect("the machine");
    let handle = db
        .tenant_as_server(ctx.tenant())
        .await
        .expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("the workspace's tables");
    let earlier = format!("{}.commit", xlarge_module_erp_import::EARLIER_KEY);
    let written = [
        (earlier.as_str(), "1"),
        (earlier.as_str(), "2"),
        (earlier.as_str(), "3"),
        ("purchase.create_order", "1"),
        ("purchase.create_order", "2"),
    ];
    for (action, id) in written {
        xlarge_platform::audit::write(
            &handle,
            xlarge_platform::audit::Record {
                tenant: "acme",
                action,
                principal: ctx.principal(),
                input: None,
                before: None,
                after: Some(json!({ "id": id })),
                subject: Some(xlarge_platform::audit::Subject {
                    kind: "record".into(),
                    id: id.into(),
                }),
            },
        )
        .await
        .expect("an audit entry");
    }

    db.advance_days(30);
    crate::trial::pass(&db, &files).await.expect("day 30");

    let fallen = plan::of(&platform, "acme")
        .await
        .expect("read")
        .expect("a plan");
    assert_eq!(fallen.plan, "ucretsiz");
    let now = xlarge_module_erp_import::manifest()
        .expect("the manifest")
        .key;
    assert_eq!(fallen.kept_app.as_deref(), Some(now.as_str()));
}
