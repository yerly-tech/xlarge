//! The mount a product outside the workspace gets from two module crates
//! (spec 166): manifests, actions, subscribers, `events.drain`, migrations
//! and seed.

use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

fn mount() -> xlarge_door::mount::Mount {
    mounted_product::mounted().expect("expense and the tax it declares")
}

#[test]
fn the_mount_carries_manifests_actions_subscribers_and_the_outbox_drain() {
    let mount = mount();

    let manifests = mount.manifests().expect("manifests");
    let keys: Vec<&str> = manifests.iter().map(|m| m.key.as_str()).collect();
    assert_eq!(keys, ["expense", "tax"]);

    let mut registry = Registry::new();
    mount.add_to(&mut registry).expect("registry pieces");
    for action in [
        "expense.create",
        "expense.approve",
        "tax.list",
        "tax.create",
    ] {
        assert!(registry.get(action).is_ok(), "{action}");
    }
    assert!(registry.get("events.drain").is_ok());
    assert_eq!(mount.drain_events().name, "events.drain");

    // The helper asks each crate. Whatever those two publish is the list,
    // including none: a subscriber added in either crate shows up here.
    let published: Vec<&str> = xlarge_module_expense::events::definitions()
        .iter()
        .chain(xlarge_module_tax::events::definitions().iter())
        .map(|subscriber| subscriber.name)
        .collect();
    let mounted: Vec<&str> = mount.subscribers().iter().map(|s| s.name).collect();
    assert_eq!(mounted, published);

    assert!(
        mount
            .schema_texts()
            .contains(&xlarge_module_expense::SCHEMA)
    );
    assert!(mount.schema_texts().contains(&xlarge_module_tax::SCHEMA));
}

#[tokio::test]
async fn the_mount_migrates_and_sows_both_modules() {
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

    let mount = mount();
    let applied = mount.migrate_all(&handle).await.expect("migrated");
    assert!(applied >= 2, "{applied}");

    let mut categories = handle
        .conn()
        .query("SELECT * FROM expense_category")
        .await
        .expect("the expense tables");
    let categories: Vec<serde_json::Value> = categories.take(0).expect("categories");
    assert!(!categories.is_empty(), "the expense categories are sown");

    let mut rates = handle
        .conn()
        .query("SELECT * FROM tax")
        .await
        .expect("the tax tables");
    let rates: Vec<serde_json::Value> = rates.take(0).expect("rates");
    assert!(!rates.is_empty(), "the tax rates are sown");

    // A second pass changes nothing and is not an error. Seed is the same
    // call the boot makes again.
    mount.migrate_all(&handle).await.expect("migrated twice");
    mount.seed(&handle).await.expect("sown again");
}

#[test]
fn mounted_actions_have_their_screens_gates_and_spoken_checks() {
    let mut registry = Registry::new();
    xlarge_door::mount![xlarge_module_partners]
        .unwrap()
        .add_to(&mut registry)
        .unwrap();
    assert!(
        registry
            .spoken()
            .any(|entry| entry.action == "partners.get")
    );
    assert!(registry.is_gated(registry.get("partners.add_bank").unwrap()));

    let mut modules = xlarge_door::mounted_modules![xlarge_module_partners];
    modules[0].manifest = || {
        let mut manifest = xlarge_module_partners::manifest()?;
        manifest.spoken[0].screen = "partners.absent".into();
        Ok(manifest)
    };
    let mount = xlarge_door::mount::Mount::new(modules, vec![]).unwrap();
    let err = mount.add_to(&mut Registry::new()).unwrap_err();
    assert_eq!(err.code, "registry.spoken_unknown_screen");
}
