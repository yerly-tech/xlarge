//! One-time migrations across a real takeout and restore.

use super::{Books, Db, NewTenant, tenant};
use xlarge_module_uom::{actions, model::UnitEdit};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::{db::Handle, simple};

async fn workspace() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    let source = tenant::create(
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
    let handle = db.tenant(&source.id()?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::seed(&handle).await?;
    Ok((db, handle))
}

async fn round_trip(db: &Db) -> Result<Handle> {
    let product = Books {
        mount: xlarge_door::mount![xlarge_module_uom]?,
    };
    let store = Store::in_memory();
    let takeout = tenant::export(db, &store, "acme").await?;
    let (restored, _) = xlarge_door::restore::restore_from(
        &product,
        db,
        &store,
        "back",
        "Acme",
        || Ok(std::io::Cursor::new(takeout.as_bytes())),
        "acme.xlarge",
    )
    .await?;
    db.tenant(&restored.id()?).await
}

#[tokio::test]
async fn a_restore_leaves_an_unseen_tour_due() -> Result<()> {
    let (db, handle) = workspace().await?;
    let invited = identity::create_user(
        &handle,
        NewUser {
            email: "invited@example.com".into(),
            name: "Invited".into(),
            role: Role::Staff,
            password: None,
        },
    )
    .await?;
    assert!(simple::tour_due(&handle, &invited.id).await?);
    let back = round_trip(&db).await?;
    assert!(simple::tour_due(&back, &invited.id).await?);
    Ok(())
}

async fn restored_symbol(change: &str) -> Result<Option<String>> {
    let (db, handle) = workspace().await?;
    let kg = actions::by_code(&handle, "KG").await?;
    assert_eq!(kg.symbol.as_deref(), Some("kg"));
    let cleared = actions::update(
        &handle,
        UnitEdit {
            id: kg.id,
            version: kg.version,
            name: None,
            symbol: Some(None),
        },
    )
    .await?;
    assert_eq!(cleared.symbol, None);
    if !change.is_empty() {
        handle.conn().query(change.to_owned()).await?.check()?;
    }
    let back = round_trip(&db).await?;
    Ok(actions::by_code(&back, "KG").await?.symbol)
}

#[tokio::test]
async fn a_restore_keeps_a_cleared_symbol_clear() -> Result<()> {
    assert_eq!(restored_symbol("").await?, None);
    Ok(())
}

#[tokio::test]
async fn a_takeout_from_before_symbols_gets_them_on_restore() -> Result<()> {
    let symbol = restored_symbol(
        "UPDATE _schema_version:uom SET version = 2;
         REMOVE TABLE uom_symbol_pass;
         REMOVE TABLE uom_symbol_attempt;",
    )
    .await?;
    assert_eq!(symbol.as_deref(), Some("kg"));
    Ok(())
}

#[tokio::test]
async fn an_unknown_version_cannot_skip_the_symbol_pass() -> Result<()> {
    for version in ["999999", "NONE", "'4'"] {
        let change = format!(
            "DEFINE FIELD OVERWRITE version ON _schema_version TYPE any;
             UPDATE _schema_version:uom SET version = {version};"
        );
        assert_eq!(
            restored_symbol(&change).await?.as_deref(),
            Some("kg"),
            "{version}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_older_boot_keeps_newer_definitions_after_an_index_failure() -> Result<()> {
    use xlarge_platform::{db::TEST_BUDGET, index_build, schema};
    let (_db, handle) = workspace().await?;
    let product = Books {
        mount: xlarge_door::mount![xlarge_module_uom]?,
    };
    let newer = identity::SCHEMA_VERSION + 1;
    schema::apply(
        &handle,
        "identity",
        newer,
        "DEFINE FUNCTION OVERWRITE fn::from_later() { RETURN 1; };
         DEFINE EVENT OVERWRITE company_later ON company WHEN false THEN {};
         DEFINE INDEX OVERWRITE broken_later ON company FIELDS name INVALID;",
    )
    .await?;
    tokio::time::timeout(TEST_BUDGET, async {
        while !index_build::in_error()
            .iter()
            .any(|key| key.ends_with(".company.broken_later"))
        {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("failed index reported");
    assert_eq!(
        schema::current_version(&handle, "identity").await?,
        Some(identity::SCHEMA_VERSION)
    );
    assert_eq!(
        schema::definitions_version(&handle, "identity").await?,
        Some(newer)
    );
    xlarge_door::restore::bring_up_to_date(&product, &handle).await?;
    handle
        .conn()
        .query("RETURN fn::from_later()")
        .await?
        .check()
        .expect("older boot removed the newer function");
    let info: Option<serde_json::Value> = handle
        .conn()
        .query("INFO FOR TABLE company")
        .await?
        .take(0)?;
    assert!(
        info.expect("company")["events"]
            .get("company_later")
            .is_some()
    );
    Ok(())
}
