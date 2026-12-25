//! A product outside the workspace mounts a named set of modules (spec 166):
//! the manifests, actions, subscribers, `events.drain`, migrations and seed
//! all come from the set, and the product's heading is an overlay that does
//! not touch the module.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

#[path = "mount/restore.rs"]
mod restore;
mod support;
use support::{Books, fake};

#[test]
fn a_set_carries_its_subscribers_and_its_outbox_drain() {
    let mount = xlarge_door::mount![fake].expect("a set with every dependency");
    let subscribers = mount.subscribers();
    assert_eq!(subscribers.len(), 1);
    assert_eq!(subscribers[0].event, "fake.happened");
    assert_eq!(mount.drain_events().name, "events.drain");
}

#[test]
fn a_set_builds_manifests_actions_and_the_outbox_drain() {
    // Expense declares products, partners, sales and invoice (spec 178 A40).
    // They are carried, with what those need, so this set still mounts only
    // expense and tax.
    let mount = xlarge_door::mount![
        xlarge_module_expense,
        xlarge_module_tax ;
        xlarge_module_uom,
        xlarge_module_currency,
        xlarge_module_partners,
        xlarge_module_products,
        xlarge_module_sales,
        xlarge_module_invoice
    ]
    .expect("a set with every dependency")
    .with_gate("books.see")
    .with_group_as("Muhasebe");

    // The manifests are the modules' own, under one heading.
    let manifests = mount.manifests().expect("manifests");
    let keys: Vec<&str> = manifests.iter().map(|m| m.key.as_str()).collect();
    assert_eq!(keys, ["expense", "tax"]);
    for manifest in &manifests {
        for entry in &manifest.extends.nav {
            assert_eq!(entry.group, "Muhasebe", "{}", entry.surface);
        }
    }

    // Every action of the set, and the outbox drain, are in the registry.
    let mut registry = Registry::new();
    mount.add_to(&mut registry).expect("registry pieces");
    for action in ["expense.create", "expense.approve", "tax.list"] {
        assert!(registry.get(action).is_ok(), "{action}");
    }
    assert!(registry.get("events.drain").is_ok());
    assert_eq!(mount.drain_events().name, "events.drain");
    assert!(
        mount
            .schema_texts()
            .contains(&xlarge_module_expense::SCHEMA)
    );
    assert!(mount.schema_texts().contains(&xlarge_module_tax::EXTENDS));
    assert!(mount.surfaces().iter().any(|(s, _)| *s == "expense.list"));
}

#[test]
fn the_books_set_mounts_no_sales_stock_or_purchase() {
    // The console's first cut: the books, with invoice and what it needs
    // compiled at the pin but mounted for no screen or action. Purchase is
    // not named at all; bank's crate reaches it where it exists.
    let mount = xlarge_door::mount![
        xlarge_module_expense,
        xlarge_module_partners,
        xlarge_module_currency,
        xlarge_module_tax,
        xlarge_module_accounting,
        xlarge_module_bank ;
        xlarge_module_invoice,
        xlarge_module_products,
        xlarge_module_sales,
        xlarge_module_uom
    ]
    .expect("the books set and its carried dependencies")
    .with_group_as("Muhasebe");

    let manifests = mount.manifests().expect("manifests");
    let keys: Vec<&str> = manifests.iter().map(|m| m.key.as_str()).collect();
    for absent in ["sales", "stock", "purchase", "invoice"] {
        assert!(!keys.contains(&absent), "{absent} is mounted: {keys:?}");
    }
    for present in [
        "expense",
        "partners",
        "currency",
        "tax",
        "accounting",
        "bank",
    ] {
        assert!(keys.contains(&present), "{present} is missing: {keys:?}");
    }

    let screens: Vec<&str> = mount.surfaces().into_iter().map(|(name, _)| name).collect();
    for absent in ["sales.", "stock.", "purchase.", "invoice."] {
        assert!(
            !screens.iter().any(|screen| screen.starts_with(absent)),
            "{absent} has a screen: {screens:?}"
        );
    }
    assert!(
        screens
            .iter()
            .any(|screen| screen.starts_with("accounting."))
    );
    // Carried so the posting run can read invoice. Not mounted, so no screen.
    assert!(
        mount
            .schema_texts()
            .contains(&xlarge_module_invoice::SCHEMA)
    );
    assert!(mount.schema_texts().contains(&xlarge_module_sales::SCHEMA));
}

#[test]
fn a_set_that_leaves_out_a_declared_dependency_is_refused() {
    let refused = xlarge_door::mount![xlarge_module_expense].expect_err("expense needs tax");
    assert_eq!(refused.code, "mount.missing_dependency");
    assert_eq!(refused.params.get("needs").map(String::as_str), Some("tax"));
}

/// `books.see` does too; another Manager, an Operator and Staff are refused,
/// even though the role table gives them the `.read` the action asks for.
#[tokio::test]
async fn books_see_is_asked_after_the_role_and_never_instead_of_it() {
    let mount = xlarge_door::mount![fake]
        .expect("a set with every dependency")
        .with_gate("books.see");
    xlarge_door::install(Books { mount });

    let db = Db::in_memory().await.expect("a database");
    let files = xlarge_platform::files::Store::in_memory();
    tenant::create(
        &db,
        NewTenant {
            key: "books".into(),
            name: "The books".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("a workspace");
    xlarge_platform::entitlement::grant(&db, "books", "fake", None, None)
        .await
        .expect("the fake");
    let tenant = TenantId::parse("books").expect("a key");
    let handle = db.tenant(&tenant).await.expect("a handle");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("its people");
    for (email, role) in [
        ("owner@example.com", xlarge_platform::identity::Role::Owner),
        (
            "manager@example.com",
            xlarge_platform::identity::Role::Manager,
        ),
        (
            "other@example.com",
            xlarge_platform::identity::Role::Manager,
        ),
        (
            "operator@example.com",
            xlarge_platform::identity::Role::Operator,
        ),
        ("staff@example.com", xlarge_platform::identity::Role::Staff),
    ] {
        xlarge_platform::identity::create_user(
            &handle,
            xlarge_platform::identity::NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await
        .expect("a person");
    }
    let open = |email: &'static str| {
        let db = db.clone();
        let files = files.clone();
        async move {
            let grant = xlarge_platform::identity::sign_in(
                &db.tenant(&TenantId::parse("books").expect("a key"))
                    .await
                    .expect("a handle"),
                email,
                "a long enough password",
            )
            .await
            .expect("signed in");
            Ctx::open(&db, &files, "books", &grant.token)
                .await
                .expect("a context")
        }
    };
    let owner = open("owner@example.com").await;
    let other = open("other@example.com").await;
    let operator = open("operator@example.com").await;
    let staff = open("staff@example.com").await;

    let registry = xlarge_door::registry().expect("the product's registry");
    let manager_id = xlarge_platform::identity::get_user(&handle, "manager@example.com")
        .await
        .expect("the manager")
        .id;
    registry
        .call(
            &owner,
            "identity.give",
            serde_json::json!({ "id": manager_id, "permission": "books.see" }),
        )
        .await
        .expect("the owner gives the manager the books");
    let manager = open("manager@example.com").await;

    for (who, allowed) in [
        (&owner, true),
        (&manager, true),
        (&other, false),
        (&operator, false),
        (&staff, false),
    ] {
        let answer = registry.call(who, "fake.read", serde_json::json!({})).await;
        assert_eq!(
            answer.is_ok(),
            allowed,
            "{} {}",
            who.principal().email,
            answer
                .as_ref()
                .err()
                .map(|err| err.code.as_str())
                .unwrap_or("allowed")
        );
        if let Err(refused) = answer {
            assert_eq!(refused.code, "product.not_allowed");
            assert_eq!(
                refused.params.get("permission").map(String::as_str),
                Some("books.see")
            );
        }
    }
}

#[tokio::test]
async fn a_mounted_set_migrates_and_sows_its_tables() {
    let db = Db::in_memory().await.expect("a database");
    tenant::create(
        &db,
        NewTenant {
            key: "books".into(),
            name: "The books".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("a workspace");
    let tenant = TenantId::parse("books").expect("a key");
    let handle = db.tenant(&tenant).await.expect("a handle");

    // Carried, not mounted: expense declares them (spec 178 A40) and their
    // tables have to exist, while this set still shows only expense and tax.
    let mount = xlarge_door::mount![
        xlarge_module_expense,
        xlarge_module_tax ;
        xlarge_module_uom,
        xlarge_module_currency,
        xlarge_module_partners,
        xlarge_module_products,
        xlarge_module_sales,
        xlarge_module_invoice
    ]
    .expect("a set with every dependency");
    let applied = mount.migrate_all(&handle).await.expect("migrated");
    assert!(applied >= 2, "{applied}");

    // The tables and the starting rows are there; a second pass changes
    // nothing and is not an error.
    let mut answer = handle
        .conn()
        .query("SELECT * FROM expense_category")
        .await
        .expect("the module's tables");
    let categories: Vec<serde_json::Value> = answer.take(0).expect("categories");
    assert!(!categories.is_empty(), "the expense categories are sown");
    mount.migrate_all(&handle).await.expect("migrated twice");
}

/// Simulate a detail query supplied by a host that this product does not run.
fn without_partner_query(
    manifest: fn() -> xlarge_platform::error::Result<xlarge_platform::ModuleManifest>,
) -> xlarge_door::mount::Mount {
    let mut modules = xlarge_door::mounted_modules![xlarge_module_partners];
    modules[0].actions = || {
        let mut actions = xlarge_module_partners::actions::definitions();
        actions.retain(|action| action.name != "partners.get");
        actions
    };
    modules[0].manifest = manifest;
    xlarge_door::mount::Mount::new(modules, vec![]).expect("one module")
}

#[test]
fn a_mounted_screen_without_its_query_is_left_out_and_logged_once() {
    let mount = without_partner_query(|| {
        let mut manifest = xlarge_module_partners::manifest()?;
        manifest
            .spoken
            .retain(|entry| entry.action != "partners.get");
        Ok(manifest)
    });
    static LOG: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    let log = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(|| tracing_subscriber::fmt::MakeWriter::make_writer(&LOG))
        .finish();
    // While only one subscriber lives in the process, a log line first reached
    // by another test's thread is asked of that thread's own subscriber (none)
    // and switched off for everyone. A second one makes tracing ask them all.
    let _second = tracing::Dispatch::new(tracing_subscriber::registry());
    tracing::subscriber::with_default(log, || {
        for _ in 0..2 {
            let mut registry = Registry::new();
            mount.add_to(&mut registry).expect("the product starts");
            assert!(registry.screen("partners.partner").is_none());
            assert!(registry.screen("partners.list").is_some());
            assert!(
                registry
                    .spoken()
                    .any(|entry| entry.action == "partners.create")
            );
        }
    });
    let bytes = LOG.lock().expect("the log");
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(
        text.lines()
            .filter(
                |line| line.contains("module=partners") && line.contains("screen=partners.partner")
            )
            .count(),
        1,
        "{text}"
    );
}

#[test]
fn a_mounted_spoken_entry_still_needs_its_screen_and_action() {
    let screen = without_partner_query(|| {
        let mut manifest = xlarge_module_partners::manifest()?;
        manifest
            .spoken
            .retain(|entry| entry.action == "partners.create");
        manifest.spoken[0].screen = "partners.partner".into();
        Ok(manifest)
    });
    let action = without_partner_query(xlarge_module_partners::manifest);
    for (mount, name, reason) in [
        (screen, "partners.create", "registry.spoken_unknown_screen"),
        (action, "partners.get", "registry.spoken_unknown_action"),
    ] {
        let err = mount
            .add_to(&mut Registry::new())
            .expect_err("an invalid spoken entry");
        assert_eq!(err.code, reason);
        assert_eq!(err.params["module"], "partners");
        assert_eq!(err.params["action"], name);
    }
}

fn with_review_table(table: &'static str) -> xlarge_door::mount::Mount {
    let mut modules = xlarge_door::mounted_modules![xlarge_module_partners];
    let mut screens = xlarge_module_partners::SURFACES.to_vec();
    screens.push(("partners.lines", table));
    modules[0].surfaces = screens.leak();
    xlarge_door::mount::Mount::new(modules, vec![]).expect("one module")
}

const LINES: &str = r#"
surface = "partners.lines"
title = "partners.title.list"
profile = "full"
[query]
action = "partners.list"
key = "lines"
[[components]]
id = "root"
type = "Card"
[[components]]
id = "lines"
parent = "root"
type = "Table"
rows = "/lines"
review_action = "partners.create"
[[components.columns]]
field = "name"
review_field = "partner"
review_lookup = "partners.get"
label = "partners.field.name"
"#;

#[test]
fn mounted_forms_and_columns_supply_review_fields() {
    let mut registry = Registry::new();
    with_review_table(LINES)
        .add_to(&mut registry)
        .expect("valid screens");
    let detail = registry.screen("partners.partner").expect("detail read");
    assert!(!detail.submits.iter().any(|action| action == "erasure.ask"));
    assert!(
        !detail
            .review_fields
            .keys()
            .any(|(action, _)| action == "erasure.ask")
    );
    let form = registry.screen("partners.form").expect("form");
    let name = &form.review_fields[&("partners.create".into(), "name".into())];
    assert_eq!(name.label, "partners.field.name");
    assert_eq!(name.format, "text");
    assert!(form.draft_fields.is_empty());
    let table = registry.screen("partners.lines").expect("table");
    let partner = &table.review_fields[&("partners.create".into(), "lines.partner".into())];
    assert_eq!(partner.label, "partners.field.name");
    assert_eq!(partner.format, "record");
    assert_eq!(partner.lookup.as_deref(), Some("partners.get"));
}

#[test]
fn an_invalid_review_lookup_refuses_the_whole_mount() {
    for lookup in ["partners.create", "partners.unknown"] {
        let mut registry = Registry::new();
        let err = with_review_table(LINES.replace("partners.get", lookup).leak())
            .add_to(&mut registry)
            .expect_err("a lookup must name a read");
        assert_eq!(err.params["surface"], "partners.lines");
        assert!(registry.iter().next().is_none());
        assert!(registry.screens().next().is_none());
        assert!(registry.spoken().next().is_none());
    }
}
