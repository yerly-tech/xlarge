//! A dashboard of cards over a list the person may already read (spec 178).

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};
use xlarge_platform::account_figures::{self, AccountFigures, Ask};
use xlarge_platform::context::Ctx;
use xlarge_platform::dashboards::{self, Card, Ready};
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Opened, Role};
use xlarge_platform::registry::{ActionDef, ActionKind, ActionResult, Registry};
use xlarge_platform::tenant::{self, NewTenant};

static SECRET_CALLS: AtomicUsize = AtomicUsize::new(0);

const READY_CARDS: &[Card] = &[Card {
    kind: "number",
    title: "dashboards.ready.accounting_count",
    action: "activities.rows",
    measure: "count",
    by: "",
    columns: &[],
    format: "number",
}];

const READY: &[Ready] = &[Ready {
    key: "desk",
    name: "dashboards.ready.accounting",
    cards: READY_CARDS,
}];

fn rows(_ctx: Ctx, _input: Value) -> ActionResult {
    Box::pin(async move {
        Ok(json!({
            "rows": [
                {"stageName": "new", "amount": "10.10"},
                {"stageName": "new", "amount": "0.20"},
                {"stageName": "won", "amount": "0.1"},
                {"stageName": "won", "amount": "0.2"},
                {"amount": "1.00"},
            ]
        }))
    })
}

fn secret(_ctx: Ctx, _input: Value) -> ActionResult {
    Box::pin(async move {
        SECRET_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(json!({ "rows": [{"secret": "hidden"}] }))
    })
}

fn scratch(_ctx: Ctx, _input: Value) -> ActionResult {
    Box::pin(async { Ok(json!({ "ok": true })) })
}

fn registry() -> Registry {
    let mut registry = Registry::new();
    registry
        .add(dashboards::definitions(READY))
        .expect("the dashboard actions");
    registry
        .add([
            ActionDef {
                name: "activities.rows",
                permission: "activities.read",
                kind: ActionKind::Read,
                confirm: false,
                script_safe: false,
                summary: "Rows for a dashboard test",
                personal: &[],
                handler: rows,
            },
            ActionDef {
                name: "activities.secret",
                permission: "identity.read",
                kind: ActionKind::Read,
                confirm: false,
                script_safe: false,
                summary: "A list this person may not read",
                personal: &[],
                handler: secret,
            },
            ActionDef {
                name: "activities.scratch",
                permission: "activities.write",
                kind: ActionKind::Write,
                confirm: false,
                script_safe: false,
                summary: "A write, which is not a list",
                personal: &[],
                handler: scratch,
            },
        ])
        .expect("no collision");
    registry
}

async fn workspace() -> Result<(Db, Ctx)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    Ok((db, ctx))
}

async fn signed(db: &Db, ctx: &Ctx, email: &str, role: Role) -> Result<Ctx> {
    let id = identity::create_user(
        ctx.handle(),
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: None,
        },
    )
    .await?
    .id;
    let grant = match identity::sign_in_vouched_for(
        ctx.handle(),
        &identity::get_by_id(ctx.handle(), &id).await?,
    )
    .await?
    {
        Opened::Session(grant) => grant,
        Opened::Waiting(_) => panic!("no second step"),
    };
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

struct Book;

static BOOK: Book = Book;
static ANSWERS: Mutex<Vec<(String, String, i64)>> = Mutex::new(Vec::new());
static MISSING: Mutex<bool> = Mutex::new(false);

impl AccountFigures for Book {
    fn figure<'a>(
        &'a self,
        _ctx: &'a Ctx,
        asked: &'a Ask,
    ) -> Pin<Box<dyn Future<Output = Result<i64>> + Send + 'a>> {
        let function = asked.function.clone();
        let account = asked.account.clone();
        Box::pin(async move {
            if *MISSING.lock().expect("missing") {
                return Err(AppError::new("figures.no_such_account").with("account", account));
            }
            let answers = ANSWERS.lock().expect("answers");
            let found = answers
                .iter()
                .find(|(name, code, _)| name == &function && code == &account)
                .map(|(_, _, value)| *value);
            Ok(found.unwrap_or(0))
        })
    }
}

fn card<'a>(kind: &'a str, title: &'a str, action: &'a str) -> serde_json::Value {
    json!({
        "kind": kind,
        "title": title,
        "action": action,
        "measure": "count",
    })
}

#[tokio::test]
async fn a_dashboard_is_cards_over_a_list_the_person_may_read() -> Result<()> {
    let schema = include_str!("../schema/tenant.surql");
    assert!(
        schema.contains(
            "DEFINE TABLE OVERWRITE saved_dashboard SCHEMAFULL PERMISSIONS FOR select FULL"
        )
    );
    let erased = include_str!("../src/identity/users.rs");
    assert!(erased.contains("DELETE saved_dashboard WHERE user = $id"));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let web = root.join("../apps/web/src");
    let mut client = std::fs::read_to_string(web.join("renderer.tsx")).expect("client");
    // The components split out of it (spec 213, 1D) are the same drawing layer.
    for part in std::fs::read_dir(web.join("components")).expect("components") {
        client += &std::fs::read_to_string(part.expect("component").path()).expect("component");
    }
    assert!(client.contains("ctx.send(\"dashboards.save\""));
    assert!(client.contains("ctx.send(\"dashboards.drop\""));

    let (db, ctx) = workspace().await?;
    let owner = signed(&db, &ctx, "ada@example.com", Role::Owner).await?;
    let staff = signed(&db, &ctx, "cam@example.com", Role::Staff).await?;
    let registry = registry();

    let listed = registry.call(&owner, "dashboards.list", json!({})).await?;
    assert_eq!(listed["rows"][0]["id"], "ready:desk");
    assert_eq!(listed["rows"][0]["ready"], true);

    let ready = registry
        .call(&owner, "dashboards.show", json!({ "id": "ready:desk" }))
        .await?;
    assert_eq!(ready["ready"], true);
    assert_eq!(ready["cards"][0]["value"], 5);
    assert_eq!(ready["cards"][0]["refused"], false);

    let saved = registry
        .call(
            &owner,
            "dashboards.save",
            json!({
                "name": "Morning",
                "cards": [
                    card("number", "Open", "activities.rows"),
                    {
                        "kind": "chart",
                        "title": "By stage",
                        "action": "activities.rows",
                        "measure": "count",
                        "by": "stageName",
                    },
                    {
                        "kind": "number",
                        "title": "Amount",
                        "action": "activities.rows",
                        "measure": "sum:amount",
                    },
                    {
                        "kind": "list",
                        "title": "Rows",
                        "action": "activities.rows",
                        "measure": "count",
                        "columns": ["stageName"],
                    },
                ],
            }),
        )
        .await?;
    let id = saved["id"].as_str().expect("id").to_string();
    assert_eq!(saved["version"], 1);

    let again = registry
        .call(
            &owner,
            "dashboards.save",
            json!({ "name": "Morning", "cards": [card("number", "Open", "activities.rows")] }),
        )
        .await
        .expect_err("the name is taken");
    assert_eq!(again.code, "dashboards.taken");

    let shown = registry
        .call(&owner, "dashboards.show", json!({ "id": id }))
        .await?;
    assert_eq!(shown["name"], "Morning");
    assert_eq!(shown["ready"], false);
    assert_eq!(shown["cards"][0]["value"], 5);
    assert_eq!(shown["cards"][0]["format"], "number");
    let points = shown["cards"][1]["points"].as_array().expect("points");
    let point = |label: &str| {
        points
            .iter()
            .find(|point| point["label"] == label)
            .unwrap_or_else(|| panic!("missing {label}"))
    };
    assert_eq!(point("")["value"], 1);
    assert_eq!(point("new")["value"], 2);
    assert_eq!(point("won")["value"], 2);
    assert_eq!(shown["cards"][2]["value"], 1160);
    assert_eq!(shown["cards"][2]["format"], "money");
    assert_eq!(shown["cards"][3]["rows"][0]["stageName"], "new");
    assert_eq!(shown["cards"][3]["partial"], false);

    let refused = registry
        .call(
            &owner,
            "dashboards.save",
            json!({ "name": "Nope", "cards": [card("number", "Write", "activities.scratch")] }),
        )
        .await
        .expect_err("a write is not a list");
    assert_eq!(refused.code, "views.not_a_list");

    let refused = registry
        .call(
            &owner,
            "dashboards.save",
            json!({ "name": "Nope", "cards": [card("number", "Self", "dashboards.list")] }),
        )
        .await
        .expect_err("a dashboard does not read itself");
    assert_eq!(refused.code, "views.not_a_list");

    let refused = registry
        .call(
            &owner,
            "dashboards.save",
            json!({ "name": "Empty", "cards": [] }),
        )
        .await
        .expect_err("no cards");
    assert_eq!(refused.code, "dashboards.bad_card");

    let kept = registry
        .call(
            &owner,
            "dashboards.drop",
            json!({ "id": "ready:desk", "version": 1 }),
        )
        .await
        .expect_err("a ready dashboard stays");
    assert_eq!(kept.code, "dashboards.ready_kept");

    let clash = registry
        .call(&owner, "dashboards.drop", json!({ "id": id, "version": 9 }))
        .await
        .expect_err("the version moved");
    assert_eq!(clash.code, "dashboards.stale");

    let stolen = registry
        .call(&staff, "dashboards.drop", json!({ "id": id, "version": 1 }))
        .await
        .expect_err("not this person's");
    assert_eq!(stolen.code, "dashboards.not_yours");

    let listed = registry.call(&owner, "dashboards.list", json!({})).await?;
    let names: Vec<&str> = listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert!(names.contains(&"Morning"));
    assert!(names.contains(&"dashboards.ready.accounting"));
    Ok(())
}

#[tokio::test]
async fn a_card_the_person_may_not_read_is_not_fetched() -> Result<()> {
    SECRET_CALLS.store(0, Ordering::SeqCst);
    let (db, ctx) = workspace().await?;
    let owner = signed(&db, &ctx, "ada@example.com", Role::Owner).await?;
    let staff = signed(&db, &ctx, "cam@example.com", Role::Staff).await?;
    let registry = registry();
    let secret = json!({
        "kind": "list",
        "title": "Secret",
        "action": "activities.secret",
        "measure": "count",
        "columns": ["secret"],
    });

    let refused = registry
        .call(
            &staff,
            "dashboards.save",
            json!({ "name": "Hidden", "cards": [secret.clone()] }),
        )
        .await
        .expect_err("staff may not read that list");
    assert_eq!(refused.code, "action.not_allowed");
    assert_eq!(SECRET_CALLS.load(Ordering::SeqCst), 0);

    let saved = registry
        .call(
            &owner,
            "dashboards.save",
            json!({ "name": "Hidden", "cards": [secret] }),
        )
        .await?;
    assert_eq!(
        SECRET_CALLS.load(Ordering::SeqCst),
        0,
        "saving does not read the list"
    );
    let id = saved["id"].as_str().expect("id").to_string();

    let shown = registry
        .call(&owner, "dashboards.show", json!({ "id": id }))
        .await?;
    assert_eq!(shown["cards"][0]["rows"][0]["secret"], "hidden");
    assert_eq!(SECRET_CALLS.load(Ordering::SeqCst), 1);

    owner
        .handle()
        .conn()
        .query("UPDATE saved_dashboard SET user = $next WHERE user = $user")
        .bind(("next", staff.principal().user.clone()))
        .bind(("user", owner.principal().user.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;

    let stripped = registry
        .call(&staff, "dashboards.show", json!({ "id": id }))
        .await?;
    assert_eq!(stripped["cards"][0]["refused"], true);
    assert!(
        !stripped.to_string().contains("hidden"),
        "a refused card carries no rows: {stripped}"
    );
    assert_eq!(
        SECRET_CALLS.load(Ordering::SeqCst),
        1,
        "the list was not read for somebody who may not"
    );
    Ok(())
}

#[tokio::test]
async fn a_formula_tile_asks_the_port_before_the_engine_is_pure() -> Result<()> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let web = root.join("../apps/web/src");
    let mut client = std::fs::read_to_string(web.join("renderer.tsx")).expect("client");
    // The components split out of it (spec 213, 1D) are the same drawing layer.
    for part in std::fs::read_dir(web.join("components")).expect("components") {
        client += &std::fs::read_to_string(part.expect("component").path()).expect("component");
    }
    assert!(client.contains("value=\"formula\""));

    let (db, ctx) = workspace().await?;
    let owner = signed(&db, &ctx, "ada@example.com", Role::Owner).await?;
    let registry = registry();
    let formula = "BALANCE(\"100\", \"2026-01-01\", \"2026-12-31\") - DEBIT(\"100\", \"2026-01-01\", \"2026-12-31\")";

    let open = account_figures::evaluate_with(&owner, formula, None)
        .await
        .expect_err("nothing is wired");
    assert_eq!(open.code, "figures.not_wired");

    account_figures::wire(&BOOK);
    *ANSWERS.lock().expect("answers") = vec![
        ("BALANCE".to_string(), "100".to_string(), 10_050),
        ("DEBIT".to_string(), "100".to_string(), 4_000),
    ];
    *MISSING.lock().expect("missing") = false;
    assert_eq!(
        account_figures::evaluate_tile(&owner, formula).await?,
        6_050
    );

    let saved = registry
        .call(
            &owner,
            "dashboards.save",
            json!({
                "name": "Cash tile",
                "cards": [{
                    "kind": "formula",
                    "title": "Cash",
                    "action": "activities.rows",
                    "measure": "count",
                    "formula": formula,
                }],
            }),
        )
        .await?;
    assert_eq!(saved["spec"]["cards"][0]["action"], "");
    assert_eq!(saved["spec"]["cards"][0]["format"], "money");
    let id = saved["id"].as_str().expect("id");

    let shown = registry
        .call(&owner, "dashboards.show", json!({ "id": id }))
        .await?;
    assert_eq!(shown["cards"][0]["kind"], "formula");
    assert_eq!(shown["cards"][0]["value"], 6_050);
    assert_eq!(shown["cards"][0]["unknown"], false);
    assert_eq!(shown["cards"][0]["format"], "money");

    *MISSING.lock().expect("missing") = true;
    let unknown = registry
        .call(&owner, "dashboards.show", json!({ "id": id }))
        .await?;
    assert_eq!(unknown["cards"][0]["unknown"], true);
    assert!(unknown["cards"][0].get("value").is_none());

    let bad = registry
        .call(
            &owner,
            "dashboards.save",
            json!({
                "name": "Not a call",
                "cards": [{
                    "kind": "formula",
                    "title": "Nope",
                    "action": "",
                    "measure": "count",
                    "formula": "f(x)",
                }],
            }),
        )
        .await
        .expect_err("not an account call");
    assert_eq!(bad.code, "formula.unknown_function");

    let free = registry
        .call(
            &owner,
            "dashboards.save",
            json!({
                "name": "A name",
                "cards": [{
                    "kind": "formula",
                    "title": "Nope",
                    "action": "",
                    "measure": "count",
                    "formula": "cash + 1",
                }],
            }),
        )
        .await
        .expect_err("a free name");
    assert_eq!(free.code, "formula.missing_variable");

    let backwards = registry
        .call(
            &owner,
            "dashboards.save",
            json!({
                "name": "Backwards",
                "cards": [{
                    "kind": "formula",
                    "title": "Nope",
                    "action": "",
                    "measure": "count",
                    "formula": "BALANCE(\"100\", \"2026-12-31\", \"2026-01-01\")",
                }],
            }),
        )
        .await
        .expect_err("the range runs backwards");
    assert_eq!(backwards.code, "figures.range_backwards");
    Ok(())
}

#[test]
fn formula_help_distinguishes_movements_from_a_balance() {
    for (language, movement, balance) in [
        ("en", "movement", "balance sheet"),
        ("de", "Bewegung", "Bilanz"),
        ("tr", "hareket", "bilan"),
    ] {
        let help = xlarge_platform::i18n::dictionary(language)
            .lines()
            .find(|line| line.starts_with("\"dashboards.help.formula\""))
            .expect("formula help");
        assert!(help.contains(movement) && help.contains(balance), "{help}");
    }
}
