//! A workspace's plan (spec 145, spec 146), walked through the server.
//!
//! A server with no plan is the one these walks already have: every community
//! module on, and the owner switches them. Marking the workspaces that have
//! no plan keeps every module on. The operator sets billing at the company
//! door, in the workspace's chain, and the entitlements follow. Users are
//! unlimited. A new workspace on the free plan is given the core only. The
//! old plan route answers 410.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::entitlement;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan;
use xlarge_platform::tenant::{self, NewTenant};

use crate::walk_helpers::{CONSOLE_ACCOUNT, CONSOLE_KEY, Fixture, knock, ready};

const CONSOLE: &str = "127.0.0.1";

fn door(fixture: &Fixture) -> axum::Router {
    let digest = std::env::temp_dir().join(format!(
        "xlarge-plan-walks-{}-{}.sha256",
        std::process::id(),
        fixture.tenant.as_str()
    ));
    std::fs::write(&digest, format!("{}\n", identity::digest_of(CONSOLE_KEY))).expect("the digest");
    xlarge_door::company::router_with(
        xlarge_door::company::Company {
            db: fixture.db.clone(),
            files: fixture.files.clone(),
            served: crate::workspaces::Served::One(fixture.tenant.clone()),
            key_digest_file: Some(digest),
            console: CONSOLE.into(),
            commit: None,
        },
        crate::company::routes(),
    )
}

async fn ask(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

async fn set_plan(door: &axum::Router, body: Value, retry: &str) -> (u16, Value) {
    knock(
        door,
        "POST",
        "/company/v1/workspaces/acme/plan",
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        Some(retry),
        Some(body),
    )
    .await
}

fn module_state(all: &Value, key: &str) -> String {
    all["modules"]
        .as_array()
        .expect("modules")
        .iter()
        .find(|row| row["id"] == key)
        .unwrap_or_else(|| panic!("{key}"))["state"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn app_state(all: &Value, key: &str) -> String {
    all["apps"]
        .as_array()
        .expect("apps")
        .iter()
        .find(|row| row["id"] == key)
        .unwrap_or_else(|| panic!("{key} in {all}"))["state"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// **Plans decide the apps, and users are unlimited** (spec 145, spec 146).
#[tokio::test]
async fn the_operator_sets_a_plan_and_people_are_not_limited() {
    let server = ready().await;
    let owner = server.owner().await;

    // A server of one's own: no plan, the modules it was given, and the
    // owner still switches them.
    let (status, listed) = ask(&server, &owner, "workspace.modules", json!({})).await;
    assert_eq!(status, 200, "{listed}");
    assert!(listed["plan"].is_null(), "{listed}");
    assert_eq!(listed["grandfathered"], false);
    assert_eq!(listed["apps"].as_array().map(Vec::len), Some(0));
    assert_eq!(module_state(&listed, "sales"), "on");
    assert!(listed.get("price").is_none());
    let (status, switched) = ask(
        &server,
        &owner,
        "workspace.switch_off",
        json!({ "id": "documents" }),
    )
    .await;
    assert_ne!(switched["code"], "workspace.plan_decides", "{switched}");
    if status == 200 {
        let (status, back) = ask(
            &server,
            &owner,
            "workspace.switch_on",
            json!({ "id": "documents" }),
        )
        .await;
        assert_eq!(status, 200, "{back}");
    }
    let (status, seats) = ask(&server, &owner, "identity.seats", json!({})).await;
    assert_eq!(status, 200, "{seats}");
    assert_eq!(seats["limited"], false);
    assert!(seats.get("seats").is_none());

    let before = entitlement::live(&server.db, "acme").await.expect("live");
    assert_eq!(
        plan::grandfather_missing(&server.db).await.expect("marked"),
        1
    );
    assert_eq!(
        plan::grandfather_missing(&server.db).await.expect("again"),
        0
    );
    assert_eq!(
        entitlement::live(&server.db, "acme").await.expect("still"),
        before,
        "grandfathering turns nothing off"
    );
    let (status, listed) = ask(&server, &owner, "workspace.modules", json!({})).await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["plan"]["key"], "ucretsiz");
    assert_eq!(listed["grandfathered"], true);
    assert_eq!(app_state(&listed, "sales"), "grandfathered");
    assert_eq!(app_state(&listed, "accreditation"), "needs_kurumsal");
    let (status, refused) = ask(
        &server,
        &owner,
        "workspace.switch_off",
        json!({ "id": "documents" }),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("workspace.plan_decides")),
        "{refused}"
    );
    let company = door(&server);
    let (status, refused) = knock(
        &company,
        "POST",
        "/company/v1/workspaces/acme/modules/accounting",
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        Some("r-give"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("workspace.plan_decides")),
        "{refused}"
    );
    assert!(
        crate::workspace::has_a_plan(&server.db, "acme")
            .await
            .expect("a plan")
    );

    let (status, refused) = ask(
        &server,
        &owner,
        "workspace.set_plan",
        json!({ "plan": "standart", "seats": 2 }),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("plan.not_yours")),
        "{refused}"
    );
    let (status, gone) = set_plan(
        &company,
        json!({ "plan": "standart", "seats": 2, "paidUntil": "2027-01-01" }),
        "r-standart",
    )
    .await;
    assert_eq!(
        (
            status,
            gone["code"].as_str(),
            gone["params"]["use"].as_str()
        ),
        (
            410,
            Some("plan.gone"),
            Some("/company/v1/workspaces/acme/billing")
        ),
        "{gone}"
    );
    let (status, set) = crate::walk_helpers::knock_role(
        &company,
        "POST",
        "/company/v1/workspaces/acme/billing",
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        Some("manager"),
        Some("r-billing"),
        Some(json!({ "apps": ["sales"], "period": "month", "paidUntil": "2027-01-01" })),
    )
    .await;
    assert_eq!(status, 200, "{set}");
    assert_eq!(set["grandfathered"], false);
    assert_eq!(set["paidUntil"], "2027-01-01");
    assert_eq!(set["apps"][0], "sales");

    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query(
            "SELECT action, actor, subject_id, subject_kind FROM audit
             WHERE action = 'workspace.set_plan' OR action = 'workspace.set_billing'
             ORDER BY seq",
        )
        .await
        .expect("the chain");
    let entries: Vec<Value> = response.take(0).expect("entries");
    assert!(
        entries
            .iter()
            .all(|row| row["action"] != "workspace.set_plan"),
        "{entries:?}"
    );
    assert_eq!(entries.len(), 1, "{entries:?}");
    assert_eq!(entries[0]["action"], "workspace.set_billing");
    assert_eq!(entries[0]["actor"], format!("console:{CONSOLE_ACCOUNT}"));
    assert_eq!(entries[0]["subject_id"], "acme");
    assert_eq!(entries[0]["subject_kind"], "workspace_billing");

    let live = entitlement::live(&server.db, "acme").await.expect("live");
    assert!(live.contains("sales"), "{live:?}");
    assert!(!live.contains("quality"), "{live:?}");
    assert!(!live.contains("accreditation"), "{live:?}");
    let words = crate::modules::dictionary("en").expect("words");
    assert!(words["app.sales.name"].is_string());

    // The owner is one person who can sign in. The console is not, and a
    // portal session is not. Users are unlimited.
    let (status, seats) = ask(&server, &owner, "identity.seats", json!({})).await;
    assert_eq!(status, 200, "{seats}");
    assert_eq!(seats["used"], 1);
    assert_eq!(seats["limited"], false);
    assert!(seats.get("seats").is_none());
    identity::open_portal_session(&handle, "customer:1")
        .await
        .expect("a portal session");
    let (status, seats) = ask(&server, &owner, "identity.seats", json!({})).await;
    assert_eq!(status, 200, "{seats}");
    assert_eq!(seats["used"], 1, "a portal session is not a seat");

    let (status, invited) = ask(
        &server,
        &owner,
        "identity.invite",
        json!({ "email": "one@example.com" }),
    )
    .await;
    assert_eq!(status, 200, "{invited}");
    let (status, again) = ask(
        &server,
        &owner,
        "identity.invite",
        json!({ "email": "one@example.com" }),
    )
    .await;
    assert_eq!(status, 200, "{again}");
    let (status, second) = ask(
        &server,
        &owner,
        "identity.invite",
        json!({ "email": "two@example.com" }),
    )
    .await;
    assert_eq!(status, 200, "{second}");
    let (status, seats) = ask(&server, &owner, "identity.seats", json!({})).await;
    assert_eq!(status, 200, "{seats}");
    assert_eq!(seats["used"], 3);
    assert_eq!(seats["limited"], false);

    // A workspace born while plans are on: the core, not the kind's modules.
    let record = tenant::create(
        &server.db,
        NewTenant {
            key: "fresh".into(),
            name: "Fresh".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("fresh");
    let fresh = server
        .db
        .tenant_as_server(&record.id().expect("id"))
        .await
        .expect("a handle");
    crate::admin::bring_up_to_date(&fresh)
        .await
        .expect("schemas");
    crate::workspace::begin_on_free(&server.db, &fresh, "fresh", Some("manufacturing"))
        .await
        .expect("the free plan");
    let born = plan::of(&server.db.platform().await.expect("platform"), "fresh")
        .await
        .expect("read")
        .expect("a row");
    assert_eq!(born.plan, "ucretsiz");
    assert!(!born.grandfathered);
    let live = entitlement::live(&server.db, "fresh").await.expect("live");
    assert!(live.contains("partners"), "{live:?}");
    assert!(!live.contains("sales"), "{live:?}");
    // The owner is created so the count of people is this walk's, not a cap.
    // The kind was remembered and its extra modules were not granted.
    identity::create_user(
        &fresh,
        NewUser {
            email: "owner@fresh.example".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("an owner");
}

/// **The subscription screen** (spec 146). With no billing the server says it
/// is not billed. A free app costs nothing, an app turned on today shows its
/// price and 30 free days. The quarter and the year follow from the month.
#[tokio::test]
async fn the_subscription_screen_shows_the_price_and_the_free_days() {
    xlarge_door::helper::open(xlarge_door::helper::Helper { team: true });
    let server = ready().await;
    let owner = server.owner().await;
    let (status, bare) = ask(&server, &owner, "workspace.subscription", json!({})).await;
    assert_eq!(status, 200, "{bare}");
    assert_eq!(bare["billed"], false);
    assert_eq!(bare["mayAsk"], false);

    let platform = server.db.platform().await.expect("platform");
    let catalog = xlarge_catalog::apps::catalog();
    let known = xlarge_platform::prices::Known {
        apps: catalog.apps.iter().map(|app| app.key.clone()).collect(),
        bundles: xlarge_catalog::apps::declared_bundles()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    };
    let priced = |app: &str| xlarge_platform::prices::LineDraft {
        app: Some(app.to_string()),
        bundle: None,
        usd: 700,
        lira: 34_900,
        eur: 650,
        outside_cap: false,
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
            lines: vec![priced("sales"), priced("stock"), priced("quality")],
        },
        &known,
        "test",
    )
    .await
    .expect("a draft");
    xlarge_platform::prices::publish(&platform, 1, "seed")
        .await
        .expect("published");

    let record = tenant::get(&server.db, "acme").await.expect("acme");
    let today = server.db.clock().today(&record.timezone).to_string();
    xlarge_platform::prices::note_app(&platform, "acme", "stock", "2020-01-01")
        .await
        .expect("stock");
    xlarge_platform::prices::note_app(&platform, "acme", "quality", &today)
        .await
        .expect("quality");
    let billing = |apps: Vec<String>, free: Option<String>| xlarge_platform::prices::Billing {
        apps,
        bundles: Vec::new(),
        free_app: free,
        period: "month".into(),
        paid_until: Some("2027-01-01".into()),
        price_version: Some(1),
        country: None,
        currency: Some("USD".into()),
        grandfathered: false,
    };
    xlarge_platform::prices::keep_billing(
        &platform,
        "acme",
        billing(
            vec!["quality".into(), "sales".into(), "stock".into()],
            Some("sales".into()),
        ),
        "test",
    )
    .await
    .expect("billing");
    xlarge_platform::prices::keep_billing(
        &platform,
        "other",
        billing(vec!["stock".into()], None),
        "test",
    )
    .await
    .expect("the other workspace");

    let (status, shown) = ask(&server, &owner, "workspace.subscription", json!({})).await;
    assert_eq!(status, 200, "{shown}");
    assert_eq!(shown["billed"], true, "{shown}");
    assert_eq!(shown["mayAsk"], true, "{shown}");
    assert_eq!(shown["period"], "workspace.period.month");
    assert_eq!(shown["paidUntil"], "2027-01-01");
    assert_eq!(shown["monthly"], "7.00 USD");
    assert_eq!(shown["quarter"], "18.00 USD");
    assert_eq!(shown["year"], "63.00 USD");
    assert_eq!(shown["cap"], "1000.00 USD");
    assert!(shown.get("discountPercent").is_none(), "{shown}");
    assert!(!shown.to_string().contains("secret-other"), "{shown}");
    let row = |key: &str| {
        shown["lines"]
            .as_array()
            .expect("lines")
            .iter()
            .find(|line| line["name"] == format!("app.{key}.name"))
            .unwrap_or_else(|| panic!("{key} in {shown}"))
            .clone()
    };
    assert_eq!(row("sales")["kind"], "free");
    assert_eq!(row("sales")["price"], "0.00 USD");
    assert_eq!(row("stock")["kind"], "priced");
    assert_eq!(row("stock")["price"], "7.00 USD");
    assert_eq!(row("quality")["kind"], "trial");
    assert_eq!(row("quality")["price"], "7.00 USD");
    assert_eq!(row("quality")["days"], "30");

    let (status, asked) = ask(&server, &owner, "workspace.ask_to_buy", json!({})).await;
    assert_eq!(status, 200, "{asked}");
    let (status, again) = ask(&server, &owner, "workspace.ask_to_buy", json!({})).await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["thread"], asked["thread"]);

    let manager = server.joins(Role::Manager).await;
    let (status, read) = ask(&server, &manager, "workspace.subscription", json!({})).await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["monthly"], "7.00 USD");
    let (status, refused) = ask(&server, &manager, "workspace.ask_to_buy", json!({})).await;
    assert_eq!(status, 403, "{refused}");
}

/// **Version 1 is seeded only on a fresh hosted database** (spec 146). A
/// server of one's own gets no list. A second seed does not replace the
/// published one.
#[tokio::test]
async fn the_opening_price_list_is_seeded_only_when_hosted() {
    let server = ready().await;
    assert!(
        !crate::workspace::seed_prices(&server.db, false)
            .await
            .expect("a server of one's own")
    );
    let platform = server.db.platform().await.expect("platform");
    assert!(
        xlarge_platform::prices::published(&platform)
            .await
            .expect("read")
            .is_none()
    );
    assert!(
        crate::workspace::seed_prices(&server.db, true)
            .await
            .expect("hosted")
    );
    let published = xlarge_platform::prices::published(&platform)
        .await
        .expect("read")
        .expect("the list");
    assert_eq!(published.published_by.as_deref(), Some("seed"));
    assert_eq!(published.proposed_by, "agent");
    assert_eq!(
        published.sources.as_deref(),
        Some("the opening price list: one app free, each other app per month, under a monthly cap")
    );
    let sales = published
        .lines
        .iter()
        .find(|line| line.app.as_deref() == Some("sales"))
        .expect("sales");
    assert_eq!((sales.usd, sales.lira, sales.eur), (700, 34_900, 650));
    assert!(!sales.outside_cap);
    let accreditation = published
        .lines
        .iter()
        .find(|line| line.app.as_deref() == Some("accreditation"))
        .expect("accreditation");
    assert_eq!(
        (accreditation.usd, accreditation.outside_cap),
        (5_900, true)
    );
    let (status, feed) = server.get("/api/v1/prices?country=US", None).await;
    assert_eq!(status, 200);
    let lines = feed["list"]["lines"]
        .as_array()
        .expect("public price lines");
    for (name, month, quarter, year) in [
        ("laboratory_standard", 19_900, 49_800, 179_100),
        ("laboratory_pro", 60_000, 150_000, 540_000),
    ] {
        let line = lines
            .iter()
            .find(|line| line["bundle"] == name)
            .expect("bundle");
        assert_eq!(line["amount"], month);
        assert_eq!(line["quarter"], quarter);
        assert_eq!(line["year"], year);
        assert_eq!(line["outsideCap"], true);
    }
    let bundle = published
        .lines
        .iter()
        .find(|line| line.bundle.as_deref() == Some("laboratory_pro"))
        .expect("the bundle");
    assert_eq!(
        (bundle.usd, bundle.lira, bundle.eur),
        (60_000, 2_999_000, 54_900)
    );
    assert!(
        !crate::workspace::seed_prices(&server.db, true)
            .await
            .expect("again")
    );
    assert_eq!(
        xlarge_platform::prices::load_all(&platform)
            .await
            .expect("lists")
            .len(),
        1
    );
}

/// **A free workspace that kept the import app before its rename still opens
/// its modules screen.** An earlier build stored the app the free plan keeps
/// under the import module's earlier key, chosen by the owner or by the end of
/// the trial. The catalog knows only the key now, so the boot moves the kept
/// app with the module's other platform rows.
#[tokio::test]
async fn a_free_workspace_that_kept_the_import_app_under_its_earlier_key_opens_its_modules() {
    let server = ready().await;
    let owner = server.owner().await;
    let earlier = xlarge_module_erp_import::EARLIER_KEY;
    let now = xlarge_module_erp_import::manifest()
        .expect("the manifest")
        .key;
    let platform = server.db.platform().await.expect("platform");
    plan::keep_on(
        &platform,
        "acme",
        plan::Draft::of("ucretsiz", None, Some(earlier.to_string()), false),
    )
    .await
    .expect("what the earlier build wrote");

    let handle = server
        .db
        .tenant_as_server(&server.tenant)
        .await
        .expect("the workspace");
    crate::workspace::arrivals(&server.db, &handle, "acme")
        .await
        .expect("the boot");

    let kept = plan::of(&platform, "acme")
        .await
        .expect("read")
        .expect("a plan");
    assert_eq!(kept.kept_app.as_deref(), Some(now.as_str()));
    let (status, listed) = ask(&server, &owner, "workspace.modules", json!({})).await;
    assert_eq!(status, 200, "{listed}");
    assert_eq!(listed["plan"]["key"], "ucretsiz", "{listed}");
    assert_eq!(listed["plan"]["keptApp"], now.as_str(), "{listed}");
}

/// **A hosted list that priced the import app under its earlier key still
/// bills it after the rename.** An earlier build seeded and published the
/// opening list from the catalog it had, so a line names the import app by its
/// earlier key, in the published version and in a retired one a paid
/// workspace still pins. The boot moves every version's line, and its record
/// id, to the key now: the app is quoted at its list price and not at 0, and
/// the operator can resubmit the current lines. A second boot changes nothing.
#[tokio::test]
async fn a_hosted_list_that_priced_the_import_app_under_its_earlier_key_still_bills_it() {
    let server = ready().await;
    let earlier = xlarge_module_erp_import::EARLIER_KEY;
    let now = xlarge_module_erp_import::manifest()
        .expect("the manifest")
        .key;
    let platform = server.db.platform().await.expect("platform");
    let catalog = xlarge_catalog::apps::catalog();
    let then = |key: &str| {
        if key == now {
            earlier.to_string()
        } else {
            key.to_string()
        }
    };
    let apps = catalog
        .apps
        .iter()
        .map(|app| xlarge_platform::prices::AppFact {
            key: then(&app.key),
            edition: app.edition.clone(),
        })
        .collect::<Vec<_>>();
    let known_then = xlarge_platform::prices::Known {
        apps: apps.iter().map(|app| app.key.clone()).collect(),
        bundles: xlarge_catalog::apps::declared_bundles()
            .iter()
            .map(|name| (*name).to_string())
            .collect(),
    };
    // What the earlier build wrote: version 1, then version 2 at another
    // price, which retires version 1.
    for (version, usd) in [(1, 700), (2, 800)] {
        let mut draft = xlarge_platform::prices::opening_list(&apps);
        for line in &mut draft.lines {
            if line.app.as_deref() == Some(earlier) {
                line.usd = usd;
            }
        }
        let saved = xlarge_platform::prices::save_draft(&platform, draft, &known_then, "seed")
            .await
            .expect("the earlier list");
        assert_eq!(saved.version, version);
        xlarge_platform::prices::publish(&platform, version, "seed")
            .await
            .expect("published");
    }
    let pinned = xlarge_platform::prices::Billing {
        apps: vec!["partners".into(), earlier.to_string()],
        bundles: vec![],
        free_app: None,
        period: "month".into(),
        paid_until: Some("2999-12-31".into()),
        price_version: Some(1),
        country: Some("US".into()),
        currency: Some("USD".into()),
        grandfathered: false,
    };
    xlarge_platform::prices::keep_billing(&platform, "acme", pinned, "seed")
        .await
        .expect("paid for");

    let handle = server
        .db
        .tenant_as_server(&server.tenant)
        .await
        .expect("the workspace");
    for _boot in 0..2 {
        assert!(
            !crate::workspace::seed_prices(&server.db, true)
                .await
                .expect("the boot's list")
        );
        crate::workspace::arrivals(&server.db, &handle, "acme")
            .await
            .expect("the boot");
    }

    let billing = xlarge_platform::prices::billing_of(&platform, "acme")
        .await
        .expect("read")
        .expect("billing");
    assert!(billing.apps.contains(&now), "{:?}", billing.apps);
    let lists = xlarge_platform::prices::load_all(&platform)
        .await
        .expect("lists");
    let price_of = |billing: &xlarge_platform::prices::Billing| {
        let quoted = xlarge_platform::prices::quote(
            &lists,
            billing,
            &[],
            "2030-01-15",
            i64::from(plan::trial_days()),
            &std::collections::BTreeMap::new(),
        )
        .expect("the quote");
        quoted
            .lines
            .iter()
            .find(|line| line.app.as_deref() == Some(now.as_str()))
            .map(|line| (line.kind.clone(), line.amount))
    };
    // The retired version the workspace still pins.
    assert_eq!(price_of(&billing), Some(("priced".into(), 700)));
    // The published version, once what was paid for has run out.
    let lapsed = xlarge_platform::prices::Billing {
        paid_until: Some("2000-01-01".into()),
        ..billing.clone()
    };
    assert_eq!(price_of(&lapsed), Some(("priced".into(), 800)));

    for list in &lists {
        let named = |key: &str| {
            list.lines
                .iter()
                .filter(|line| line.app.as_deref() == Some(key))
                .count()
        };
        assert_eq!(named(earlier), 0, "version {}", list.version);
        assert_eq!(named(&now), 1, "version {}", list.version);
        for (key, kept) in [(earlier, false), (now.as_str(), true)] {
            let there: Option<bool> = platform
                .conn()
                .query("RETURN record::exists(type::record('price_line', $id))")
                .bind(("id", format!("{}-app-{key}", list.version)))
                .await
                .expect("ask")
                .take(0)
                .expect("read");
            assert_eq!(there, Some(kept), "version {} line {key}", list.version);
        }
    }
    // The operator resubmits the current lines as they stand.
    let current = xlarge_platform::prices::published(&platform)
        .await
        .expect("read")
        .expect("the list");
    let known_now = xlarge_platform::prices::Known {
        apps: catalog.apps.iter().map(|app| app.key.clone()).collect(),
        bundles: known_then.bundles.clone(),
    };
    let again = xlarge_platform::prices::ListDraft {
        currency_source: current.currency_source.clone(),
        cap_usd: current.cap_usd,
        cap_lira: current.cap_lira,
        cap_eur: current.cap_eur,
        proposed_by: "operator".into(),
        sources: current.sources.clone(),
        note: None,
        lines: current
            .lines
            .iter()
            .map(|line| xlarge_platform::prices::LineDraft {
                app: line.app.clone(),
                bundle: line.bundle.clone(),
                usd: line.usd,
                lira: line.lira,
                eur: line.eur,
                outside_cap: line.outside_cap,
            })
            .collect(),
    };
    xlarge_platform::prices::save_draft(&platform, again, &known_now, "operator")
        .await
        .expect("the current lines resubmitted");
}
