//! A renamed module's rows, marks and grants move from the key it named as
//! its earlier one, and nothing else moves: another module's tables, a table
//! whose name only begins with the same letters, and a grant list that did
//! not change are left exactly as they were.

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::module_rename::{self, Rename};
use xlarge_platform::tenant::{self, NewTenant};

const RENAME: Rename<'static> = Rename {
    earlier: "old",
    now: "fresh",
    codes: &[("report", "code")],
};

async fn workspace(key: &str) -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: key.into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant_as_server(&TenantId::parse(key)?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    Ok((db, handle))
}

async fn rows(handle: &Handle, query: &str) -> Result<Vec<serde_json::Value>> {
    handle
        .conn()
        .query(query)
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

async fn run(handle: &Handle, query: &str) -> Result<()> {
    handle
        .conn()
        .query(query)
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

async fn tables(handle: &Handle) -> Result<Vec<String>> {
    let info = rows(handle, "INFO FOR DB").await?;
    Ok(info
        .first()
        .and_then(|db| db["tables"].as_object())
        .map(|tables| tables.keys().cloned().collect())
        .unwrap_or_default())
}

#[tokio::test]
async fn only_the_named_key_moves_and_the_record_ids_stay() -> Result<()> {
    let (_db, handle) = workspace("acme").await?;
    run(
        &handle,
        "DEFINE TABLE old_link SCHEMAFULL;
         DEFINE FIELD kind ON old_link TYPE string;
         DEFINE INDEX old_link_kind ON old_link FIELDS kind UNIQUE;
         DEFINE TABLE old_report SCHEMAFULL;
         DEFINE FIELD code ON old_report TYPE option<string>;
         DEFINE FIELD line ON old_report TYPE int;
         CREATE old_link:kept SET kind = 'partner';
         CREATE old_report:refused SET code = 'old.disagrees', line = 2;
         CREATE old_report:other SET code = 'partners.missing', line = 3;
         CREATE old_report:none SET line = 4;
         DEFINE TABLE other_preview SCHEMALESS;
         DEFINE TABLE other_link SCHEMALESS;
         DEFINE TABLE oldish_link SCHEMALESS;
         CREATE other_preview:one SET role = 'x';
         CREATE other_link:one SET kind = 'x';
         CREATE oldish_link:one SET kind = 'x';
         CREATE app_user:clerk CONTENT { email: 'clerk@example.com', name: 'Clerk', role: 'staff',
             state: 'active', added: ['zeta.read', 'old.load'] };
         CREATE app_user:kept CONTENT { email: 'kept@example.com', name: 'Kept', role: 'staff',
             state: 'active', added: ['zeta.read', 'alpha.read'] };
         CREATE app_user:narrowed CONTENT { email: 'narrow@example.com', name: 'Narrow', role: 'staff',
             state: 'active', modules: ['other', 'old'] };
         CREATE app_user:owner CONTENT { email: 'owner@example.com', name: 'Owner', role: 'owner',
             state: 'active', added: ['old.load'] };",
    )
    .await?;
    xlarge_platform::schema::apply(&handle, "old", 3, "DEFINE TABLE IF NOT EXISTS old_link;")
        .await?;
    xlarge_platform::seed::once(&handle, "old", || async { Ok(2) }).await?;
    run(
        &handle,
        "CREATE job SET key = 'old.nightly', action = 'old.sweep', schedule = 'every', every_seconds = 60;
         CREATE job SET key = 'other.nightly', action = 'other.sweep', schedule = 'every', every_seconds = 60;",
    )
    .await?;
    let version_before = rows(
        &handle,
        "SELECT version, fingerprint FROM _schema_version:old",
    )
    .await?;

    assert!(module_rename::move_workspace(&handle, &RENAME).await?);

    // The rows, under their ids, and the codes under the key with them.
    assert_eq!(
        rows(&handle, "SELECT VALUE kind FROM fresh_link:kept").await?,
        [serde_json::json!("partner")]
    );
    assert_eq!(
        rows(
            &handle,
            "SELECT record::id(id) AS id, code, type::is_none(code) AS absent
             FROM fresh_report ORDER BY id"
        )
        .await?,
        [
            serde_json::json!({ "id": "none", "code": null, "absent": true }),
            serde_json::json!({ "id": "other", "code": "partners.missing", "absent": false }),
            serde_json::json!({ "id": "refused", "code": "fresh.disagrees", "absent": false }),
        ]
    );
    let now = tables(&handle).await?;
    for gone in ["old_link", "old_report"] {
        assert!(
            !now.iter().any(|table| table == gone),
            "{gone} is still defined: {now:?}"
        );
    }
    for kept in ["other_preview", "other_link", "oldish_link"] {
        assert!(
            now.iter().any(|table| table == kept),
            "{kept} went: {now:?}"
        );
    }
    for table in ["other_preview", "other_link", "oldish_link"] {
        let found = rows(
            &handle,
            &format!("SELECT VALUE record::id(id) FROM {table}"),
        )
        .await?;
        assert_eq!(found, [serde_json::json!("one")], "{table}");
    }

    // The grants: a changed list moves and is sorted, an unchanged one keeps
    // its order, an absent one stays absent: NONE, never NULL.
    let users = rows(
        &handle,
        "SELECT record::id(id) AS id, added, modules,
             type::is_none(added) AS no_added, type::is_none(modules) AS no_modules
         FROM app_user ORDER BY id",
    )
    .await?;
    let none = serde_json::Value::Null;
    let user = |id: &str, added: serde_json::Value, modules: serde_json::Value| {
        serde_json::json!({
            "id": id,
            "no_added": added.is_null(),
            "no_modules": modules.is_null(),
            "added": added,
            "modules": modules,
        })
    };
    assert_eq!(
        users,
        [
            user(
                "clerk",
                serde_json::json!(["fresh.load", "zeta.read"]),
                none.clone()
            ),
            user(
                "kept",
                serde_json::json!(["zeta.read", "alpha.read"]),
                none.clone()
            ),
            user(
                "narrowed",
                none.clone(),
                serde_json::json!(["other", "fresh"])
            ),
            user("owner", serde_json::json!(["fresh.load"]), none.clone()),
        ]
    );

    // The jobs, and the marks that say the module is on.
    assert_eq!(
        rows(&handle, "SELECT key, action FROM job WHERE key IN ['old.nightly', 'fresh.nightly', 'other.nightly'] ORDER BY key").await?,
        [
            serde_json::json!({ "key": "fresh.nightly", "action": "fresh.sweep" }),
            serde_json::json!({ "key": "other.nightly", "action": "other.sweep" }),
        ]
    );
    assert_eq!(
        rows(
            &handle,
            "SELECT version, fingerprint FROM _schema_version:fresh"
        )
        .await?,
        version_before,
        "the version keeps its number and fingerprint"
    );
    assert!(
        rows(&handle, "SELECT * FROM _schema_version:old")
            .await?
            .is_empty()
    );
    assert_eq!(
        rows(&handle, "SELECT module, rows FROM _seeded:fresh").await?,
        [serde_json::json!({ "module": "fresh", "rows": 2 })]
    );
    assert!(rows(&handle, "SELECT * FROM _seeded:old").await?.is_empty());

    // Nothing is left to move, and a second pass changes nothing.
    let before = rows(&handle, "SELECT * FROM app_user ORDER BY id").await?;
    assert!(!module_rename::move_workspace(&handle, &RENAME).await?);
    assert_eq!(
        rows(&handle, "SELECT * FROM app_user ORDER BY id").await?,
        before
    );
    Ok(())
}

#[tokio::test]
async fn a_workspace_without_the_earlier_key_is_left_alone() -> Result<()> {
    let (_db, handle) = workspace("acme").await?;
    run(
        &handle,
        "DEFINE TABLE other_preview SCHEMALESS;
         DEFINE TABLE other_link SCHEMALESS;
         CREATE app_user:clerk CONTENT { email: 'clerk@example.com', name: 'Clerk', role: 'staff',
             state: 'active', added: ['other.load'] };",
    )
    .await?;
    let before = tables(&handle).await?;
    assert!(!module_rename::move_workspace(&handle, &RENAME).await?);
    assert_eq!(tables(&handle).await?, before);
    assert_eq!(
        rows(&handle, "SELECT VALUE added FROM app_user:clerk").await?,
        [serde_json::json!(["other.load"])]
    );
    Ok(())
}

#[tokio::test]
async fn the_platform_rows_of_one_workspace_move() -> Result<()> {
    let (db, _handle) = workspace("acme").await?;
    entitlement::grant(&db, "acme", "old", Some("since the start".into()), None).await?;
    entitlement::grant(&db, "acme", "partners", None, None).await?;
    entitlement::grant(&db, "globex", "old", None, None).await?;
    entitlement::keep_free(&db, Some(&["old".to_string(), "partners".to_string()])).await?;
    let platform = db.platform().await?;
    run(
        &platform,
        "CREATE workspace_app SET tenant = 'acme', app = 'old', since = '2026-01-02';
         CREATE workspace_app SET tenant = 'acme', app = 'partners', since = '2026-01-03';
         CREATE workspace_billing:acme SET apps = ['partners', 'old'], free_app = 'old';
         CREATE workspace_plan:acme SET plan = 'ucretsiz', kept_app = 'old', grandfathered = false,
             warned_23 = false, warned_28 = false;
         CREATE workspace_plan:globex SET plan = 'ucretsiz', kept_app = 'old', grandfathered = false,
             warned_23 = false, warned_28 = false;",
    )
    .await?;

    module_rename::move_platform(&platform, "acme", &RENAME).await?;

    let acme: Vec<(String, Option<String>)> = entitlement::list(&db, "acme")
        .await?
        .into_iter()
        .map(|row| (row.module, row.note))
        .collect();
    assert_eq!(
        acme,
        [
            ("fresh".to_string(), Some("since the start".to_string())),
            ("partners".to_string(), None),
        ]
    );
    let globex: Vec<String> = entitlement::list(&db, "globex")
        .await?
        .into_iter()
        .map(|row| row.module)
        .collect();
    assert_eq!(
        globex,
        ["old"],
        "another workspace's grant moves with its own pass"
    );
    assert_eq!(
        rows(
            &platform,
            "SELECT app, since FROM workspace_app WHERE tenant = 'acme' ORDER BY app"
        )
        .await?,
        [
            serde_json::json!({ "app": "fresh", "since": "2026-01-02" }),
            serde_json::json!({ "app": "partners", "since": "2026-01-03" }),
        ]
    );
    assert_eq!(
        rows(
            &platform,
            "SELECT apps, free_app FROM workspace_billing:acme"
        )
        .await?,
        [serde_json::json!({ "apps": ["partners", "fresh"], "free_app": "fresh" })]
    );
    // The app the free plan keeps is read against the catalog, which knows
    // only the key now.
    assert_eq!(
        rows(
            &platform,
            "SELECT record::id(id) AS tenant, kept_app FROM workspace_plan ORDER BY tenant"
        )
        .await?,
        [
            serde_json::json!({ "tenant": "acme", "kept_app": "fresh" }),
            serde_json::json!({ "tenant": "globex", "kept_app": "old" }),
        ]
    );
    let free: Vec<String> = entitlement::free(&db)
        .await?
        .unwrap_or_default()
        .into_iter()
        .collect();
    assert_eq!(free, ["fresh", "partners"]);

    // Twice is once.
    module_rename::move_platform(&platform, "acme", &RENAME).await?;
    assert_eq!(entitlement::list(&db, "acme").await?.len(), 2);
    Ok(())
}
