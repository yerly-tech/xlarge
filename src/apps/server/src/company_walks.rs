//! What the company's console does at the company door beside conversations
//! (spec 085), walked through the server: a paid module given, with the free
//! ones it needs and the paid ones named beside it, until a day or for good,
//! once per retry key, answering the owner's ask and in the workspace's own
//! chain as `console:<account>`; taken back, refused while another needs it;
//! refused to the owner, for a free module and for a paid need nobody named;
//! and the list of sign-ups, with no address in it.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::db::TenantId;
use xlarge_platform::entitlement;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::sign_up;
use xlarge_platform::tenant::NewTenant;

use crate::walk_helpers::{CONSOLE_ACCOUNT, CONSOLE_KEY, Fixture, knock, knock_role, ready};

const CONSOLE: &str = "127.0.0.1";

/// The list the hosted service starts with in spec 084's walk: the books and
/// the laboratory are paid.
const FREE: [&str; 12] = [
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
];

fn door(fixture: &Fixture, served: crate::workspaces::Served) -> axum::Router {
    let digest = std::env::temp_dir().join(format!(
        "xlarge-company-walks-{}-{}.sha256",
        std::process::id(),
        fixture.tenant.as_str()
    ));
    std::fs::write(&digest, format!("{}\n", identity::digest_of(CONSOLE_KEY)))
        .expect("the digest, as the server keeps it");
    xlarge_door::company::router_with(
        xlarge_door::company::Company {
            db: fixture.db.clone(),
            files: fixture.files.clone(),
            served,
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

/// The console gives, with its key, from its address, as its account.
async fn give(door: &axum::Router, module: &str, retry: &str, body: Value) -> (u16, Value) {
    knock(
        door,
        "POST",
        &format!("/company/v1/workspaces/acme/modules/{module}"),
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        Some(retry),
        Some(body),
    )
    .await
}

async fn take_back(door: &axum::Router, module: &str, retry: &str) -> (u16, Value) {
    knock(
        door,
        "DELETE",
        &format!("/company/v1/workspaces/acme/modules/{module}"),
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        Some(retry),
        None,
    )
    .await
}

fn state_of(all: &Value, key: &str) -> Value {
    all["modules"]
        .as_array()
        .expect("modules")
        .iter()
        .find(|row| row["id"] == key)
        .unwrap_or_else(|| panic!("{key} in {all}"))["state"]
        .clone()
}

/// **The console gives a paid module, and takes it back** (spec 085): the
/// owner asks for the books; the console gives them, answering the ask, once
/// for one retry key, in the workspace's chain; a free module, an unknown one,
/// a paid need nobody named and the owner's own call are refused; a give until
/// a day ends then, and one for a day gone by is refused; taking back is
/// refused while another module needs it, and keeps the row.
#[tokio::test]
async fn the_console_gives_a_paid_module_and_takes_it_back_at_the_company_door() {
    xlarge_door::helper::open(xlarge_door::helper::Helper { team: true });
    let server = ready().await;
    let free: Vec<String> = FREE.map(String::from).to_vec();
    entitlement::keep_free(&server.db, Some(&free))
        .await
        .expect("kept");
    // Payment needs the bank, so it is off before the bank can be taken.
    for module in ["payment", "bank", "accounting"] {
        entitlement::revoke(&server.db, server.tenant.as_str(), module)
            .await
            .expect("revoked");
    }
    let owner = server.owner().await;
    let (status, asked) = ask(
        &server,
        &owner,
        "workspace.ask_for",
        json!({ "id": "accounting" }),
    )
    .await;
    assert_eq!(status, 200, "{asked}");
    let thread = asked["thread"]
        .as_str()
        .expect("a conversation")
        .to_string();
    let door = door(
        &server,
        crate::workspaces::Served::One(server.tenant.clone()),
    );

    // Turned away as a stranger without the account, and asked for a retry
    // key without one.
    let (status, _) = knock(
        &door,
        "POST",
        "/company/v1/workspaces/acme/modules/accounting",
        Some(CONSOLE_KEY),
        CONSOLE,
        None,
        Some("r-0"),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, 403);
    let (status, refused) = knock(
        &door,
        "POST",
        "/company/v1/workspaces/acme/modules/accounting",
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        None,
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("company.retry_key_required"))
    );
    let (status, refused) = knock(
        &door,
        "POST",
        "/company/v1/workspaces/nobody/modules/accounting",
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        Some("r-0"),
        Some(json!({})),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (404, Some("company.no_such_workspace"))
    );

    // Not the team's to give: a free module, one this build lacks, and a paid
    // need nobody named.
    let (status, refused) = give(&door, "sales", "r-1", json!({})).await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("workspace.free_here")),
        "{refused}"
    );
    let (status, refused) = give(&door, "nothing_here", "r-2", json!({})).await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (404, Some("workspace.no_such_module")),
        "{refused}"
    );
    let (status, refused) = give(&door, "bank", "r-3", json!({})).await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("workspace.needs_paid")),
        "{refused}"
    );
    assert_eq!(refused["params"]["module"], "bank", "{refused}");
    assert_eq!(refused["params"]["needs"], "accounting", "{refused}");

    // Given, answering the ask; the same retry key again lands nothing more.
    let (status, given) = give(
        &door,
        "accounting",
        "r-4",
        json!({ "thread": thread, "note": "order 2026-118" }),
    )
    .await;
    assert_eq!(status, 200, "{given}");
    assert_eq!(given["given"], json!(["accounting"]), "{given}");
    let (status, again) = give(
        &door,
        "accounting",
        "r-4",
        json!({ "thread": thread, "note": "order 2026-118" }),
    )
    .await;
    assert_eq!(
        (status, again["repeated"].as_bool()),
        (200, Some(true)),
        "{again}"
    );
    let (_, all) = ask(&server, &owner, "workspace.modules", json!({})).await;
    assert_eq!(state_of(&all, "accounting"), "on_paid", "{all}");
    let (_, mine) = ask(&server, &owner, "support.thread", json!({ "id": thread })).await;
    assert_eq!(mine["state"], "answered", "{mine}");
    let team: Vec<&str> = mine["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .filter(|m| m["side"] == "team")
        .filter_map(|m| m["text"].as_str())
        .collect();
    assert_eq!(team.len(), 1, "answered once: {mine}");
    assert!(
        team[0].contains("Muhasebe") && team[0].contains("acme"),
        "{}",
        team[0]
    );
    let (_, bell) = ask(&server, &owner, "notify.list", json!({ "limit": 20 })).await;
    assert!(bell.to_string().contains("support.replied"), "{bell}");

    // The owner holds the permission and is refused all the same.
    let (status, posing) = ask(&server, &owner, "workspace.give", json!({ "id": "bank" })).await;
    assert_eq!(
        (status, posing["code"].as_str()),
        (403, Some("workspace.not_yours_to_give")),
        "{posing}"
    );

    // The bank now finds the books on; given until today, it ends tonight
    // where the workspace is; a day gone by is refused.
    let today = xlarge_platform::clock::LocalDay::of(server.db.clock().now(), "Europe/Istanbul");
    let yesterday = today.date.pred_opt().expect("a day before");
    let (status, refused) = give(
        &door,
        "bank",
        "r-5",
        json!({ "until": yesterday.format("%Y-%m-%d").to_string() }),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("workspace.until_past")),
        "{refused}"
    );
    let (status, given) = give(
        &door,
        "bank",
        "r-6",
        json!({ "until": today.date.format("%Y-%m-%d").to_string() }),
    )
    .await;
    assert_eq!(status, 200, "{given}");
    let rows = entitlement::list(&server.db, server.tenant.as_str())
        .await
        .expect("rows");
    let bank = rows
        .iter()
        .find(|row| row.module == "bank")
        .expect("bank's row");
    assert_eq!(bank.until, Some(today.ends_at()), "{bank:?}");
    assert!(bank.is_live());
    let books = rows
        .iter()
        .find(|row| row.module == "accounting")
        .expect("the books' row");
    assert_eq!(books.until, None, "the books were given for good");
    assert_eq!(books.note.as_deref(), Some("order 2026-118"));

    // Taken back: not while the bank needs the books; the bank's row stays,
    // off.
    let (status, refused) = take_back(&door, "accounting", "r-7").await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("entitlement.needed_by")),
        "{refused}"
    );
    let (status, taken) = take_back(&door, "bank", "r-8").await;
    assert_eq!(status, 200, "{taken}");
    let (status, refused) = take_back(&door, "sales", "r-9").await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (400, Some("workspace.free_here")),
        "{refused}"
    );
    let rows = entitlement::list(&server.db, server.tenant.as_str())
        .await
        .expect("rows");
    let bank = rows
        .iter()
        .find(|row| row.module == "bank")
        .expect("bank's row");
    assert!(!bank.enabled, "{bank:?}");

    // The chain: the console gave and took, in this workspace.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query(
            "SELECT action, actor, subject_id FROM audit
             WHERE action IN ['workspace.give', 'workspace.take_back'] ORDER BY seq",
        )
        .await
        .expect("the chain");
    let entries: Vec<Value> = response.take(0).expect("entries");
    let acts: Vec<(String, String)> = entries
        .iter()
        .map(|entry| {
            (
                entry["action"].as_str().unwrap_or_default().to_string(),
                entry["subject_id"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        acts,
        [
            ("workspace.give".to_string(), "accounting".to_string()),
            ("workspace.give".to_string(), "bank".to_string()),
            ("workspace.take_back".to_string(), "bank".to_string()),
        ],
        "{entries:?}"
    );
    for entry in &entries {
        assert_eq!(
            entry["actor"],
            format!("console:{CONSOLE_ACCOUNT}"),
            "{entry}"
        );
    }
}

/// A workspace as the hosted service's sign-up makes it: provisioned as a
/// kind, with its owner, and its sign-up row.
async fn signed_up(fixture: &Fixture, key: &str, kind: Option<&str>) -> TenantId {
    sign_up::reserve(
        &fixture.db,
        &sign_up::Asked {
            tenant: key.into(),
            email: format!("owner@{key}.example"),
            domain: format!("{key}.example"),
            tax_number: "1234567890".into(),
            plans: false,
            free_mail: false,
            terms: "2026-10-12".into(),
        },
        sign_up::Limits {
            per_day: 100,
            per_domain: 3,
        },
    )
    .await
    .expect("its sign-up");
    crate::provision_as(
        &fixture.db,
        NewTenant {
            key: key.into(),
            name: format!("{key} Ltd"),
            timezone: None,
            base_currency: None,
            state: None,
        },
        kind,
        None,
    )
    .await
    .expect("a workspace");
    let tenant = TenantId::parse(key).expect("a key");
    let handle = fixture.db.tenant(&tenant).await.expect("a handle");
    identity::create_user(
        &handle,
        NewUser {
            email: format!("owner@{key}.example"),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("an owner");
    tenant
}

/// **The list of sign-ups** (spec 085): the workspaces made by signing up,
/// newest first, each with its kind, how many people, what is on, what is
/// asked for and when somebody last signed in, a page at a time, and no
/// address anywhere in it.
#[tokio::test]
async fn the_console_lists_the_sign_ups_with_no_address_in_them() {
    let server = ready().await;
    let shop = signed_up(&server, "bolt", Some("retail")).await;
    let cafe = signed_up(&server, "kahve", None).await;
    let handle = server.db.tenant(&shop).await.expect("a handle");
    identity::sign_in(&handle, "owner@bolt.example", "a long enough password")
        .await
        .expect("signed in");
    handle
        .conn()
        .query(
            "CREATE support_thread SET author = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0],
                 screen = 'workspace.module:accounting';",
        )
        .await
        .and_then(|response| response.check())
        .expect("an ask waiting");
    let door = door(
        &server,
        crate::workspaces::Served::ByHost {
            domain: "xl.example".into(),
        },
    );

    let (status, listed) = knock(
        &door,
        "GET",
        "/company/v1/sign-ups",
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{listed}");
    let rows = listed["signUps"].as_array().expect("rows");
    let keys: Vec<&str> = rows.iter().filter_map(|row| row["key"].as_str()).collect();
    assert_eq!(
        keys,
        [cafe.as_str(), shop.as_str()],
        "newest first, acme never signed up"
    );
    let bolt = &rows[1];
    assert_eq!(bolt["name"], "bolt Ltd");
    assert_eq!(bolt["kind"], "retail");
    assert_eq!(bolt["people"], 1);
    assert_eq!(bolt["terms"], "2026-10-12");
    assert_eq!(bolt["asked"], json!(["accounting"]));
    assert!(bolt["lastSignInAt"].is_string(), "{bolt}");
    assert!(
        bolt["modules"]
            .as_array()
            .expect("modules")
            .contains(&json!("sales")),
        "{bolt}"
    );
    assert_eq!(rows[0]["kind"], Value::Null);
    assert!(
        rows[0]["lastSignInAt"].is_null(),
        "nobody signed in at kahve"
    );
    assert_eq!(listed["next"], Value::Null);
    assert!(
        !listed.to_string().contains('@'),
        "an address crossed: {listed}"
    );

    // A page at a time.
    let company = xlarge_door::company::Company {
        db: server.db.clone(),
        files: server.files.clone(),
        served: crate::workspaces::Served::ByHost {
            domain: "xl.example".into(),
        },
        key_digest_file: None,
        console: CONSOLE.into(),
        commit: None,
    };
    let first = crate::company::listed(&company, None, 1)
        .await
        .expect("a page");
    assert_eq!(first.sign_ups.len(), 1);
    assert_eq!(first.sign_ups[0].key, "kahve");
    let next = first.next.expect("another page");
    let second = crate::company::listed(&company, Some(&next), 1)
        .await
        .expect("the next page");
    assert_eq!(second.sign_ups.len(), 1);
    assert_eq!(second.sign_ups[0].key, "bolt");
    assert!(second.next.is_none());
}

fn draft(version_price: i64) -> Value {
    json!({
        "currencySource": "USD",
        "capUsd": 100_000,
        "capLira": 100_000,
        "capEur": 100_000,
        "proposedBy": "agent",
        "sources": "the opening price list: one app free, each other app per month, under a monthly cap",
        "lines": [{
            "app": "sales",
            "usd": version_price,
            "lira": version_price,
            "eur": version_price,
            "outsideCap": false
        }]
    })
}

async fn company_call(
    door: &axum::Router,
    method: &str,
    path: &str,
    role: Option<&str>,
    retry: Option<&str>,
    body: Option<Value>,
) -> (u16, Value) {
    knock_role(
        door,
        method,
        path,
        Some(CONSOLE_KEY),
        CONSOLE,
        Some(CONSOLE_ACCOUNT),
        role,
        retry,
        body,
    )
    .await
}

/// **The console writes a price and cannot publish it as an agent** (spec 146).
/// A manager publishes. The old plan route is gone. Billing is the owner's
/// or a manager's, and a renewal names the move.
#[tokio::test]
async fn an_agent_drafts_a_price_and_a_manager_publishes_it() {
    let server = ready().await;
    let door = door(
        &server,
        crate::workspaces::Served::One(server.tenant.clone()),
    );
    let platform = server.db.platform().await.expect("platform");
    xlarge_platform::prices::note_app(&platform, "acme", "sales", "2020-01-01")
        .await
        .expect("the first day");

    let (status, empty) = company_call(&door, "GET", "/company/v1/prices", None, None, None).await;
    assert_eq!(status, 200, "{empty}");
    assert_eq!(empty["lists"].as_array().map(Vec::len), Some(0));

    let (status, refused) = company_call(
        &door,
        "POST",
        "/company/v1/prices/drafts",
        None,
        None,
        Some(draft(700)),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("price.role_required")),
        "{refused}"
    );
    let (status, drafted) = company_call(
        &door,
        "POST",
        "/company/v1/prices/drafts",
        Some("agent"),
        None,
        Some(draft(700)),
    )
    .await;
    assert_eq!(status, 200, "{drafted}");
    assert_eq!(drafted["version"], 1);
    assert_eq!(drafted["state"], "draft");
    assert_eq!(drafted["proposedBy"], "agent");

    let (status, refused) = company_call(
        &door,
        "POST",
        "/company/v1/prices/drafts/1/publish",
        Some("agent"),
        None,
        None,
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("price.agent_cannot_publish")),
        "{refused}"
    );
    let (status, refused) = company_call(
        &door,
        "POST",
        "/company/v1/prices/drafts/1/publish",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("price.role_required")),
        "{refused}"
    );
    let (status, published) = company_call(
        &door,
        "POST",
        "/company/v1/prices/drafts/1/publish",
        Some("manager"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{published}");
    assert_eq!(published["state"], "published");
    let history = xlarge_platform::prices::history(&platform, 1)
        .await
        .expect("history");
    assert!(
        history.iter().any(|row| row.who.contains(CONSOLE_ACCOUNT)
            && row.who.contains("manager")
            && row.before.is_some()),
        "{history:?}"
    );

    let (status, gone) = company_call(
        &door,
        "POST",
        "/company/v1/workspaces/acme/plan",
        Some("owner"),
        Some("r-plan"),
        Some(json!({ "plan": "standart", "seats": 2 })),
    )
    .await;
    assert_eq!(
        (status, gone["code"].as_str()),
        (410, Some("plan.gone")),
        "{gone}"
    );

    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let until = xlarge_platform::plan::add_days(&today, 10).expect("a day");
    let (status, refused) = company_call(
        &door,
        "POST",
        "/company/v1/workspaces/acme/billing",
        Some("agent"),
        Some("r-agent"),
        Some(json!({ "apps": ["sales"], "priceVersion": 1, "paidUntil": until })),
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("price.agent_cannot_publish")),
        "{refused}"
    );
    let (status, billed) = company_call(
        &door,
        "POST",
        "/company/v1/workspaces/acme/billing",
        Some("owner"),
        Some("r-bill"),
        Some(json!({
            "apps": ["sales"],
            "period": "month",
            "priceVersion": 1,
            "paidUntil": until,
            "currency": "USD"
        })),
    )
    .await;
    assert_eq!(status, 200, "{billed}");
    assert_eq!(billed["priceVersion"], 1);
    assert_eq!(billed["grandfathered"], false);
    let (status, read) = company_call(
        &door,
        "GET",
        "/company/v1/workspaces/acme/billing",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["billing"]["apps"][0], "sales");
    let written = xlarge_platform::prices::billing_history(&platform, "acme")
        .await
        .expect("billing history");
    assert!(
        written
            .iter()
            .any(|row| row.who.contains("owner") && row.before.is_none()),
        "{written:?}"
    );

    let (status, second) = company_call(
        &door,
        "POST",
        "/company/v1/prices/drafts",
        Some("agent"),
        None,
        Some(draft(900)),
    )
    .await;
    assert_eq!(status, 200, "{second}");
    assert_eq!(second["version"], 2);
    let (status, published) = company_call(
        &door,
        "POST",
        "/company/v1/prices/drafts/2/publish",
        Some("Manager"),
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{published}");
    let (status, due) = company_call(
        &door,
        "GET",
        "/company/v1/renewals?days=30",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(status, 200, "{due}");
    let row = due["renewals"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["workspace"] == "acme")
        .unwrap_or_else(|| panic!("{due}"));
    assert_eq!(row["fromVersion"], 1);
    assert_eq!(row["toVersion"], 2);
    assert_eq!(row["monthlyNow"], 700);
    assert_eq!(row["monthlyNext"], 900);
    assert_eq!(row["difference"], 200);
}

/// **The console marks a transfer received** (spec 171): the owner asks for
/// a year; an agent is refused; the owner or a manager marks it received
/// once, and that extends `paid_until`.
#[tokio::test]
async fn the_console_marks_a_transfer_received_and_an_agent_is_refused() {
    xlarge_platform::pay::serve_iban("TR330006100519786457841326");
    let server = ready().await;
    let door = door(
        &server,
        crate::workspaces::Served::One(server.tenant.clone()),
    );
    let platform = server.db.platform().await.expect("platform");
    let known = xlarge_platform::prices::Known {
        apps: xlarge_catalog::apps::catalog()
            .apps
            .iter()
            .map(|app| app.key.clone())
            .collect(),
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
                app: Some("sales".into()),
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
    platform
        .conn()
        .query("DELETE workspace_app WHERE tenant = $tenant AND app = $app")
        .bind(("tenant", "acme"))
        .bind(("app", "sales"))
        .await
        .and_then(|response| response.check())
        .expect("clear");
    xlarge_platform::prices::note_app(&platform, "acme", "sales", "2020-01-01")
        .await
        .expect("past");
    xlarge_platform::prices::keep_billing(
        &platform,
        "acme",
        xlarge_platform::prices::Billing {
            apps: vec!["sales".into()],
            bundles: Vec::new(),
            free_app: None,
            period: "month".into(),
            paid_until: Some("2026-06-01".into()),
            price_version: Some(1),
            country: Some("TR".into()),
            currency: Some("TRY".into()),
            grandfathered: false,
        },
        "test",
    )
    .await
    .expect("billing");

    let owner = server.owner().await;
    let (status, asked) = ask(
        &server,
        &owner,
        "workspace.ask_year",
        json!({ "preInformation": true, "distanceContract": true, "noWithdrawal": true }),
    )
    .await;
    assert_eq!(status, 200, "{asked}");
    let reference = asked["reference"].as_str().expect("a code").to_string();

    let (status, refused) = company_call(
        &door,
        "POST",
        &format!("/company/v1/workspaces/acme/transfers/{reference}/received"),
        Some("agent"),
        Some("r-agent-transfer"),
        None,
    )
    .await;
    assert_eq!(
        (status, refused["code"].as_str()),
        (403, Some("price.agent_cannot_publish")),
        "{refused}"
    );

    let (status, received) = company_call(
        &door,
        "POST",
        &format!("/company/v1/workspaces/acme/transfers/{reference}/received"),
        Some("owner"),
        Some("r-recv"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{received}");
    assert_eq!(received["already"], false);
    let billed = xlarge_platform::prices::billing_of(&platform, "acme")
        .await
        .expect("read")
        .expect("billing");
    assert_eq!(billed.period, "year");
    assert_ne!(billed.paid_until.as_deref(), Some("2026-06-01"));
    let history = xlarge_platform::prices::billing_history(&platform, "acme")
        .await
        .expect("history");
    assert!(
        history
            .iter()
            .any(|row| row.who.contains("console") || row.who == CONSOLE_ACCOUNT),
        "{history:?}"
    );

    let (status, again) = company_call(
        &door,
        "POST",
        &format!("/company/v1/workspaces/acme/transfers/{reference}/received"),
        Some("manager"),
        Some("r-recv-2"),
        None,
    )
    .await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["already"], true);
}
