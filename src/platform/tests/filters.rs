//! A saved filter: one person's own, or one a manager has shared (spec 178).

use serde_json::json;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::filters::{self, At, Saving, Spec};
use xlarge_platform::identity::{self, NewUser, Opened, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant::{self, NewTenant};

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

#[tokio::test]
async fn a_filter_is_one_persons_until_a_manager_shares_it() -> Result<()> {
    let schema = include_str!("../schema/tenant.surql");
    assert!(
        schema
            .contains("DEFINE TABLE OVERWRITE saved_filter SCHEMAFULL PERMISSIONS FOR select FULL")
    );
    let erased = include_str!("../src/identity/users.rs");
    assert!(erased.contains("DELETE saved_filter WHERE user = $id"));

    let (db, ctx) = workspace().await?;
    let operator = signed(&db, &ctx, "ada@example.com", Role::Operator).await?;
    let manager = signed(&db, &ctx, "bea@example.com", Role::Manager).await?;
    let staff = signed(&db, &ctx, "cam@example.com", Role::Staff).await?;

    let mine = filters::save(
        &operator,
        Saving {
            surface: "crm.leads".into(),
            name: "Open ones".into(),
            spec: Spec {
                query: Some("open".into()),
                ..Spec::default()
            },
        },
    )
    .await
    .expect("save");
    assert!(!mine.shared);
    assert_eq!(mine.version, 1);
    assert_eq!(mine.user, operator.principal().user);

    let refused = filters::publish(
        &operator,
        &At {
            id: mine.id.clone(),
            version: mine.version,
        },
    )
    .await
    .expect_err("an operator does not share");
    assert_eq!(refused.code, "filters.not_a_manager");

    let shared = filters::save(
        &manager,
        Saving {
            surface: "crm.leads".into(),
            name: "Everyone".into(),
            spec: Spec {
                by: vec!["stageName".into()],
                ..Spec::default()
            },
        },
    )
    .await
    .expect("save shared");
    let shared = filters::publish(
        &manager,
        &At {
            id: shared.id.clone(),
            version: shared.version,
        },
    )
    .await
    .expect("publish");
    assert!(shared.shared);
    assert_eq!(shared.version, 2);

    let stolen = filters::publish(
        &manager,
        &At {
            id: mine.id.clone(),
            version: mine.version,
        },
    )
    .await
    .expect_err("not the author's");
    assert_eq!(stolen.code, "filters.not_yours");

    let listed = filters::list(&staff, "crm.leads").await.expect("list");
    let names: Vec<&str> = listed["filters"]
        .as_array()
        .expect("filters")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(names, ["Everyone"]);
    assert_eq!(listed["filters"][0]["mine"], false);

    let as_manager = filters::list(&manager, "crm.leads").await.expect("list");
    assert_eq!(as_manager["filters"][0]["mine"], true);

    let mut registry = Registry::new();
    registry
        .add(filters::definitions())
        .expect("the filter actions");
    let seen = registry
        .call(&staff, "filters.read", json!({ "surface": "crm.leads" }))
        .await
        .expect("read through the registry");
    assert_eq!(seen["filters"].as_array().expect("filters").len(), 1);
    let refused = registry
        .call(
            &staff,
            "filters.publish",
            json!({ "id": shared.id, "version": shared.version }),
        )
        .await
        .expect_err("staff may not share");
    assert_eq!(refused.code, "action.not_allowed");

    let not_theirs = filters::remove(
        &staff,
        &At {
            id: shared.id.clone(),
            version: shared.version,
        },
    )
    .await
    .expect_err("somebody else's");
    assert_eq!(not_theirs.code, "filters.not_yours");

    let gone = filters::remove(
        &operator,
        &At {
            id: mine.id,
            version: mine.version,
        },
    )
    .await
    .expect("remove");
    assert_eq!(gone.name, "Open ones");

    let bad = filters::save(
        &operator,
        Saving {
            surface: "leads".into(),
            name: "No".into(),
            spec: Spec::default(),
        },
    )
    .await
    .expect_err("a surface is module.screen");
    assert_eq!(bad.code, "filters.bad_name");
    Ok(())
}
