//! Move what a renamed module kept under its earlier key to the key it has now.
//!
//! The module names its earlier key; nothing here guesses it from the tables a
//! workspace happens to hold. Only tables whose name is that key and `_` are
//! moved, so another module's tables are never touched.
//!
//! A workspace keeps the module in four places: its tables, its schema version
//! and seed note (`_schema_version`, `_seeded`, which say the module is on),
//! its jobs, whose keys begin with the module's key, and each person's grants
//! (`app_user.added`, `app_user.modules`). The platform's database keeps the
//! workspace's grant (`entitlement`), the day each app was turned on
//! (`workspace_app`), what it pays for (`workspace_billing`), the app its
//! free plan keeps (`workspace_plan.kept_app`) and the server's free list
//! (`entitlement_free`).
//!
//! Each table moves in one transaction: its rows are copied under the same
//! record ids and the earlier table is removed, or nothing happens. The
//! transaction is what holds against a crash or a second server mid-move; the
//! handle's turn only orders the moves of this process. Every step can run
//! again: a step that finds nothing under the earlier key does nothing.

use std::collections::BTreeSet;

use crate::db::{Handle, SCHEMA_RETRY_FOR, again_on_conflict_for};
use crate::error::{AppError, Result};
use serde_json::Value;

/// One renamed module.
#[derive(Debug, Clone, Copy)]
pub struct Rename<'a> {
    /// The key earlier builds gave the module.
    pub earlier: &'a str,
    /// The key it has now.
    pub now: &'a str,
    /// Fields that hold one of the module's own codes (`<key>.<word>`), as
    /// `(table, field)` with the table named without the key: `("report",
    /// "code")` is the field `code` of `<key>_report`. The code moves with
    /// the key, so it still names a word the dictionaries have.
    pub codes: &'a [(&'a str, &'a str)],
}

/// A name that may go into a statement: ASCII letters, digits and underscore.
/// `REMOVE TABLE` and a field name in `SET` take no bound parameter.
fn plain(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn not_plain(name: &str) -> AppError {
    AppError::internal("module_rename.not_a_plain_name").with("name", name)
}

/// What a batch that is one transaction says went wrong: the statement that
/// failed, not the placeholder every other statement carries.
fn checked(errors: std::collections::HashMap<usize, surrealdb::Error>) -> Result<()> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(crate::db::first_real_error(errors))
    }
}

async fn tables_in(handle: &Handle) -> Result<BTreeSet<String>> {
    let mut response = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?;
    let info: Option<Value> = response.take(0).map_err(AppError::from)?;
    Ok(info
        .as_ref()
        .and_then(|db| db["tables"].as_object())
        .map(|tables| tables.keys().cloned().collect())
        .unwrap_or_default())
}

/// The earlier tables, as `(earlier table, table now)`: exactly the ones whose
/// name begins with the earlier key and `_`.
fn earlier_tables(tables: &BTreeSet<String>, rename: &Rename<'_>) -> Vec<(String, String)> {
    let prefix = format!("{}_", rename.earlier);
    tables
        .iter()
        .filter_map(|table| {
            let rest = table.strip_prefix(&prefix)?;
            (!rest.is_empty()).then(|| (table.clone(), format!("{}_{rest}", rename.now)))
        })
        .collect()
}

/// Whether the bookkeeping row `table:key` exists. The table may not.
async fn marked(
    handle: &Handle,
    tables: &BTreeSet<String>,
    table: &str,
    key: &str,
) -> Result<bool> {
    if !tables.contains(table) {
        return Ok(false);
    }
    let found: Vec<Value> = handle
        .conn()
        .query("SELECT VALUE id FROM type::record($table, $key)")
        .bind(("table", table.to_string()))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(!found.is_empty())
}

/// One table's rows under the key now, with their record ids, and the earlier
/// table removed, in one transaction. A row already under the key now is kept
/// as it is. The codes this table holds move with the key.
async fn move_table(handle: &Handle, rename: &Rename<'_>, table: &str, now: &str) -> Result<()> {
    if !plain(table) {
        return Err(not_plain(table));
    }
    let suffix = &now[rename.now.len() + 1..];
    let mut recode = String::new();
    for (of, field) in rename.codes {
        if *of != suffix {
            continue;
        }
        if !plain(field) {
            return Err(not_plain(field));
        }
        // On the row just copied, so the table it names exists.
        recode.push_str(&format!(
            "UPDATE $to SET {field} = string::concat($now_dot, string::slice({field}, string::len($earlier_dot)))
                     WHERE {field} != NONE AND string::starts_with({field}, $earlier_dot);\n"
        ));
    }
    let body = format!(
        "BEGIN TRANSACTION;
         FOR $id IN (SELECT VALUE id FROM type::table($earlier)) {{
             LET $to = type::record($now, record::id($id));
             IF !record::exists($to) {{
                 CREATE $to CONTENT (SELECT * OMIT id FROM ONLY $id);
                 {recode}
             }};
         }};
         REMOVE TABLE IF EXISTS {table};
         COMMIT TRANSACTION;"
    );
    let _turn = handle.turn().lock().await;
    again_on_conflict_for(SCHEMA_RETRY_FOR, || async {
        handle
            .conn()
            .query(body.as_str())
            .bind(("earlier", table.to_string()))
            .bind(("now", now.to_string()))
            .bind(("earlier_dot", format!("{}.", rename.earlier)))
            .bind(("now_dot", format!("{}.", rename.now)))
            .await
            .map_err(AppError::from)
            .map(|mut response| response.take_errors())
            .and_then(checked)
    })
    .await
}

/// Each person's grants: a permission under the earlier key (`<key>.load`)
/// and the module in a narrowed list. Only a list that changes is written; a
/// changed `added` is sorted and unique again, as the action keeps it.
const MOVE_GRANTS: &str = "BEGIN TRANSACTION;
    FOR $user IN (SELECT id, added FROM app_user WHERE added != NONE) {
        LET $next = array::map($user.added, |$permission| IF string::starts_with($permission, $earlier_dot)
            THEN string::concat($now_dot, string::slice($permission, string::len($earlier_dot)))
            ELSE $permission END);
        IF $next != $user.added {
            UPDATE $user.id SET added = array::sort(array::distinct($next));
        };
    };
    FOR $user IN (SELECT id, modules FROM app_user WHERE modules != NONE AND $earlier IN modules) {
        UPDATE $user.id SET modules = array::distinct(array::map($user.modules, |$module| IF $module = $earlier
            THEN $now ELSE $module END));
    };
    COMMIT TRANSACTION;";

/// The module's jobs: a key under the earlier key moves, and its action with
/// it. A job already under the key now is kept, and the earlier one goes.
const MOVE_JOBS: &str = "BEGIN TRANSACTION;
    FOR $job IN (SELECT id, key, action FROM job WHERE string::starts_with(key, $earlier_dot)) {
        LET $key = string::concat($now_dot, string::slice($job.key, string::len($earlier_dot)));
        IF count(SELECT id FROM job WHERE key = $key) > 0 {
            DELETE $job.id;
        } ELSE IF string::starts_with($job.action, $earlier_dot) {
            UPDATE $job.id SET key = $key,
                action = string::concat($now_dot, string::slice($job.action, string::len($earlier_dot)));
        } ELSE {
            UPDATE $job.id SET key = $key;
        };
    };
    COMMIT TRANSACTION;";

/// A seed note, or a schema version, under the key now. A row already there
/// is kept; the earlier one goes either way. The schema version keeps its
/// number and fingerprint, so the module's next apply is an upgrade from the
/// earlier build's schema, with its fill of new fields' defaults.
const MOVE_SEED_NOTE: &str = "BEGIN TRANSACTION;
    LET $from = type::record('_seeded', $earlier);
    LET $to = type::record('_seeded', $now);
    LET $row = (SELECT * OMIT id FROM ONLY $from);
    IF $row != NONE AND !record::exists($to) {
        CREATE $to SET module = $now, rows = $row.rows, sown_at = $row.sown_at;
    };
    DELETE $from;
    COMMIT TRANSACTION;";

const MOVE_SCHEMA_VERSION: &str = "BEGIN TRANSACTION;
    LET $from = type::record('_schema_version', $earlier);
    LET $to = type::record('_schema_version', $now);
    LET $row = (SELECT * OMIT id FROM ONLY $from);
    IF $row != NONE AND !record::exists($to) {
        CREATE $to SET module = $now, version = $row.version,
            applied_at = $row.applied_at, fingerprint = $row.fingerprint;
    };
    DELETE $from;
    COMMIT TRANSACTION;";

async fn run(handle: &Handle, body: &'static str, earlier: &str, now: &str) -> Result<()> {
    let _turn = handle.turn().lock().await;
    again_on_conflict_for(SCHEMA_RETRY_FOR, || async {
        handle
            .conn()
            .query(body)
            .bind(("earlier", earlier.to_string()))
            .bind(("now", now.to_string()))
            .bind(("earlier_dot", format!("{earlier}.")))
            .bind(("now_dot", format!("{now}.")))
            .await
            .map_err(AppError::from)
            .map(|mut response| response.take_errors())
            .and_then(checked)
    })
    .await
}

/// Move one workspace from the earlier key to the key now: its tables, its
/// people's grants, its jobs, and last the marks that say the module is on.
/// Run before anything reads which modules the workspace carries, and never
/// inside a schema apply: each move takes the handle's turn, which a schema
/// apply holds too.
///
/// Returns whether there was anything under the earlier key.
pub async fn move_workspace(handle: &Handle, rename: &Rename<'_>) -> Result<bool> {
    if rename.earlier == rename.now || !plain(rename.earlier) || !plain(rename.now) {
        return Err(AppError::internal("module_rename.bad_keys"));
    }
    let tables = tables_in(handle).await?;
    let moving = earlier_tables(&tables, rename);
    let extends = |key: &str| format!("{key}__extends");
    let versions = [
        (rename.earlier.to_string(), rename.now.to_string()),
        (extends(rename.earlier), extends(rename.now)),
    ];
    let mut versioned = Vec::new();
    for (from, to) in &versions {
        if marked(handle, &tables, crate::schema::VERSION_TABLE, from).await? {
            versioned.push((from, to));
        }
    }
    let sown = marked(handle, &tables, crate::seed::SEEDED_TABLE, rename.earlier).await?;
    if moving.is_empty() && versioned.is_empty() && !sown {
        return Ok(false);
    }
    for (earlier, now) in &moving {
        move_table(handle, rename, earlier, now).await?;
    }
    if tables.contains("app_user") {
        run(handle, MOVE_GRANTS, rename.earlier, rename.now).await?;
    }
    if tables.contains("job") {
        run(handle, MOVE_JOBS, rename.earlier, rename.now).await?;
    }
    // The marks last: while one is under the earlier key, the next boot
    // finds the module there and repeats whatever was not finished.
    if sown {
        run(handle, MOVE_SEED_NOTE, rename.earlier, rename.now).await?;
    }
    for (from, to) in versioned {
        run(handle, MOVE_SCHEMA_VERSION, from, to).await?;
    }
    tracing::info!(
        earlier = rename.earlier,
        now = rename.now,
        tables = moving.len(),
        database = handle.database(),
        "module moved to its new key"
    );
    Ok(true)
}

/// The platform's rows for one workspace: its grant, the day each app was
/// turned on, what it pays for and has for nothing, the app its free plan
/// keeps (read against the catalog, which knows only the key now), and the
/// server's free list. A row already under the key now is kept, and the earlier one goes;
/// of two app days the first stays. The grant takes the workspace's
/// `entitlement_turn` first, as every switch of its modules does, so a switch
/// beside it goes again and reads the moved row.
const MOVE_PLATFORM: &str = "BEGIN TRANSACTION;
    UPSERT type::record('entitlement_turn', $tenant) SET turns = (turns ?? 0) + 1;
    LET $from = type::record('entitlement', string::concat($tenant, '__', $earlier));
    LET $to = type::record('entitlement', string::concat($tenant, '__', $now));
    LET $row = (SELECT * OMIT id FROM ONLY $from);
    DELETE $from;
    IF $row != NONE AND !record::exists($to) {
        CREATE $to CONTENT $row;
        UPDATE $to SET module = $now;
    };
    FOR $day IN (SELECT id, since FROM workspace_app WHERE tenant = $tenant AND app = $earlier) {
        LET $kept = (SELECT id, since FROM workspace_app WHERE tenant = $tenant AND app = $now);
        IF array::len($kept) = 0 {
            UPDATE $day.id SET app = $now;
        } ELSE {
            IF $day.since < $kept[0].since {
                UPDATE $kept[0].id SET since = $day.since;
            };
            DELETE $day.id;
        };
    };
    UPDATE type::record('workspace_billing', $tenant)
        SET apps = array::distinct(array::map(apps, |$app| IF $app = $earlier THEN $now ELSE $app END))
        WHERE $earlier IN apps;
    UPDATE type::record('workspace_billing', $tenant) SET free_app = $now WHERE free_app = $earlier;
    UPDATE type::record('workspace_plan', $tenant) SET kept_app = $now WHERE kept_app = $earlier;
    UPDATE entitlement_free:server
        SET modules = array::distinct(array::map(modules, |$module| IF $module = $earlier THEN $now ELSE $module END))
        WHERE $earlier IN modules;
    COMMIT TRANSACTION;";

/// Move one workspace's rows in the platform's database from the earlier key
/// to the key now (`MOVE_PLATFORM`). `platform` is a handle on the platform's
/// database; the workspace's own database has none of these rows.
pub async fn move_platform(platform: &Handle, tenant: &str, rename: &Rename<'_>) -> Result<()> {
    if rename.earlier == rename.now {
        return Err(AppError::internal("module_rename.bad_keys"));
    }
    again_on_conflict_for(SCHEMA_RETRY_FOR, || async {
        platform
            .conn()
            .query(MOVE_PLATFORM)
            .bind(("tenant", tenant.to_string()))
            .bind(("earlier", rename.earlier.to_string()))
            .bind(("now", rename.now.to_string()))
            .await
            .map_err(AppError::from)
            .map(|mut response| response.take_errors())
            .and_then(checked)
    })
    .await
}
