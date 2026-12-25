//! What happens to a database that has been in use when the product changes.
//!
//! There are no numbered migration files here. A module owns one schema file
//! written so that applying it again changes nothing, and a version number in
//! its manifest; a server brings a database up to date at boot. That is a
//! promise about data somebody depends on, so it is tested rather than assumed.

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::{audit, schema, series};

/// What the next version of a module's schema might do: add a table, add a
/// field to a table that already has rows, and add an index. The three changes
/// that carry a risk of losing something.
///
/// The fourth — moving the expression of a column that is computed and stored —
/// carries a risk of *keeping* something, and has a file of its own below, in
/// `a_derived_column_whose_expression_moves_is_recomputed`.
const NEXT_VERSION: &str = r#"
DEFINE TABLE IF NOT EXISTS visit SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS at ON visit TYPE datetime DEFAULT time::now();

DEFINE FIELD IF NOT EXISTS nickname ON app_user TYPE option<string>;
DEFINE FIELD IF NOT EXISTS signature ON attachment TYPE option<string>;

DEFINE INDEX IF NOT EXISTS app_user_name ON app_user FIELDS name;
"#;

async fn a_database_in_use() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;

    identity::create_user(
        &handle,
        NewUser {
            email: "ahmet@example.com".into(),
            name: "Ahmet".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    series::ensure(
        &handle,
        series::NewSeries {
            key: "invoice".into(),
            prefix: "INV-".into(),
            padding: 6,
            reset: series::Reset::Never,
            show_period: false,
        },
    )
    .await?;
    series::next(&handle, "invoice", "Europe/Istanbul").await?;
    series::next(&handle, "invoice", "Europe/Istanbul").await?;
    Ok(handle)
}

#[tokio::test]
async fn a_database_with_data_in_it_survives_the_next_schema() -> Result<()> {
    let handle = a_database_in_use().await?;

    // The next version arrives, the way a server applies it at boot.
    let applied = schema::apply(
        &handle,
        "identity",
        identity::SCHEMA_VERSION + 1,
        NEXT_VERSION,
    )
    .await?;
    assert!(
        applied,
        "a database behind the version takes the new statements"
    );

    // Nothing that was there is gone.
    let people = identity::list_users(&handle).await?;
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].email, "ahmet@example.com");
    assert_eq!(people[0].name, "Ahmet");

    // Including what somebody could still sign in with.
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;

    // And a count that people have seen carries on rather than restarting.
    let next = series::next(&handle, "invoice", "Europe/Istanbul").await?;
    assert_eq!(next, "INV-000003");

    // The new field is there, empty, on the row that existed before it did.
    let mut response = handle
        .conn()
        .query("SELECT nickname FROM app_user ORDER BY id LIMIT 1")
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows.len(), 1);
    assert!(rows[0]["nickname"].is_null(), "{:?}", rows[0]);

    // And the new table answers.
    handle
        .conn()
        .query("CREATE visit SET at = time::now()")
        .await?
        .check()?;
    Ok(())
}

// turkish-on-purpose: the dotted capital I is the whole of this defect — the
// two folds disagree about that one letter, so it has to be written out.
/// The fourth change a next version can make, and the one nothing caught: a
/// derived column whose expression moves, on a database that already holds a
/// row.
///
/// `DEFINE FIELD … VALUE <expression>` is computed when a row is written and
/// stored. Redefining it changes what the **next** write computes and nothing
/// that is already there, and redefining the unique index over it indexes what
/// is stored — so both statements succeed, report nothing, and leave the old
/// value in place. A workspace created before `product.sku_key` moved from
/// `string::lowercase(sku)` to `fn::fold_key(sku)` kept `İST-1` stored as
/// `i̇st-1` — a plain `i` and a combining dot, which is what English folding
/// makes of the Turkish dotted capital — and then accepted `İST-1` a second
/// time as `ist-1`. Two live rows, one SKU, both printing the same on every
/// label, against invariant 202, and it survived every restart.
///
/// The three cases above are about what a schema change must not lose. This one
/// is about what it must not leave behind. Found by the phase 2 audit,
/// 2026-09-21; measured on the real `product` table before it was written.
#[tokio::test]
async fn a_derived_column_whose_expression_moves_is_recomputed() -> Result<()> {
    let handle = a_database_in_use().await?;

    // Yesterday's file: a key folded the way English folds, and a unique index
    // that believes what is stored.
    let before = "DEFINE TABLE OVERWRITE label SCHEMAFULL;
                  DEFINE FIELD OVERWRITE code ON label TYPE string;
                  DEFINE FIELD OVERWRITE code_key ON label VALUE string::lowercase(code);
                  DEFINE INDEX OVERWRITE label_code ON label FIELDS code_key UNIQUE;";
    assert!(schema::apply(&handle, "labels", 1, before).await?);
    // turkish-on-purpose: the dotted capital I is what the two folds disagree
    // about, so the row this test writes has to be spelt with it.
    handle
        .conn()
        .query("CREATE label:one SET code = 'İST-1'")
        .await?
        .check()?;

    // Today's: the Turkish fold, and — after the marker — the sentence that
    // brings what is stored up to what the definitions now say. Any write of a
    // row recomputes every `VALUE` field on it, so a module's recompute names
    // whatever column its own guards will let it move.
    let after = format!(
        "DEFINE TABLE OVERWRITE label SCHEMAFULL;
         DEFINE FIELD OVERWRITE code ON label TYPE string;
         DEFINE FIELD OVERWRITE code_key ON label VALUE fn::fold_key(code);
         DEFINE INDEX OVERWRITE label_code ON label FIELDS code_key UNIQUE;
{}
         UPDATE label SET code = code WHERE code_key != fn::fold_key(code);",
        schema::RECOMPUTE_MARKER
    );
    assert!(
        schema::apply(&handle, "labels", 1, &after).await?,
        "the changed file is applied"
    );

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code_key FROM label")
        .await?
        .take(0)?;
    assert_eq!(
        rows[0]["code_key"], "ist-1",
        "the row still holds what the expression the file replaced computed"
    );

    // turkish-on-purpose: the same letter, for the same reason.
    // Which is the whole of it: an upgraded workspace refuses the second
    // `İST-1` exactly as a fresh one does.
    let again = handle
        .conn()
        .query("CREATE label:two SET code = 'İST-1'")
        .await?
        .check();
    assert!(
        again.is_err(),
        "the same code was accepted twice after an upgrade"
    );
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code FROM label")
        .await?
        .take(0)?;
    assert_eq!(rows.len(), 1, "two live rows with one code: {rows:?}");

    // An edit that moves no expression writes no row: the recompute asks the
    // database to compare what is stored with what the file now computes, so
    // the ordinary case costs a scan and moves nobody's `updated_at`.
    let was: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code_key, id FROM label")
        .await?
        .take(0)?;
    assert!(schema::apply(&handle, "labels", 1, &format!("{after}\n-- a comment")).await?);
    let now: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT code_key, id FROM label")
        .await?
        .take(0)?;
    assert_eq!(was, now);

    // And a workspace being born has nothing to bring up to date, so the
    // recompute is not run there. This one would stop the apply if it were.
    let db = Db::in_memory().await?;
    let fresh = db.tenant(&TenantId::parse("beta")?).await?;
    let would_refuse = format!(
        "DEFINE TABLE OVERWRITE label SCHEMAFULL;\n{}\nTHROW 'a recompute ran on a new workspace';",
        schema::RECOMPUTE_MARKER
    );
    assert!(schema::apply(&fresh, "labels", 1, &would_refuse).await?);
    Ok(())
}

/// A recompute that fails says why. In a transaction that failed, every other
/// statement answers "was not executed" too, and the boot was told the first of
/// those instead of the refusal that stopped it.
#[tokio::test]
async fn a_recompute_that_fails_reports_its_own_error() -> Result<()> {
    let handle = a_database_in_use().await?;
    let file = "DEFINE TABLE OVERWRITE label SCHEMALESS;";
    assert!(schema::apply(&handle, "labels", 1, file).await?);
    let refusing = format!(
        "{file}\n{}\nBEGIN;
         UPDATE label SET seen = true;
         THROW '{{\"code\":\"label.two_rows_collide\",\"field\":\"code\"}}';
         COMMIT;",
        schema::RECOMPUTE_MARKER
    );
    let refused = schema::apply(&handle, "labels", 2, &refusing)
        .await
        .expect_err("the recompute refuses");
    assert_eq!(refused.code, "label.two_rows_collide", "{refused:?}");
    assert_eq!(refused.field.as_deref(), Some("code"), "{refused:?}");
    Ok(())
}

#[tokio::test]
async fn a_database_already_at_the_new_version_is_left_alone() -> Result<()> {
    let handle = a_database_in_use().await?;
    assert!(
        schema::apply(
            &handle,
            "identity",
            identity::SCHEMA_VERSION + 1,
            NEXT_VERSION
        )
        .await?
    );

    // A second server starting, or the same one restarting. Applying again is
    // not an error and changes nothing, which is what lets a server bring a
    // database up to date by itself rather than asking an operator to.
    assert!(
        !schema::apply(
            &handle,
            "identity",
            identity::SCHEMA_VERSION + 1,
            NEXT_VERSION
        )
        .await?
    );
    assert_eq!(identity::list_users(&handle).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn the_audit_chain_still_verifies_after_an_upgrade() -> Result<()> {
    let handle = a_database_in_use().await?;
    audit::write(
        &handle,
        audit::Record {
            // Not about one record of a module's (spec 008).
            subject: None,
            tenant: "acme",
            action: "notes.write",
            principal: &xlarge_platform::identity::Principal::system(),
            input: None,
            before: None,
            after: Some(serde_json::json!({ "text": "before the upgrade" })),
        },
    )
    .await?;

    schema::apply(
        &handle,
        "identity",
        identity::SCHEMA_VERSION + 1,
        NEXT_VERSION,
    )
    .await?;

    // The chain is the one thing an upgrade must not be able to disturb: if a
    // schema change could break it, nobody could tell that from tampering.
    assert!(audit::verify(&handle).await?.is_whole());
    audit::write(
        &handle,
        audit::Record {
            // Not about one record of a module's (spec 008).
            subject: None,
            tenant: "acme",
            action: "notes.write",
            principal: &xlarge_platform::identity::Principal::system(),
            input: None,
            before: None,
            after: Some(serde_json::json!({ "text": "after the upgrade" })),
        },
    )
    .await?;
    assert!(audit::verify(&handle).await?.is_whole());
    assert_eq!(audit::all(&handle).await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn a_version_that_goes_backwards_changes_nothing() -> Result<()> {
    let handle = a_database_in_use().await?;
    schema::apply(
        &handle,
        "identity",
        identity::SCHEMA_VERSION + 1,
        NEXT_VERSION,
    )
    .await?;

    // An older binary, started by accident against a newer database. It must
    // not undo anything: the newest schema wins, and the operator finds out
    // from the product rather than from a missing column.
    let applied = schema::apply(
        &handle,
        "identity",
        3,
        "DEFINE TABLE IF NOT EXISTS nonsense;",
    )
    .await?;
    assert!(
        !applied,
        "an older version does not reach into a newer database"
    );

    let mut response = handle.conn().query("INFO FOR DB").await?;
    let info: Option<serde_json::Value> = response.take(0)?;
    let tables = info.expect("the database describes itself");
    assert!(
        tables["tables"].get("nonsense").is_none(),
        "the older schema was not applied"
    );
    Ok(())
}

/// The tenant schema exactly as it was committed at version 2, before stream
/// tickets existed. Kept as a file rather than rebuilt, because the point is a
/// database somebody really could have.
const TENANT_SCHEMA_V2: &str = include_str!("fixtures/tenant-schema-v2.surql");

#[tokio::test]
async fn a_workspace_from_the_previous_build_takes_the_platforms_changes() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;

    // Yesterday's database: the version-2 schema, somebody in it, signed in.
    assert!(schema::apply(&handle, "identity", 2, TENANT_SCHEMA_V2).await?);
    identity::create_user(
        &handle,
        NewUser {
            email: "ahmet@example.com".into(),
            name: "Ahmet".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let owner = identity::get_user(&handle, "ahmet@example.com").await?;
    let before = identity::issue_stream_ticket(&handle, &owner.id, None).await;
    assert!(
        before.is_err(),
        "the old schema refuses a stream ticket, which is what this test is about"
    );

    // Today's server starts against it.
    assert!(
        identity::migrate(&handle).await?,
        "a database behind the version takes the new file"
    );

    // The change arrived: a stream ticket can be issued and spent.
    let ticket = identity::issue_stream_ticket(&handle, &owner.id, None).await?;
    identity::spend_ticket(&handle, &ticket.token).await?;

    // And nothing that was there is gone.
    identity::sign_in(&handle, "ahmet@example.com", "a long enough password").await?;
    assert_eq!(identity::list_users(&handle).await?.len(), 1);
    Ok(())
}

/// Every schema file this build applies to a workspace.
///
/// One list, because two scans of the same thing drift: the one below read
/// `schema.surql` and not `extends.surql` for a year, and reported clean about
/// the half it never opened.
fn every_schema_in_this_build() -> Vec<std::path::PathBuf> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut schemas = vec![
        root.join("platform/schema/tenant.surql"),
        root.join("platform/schema/platform.surql"),
        // The module contract's fixture, which is the one a contributor
        // copies. It lives outside `src/modules`, so the loop below cannot
        // see it, and a rule broken in the file people start from is a rule
        // broken in every module that starts there.
        root.join("../docs/examples/module-hello/schema.surql"),
        root.join("../docs/examples/module-hello/extends.surql"),
    ];
    for module in std::fs::read_dir(root.join("modules")).expect("the modules folder") {
        let dir = module.expect("a module").path();
        // `extends.surql` beside `schema.surql`. A module's additions to
        // somebody else's table are applied by the same code, and the contract
        // states this rule for both files in one sentence — but this scan
        // opened only the first of them, so `IF NOT EXISTS` in an addition
        // would have reached every new workspace and no existing one, which is
        // the exact silence `an_edited_addition_reaches_a_workspace_that_already_exists`
        // below exists to prevent. Found by the phase 2 audit, 2026-09-21.
        for name in ["schema.surql", "extends.surql"] {
            let file = dir.join(name);
            if file.exists() {
                schemas.push(file);
            }
        }
    }
    assert!(
        schemas.len() >= 20,
        "this scan has gone quiet: {} files, and there were 22 — the platform's \
         two, the fixture's two, and a schema and an extends for every module",
        schemas.len()
    );
    schemas
}

#[test]
fn every_definition_in_every_schema_is_one_a_later_build_can_change() {
    // A definition written IF NOT EXISTS never reaches a database that already
    // has the old one, however many times the version is raised. That is how a
    // changed rule reached new workspaces and no existing one. Sequences are
    // the exception: redefining one would start its count again.
    for file in every_schema_in_this_build() {
        let text = std::fs::read_to_string(&file).expect("a schema file");
        for line in text.lines().map(str::trim_start) {
            if line.starts_with("DEFINE ") && line.contains("IF NOT EXISTS") {
                assert!(
                    line.starts_with("DEFINE SEQUENCE"),
                    "{}: `{line}` would never change on a database that already has it",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn nothing_below_a_recompute_marker_defines_anything() {
    // What follows the marker is run only on a workspace that already carried
    // the module, because a workspace being born has nothing to bring up to
    // date. So a definition written below it would reach every existing
    // workspace and no new one — the same silence as `IF NOT EXISTS` above,
    // arriving from the other end, and the marker is one line long and easy to
    // step over while editing.
    for file in every_schema_in_this_build() {
        let text = std::fs::read_to_string(&file).expect("a schema file");
        let mut below = false;
        for line in text.lines() {
            if line.trim() == xlarge_platform::schema::RECOMPUTE_MARKER {
                assert!(!below, "{}: two recompute markers", file.display());
                below = true;
                continue;
            }
            assert!(
                !(below && line.trim_start().starts_with("DEFINE ")),
                "{}: `{}` is below the recompute marker, so it would never reach \
                 a workspace being created",
                file.display(),
                line.trim()
            );
        }
    }
}

/// An edited `extends.surql` reaches a workspace that already exists.
///
/// This was the quiet one. A module's additions to somebody else's tables had a
/// key of their own — `<module>__extends` — but were applied at the module's
/// own `schema_version`. So a module that added a field to another module's
/// table and left its `schema_version` alone, which the contract and three
/// comments said it could do, applied nothing at all on every workspace that
/// already existed: new workspaces got the field, old ones did not, both
/// reading the same version, with no error and no log line. The first write
/// that used the field succeeded on one and stored nothing on the other.
///
/// What decides is the file now. Nobody has to remember a number, because the
/// failure was somebody not remembering and being told they did not have to.
#[tokio::test]
async fn an_edited_addition_reaches_a_workspace_that_already_exists() -> Result<()> {
    let handle = a_database_in_use().await?;

    let first = "DEFINE FIELD OVERWRITE stock_bin ON app_user TYPE option<string>;";
    assert!(
        schema::apply_when_changed(&handle, "stock__extends", first).await?,
        "the first version of the file is applied"
    );
    assert!(
        !schema::apply_when_changed(&handle, "stock__extends", first).await?,
        "the same file again is not applied again"
    );

    // The module adds a second field and raises no number, because there is
    // none to raise.
    let second =
        format!("{first}\nDEFINE FIELD OVERWRITE stock_note ON app_user TYPE option<string>;");
    assert!(
        schema::apply_when_changed(&handle, "stock__extends", &second).await?,
        "an edited file is applied, with no version anywhere to move"
    );

    // And it is really there, on a table with a row in it from before.
    handle
        .conn()
        .query("UPDATE app_user SET stock_note = 'bay 4' WHERE email = 'ahmet@example.com'")
        .await?
        .check()?;
    let mut response = handle
        .conn()
        .query("SELECT stock_note FROM app_user ORDER BY id LIMIT 1")
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows[0]["stock_note"], "bay 4");
    Ok(())
}

/// An edited schema file reaches a workspace that already exists, whether or
/// not anybody raised its number.
///
/// The same failure as the addition above, one level down, and it had
/// happened: `products` changed its schema three times and `stock` several,
/// the platform's own `tenant.surql` once more, and nobody raised a number. A
/// workspace created before each change went on running the rule it replaced
/// — the one in a container on this machine among them — with no error and no
/// log line. Found by the design review of contract rule 10, 2026-09-18.
///
/// The number still counts when it moves; it is simply no longer the only
/// thing that does.
#[tokio::test]
async fn an_edited_schema_reaches_a_workspace_that_already_exists_at_the_same_version() -> Result<()>
{
    let handle = a_database_in_use().await?;

    let first = "DEFINE TABLE OVERWRITE visit SCHEMAFULL;
                 DEFINE FIELD OVERWRITE at ON visit TYPE datetime;";
    assert!(schema::apply(&handle, "visits", 1, first).await?);
    assert!(
        !schema::apply(&handle, "visits", 1, first).await?,
        "the same file at the same number is not applied again"
    );

    // An edit, and the number left where it was — which is what happened.
    let second = format!("{first}\nDEFINE FIELD OVERWRITE note ON visit TYPE option<string>;");
    assert!(
        schema::apply(&handle, "visits", 1, &second).await?,
        "an edited file at the same number was not applied"
    );
    handle
        .conn()
        .query("CREATE visit SET at = time::now(), note = 'the new field is there'")
        .await?
        .check()?;

    // And a workspace whose record was written before fingerprints existed —
    // every workspace alive today — takes the file once, which is how today's
    // drift closes by itself on the next boot.
    handle
        .conn()
        .query(format!(
            "UPDATE {} SET fingerprint = NONE WHERE module = 'visits'",
            schema::VERSION_TABLE
        ))
        .await?
        .check()?;
    assert!(
        schema::apply(&handle, "visits", 1, &second).await?,
        "a record with no fingerprint was taken as up to date"
    );
    assert!(!schema::apply(&handle, "visits", 1, &second).await?);
    Ok(())
}

/// Two processes bring one workspace's schema forward at the same moment — a
/// server waiting for its workspace and the command that makes it, or two
/// servers starting together — and both succeed. SurrealDB 3.3.0 reports the
/// collision on its catalogue that 3.2 let pass, and the first deploy to the
/// hosted server was refused on it (spec 006).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schema_brought_forward_twice_at_once_is_brought_forward()
-> xlarge_platform::error::Result<()> {
    let db = xlarge_platform::db::Db::in_memory().await?;
    let handle = db
        .tenant(&xlarge_platform::db::TenantId::parse("acme")?)
        .await?;
    let mut both = Vec::new();
    for _ in 0..6 {
        let handle = handle.clone();
        both.push(tokio::spawn(async move {
            xlarge_platform::identity::migrate(&handle).await
        }));
    }
    for one in both {
        one.await.expect("a task")?;
    }
    Ok(())
}

/// The same race, run fifty times: two upgrades of one workspace start
/// together, both end with its schema brought forward, and neither is answered
/// `db.busy`. One in the whole suite was (2026-11-13 08:10), when a loaded
/// machine stretched the retry past its budget; the wait is now the other
/// apply finishing, not a person's three seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schema_brought_forward_twice_at_once_is_brought_forward_fifty_times()
-> xlarge_platform::error::Result<()> {
    let db = xlarge_platform::db::Db::in_memory().await?;
    let handle = db
        .tenant(&xlarge_platform::db::TenantId::parse("acme")?)
        .await?;
    for round in 0..50 {
        let module = format!("race_{round}");
        let surql = format!(
            "DEFINE TABLE OVERWRITE race_{round} SCHEMAFULL;
             DEFINE FIELD OVERWRITE at ON race_{round} TYPE datetime;"
        );
        let mut both = Vec::new();
        for _ in 0..2 {
            let handle = handle.clone();
            let module = module.clone();
            let surql = surql.clone();
            both.push(tokio::spawn(async move {
                schema::apply(&handle, &module, 1, &surql).await
            }));
        }
        let mut applied = 0;
        for one in both {
            if one.await.expect("a task")? {
                applied += 1;
            }
        }
        assert_eq!(
            schema::current_version(&handle, &module).await?,
            Some(1),
            "round {round} left the schema behind"
        );
        assert_eq!(
            applied, 1,
            "round {round} had {applied} writers claim they applied the schema"
        );
    }
    Ok(())
}

/// Counts the door kept before its keys were an HMAC held a plain SHA-256 of
/// an address; the upgrade removes them (yerly, 2026-10-05).
#[tokio::test]
async fn the_upgrade_removes_the_counts_kept_before() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    assert!(schema::apply(&handle, "identity", 2, TENANT_SCHEMA_V2).await?);
    handle
        .conn()
        .query(
            "CREATE door_count:old SET since = time::now(), refused = 3;
             CREATE call_count:old SET since = time::now(), calls = 9;",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    assert!(identity::migrate(&handle).await?);
    let mut left = handle
        .conn()
        .query("SELECT VALUE id FROM door_count; SELECT VALUE id FROM call_count;")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let doors: Vec<surrealdb::types::RecordId> = left
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let calls: Vec<surrealdb::types::RecordId> = left
        .take(1)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert!(doors.is_empty() && calls.is_empty(), "{doors:?} {calls:?}");
    Ok(())
}

/// A session written before `view_only` existed holds NONE, and so does an
/// account written before `trying` existed. A bool or an int cannot be NONE,
/// so any later update of the row was refused with `db.unexpected` (the
/// company console, 2026-10-23, "Bu oturumu kapat"). The upgrade fills both,
/// and ending that session — and every other one — works.
///
/// The other fields added to `session`, `app_user` and `tenant` after the
/// first schema are `option` and may stay empty: `subject`, `wrong_codes`,
/// `stepped`, `device`, `trying_at`, `modules`, `reply_to`, `expires_at`.
#[tokio::test]
async fn a_session_from_before_view_only_can_be_ended() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    let user = identity::create_user(
        &handle,
        NewUser {
            email: "ahmet@example.com".into(),
            name: "Ahmet".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;

    // The rows were written when these fields were not in the schema.
    handle
        .conn()
        .query(
            "REMOVE FIELD view_only ON session;
             REMOVE FIELD trying ON app_user;",
        )
        .await?
        .check()?;
    let mut ids = Vec::new();
    for n in 0..3 {
        let id = xlarge_platform::ids::new_id();
        let hash = format!("{:064x}", n);
        handle
            .conn()
            .query(
                "CREATE type::record('session', $id) SET
                     token_hash = $hash,
                     user = type::record('app_user', $user),
                     kind = 'person',
                     expires_at = time::now() + 1d",
            )
            .bind(("id", id.clone()))
            .bind(("hash", hash))
            .bind(("user", user.id.clone()))
            .await?
            .check()?;
        ids.push(id);
    }
    // Behind this build, the way a workspace that has been running is.
    handle
        .conn()
        .query(format!(
            "UPDATE type::record('{table}', 'identity')
             SET version = $before, fingerprint = NONE",
            table = schema::VERSION_TABLE
        ))
        .bind(("before", identity::SCHEMA_VERSION - 1))
        .await?
        .check()?;
    assert!(identity::migrate(&handle).await?);

    let ended = &ids[0];
    let keep = &ids[2];
    identity::end_own_session(&handle, &user.id, ended).await?;
    identity::end_other_sessions(&handle, &user.id, keep).await?;

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, view_only,
                    revoked_at != NONE AS ended
             FROM session",
        )
        .await?
        .take(0)?;
    for row in &rows {
        assert_eq!(row["view_only"], false, "{row}");
    }
    let by_id = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("{id} missing from {rows:?}"))
    };
    assert_eq!(by_id(ended)["ended"], true);
    assert_eq!(by_id(&ids[1])["ended"], true, "end other sessions");
    assert_eq!(by_id(keep)["ended"], false, "the session that asked stays");

    // An account from before `trying` can still be written.
    handle
        .conn()
        .query("UPDATE type::record('app_user', $id) SET failed_attempts = 0")
        .bind(("id", user.id.clone()))
        .await?
        .check()?;
    let trying: Vec<i64> = handle
        .conn()
        .query("SELECT VALUE trying FROM type::record('app_user', $id)")
        .bind(("id", user.id))
        .await?
        .take(0)?;
    assert_eq!(trying, vec![0]);
    Ok(())
}

// ───────────── a new field with a default, over rows that predate it ─────────────

/// A table in use the way module tables are: a version that must move by one,
/// a state whose last value is final, a list of objects, a computed stamp.
const THING_V1: &str = r#"
DEFINE TABLE OVERWRITE thing SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON thing TYPE string;
DEFINE FIELD OVERWRITE state ON thing TYPE string DEFAULT 'open' ASSERT $value IN ['open', 'closed'];
DEFINE FIELD OVERWRITE note ON thing TYPE option<string> DEFAULT 'none yet';
DEFINE FIELD OVERWRITE parts ON thing TYPE array<object> DEFAULT [];
DEFINE FIELD OVERWRITE parts.*.n ON thing TYPE string;
DEFINE FIELD OVERWRITE version ON thing TYPE int DEFAULT 1;
DEFINE FIELD OVERWRITE updated_at ON thing TYPE datetime DEFAULT time::now() VALUE time::now();
DEFINE EVENT OVERWRITE thing_version_moves ON TABLE thing
    WHEN $event = "UPDATE" AND $after.version != $before.version + 1
    THEN { THROW '{"code":"thing.stale","field":"version"}' };
DEFINE EVENT OVERWRITE thing_closed_is_final ON TABLE thing
    WHEN $event = "UPDATE" AND $before.state = 'closed'
    THEN { THROW '{"code":"thing.final","field":"state"}' };
"#;

/// The next version: four fields, each with a default, on the same table.
const THING_V2_FIELDS: &str = r#"
DEFINE FIELD OVERWRITE relation ON thing TYPE string
    ASSERT $value IN ['company', 'contact'] DEFAULT 'company';
DEFINE FIELD OVERWRITE company ON thing TYPE string DEFAULT 'the' READONLY;
DEFINE FIELD OVERWRITE parts.*.scrap ON thing TYPE decimal DEFAULT 0dec;
DEFINE FIELD OVERWRITE label ON thing TYPE option<string> DEFAULT 'plain';
"#;

async fn things_in_use() -> Result<Handle> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    schema::apply(&handle, "things", 1, THING_V1).await?;
    handle
        .conn()
        .query(
            "CREATE thing:open SET name = 'open one', parts = [{ n: 'x' }, { n: 'y' }];
             CREATE thing:cleared SET name = 'cleared';
             UPDATE thing:cleared SET note = NONE, version = version + 1;
             CREATE thing:closed SET name = 'closed one', state = 'closed';",
        )
        .await?
        .check()?;
    Ok(handle)
}

async fn thing(handle: &Handle, id: &str) -> Result<serde_json::Value> {
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(
            "SELECT name, state, note, relation, company, label, version,
                    <string> parts.scrap AS scrap
             FROM type::record('thing', $id)",
        )
        .bind(("id", id.to_string()))
        .await?
        .take(0)?;
    Ok(rows.into_iter().next().unwrap_or_default())
}

/// SurrealDB writes a `DEFAULT` when a row is created and never after, and an
/// `UPDATE` of a row lacking a typed field is refused (3.3.5, measured). So
/// the schema step gives every old row the default of a field it adds, once —
/// with the table's own rules on, a person's `NONE` left alone, and a row its
/// guard keeps left as it is.
#[tokio::test]
async fn a_new_field_with_a_default_reaches_the_rows_written_before_it() -> Result<()> {
    let handle = things_in_use().await?;
    let v2 = format!("{THING_V1}{THING_V2_FIELDS}");
    assert!(schema::apply(&handle, "things", 2, &v2).await?);

    let open = thing(&handle, "open").await?;
    assert_eq!(open["relation"], "company", "{open}");
    assert_eq!(open["company"], "the", "a READONLY field too: {open}");
    assert_eq!(open["label"], "plain", "a new optional field: {open}");
    assert_eq!(
        open["scrap"], "[0dec, 0dec]",
        "every object of the list: {open}"
    );
    assert_eq!(
        open["version"], 2,
        "moved by one, as its event demands: {open}"
    );
    assert_eq!(open["note"], "none yet", "a value it had is kept: {open}");

    // A NONE somebody chose in a field that was already there stays NONE.
    let cleared = thing(&handle, "cleared").await?;
    assert!(cleared["note"].is_null(), "{cleared}");
    assert_eq!(cleared["relation"], "company", "{cleared}");

    // A row its own guard keeps is left exactly as it was.
    let closed = thing(&handle, "closed").await?;
    assert!(closed["relation"].is_null(), "{closed}");
    assert_eq!(closed["version"], 1, "{closed}");

    // The old row can be written again, and the field is READONLY again.
    handle
        .conn()
        .query("UPDATE thing:open SET name = 'renamed', version = version + 1")
        .await?
        .check()?;
    let moved = handle
        .conn()
        .query("UPDATE thing:open SET company = 'other', version = version + 1")
        .await?
        .check();
    assert!(moved.is_err(), "READONLY came back after the fill");

    // Each field was looked at once: a later apply of the file reads nothing.
    let marks = |handle: Handle| async move {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(format!(
                "SELECT record::id(id) AS key, state, kept, <string> at AS at FROM {}
                 WHERE record::id(id)[0] = 'thing' ORDER BY key",
                schema::FILLED_TABLE
            ))
            .await?
            .take(0)?;
        Ok::<_, xlarge_platform::error::AppError>(rows)
    };
    let first = marks(handle.clone()).await?;
    let relation = first
        .iter()
        .find(|row| row["key"] == serde_json::json!(["thing", "relation"]))
        .expect("relation was looked at");
    assert_eq!(relation["state"], "filled");
    assert_eq!(relation["kept"], 1, "the closed row, counted");
    let again = format!("{v2}\n-- the file changed, nothing else\n");
    assert!(schema::apply(&handle, "things", 2, &again).await?);
    assert_eq!(marks(handle.clone()).await?, first, "looked at once");
    Ok(())
}

/// A fill that stopped half way — the field defined, the old rows not yet
/// written — is finished by the next apply, which comes because the file was
/// never recorded. Shown with an optional field, the one that would otherwise
/// be taken for a field defined long ago and left alone.
#[tokio::test]
async fn a_fill_stopped_half_way_is_finished_by_the_next_apply() -> Result<()> {
    let handle = things_in_use().await?;
    handle
        .conn()
        .query(format!(
            "DEFINE FIELD OVERWRITE label ON thing TYPE option<string> DEFAULT 'plain';
             UPSERT {}:['thing', 'label'] SET state = 'pending', at = time::now();",
            schema::FILLED_TABLE
        ))
        .await?
        .check()?;
    let v2 = format!("{THING_V1}{THING_V2_FIELDS}");
    schema::apply(&handle, "things", 2, &v2).await?;
    assert_eq!(thing(&handle, "open").await?["label"], "plain");
    Ok(())
}

/// A field a module adds to somebody else's table (`extends.surql`) meets the
/// owner's rows, which are already there.
#[tokio::test]
async fn a_field_added_to_another_modules_table_reaches_its_rows() -> Result<()> {
    let handle = things_in_use().await?;
    schema::apply_when_changed(
        &handle,
        "other__extends",
        "DEFINE FIELD OVERWRITE kept_by ON thing TYPE string DEFAULT 'nobody';",
    )
    .await?;
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE kept_by FROM thing:open")
        .await?
        .take(0)?;
    assert_eq!(rows, vec![serde_json::json!("nobody")]);
    Ok(())
}

/// A file that backfills a field itself decides that field's value for old
/// rows, and its `UPDATE` runs once the other new fields are filled: before,
/// the statement was refused on an old row for the next new field it did not
/// name (inspection's three one-field backfills on a bce99de workspace), and a
/// default written first would have hidden the rows it looks for.
#[tokio::test]
async fn a_backfill_a_file_writes_itself_keeps_its_value() -> Result<()> {
    const GADGET_V1: &str = "
        DEFINE TABLE OVERWRITE gadget SCHEMAFULL;
        DEFINE FIELD OVERWRITE name ON gadget TYPE string;
        DEFINE FIELD OVERWRITE registered_at ON gadget TYPE datetime;
    ";
    const GADGET_V2: &str = "
        DEFINE FIELD OVERWRITE kind ON gadget TYPE string DEFAULT 'plain';
        DEFINE FIELD OVERWRITE hold_from ON gadget TYPE datetime DEFAULT time::now();
        UPDATE gadget SET hold_from = registered_at WHERE hold_from = NONE;
    ";
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    schema::apply(&handle, "gadgets", 1, GADGET_V1).await?;
    handle
        .conn()
        .query("CREATE gadget:old SET name = 'old', registered_at = d'2026-01-02T03:04:05Z';")
        .await?
        .check()?;

    let v2 = format!("{GADGET_V1}{GADGET_V2}");
    assert!(schema::apply(&handle, "gadgets", 2, &v2).await?);

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT kind, hold_from = registered_at AS held_from_registration FROM gadget:old")
        .await?
        .take(0)?;
    let old = rows.into_iter().next().unwrap_or_default();
    assert_eq!(old["kind"], "plain", "{old}");
    assert_eq!(
        old["held_from_registration"], true,
        "the file's own value: {old}"
    );
    Ok(())
}

/// A file that backfills two new fields below its `-- recompute` line, one
/// statement each, as `tenant.surql` does for `mail_group` (schema 84). The
/// fields stay loose until the recompute has run: before, they were tightened
/// first, and the first `UPDATE` was refused on an old row for the second
/// field it does not name, which stopped the apply and the boot with it.
#[tokio::test]
async fn backfills_below_the_recompute_line_run_while_their_fields_are_loose() -> Result<()> {
    const GROUP_V1: &str = "
        DEFINE TABLE OVERWRITE crew SCHEMAFULL;
        DEFINE FIELD OVERWRITE name ON crew TYPE string;
    ";
    const GROUP_V2: &str = "
        DEFINE FIELD OVERWRITE moderated ON crew TYPE bool DEFAULT false;
        DEFINE FIELD OVERWRITE accepts_outside ON crew TYPE bool DEFAULT false;
        -- recompute
        UPDATE crew SET moderated = true WHERE moderated = NONE;
        UPDATE crew SET accepts_outside = true WHERE accepts_outside = NONE;
    ";
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    schema::apply(&handle, "crews", 1, GROUP_V1).await?;
    handle
        .conn()
        .query("CREATE crew:old SET name = 'old';")
        .await?
        .check()?;

    let v2 = format!("{GROUP_V1}{GROUP_V2}");
    assert!(schema::apply(&handle, "crews", 2, &v2).await?);

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT moderated, accepts_outside FROM crew:old")
        .await?
        .take(0)?;
    let old = rows.into_iter().next().unwrap_or_default();
    assert_eq!(old["moderated"], true, "the file's own value: {old}");
    assert_eq!(old["accepts_outside"], true, "the file's own value: {old}");

    // Tight again once the recompute is done: NONE is refused.
    let loose = handle
        .conn()
        .query("UPDATE crew:old SET moderated = NONE")
        .await?
        .check();
    assert!(loose.is_err(), "moderated stayed loose after the apply");
    Ok(())
}

/// A row the recompute creates while the table's fields are loose still gets
/// their defaults: `crm`'s recompute sows the sales pipeline, and its
/// `version` came out `NONE` when the loose definition dropped the default.
#[tokio::test]
async fn a_row_the_recompute_creates_gets_the_defaults_of_loose_fields() -> Result<()> {
    const CREW_V1: &str = "
        DEFINE TABLE OVERWRITE crew SCHEMAFULL;
        DEFINE FIELD OVERWRITE name ON crew TYPE string;
        DEFINE FIELD OVERWRITE version ON crew TYPE int DEFAULT 1;
    ";
    const CREW_V2: &str = "
        DEFINE FIELD OVERWRITE moderated ON crew TYPE bool DEFAULT false;
        -- recompute
        UPDATE crew SET moderated = true WHERE moderated = NONE;
        CREATE crew:sown SET name = 'sown';
    ";
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    schema::apply(&handle, "crews", 1, CREW_V1).await?;
    handle
        .conn()
        .query("CREATE crew:old SET name = 'old';")
        .await?
        .check()?;

    let v2 = format!("{CREW_V1}{CREW_V2}");
    assert!(schema::apply(&handle, "crews", 2, &v2).await?);

    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE [version, moderated] FROM [crew:old, crew:sown]")
        .await?
        .take(0)?;
    assert_eq!(
        rows,
        vec![serde_json::json!([1, true]), serde_json::json!([1, false])],
        "the old row keeps its version and takes the file's value; the sown one \
         gets both defaults"
    );
    Ok(())
}

/// A ledger at its first version: typed decimals, one of them in a list.
const LEDGER_V1: &str = "
    DEFINE TABLE OVERWRITE ledger SCHEMAFULL;
    DEFINE FIELD OVERWRITE name ON ledger TYPE string;
    DEFINE FIELD OVERWRITE amount ON ledger TYPE decimal;
    DEFINE FIELD OVERWRITE lines ON ledger TYPE array<object> DEFAULT [];
    DEFINE FIELD OVERWRITE lines.*.debit ON ledger TYPE decimal;
";

/// The next version: a READONLY decimal with a default, which old rows lack.
const LEDGER_V2_FIELDS: &str = "
    DEFINE FIELD OVERWRITE rate ON ledger TYPE decimal DEFAULT 20dec READONLY;
";

/// Every decimal of the ledger refuses a number at the bound
/// (GHSA-g422-fj9r-m92g), and takes one just below it.
async fn ledger_decimals_are_bounded(handle: &Handle, when: &str) -> Result<()> {
    for (field, value) in [
        ("amount", "1000000000000000dec"),
        ("rate", "1000000000000000dec"),
        ("lines", "[{ debit: 1000000000000000dec }]"),
    ] {
        let stored = handle
            .conn()
            .query(format!(
                "CREATE ledger SET name = 'huge', amount = 1dec, rate = 1dec, {field} = {value}"
            ))
            .await
            .and_then(|response| response.check());
        let err = stored.expect_err(&format!("{when}: {field} = {value} was stored"));
        assert_eq!(
            xlarge_platform::error::AppError::from(err).code,
            "db.invalid_value",
            "{when}: {field} = {value}"
        );
    }
    handle
        .conn()
        .query(
            "CREATE ledger SET name = 'large', amount = 999999999999999dec,
                 rate = 999999999999999dec, lines = [{ debit: 999999999999999dec }]",
        )
        .await?
        .check()?;
    Ok(())
}

/// A workspace with rows at an older version is brought forward, and the fill
/// that gives them a new field's default defines fields again on the way — a
/// READONLY one without the word and with it, the others loose and tight. Each
/// comes back with the decimal bound: before, it came back as the file wrote
/// it, the file was recorded, and the bound was gone from that workspace.
#[tokio::test]
async fn an_upgraded_workspace_keeps_the_bound_on_its_decimals() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    schema::apply(&handle, "ledgers", 1, LEDGER_V1).await?;
    handle
        .conn()
        .query("CREATE ledger:old SET name = 'old', amount = 5dec, lines = [{ debit: 5dec }];")
        .await?
        .check()?;
    let v2 = format!("{LEDGER_V1}{LEDGER_V2_FIELDS}");
    assert!(schema::apply(&handle, "ledgers", 2, &v2).await?);
    let rate: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE <string> rate FROM ledger:old")
        .await?
        .take(0)?;
    assert_eq!(
        rate,
        vec![serde_json::json!("20")],
        "the old row was filled"
    );
    ledger_decimals_are_bounded(&handle, "upgraded").await
}

/// A restore forgets what was filled (`schema::carried_before`), so the next
/// apply looks at every field again and defines the same ones again; they keep
/// the bound too.
#[tokio::test]
async fn a_restored_workspace_keeps_the_bound_on_its_decimals() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    let v2 = format!("{LEDGER_V1}{LEDGER_V2_FIELDS}");
    schema::apply(&handle, "ledgers", 2, &v2).await?;
    handle
        .conn()
        .query("CREATE ledger:kept SET name = 'kept', amount = 5dec, lines = [{ debit: 5dec }];")
        .await?
        .check()?;
    schema::carried_before(&handle, &["ledgers".to_string()]).await?;
    assert!(schema::apply(&handle, "ledgers", 2, &v2).await?);
    ledger_decimals_are_bounded(&handle, "restored").await
}

/// SurrealDB 4.1 refuses even a byte-for-byte overwrite of a materialized
/// destination. That makes its catalogue scan observable without a clock.
#[tokio::test]
async fn unchanged_fields_do_not_recheck_every_materialized_destination() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = db.tenant_as_server(&TenantId::parse("acme")?).await?;
    let destination =
        "DEFINE FIELD OVERWRITE posts ON author TYPE array<record<post>> READONLY DEFAULT [];";
    schema::apply(
        &handle,
        "authors",
        1,
        &format!("DEFINE TABLE OVERWRITE author SCHEMALESS; {destination}"),
    )
    .await?;
    schema::apply(&handle, "posts", 1, "DEFINE TABLE OVERWRITE post SCHEMALESS;
        DEFINE FIELD OVERWRITE author ON post TYPE option<record<author>> REFERENCE MATERIALIZE INTO author.posts;").await?;
    let v2 = format!("{destination} DEFINE FIELD OVERWRITE name ON author TYPE string;");
    schema::apply(&handle, "authors", 2, &v2).await?;
    // A takeout forgets the fill markers. A complete row must not
    // cause the fill to drop READONLY or relax the other fields.
    handle
        .conn()
        .query("CREATE author:one SET name = 'One'")
        .await?
        .check()?;
    schema::carried_before(&handle, &["authors".into()]).await?;
    schema::apply(&handle, "authors", 2, &v2).await?;
    assert!(
        schema::apply(
            &handle,
            "authors",
            3,
            "DEFINE FIELD OVERWRITE posts ON author TYPE string;"
        )
        .await
        .is_err()
    );
    Ok(())
}
