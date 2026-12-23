//! Sending a schema file's indexes, and only the ones that need it (spec 139).
//!
//! On SurrealDB 3.3.4 `DEFINE INDEX … OVERWRITE` over an index that is
//! already there throws it away and builds it again from every row, the same
//! definition included (surrealdb-core 3.3.4,
//! `legacy/expr/statements/define/index.rs`). A schema file is sent whole
//! whenever it changes, so any edit to one cost a large workspace a rebuild of
//! every index in it at its next boot, the server answering nothing meanwhile:
//! 46.7 s of a 52.7 s boot over 100,000 ledger entries (spec 138, As built).
//!
//! So each index keeps a fingerprint, in `_index_fingerprint`, of its table,
//! its name and its statement, beside the definition SurrealDB showed for it
//! once built. An index is left alone only when all of it holds: the
//! fingerprint matches, SurrealDB still shows the same definition, and its
//! build is `ready`. Concurrent builders follow the database's live build.
//! If the fingerprint is missing, an ordinary index with the exact requested
//! definition can be adopted. UNIQUE indexes still require verification.
//!
//! A new or changed ordinary index on a workspace that already has rows is
//! built `CONCURRENTLY`, behind a server that answers: SurrealDB's planner
//! ignores an index until it is `ready`, so a list reads the table meanwhile,
//! slower and never wrong. A UNIQUE index is always built before the server
//! answers, because 3.3.4 lets a duplicate in while one builds `CONCURRENTLY`
//! and then leaves it in `error`, the rule gone with nobody told (measured,
//! spec 139).

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::schema::AppliedVersion;
use crate::surql::IndexStatement;

/// Where each index's fingerprint is kept, in every workspace's database.
pub const FINGERPRINT_TABLE: &str = "_index_fingerprint";

/// How often a background build is asked how it is getting on.
const WATCH_EVERY: Duration = Duration::from_secs(1);

/// The indexes this process has seen in `error` and not yet seen rebuilt,
/// as `database.table.index`. `/health` names them.
static IN_ERROR: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The indexes this process last saw in `error`, for `/health`.
pub fn in_error() -> Vec<String> {
    IN_ERROR
        .lock()
        .map(|set| set.iter().cloned().collect())
        .unwrap_or_default()
}

/// A deletion or restore ends the lifetime of every old index in this database.
pub(crate) fn forget(database: &str) {
    let prefix = format!("{database}.");
    if let Ok(mut set) = IN_ERROR.lock() {
        set.retain(|name| !name.starts_with(&prefix));
    }
}

/// An admin command may have deleted a workspace in another process.
/// Consult the registry only for workspaces already degrading health.
pub async fn forget_deleted(db: &crate::db::Db) -> Result<()> {
    let keys: Vec<_> = in_error()
        .into_iter()
        .filter_map(|name| {
            let (database, _) = name.split_once('.')?;
            database.strip_prefix("t_").map(str::to_owned)
        })
        .collect();
    if keys.is_empty() {
        return Ok(());
    }
    let deleted: Vec<String> = db
        .platform()
        .await?
        .conn()
        .query("SELECT VALUE key FROM tenant WHERE key IN $keys AND state = 'deleted'")
        .bind(("keys", keys))
        .await?
        .take(0)?;
    for key in deleted {
        forget(&crate::db::TenantId::parse(&key)?.database());
    }
    Ok(())
}

fn mark(handle: &Handle, index: &IndexStatement, broken: bool) {
    let key = format!("{}.{}.{}", handle.database(), index.table, index.name);
    if let Ok(mut set) = IN_ERROR.lock() {
        if broken {
            set.insert(key);
        } else {
            set.remove(&key);
        }
    }
}

/// What SurrealDB and the fingerprint table say about one index.
#[derive(Debug, Default)]
struct Found {
    /// The definition SurrealDB shows (`INFO FOR TABLE`), when it has one.
    shown: Option<String>,
    /// `started`, `indexing`, `ready` or `error` (`INFO FOR INDEX`).
    status: Option<String>,
    reason: Option<String>,
    counters: (u64, u64),
    kept_fingerprint: Option<String>,
    kept_shown: Option<String>,
}

impl Found {
    fn matches_definition(&self, fingerprint: &str) -> bool {
        self.kept_fingerprint.as_deref() == Some(fingerprint)
            && self.shown.is_some()
            && (self.kept_shown.is_none() || self.kept_shown == self.shown)
    }

    fn needs_restart(&self, wanted: &str) -> Result<bool> {
        if self.shown.is_some() && !self.matches_definition(wanted) {
            return Ok(true);
        }
        if self.shown.is_none() || matches!(self.status.as_deref(), None | Some("aborted")) {
            return Err(AppError::internal("db.index_watch_ended"));
        }
        Ok(false)
    }

    fn current(&self, fingerprint: &str) -> bool {
        self.matches_definition(fingerprint) && self.status.as_deref() == Some("ready")
    }
}

/// Send `indexes`, each only if it needs it. `upgrading` is false for a
/// workspace being born: its tables are empty, every index is built at once,
/// and its fingerprints are written in one statement.
///
/// Return the ordinary indexes to build once the rest of the file succeeds.
/// Keeping them together lets the caller finish the file exactly once.
pub(crate) async fn send(
    handle: &Handle,
    indexes: &[IndexStatement],
    upgrading: bool,
) -> Result<Vec<IndexStatement>> {
    if indexes.is_empty() {
        return Ok(Vec::new());
    }
    define_table(handle).await?;
    if !upgrading {
        let all = indexes
            .iter()
            .map(|index| format!("{};", index.text))
            .collect::<String>();
        crate::db::define_again_on_conflict(handle.conn(), &all).await?;
        keep_all(handle, indexes).await?;
        return Ok(Vec::new());
    }
    let mut pending = Vec::new();
    for index in indexes {
        let found = found(handle, index).await?;
        let fingerprint = fingerprint(index);
        if found.current(&fingerprint) {
            if found.kept_shown.is_none() {
                keep(handle, index, &fingerprint, found.shown.as_deref()).await?;
            }
            continue;
        }
        if found.status.as_deref() == Some("error") {
            mark(handle, index, true);
            tracing::error!(
                database = handle.database(),
                table = index.table.as_str(),
                index = index.name.as_str(),
                reason = found.reason.as_deref().unwrap_or(""),
                "an index is in error, and is built again"
            );
        }
        // An upgrade or restore can add a whole empty table. Deferring
        // its index leaves the file unrecorded, so the grant step runs
        // the same definitions and recompute again.
        if index.unique || (found.status.is_none() && empty(handle, &index.table).await) {
            build_now(handle, index, &fingerprint, &found).await?;
        } else {
            pending.push(index.clone());
        }
    }
    Ok(pending)
}

/// One row is enough to keep a normal index off the startup path.
/// If we cannot tell, retain the background build.
async fn empty(handle: &Handle, table: &str) -> bool {
    handle
        .conn()
        .query("SELECT VALUE id FROM type::table($table) LIMIT 1;")
        .bind(("table", table.to_string()))
        .await
        .and_then(|mut response| response.take(0))
        .is_ok_and(|ids: Vec<serde_json::Value>| ids.is_empty())
}

/// Built before the server answers. A refusal (a duplicate under a UNIQUE
/// index) stops the boot and names the index.
async fn build_now(
    handle: &Handle,
    index: &IndexStatement,
    fingerprint: &str,
    previous: &Found,
) -> Result<()> {
    let started = std::time::Instant::now();
    if let Err(err) =
        crate::db::define_again_on_conflict(handle.conn(), &format!("{};", index.text)).await
    {
        mark(handle, index, true);
        tracing::error!(
            database = handle.database(),
            table = index.table.as_str(),
            index = index.name.as_str(),
            code = err.code,
            "an index could not be built"
        );
        return Err(err.with("index", format!("{}.{}", index.table, index.name)));
    }
    let shown = found(handle, index).await?.shown;
    // A 4.x OVERWRITE can reuse a healthy index. If we lost the fingerprint
    // and the definition did not change, verify uniqueness over all rows again
    // before trusting the index and recording a new fingerprint.
    if previous.kept_fingerprint.is_none() && previous.shown.is_some() && previous.shown == shown {
        let rebuild = format!("REBUILD INDEX {} ON {};", index.name, index.table);
        crate::db::define_again_on_conflict(handle.conn(), &rebuild)
            .await
            .map_err(|err| {
                mark(handle, index, true);
                err.with("index", format!("{}.{}", index.table, index.name))
            })?;
    }
    mark(handle, index, false);
    keep(handle, index, fingerprint, shown.as_deref()).await?;
    let rows = rows(handle, &index.table).await;
    tracing::info!(
        database = handle.database(),
        table = index.table.as_str(),
        index = index.name.as_str(),
        rows,
        ms = started.elapsed().as_millis() as u64,
        "index built"
    );
    Ok(())
}

/// Background builds take turns, one at a time in this process, the way
/// SurrealDB adopts stranded ones: three over 100,000 entries at once held the
/// rest of a boot back for seconds (spec 139). An index waiting its turn keeps
/// the definition it had, or none, and a list reads as it did before.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Try every index even after a failure. A command waits for the entire
/// file and the server still reports every failed index through /health.
pub(crate) async fn build_behind(
    handle: &Handle,
    file: &AppliedVersion,
    indexes: Vec<IndexStatement>,
) -> Result<()> {
    let mut result = Ok(());
    for index in indexes {
        let turn = &TURN;
        #[cfg(test)]
        let turn = tests::PROCESS_TURN.try_with(|turn| *turn).unwrap_or(turn);
        let _turn = turn.lock().await;
        let outcome = watch(handle, file, &index).await;
        match &outcome {
            Ok(()) => mark(handle, &index, false),
            Err(err) => {
                // Deleting a workspace or table cancels its watch.
                let gone = match handle
                    .conn()
                    .query("RETURN schema::table::exists($table)")
                    .bind(("table", index.table.clone()))
                    .await
                    .and_then(|mut result| result.take(0))
                {
                    Ok(Some(false)) => true,
                    Ok(_) => false,
                    Err(error) => error.is_not_found(),
                };
                mark(handle, &index, !gone);
                tracing::error!(database = handle.database(), table = index.table.as_str(),
                    index = index.name.as_str(), error = %err, "could not finish index");
            }
        }
        result = result.and(
            outcome.map_err(|err| err.with("index", format!("{}.{}", index.table, index.name))),
        );
    }
    result
}

// Only rows scanned or updates applied count. New writes can grow the pending
// queue even when the builder has stopped. Wall-clock changes do not count.
const STALL_AFTER: Duration = Duration::from_secs(30 * 60);

struct Progress {
    counters: (u64, u64),
    since: Instant,
}

impl Progress {
    fn new(since: Instant) -> Self {
        Self {
            counters: (0, 0),
            since,
        }
    }

    fn stalled(&mut self, now: Instant, counters: (u64, u64)) -> bool {
        if counters != self.counters {
            self.counters = counters;
            self.since = now;
        }
        now.duration_since(self.since) >= STALL_AFTER
    }
}

async fn watch(handle: &Handle, file: &AppliedVersion, index: &IndexStatement) -> Result<()> {
    let wanted = fingerprint(index);
    start(handle, file, index, &wanted).await?;
    // A competing server can replace the index after our atomic start.
    // Bound replacements, never the duration of the requested build.
    let mut retries = 2;
    let mut progress = Progress::new(Instant::now());
    loop {
        let live = found(handle, index).await?;
        match live.status.as_deref() {
            _ if live.needs_restart(&wanted)? => {
                if retries == 0 {
                    return Err(AppError::internal("db.index_changed"));
                }
                retries -= 1;
                start(handle, file, index, &wanted).await?;
                progress = Progress::new(Instant::now());
            }
            Some("ready") => return Ok(()),
            Some("error") => {
                return Err(AppError::internal("db.index_failed")
                    .with("reason", live.reason.unwrap_or_default()));
            }
            _ => {
                if progress.stalled(Instant::now(), live.counters) {
                    return Err(AppError::internal("db.index_stalled"));
                }
                tokio::time::sleep(WATCH_EVERY).await;
            }
        }
    }
}

/// Check and define in one database statement. A racing server rechecks on
/// conflict. Equal numbers can name different extension files. Once another
/// file finishes and clears the marker, its recorded fingerprint wins.
async fn start(
    handle: &Handle,
    file: &AppliedVersion,
    index: &IndexStatement,
    wanted: &str,
) -> Result<()> {
    crate::db::again_on_conflict(|| async {
        let mut response = handle
            .conn()
            .query(start_statement(index))
            .bind(("module", file.module.clone()))
            .bind(("version", file.version))
            .bind(("file", file.fingerprint.clone()))
            .bind(("table", index.table.clone()))
            .bind(("name", index.name.clone()))
            .bind(("wanted", wanted.to_owned()))
            .bind((
                "expected",
                index.folded().replacen("INDEX OVERWRITE ", "INDEX ", 1),
            ))
            .await
            .and_then(|response| response.check())
            .map_err(|err| {
                let refused = err.is_query() || err.is_validation() || err.is_not_allowed();
                let mapped = AppError::from(err);
                if refused && !matches!(mapped.code.as_str(), "db.conflict" | "db.took_too_long") {
                    AppError::internal("db.index_failed").with("reason", mapped)
                } else {
                    mapped
                }
            })?;
        if response.take::<Option<bool>>(0)? == Some(false) {
            return Err(AppError::internal("db.index_superseded").with("module", &file.module));
        }
        Ok(())
    })
    .await
}

fn start_statement(index: &IndexStatement) -> String {
    format!(
        "IF schema::table::exists($table) AND schema::table::exists('{FINGERPRINT_TABLE}') {{
            LET $row = type::record('{versions}', $module);
            IF ($row.version ?? 0) > $version OR ($row.definitions_version ?? 0) > $version OR
               ($row.version = $version AND $row.definitions_version = NONE AND $row.fingerprint != $file) {{
                RETURN false;
            }};
            LET $key = type::record('{FINGERPRINT_TABLE}', [$table, $name]);
            LET $shown = (INFO FOR TABLE {table}).indexes[$name];
            LET $state = IF $shown != NONE {{ (INFO FOR INDEX {name} ON {table}).building.status }};
            IF $shown = NONE OR $state IN ['error', 'aborted'] OR
               ($shown != $expected AND
                   ($key.fingerprint != $wanted OR $key.shown != $shown)) {{
                {statement} CONCURRENTLY;
                UPSERT $key SET fingerprint = $wanted, shown = (INFO FOR TABLE {table}).indexes[$name];
            }} ELSE IF $shown = $expected AND ($key.fingerprint != $wanted OR $key.shown != $shown) {{
                UPSERT $key SET fingerprint = $wanted, shown = $shown;
            }};
            RETURN true;
        }};",
        versions = crate::schema::VERSION_TABLE,
        table = index.table, name = index.name, statement = index.text,
    )
}

async fn define_table(handle: &Handle) -> Result<()> {
    crate::db::define_again_on_conflict(
        handle.conn(),
        &format!(
            "DEFINE TABLE IF NOT EXISTS {FINGERPRINT_TABLE} SCHEMAFULL PERMISSIONS FOR select FULL;
             DEFINE FIELD IF NOT EXISTS fingerprint ON {FINGERPRINT_TABLE} TYPE string;
             DEFINE FIELD IF NOT EXISTS shown ON {FINGERPRINT_TABLE} TYPE option<string>;"
        ),
    )
    .await
}

/// The three answers about one index, in one round trip.
///
/// A question that fails answers nothing, and nothing is the answer that
/// rebuilds: an index this cannot read about is never taken for current.
async fn found(handle: &Handle, index: &IndexStatement) -> Result<Found> {
    let mut response = handle
        .conn()
        .query(questions(index))
        .bind(("table", index.table.clone()))
        .bind(("name", index.name.clone()))
        .await
        .map_err(AppError::from)?;
    let table: Vec<serde_json::Value> = response.take(0).unwrap_or_default();
    let building: Vec<serde_json::Value> = response.take(1).unwrap_or_default();
    let kept: Vec<serde_json::Value> = response.take(2).unwrap_or_default();
    let text =
        |value: Option<&serde_json::Value>| value.and_then(|v| v.as_str()).map(str::to_string);
    let building = building.first().and_then(|v| v.get("building"));
    let kept = kept.first();
    let count = |key: &str| building.and_then(|b| b[key].as_u64()).unwrap_or_default();
    Ok(Found {
        shown: text(
            table
                .first()
                .and_then(|t| t.get("indexes"))
                .and_then(|i| i.get(&index.name)),
        ),
        status: text(building.and_then(|b| b.get("status"))),
        counters: (count("initial"), count("updated")),
        reason: text(building.and_then(|b| b.get("error"))),
        kept_fingerprint: text(kept.and_then(|k| k.get("fingerprint"))),
        kept_shown: text(kept.and_then(|k| k.get("shown"))),
    })
}

/// `INFO FOR TABLE` and `INFO FOR INDEX` take no parameter for what they are
/// about, so the two names are written into the text. Both come from a schema
/// file compiled into the program, never from a request, and
/// `surql::overwritten_indexes` keeps only plain identifiers
/// (`tenant_boundary::no_text_from_outside_reaches_a_query_body`).
fn questions(index: &IndexStatement) -> String {
    format!(
        "INFO FOR TABLE {table};
         INFO FOR INDEX {name} ON {table};
         SELECT fingerprint, shown FROM type::record('{FINGERPRINT_TABLE}', [$table, $name]);",
        table = index.table,
        name = index.name,
    )
}

async fn keep(
    handle: &Handle,
    index: &IndexStatement,
    fingerprint: &str,
    shown: Option<&str>,
) -> Result<()> {
    let mut row = serde_json::json!({
        "table": index.table,
        "name": index.name,
        "fingerprint": fingerprint,
    });
    // Left out rather than null: a JSON null arrives as NULL, which an
    // `option<string>` refuses, and a missing field reads as NONE.
    if let Some(shown) = shown {
        row["shown"] = shown.into();
    }
    write(handle, vec![row]).await
}

/// A workspace being born: every fingerprint in one statement, with no
/// definition kept beside it. The first boot that sends the file again reads
/// each `ready` index once and fills it in.
async fn keep_all(handle: &Handle, indexes: &[IndexStatement]) -> Result<()> {
    let rows = indexes
        .iter()
        .map(|index| {
            serde_json::json!({
                "table": index.table,
                "name": index.name,
                "fingerprint": fingerprint(index),
            })
        })
        .collect();
    write(handle, rows).await
}

/// Fingerprint rows written, again if another process was writing them too:
/// two servers bringing one workspace forward at once write the same rows,
/// and the last one written says the same thing.
async fn write(handle: &Handle, rows: Vec<serde_json::Value>) -> Result<()> {
    crate::db::again_on_conflict(|| async {
        handle
            .conn()
            .query(format!(
                "FOR $one IN $rows {{
                   UPSERT type::record('{FINGERPRINT_TABLE}', [$one.table, $one.name])
                     SET fingerprint = $one.fingerprint, shown = $one.shown RETURN NONE;
                 }};"
            ))
            .bind(("rows", rows.clone()))
            .await
            .and_then(|response| response.check())
            .map(|_| ())
            .map_err(AppError::from)
    })
    .await
}

/// How many rows a table holds, for the log. A count that failed is only a
/// number missing from a log line, and an empty table has no group to count.
async fn rows(handle: &Handle, table: &str) -> i64 {
    let counts: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT count() FROM type::table($table) GROUP ALL;")
        .bind(("table", table.to_string()))
        .await
        .and_then(|mut response| response.take(0))
        .unwrap_or_default();
    counts
        .first()
        .and_then(|row| row.get("count").and_then(serde_json::Value::as_i64))
        .unwrap_or(0)
}

/// The table, the name and the statement with its whitespace folded.
fn fingerprint(index: &IndexStatement) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(index.table.as_bytes());
    hasher.update([0]);
    hasher.update(index.name.as_bytes());
    hasher.update([0]);
    hasher.update(index.folded().as_bytes());
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests;
