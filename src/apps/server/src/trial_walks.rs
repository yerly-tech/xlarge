//! A sign-up with plans on is a thirty-day trial (spec 145): standard, or
//! enterprise for a kind that asks for it on a build that has it; ten apps at
//! the start;
//! the days-left line on every page; one mail on day 23 and one on day 28;
//! the free plan on day 30, one app kept and the others read-only; a write
//! refused and the takeout downloaded, carrying the till, and restored; those
//! apps switched off on day 120, and nothing deleted. The clock moves. Nobody
//! sleeps.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::clock::Clock;
use xlarge_platform::db::Db;
use xlarge_platform::entitlement;
use xlarge_platform::plan;
use xlarge_platform::tenant::{self, State};

use crate::http::Api;
use crate::modules;
use crate::walk_helpers::{at, no_network, router};

const TERMS: &str = "2026-10-12";
const STARTED: &str = "2026-10-23T09:00:00Z";

fn eleven() -> Vec<&'static str> {
    vec![
        "sales",
        "purchase",
        "stock",
        "pos",
        "quality",
        "vehicles",
        "visitors",
        "weighbridge",
        "emergency",
        "manufacturing",
        "instruments",
    ]
}

async fn send(
    router: &axum::Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let request = axum::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", "xl.test")
        .header("content-type", "application/json")
        .body(axum::body::Body::from(
            body.map(|body| body.to_string()).unwrap_or_default(),
        ))
        .expect("a request");
    let response = tower::ServiceExt::oneshot(router.clone(), request)
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("a body");
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

fn code_for(email: &str) -> Option<String> {
    crate::sign_up::SENT
        .lock()
        .expect("the codes")
        .iter()
        .rev()
        .find(|(to, _)| to == email)
        .map(|(_, code)| code.clone())
}

async fn ask_for(
    router: &axum::Router,
    email: &str,
    workspace: &str,
    extra: Value,
) -> (u16, Value) {
    let mut asked = extra;
    let object = asked.as_object_mut().expect("an object");
    object.insert("email".into(), json!(email));
    object.insert("company".into(), json!("Beta Kimya"));
    object.insert("workspace".into(), json!(workspace));
    object.insert("terms".into(), json!(TERMS));
    object.insert("country".into(), json!("tr"));
    object.entry("taxNumber").or_insert(json!("1234567890"));
    send(router, "POST", "/api/v1/sign-up/code", Some(asked)).await
}

async fn sign_up(
    router: &axum::Router,
    email: &str,
    workspace: &str,
    kind: &str,
    language: &str,
    tax: &str,
) -> (String, String) {
    let (status, sent) = send(
        router,
        "POST",
        "/api/v1/sign-up/code",
        Some(json!({
            "email": email,
            "name": "Ayse Kaya",
            "company": "Beta Kimya",
            "workspace": workspace,
            "kind": kind,
            "language": language,
            "country": "tr", "taxNumber": tax,
            "terms": TERMS,
        })),
    )
    .await;
    assert_eq!(status, 200, "{sent}");
    let code = code_for(&email.to_lowercase()).expect("a code");
    let (status, made) = send(
        router,
        "POST",
        "/api/v1/sign-up",
        Some(json!({ "email": email, "code": code })),
    )
    .await;
    assert_eq!(status, 200, "{made}");
    (
        made["host"].as_str().expect("a host").to_string(),
        made["session"].as_str().expect("a session").to_string(),
    )
}

#[derive(Debug)]
struct Letter {
    about: String,
    subject: String,
}

async fn download(router: &axum::Router, host: &str, token: &str, id: &str) -> (u16, String) {
    let request = axum::http::Request::builder()
        .method("GET")
        .uri(format!(
            "/api/v1/export/workspace.takeout_file?shape=file&about={id}"
        ))
        .header("host", host)
        .header("authorization", format!("Bearer {token}"))
        .body(axum::body::Body::empty())
        .expect("a request");
    let response = tower::ServiceExt::oneshot(router.clone(), request)
        .await
        .expect("a response");
    let status = response.status().as_u16();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 24)
        .await
        .expect("a body");
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

/// The trial's clock has moved thirty days; a sensitive act asks a person to
/// prove themselves again when their password or code was not entered in the
/// last ten minutes (spec 178, task 3). The test's owner signed in by a mailed
/// code and has no password to retype, so the proof is written as that sign-in
/// would have.
async fn prove_again(db: &Db, tenant: &str, token: &str) {
    let id = xlarge_platform::db::TenantId::parse(tenant).expect("a key");
    let handle = db.tenant(&id).await.expect("a handle");
    let principal = xlarge_platform::identity::authenticate(&handle, token)
        .await
        .expect("the session");
    xlarge_platform::identity::prove(
        &handle,
        principal.session.as_deref().expect("a session"),
        db.clock().now(),
    )
    .await
    .expect("proved");
}

async fn till_names(db: &Db, tenant: &str) -> Vec<String> {
    let id = xlarge_platform::db::TenantId::parse(tenant).expect("a key");
    let handle = db.tenant(&id).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT VALUE name FROM pos_till")
        .await
        .expect("the tills");
    response.take(0).expect("names")
}

async fn letters(db: &Db, tenant: &str) -> Vec<Letter> {
    let id = xlarge_platform::db::TenantId::parse(tenant).expect("a key");
    let handle = db.tenant(&id).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT about, subject FROM mail WHERE kind = 'trial.reminder'")
        .await
        .expect("the mail");
    let rows: Vec<Value> = response.take(0).expect("the rows");
    rows.into_iter()
        .map(|row| Letter {
            about: row["about"].as_str().unwrap_or_default().to_string(),
            subject: row["subject"].as_str().unwrap_or_default().to_string(),
        })
        .collect()
}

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

/// Outside the door the business walk stands up inside its own test, plans,
/// the hosted domain and the sign-up terms stay off (spec 173). The suite's
/// servers do not pass them, and a server of one's own does not either. The
/// walk turns the three on only as arguments of that door. The self-host
/// stack sets neither the sign-up terms nor plans.
#[test]
fn plans_the_domain_and_the_terms_stay_off_outside_the_trial_door() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let read = |relative: &str| std::fs::read_to_string(root.join(relative)).expect(relative);
    let switches = [
        "XLARGE_PLANS",
        "XLARGE_DOMAIN",
        "XLARGE_SIGN_UP_TERMS",
        "--plans",
        "--domain",
        "--sign-up-terms",
    ];
    for relative in [
        "src/apps/web/playwright.config.ts",
        "src/apps/web/playwright.helper-off.config.ts",
        "src/apps/web/playwright.helper-no-team.config.ts",
        "src/apps/web/playwright.screens.config.ts",
        "src/apps/web/playwright.sign.config.ts",
    ] {
        let text = read(relative);
        for name in switches {
            assert!(!text.contains(name), "{relative} turns on {name}");
        }
    }

    let journey = read("src/apps/web/tests/journey-business.spec.ts");
    let door_at = journey
        .find("async function startDoor")
        .expect("the trial door");
    let before = &journey[..door_at];
    let after = &journey[door_at..];
    for flag in ["--plans", "--domain", "--sign-up-terms"] {
        assert!(!before.contains(flag), "the payment walk turns on {flag}");
        assert_eq!(
            after.matches(flag).count(),
            1,
            "{flag} belongs only to the trial door"
        );
    }
    assert!(!journey.contains("XLARGE_PLANS"));
    assert!(!journey.contains("XLARGE_DOMAIN"));
    assert!(!journey.contains("XLARGE_SIGN_UP_TERMS"));

    let own = read("deploy/docker-compose.yml");
    for name in ["XLARGE_SIGN_UP_TERMS", "XLARGE_PLANS"] {
        let set = own.lines().any(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with('#') && trimmed.contains(name)
        });
        assert!(!set, "the self-host stack sets {name}");
    }
}
