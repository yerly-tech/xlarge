//! Applying a module's schema, idempotently, with a version record.
//!
//! There are no numbered migration files. A module owns one `schema.surql`
//! and a version in its manifest. Every definition in it is `OVERWRITE`, so the
//! file is the truth, and a database reads it again **whenever the file
//! changes** — or when the version rises, which still counts but is no longer
//! the only thing that does. The one exception is a sequence, written
//! `IF NOT EXISTS`, because redefining one starts its count again. Applying the
//! file twice changes nothing and is not an error — measured over a workspace
//! in use by `applying_every_schema_again_keeps_rows_extensions_and_counters`
//! in the server — which is what lets a server bring a tenant up to date on its
//! own instead of asking an operator to run something.
//!
//! **A definition is not always enough, and that is what the recompute section
//! is for.** A `DEFINE FIELD … VALUE <expression>` is computed when a row is
//! written and stored; redefining it changes what the *next* write computes and
//! nothing that is already there, and redefining the unique index over it
//! indexes what is stored. So a workspace created before `product.sku_key`
//! moved from `string::lowercase(sku)` to `fn::fold_key(sku)` kept the old
//! folding for ever — and then accepted the same SKU a second time, both rows
//! live, both printing the same on every label. Measured on SurrealDB 3.2.4,
//! against the real `product` table, by the phase 2 audit (2026-09-21).
//!
//! A file may therefore end with a line that reads `-- recompute`, and whatever
//! follows it is run — as the server, on the same connection, after every
//! definition above it — whenever the file is applied to a database that
//! already carried this module. Not on a first apply: there is nothing to bring
//! up to date on a workspace being born. The statement is the module's own
//! sentence and not something the platform can write for it, because only the
//! module knows its own guards: a bare `UPDATE product` is refused by the
//! module's own `products.stale` event, so its recompute moves the version with
//! the key, and it says `WHERE` the stored key differs from what the file now
//! computes, so an edit that moves no expression writes no row and moves
//! nobody's `updated_at`.
//!
//! This is not a tenth extension point (ADR 0024). It is the ninth — "tables,
//! and a way to change them" — saying the rest of what it always meant: the
//! file is the truth, derived columns included. The marker is a SurrealQL
//! comment, so a file carrying one is still one valid file that a person can
//! read top to bottom or paste into a shell.

use std::time::Instant;

use surrealdb::types::SurrealValue;

mod defaults;
pub use defaults::{Defaulted, FILLED_TABLE, FieldPath, defaulted};

use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::surql::IndexStatement;

tokio::task_local! {
    static ONE_SHOT: ();
}

/// Commands must finish each file before reporting success or dropping the
/// runtime. Keep this local to the calling task so server starts never wait.
pub async fn one_shot<F: std::future::Future>(command: F) -> F::Output {
    ONE_SHOT.scope((), command).await
}

/// The table that records which version of which module a database carries.
pub const VERSION_TABLE: &str = "_schema_version";

/// The full-text analyzer every searched list uses (spec 165). The platform
/// owns it, not a module (module boundary R3), and it is sent before a
/// module's definitions so an old workspace gains it on its next apply.
///
/// `blank, class` keeps a code whole and also splits it at its punctuation,
/// so `S-000` is a prefix of `S-000418` and `x12b` is a word inside
/// `MFG-x12b`. `lowercase, ascii` folds case and the Turkish letters the way
/// `fn::fold_key` does; `edgengram(1, 64)` keeps every prefix of a word.
pub const SEARCH_ANALYZER: &str = "DEFINE ANALYZER OVERWRITE xlarge_search \
    TOKENIZERS blank, class FILTERS lowercase, ascii, edgengram(1, 64);";

/// The line that divides a schema file's definitions from the work that brings
/// what is already stored up to what they now say.
///
/// A comment to SurrealDB and a marker to this module, which is deliberate: the
/// file stays one file, valid on its own, and nothing downstream that reads a
/// schema as text has to learn a second format.
pub const RECOMPUTE_MARKER: &str = "-- recompute";

/// SurrealDB carries its own value model rather than serde, so a type that
/// crosses the driver derives `SurrealValue`. serde stays for the wire.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, SurrealValue)]
pub struct AppliedVersion {
    pub module: String,
    pub version: u32,
    pub applied_at: chrono::DateTime<chrono::Utc>,
    /// A hash of the file this row was written from. `None` on a row written
    /// before fingerprints were kept, which is taken as "not known to be
    /// current" — so every workspace older than this takes its files once.
    pub fingerprint: Option<String>,
}

/// Keep the original shape available to writers of pre-4.1 rows. Even a
/// NONE field in CONTENT is rejected by an older SCHEMAFULL table.
#[derive(Clone, SurrealValue)]
struct StoredVersion {
    #[surreal(flatten)]
    applied: AppliedVersion,
    index_format: Option<i64>,
    // Published only after recompute and tightening, while the file is pending.
    definitions_version: Option<u32>,
    // Only on a restore's version-zero row. Replacing it after apply clears this hint.
    restored_from: Option<u32>,
    // Replacing the schema row invalidates its post-schema work too.
    upgrade_done: Option<bool>,
    backfill: Option<u32>,
    backfill_epoch: Option<i64>,
}

impl StoredVersion {
    fn defined(&self) -> u32 {
        self.applied
            .version
            .max(self.definitions_version.unwrap_or_default())
    }
}

impl AppliedVersion {
    fn current(self) -> StoredVersion {
        StoredVersion {
            applied: self,
            index_format: Some(4),
            definitions_version: None,
            restored_from: None,
            upgrade_done: None,
            backfill: None,
            backfill_epoch: None,
        }
    }
}

/// Apply `surql` for `module` if the file has changed since it was last
/// applied, or the database is behind `version` — and never if the database is
/// already at a higher number than this binary knows.
///
/// Returns true when something was applied, false when it was already current.
pub async fn apply(handle: &Handle, module: &str, version: u32, surql: &str) -> Result<bool> {
    apply_leaving(handle, module, version, surql, &[]).await
}

/// [`apply`], with fields the default fill leaves alone, as `(table, field)`:
/// the module's own code gives their old rows a value once this returns.
///
/// A company assigned from what a row is about (`files::assign_companies`,
/// `approval::assign_companies`, the portal's links) is found by its
/// `company = NONE`. Filled with the default first, every old row took
/// `company:the` and the pass after found nothing to assign.
pub async fn apply_leaving(
    handle: &Handle,
    module: &str,
    version: u32,
    surql: &str,
    by_code: &[(&str, &str)],
) -> Result<bool> {
    apply_file(handle, module, Some(version), surql, by_code, None).await
}

/// A restartable repair of legacy rows only. Installing a schema or restoring
/// a workspace replaces the version row. Ordinary imports leave this mark alone.
pub(crate) async fn finish_upgrade(
    handle: &Handle,
    module: &str,
    version: u32,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    if handle.company_scope().restricted {
        return Ok(());
    }
    let row: StoredVersion = handle
        .conn()
        .select((VERSION_TABLE, module))
        .await?
        .ok_or_else(|| contended(handle, module))?;
    if row.defined() > version || row.upgrade_done == Some(true) {
        return Ok(());
    }
    work.await?;
    // A pending index build will replace the row. Never mark a newer apply.
    if row.definitions_version.is_some() {
        return Ok(());
    }
    let mut committed = handle
        .guarded(
            "UPDATE type::record('_schema_version', $module) SET upgrade_done = true
             WHERE applied_at = <datetime>$at AND version = $version AND definitions_version = NONE
             RETURN VALUE module",
        )
        .bind("module", module)
        .bind("at", row.applied.applied_at)
        .bind("version", version)
        .run()
        .await?;
    let marked: Vec<String> = committed.answer()?;
    if marked.is_empty() {
        return Err(contended(handle, module));
    }
    Ok(())
}

/// One independently versioned, restartable pass after a module's schema.
/// Schema CONTENT replaces the whole row, so an upgrade or a restore also
/// forgets completion. Concurrent starters may both do work: each write must
/// be idempotent. No claim or lease survives a dropped future.
pub async fn backfill(
    handle: &Handle,
    module: &crate::manifest::ModuleManifest,
    version: u32,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    backfill_checked(handle, module, version, "", async { Ok(true) }, work).await
}

/// Check a finished pass when an older writer can still undo its work.
pub async fn backfill_checked(
    handle: &Handle,
    module: &crate::manifest::ModuleManifest,
    version: u32,
    indexes: &'static str,
    still_done: impl Future<Output = Result<bool>>,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    backfill_for(
        handle,
        &module.key,
        module.schema_version,
        version,
        indexes,
        still_done,
        work,
    )
    .await
}

async fn backfill_for(
    handle: &Handle,
    key: &str,
    schema_version: u32,
    version: u32,
    indexes: &'static str,
    still_done: impl Future<Output = Result<bool>>,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    let mut status = handle.conn().query(
        "SELECT * FROM ONLY type::record('_schema_version', $module);
         RETURN array::len((SELECT VALUE id FROM _backfill_import WHERE started < time::now() - 24h LIMIT 1)) > 0;"
    ).bind(("module", key.to_owned())).await?.check()?;
    let row: StoredVersion = if status.take::<Option<bool>>(1)? == Some(true) {
        // A peer may have cleaned up already. Only advance the epoch when
        // we actually remove a note, and use the resulting version row.
        handle.guarded(format!(
            "LET $expired = (DELETE _backfill_import WHERE started < time::now() - 24h RETURN BEFORE);
             IF array::len($expired) > 0 {{ {INVALIDATE} }};"
        )).run().await?;
        stored_version(handle, key).await?
    } else {
        status.take(0)?
    }.ok_or_else(|| contended(handle, key))?;
    if row.defined() > schema_version || row.backfill.is_some_and(|done| done > version) {
        return Ok(());
    }
    // An old server may share the schema version but know no repair.
    // Keep the indexes on the pass's version so the files never alternate.
    if !indexes.is_empty() {
        apply(
            handle,
            &format!("{key}__backfill_indexes"),
            version,
            indexes,
        )
        .await?;
    }
    if row.backfill == Some(version) {
        if still_done.await? {
            return Ok(());
        }
        // A failed repair must leave the pass due, even on an older build.
        mark(handle, &row, version, None).await?;
    }

    work.await?;
    // Never certify a partial company view, or a different application of
    // the schema. A pending index build replaces this row when it finishes.
    if handle.company_scope().restricted || row.definitions_version.is_some() {
        return Ok(());
    }
    mark(handle, &row, version, Some(version)).await
}

async fn mark(handle: &Handle, row: &StoredVersion, version: u32, done: Option<u32>) -> Result<()> {
    crate::db::again_on_conflict(|| async {
        handle
            .conn()
            .query(
                "UPDATE type::record('_schema_version', $module) SET backfill = $done
                 WHERE applied_at = $at AND definitions_version = NONE
                   AND (backfill_epoch ?? 0) = $epoch
                   AND (backfill ?? 0) <= $step
                   AND ($done = NONE OR array::len((SELECT VALUE id FROM _backfill_import LIMIT 1)) = 0);",
            )
            .bind(("module", row.applied.module.clone()))
            .bind(("done", done))
            .bind(("step", version))
            .bind(("at", row.applied.applied_at))
            .bind(("epoch", row.backfill_epoch.unwrap_or_default()))
            .await?
            .check()?;
        Ok(())
    })
    .await
}

/// An import or an operator can request another pass without replaying DDL.
/// Advance the epoch even for an unfinished pass: its late completion cannot
/// certify rows it never saw.
pub async fn reset_backfills(handle: &Handle) -> Result<()> {
    ensure_version_table(handle).await?;
    handle.guarded(INVALIDATE).run().await?;
    Ok(())
}

const INVALIDATE: &str = "UPDATE _schema_version SET backfill = NONE,
    backfill_epoch = (backfill_epoch ?? 0) + 1 RETURN NONE";

/// One note per batch, including direct writes outside guarded transactions.
/// The door ends requests at 30 seconds. Bound even a command-line batch
/// to 23 hours so a 24-hour note outlives its writer, with an hour to spare.
pub async fn importing<T>(handle: &Handle, work: impl Future<Output = Result<T>>) -> Result<T> {
    ensure_version_table(handle).await?;
    let id = crate::ids::new_id();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(23 * 3600);
    handle
        .guarded(INVALIDATE)
        .and("CREATE type::record('_backfill_import', $id) SET started = time::now()")
        .bind("id", &id)
        .run()
        .await?;
    let result = tokio::time::timeout_at(deadline, work).await;
    handle
        .guarded(INVALIDATE)
        .and("DELETE type::record('_backfill_import', $id)")
        .bind("id", id)
        .run()
        .await?;
    result.map_err(|_| AppError::took_too_long("action.took_too_long"))?
}

/// An extension counts changes to its own file instead of sharing the
/// version of the module whose table it extends.
pub async fn apply_when_changed(handle: &Handle, module: &str, surql: &str) -> Result<bool> {
    apply_file(handle, module, None, surql, &[], None).await
}

struct Work {
    before: Option<StoredVersion>,
    record: AppliedVersion,
    pending: Vec<IndexStatement>,
}

async fn prepare(
    handle: &Handle,
    module: &str,
    number: Option<u32>,
    surql: &str,
    by_code: &[(&str, &str)],
    repair: bool,
) -> Result<Option<Work>> {
    ensure_version_table(handle).await?;
    if number.is_some() {
        define(handle, SEARCH_ANALYZER).await?;
    }
    let found: Option<StoredVersion> = handle.conn().select((VERSION_TABLE, module)).await?;
    let fingerprint = fingerprint(surql);
    let version = if let Some(row) = &found {
        if number.is_some_and(|v| row.defined() > v) {
            return Ok(None);
        }
        if number.is_none_or(|v| row.applied.version == v)
            && row.applied.fingerprint.as_ref() == Some(&fingerprint)
        {
            if !repair {
                return Ok(row.index_format.is_none().then(|| Work {
                    record: row.applied.clone(),
                    before: found.clone(),
                    pending: vec![],
                }));
            }
            // Repair the file in full without advancing an unchanged extension.
            row.applied.version
        } else {
            number.unwrap_or_else(|| row.applied.version + 1)
        }
    } else {
        number.unwrap_or(1)
    };
    let upgrading = found.is_some();
    // Both halves are this same file — part of the program, read by
    // `include_str!`, never a request — and both are named in the list a query
    // body's contents have to be justified on
    // (`tenant_boundary::no_text_from_outside_reaches_a_query_body`).
    let (definitions, row_statements) = split_recompute(surql);
    // Bounded once, here, so every statement sent from now on carries the
    // bound: the fill sends a field again from the plan, as `before` read it
    // (`tighten`, a READONLY field put back), and an unbounded one would be
    // the field's last word in this workspace once the file is recorded.
    let definitions = &crate::surql::decimals_bounded(definitions);
    // Before the definitions: which new fields with a default old rows lack,
    // written down so a fill stopped half way is picked up (`defaults`).
    let mut plan = defaults::before(handle, definitions, surql, by_code).await?;
    // Filled once the definitions are in, before the file's own statements on
    // rows and the recompute, whose `UPDATE` an old row lacking a typed field
    // would refuse.
    let pending = define_with_indexes(handle, module, definitions, &mut plan, upgrading).await?;
    audit_stored_decimals(handle, module, definitions, upgrading).await?;
    recompute(handle, module, row_statements, upgrading).await?;
    // Tight again only now: a field the file backfills below its marker is
    // still `NONE` on old rows until the recompute writes it, and the
    // recompute's first `UPDATE` was refused for the next one it does not name
    // (`mail_group`'s two backfills, schema 84).
    defaults::tighten(handle, &plan.loose).await?;
    Ok(Some(Work {
        before: found,
        record: AppliedVersion {
            module: module.into(),
            version,
            fingerprint: Some(fingerprint),
            applied_at: chrono::Utc::now(),
        },
        pending,
    }))
}

/// 3.x term counts, decimal encodings and datetime ordering can be stale.
///
/// Every index this file defines, in any form it is written, is read back
/// from the database (`INFO FOR TABLE`) rather than from the file's text: its
/// definition, and the type of each field it covers wherever that field was
/// defined, this module's file or another's. It is rebuilt unless every field
/// it covers is a string, a bool, a record or a uuid, whose order did not
/// change. A full-text or vector index is always rebuilt, and so is one over a
/// field nobody typed, which may hold a decimal or a datetime. Each rebuild
/// runs outside a transaction.
async fn rebuild_indexes(handle: &Handle, surql: &str) -> Result<()> {
    let (definitions, _) = split_recompute(surql);
    let mut by_table: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (name, table) in crate::surql::defined_indexes(definitions) {
        by_table.entry(table).or_default().push(name);
    }
    for (table, names) in by_table {
        let held = table_held(handle, &table).await?;
        for name in names {
            let Some(index) = held.indexes.get(&name) else {
                continue;
            };
            if order_may_have_changed(index, &held.fields) {
                define(handle, &format!("REBUILD INDEX {name} ON {table};"))
                    .await
                    .map_err(|err| err.with("index", format!("{table}.{name}")))?;
            }
        }
    }
    Ok(())
}

/// What `INFO FOR TABLE` says a table holds: its indexes and its fields, each
/// by name with its definition. A field under an array is named with `.*`.
struct TableHeld {
    indexes: std::collections::HashMap<String, String>,
    fields: std::collections::HashMap<String, String>,
}

/// `INFO FOR TABLE` takes no parameter for what it is about, so the name is
/// written into the text: it is an identifier a schema file compiled into the
/// program defines an index on (`surql::defined_indexes` keeps only those).
async fn table_held(handle: &Handle, table: &str) -> Result<TableHeld> {
    let info: Option<serde_json::Value> = handle
        .conn()
        .query(format!("INFO FOR TABLE {table}"))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let named = |key: &str| {
        info.as_ref()
            .and_then(|info| info.get(key))
            .and_then(serde_json::Value::as_object)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|(name, text)| {
                        Some((
                            name.replace("[*]", ".*"),
                            text.as_str()?.replace("[*]", ".*"),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    Ok(TableHeld {
        indexes: named("indexes"),
        fields: named("fields"),
    })
}

/// Whether an index, as the database defines it, may be ordered by a 3.x
/// encoding that 4.x reads differently. Every doubt rebuilds.
fn order_may_have_changed(index: &str, fields: &std::collections::HashMap<String, String>) -> bool {
    let words: Vec<&str> = index.split_whitespace().collect();
    let upper = |word: &str| word.trim_end_matches(';').to_ascii_uppercase();
    if words.iter().any(|word| {
        matches!(
            upper(word).as_str(),
            "FULLTEXT" | "SEARCH" | "HNSW" | "DISKANN" | "MTREE"
        )
    }) {
        return true;
    }
    let Some(from) = words
        .iter()
        .position(|word| matches!(upper(word).as_str(), "FIELDS" | "COLUMNS"))
    else {
        return true;
    };
    let mut covered = String::new();
    for word in &words[from + 1..] {
        if matches!(
            upper(word).as_str(),
            "UNIQUE" | "COUNT" | "COMMENT" | "CONCURRENTLY" | "DEFER"
        ) {
            break;
        }
        covered.push_str(word);
    }
    let covered: Vec<&str> = covered
        .trim_end_matches(';')
        .split(',')
        .map(str::trim)
        .filter(|field| !field.is_empty())
        .collect();
    covered.is_empty()
        || covered.iter().any(|field| {
            *field != "id"
                && !fields
                    .get(*field)
                    .and_then(|definition| type_of(definition))
                    .is_some_and(keeps_its_order)
        })
}

/// The type of a field definition, `option<record<partner>>` say: what follows
/// `TYPE` up to the next clause. `None` for a field defined with no type.
fn type_of(definition: &str) -> Option<String> {
    let words: Vec<&str> = definition.split_whitespace().collect();
    let at = words
        .iter()
        .position(|word| word.eq_ignore_ascii_case("TYPE"))?;
    let mut kind = String::new();
    for word in &words[at + 1..] {
        if word.chars().all(|c| c.is_ascii_uppercase() || c == '_') && word.len() > 1 {
            break;
        }
        kind.push_str(word);
    }
    Some(kind.trim_end_matches(';').to_string())
}

/// A string, bool, record or uuid, maybe optional: kinds whose index order
/// 3.x and 4.x agree on. A record's tables are names, not kinds.
fn keeps_its_order(kind: String) -> bool {
    let mut outside = String::new();
    let mut depth_in_record = 0usize;
    let lower = kind.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(c) = rest.chars().next() {
        if depth_in_record == 0 && rest.starts_with("record<") {
            outside.push_str("record ");
            depth_in_record = 1;
            rest = &rest["record<".len()..];
            continue;
        }
        if depth_in_record > 0 {
            match c {
                '<' => depth_in_record += 1,
                '>' => depth_in_record -= 1,
                _ => {}
            }
        } else {
            outside.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    outside
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .all(|word| {
            matches!(
                word,
                "option" | "none" | "string" | "bool" | "record" | "uuid"
            )
        })
}

/// Say which modules a workspace carried, after a restore took its version
/// table away.
///
/// A restore removes the table a takeout brought: its numbers and fingerprints
/// are the takeout's word, and one that claimed to be current would skip this
/// build's definitions. But with no row a module is taken for newborn, and a
/// newborn workspace is never recomputed — so rows an older build wrote kept
/// what that build derived. A restored phase-2 workspace had its stock lines
/// without the key its list pages by, and the list refused every page. Each
/// module the takeout carried is written down again at version 0 with no
/// fingerprint, which says "carried, and not known to be current": its file is
/// applied and its recompute runs, exactly as for a server upgrading in place.
/// The record of which old rows were given a new field's default goes too.
pub async fn carried_before(handle: &Handle, modules: &[String]) -> Result<()> {
    carried_versions(handle, modules.iter().cloned().map(|name| (name, None))).await
}

/// As [`carried_before`], with the takeout's numbers kept separately for
/// one-time migrations. Only [`migration_version`] may use them.
pub async fn carried_versions(
    handle: &Handle,
    modules: impl IntoIterator<Item = (String, Option<u32>)>,
) -> Result<()> {
    ensure_version_table(handle).await?;
    crate::index_build::forget(handle.database());
    // What the takeout says it filled is its word too: every field is looked
    // at again over the rows it brought.
    defaults::forget(handle).await?;
    for (module, restored_from) in modules {
        let mut record = AppliedVersion {
            module: module.clone(),
            version: 0,
            applied_at: chrono::Utc::now(),
            fingerprint: None,
        }
        .current();
        record.restored_from = restored_from;
        let _: Option<AppliedVersion> = handle
            .conn()
            .upsert((VERSION_TABLE, module.as_str()))
            .content(record)
            .await
            .map_err(AppError::from)?;
    }
    Ok(())
}

/// Find values written before every decimal got its bound. Redefining a field
/// on SurrealDB 3.3.5 changes later writes, not what an old row holds. Only the
/// stored columns are selected: a computed total could overflow while looking
/// for the value that would overflow it.
async fn audit_stored_decimals(
    handle: &Handle,
    module: &str,
    definitions: &str,
    upgrading: bool,
) -> Result<()> {
    if !upgrading {
        return Ok(());
    }
    let mut tables = std::collections::BTreeMap::<String, Vec<String>>::new();
    for (table, field) in crate::surql::stored_decimals(definitions) {
        tables.entry(table).or_default().push(field);
    }
    for (table, fields) in tables {
        let roots = fields
            .iter()
            .map(|field| field.split('.').next().expect("a field path"))
            .collect::<std::collections::BTreeSet<_>>();
        let selected = roots
            .into_iter()
            .map(|root| format!("`{root}`"))
            .collect::<Vec<_>>()
            .join(", ");
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(format!("SELECT id, {selected} FROM `{table}`"))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        for row in rows {
            let record = row
                .get("id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown");
            for path in &fields {
                let path = path.split('.').collect::<Vec<_>>();
                let mut found = Vec::new();
                decimals_at(&row, &path, &mut found);
                for _ in found {
                    tracing::warn!(
                        module,
                        database = handle.database(),
                        table,
                        record,
                        field = path.join("."),
                        "a stored decimal is outside the sum-safe bound"
                    );
                }
            }
        }
    }
    Ok(())
}

fn decimals_at(value: &serde_json::Value, path: &[&str], found: &mut Vec<rust_decimal::Decimal>) {
    let Some((part, rest)) = path.split_first() else {
        let text = match value {
            serde_json::Value::Number(number) => number.to_string(),
            serde_json::Value::String(text) => text.strip_suffix("dec").unwrap_or(text).to_string(),
            _ => return,
        };
        if let Ok(number) = text.parse::<rust_decimal::Decimal>()
            && (number >= rust_decimal::Decimal::from(1_000_000_000_000_000_i64)
                || number <= rust_decimal::Decimal::from(-1_000_000_000_000_000_i64))
        {
            found.push(number);
        }
        return;
    };
    if *part == "*" {
        if let serde_json::Value::Array(values) = value {
            for value in values {
                decimals_at(value, rest, found);
            }
        }
    } else if let Some(value) = value.get(*part) {
        decimals_at(value, rest, found);
    }
}

/// Which version of `module` this database carries, if any. A database no
/// schema has been applied to yet carries none, rather than refusing to be
/// asked (spec 010: a module asks before it applies its own).
pub async fn current_version(handle: &Handle, module: &str) -> Result<Option<u32>> {
    Ok(stored_version(handle, module)
        .await?
        .map(|row| row.applied.version))
}

/// Minimum-version checks need the definitions and constraints, even when
/// ordinary indexes are pending. A restore's zero and migration hint alone
/// never qualify. Only current_version reports the completed file.
pub async fn definitions_version(handle: &Handle, module: &str) -> Result<Option<u32>> {
    Ok(stored_version(handle, module)
        .await?
        .map(|row| row.defined())
        .filter(|v| *v > 0))
}

/// What the workspace had reached before a one-time migration. A takeout
/// cannot speak for a newer build. An unknown version keeps the restore's
/// zero, while an absent row still means a new module.
pub async fn migration_version(handle: &Handle, module: &str, build: u32) -> Result<Option<u32>> {
    Ok(stored_version(handle, module).await?.map(|row| {
        row.restored_from
            .filter(|&version| row.applied.version == 0 && version <= build)
            .unwrap_or(row.applied.version)
    }))
}

async fn stored_version(handle: &Handle, module: &str) -> Result<Option<StoredVersion>> {
    ensure_version_table(handle).await?;
    let found: Option<StoredVersion> = handle
        .conn()
        .select((VERSION_TABLE, module))
        .await
        .map_err(AppError::from)?;
    Ok(found)
}

async fn ensure_version_table(handle: &Handle) -> Result<()> {
    define(
        handle,
        &format!(
            "DEFINE TABLE IF NOT EXISTS {VERSION_TABLE} SCHEMAFULL PERMISSIONS FOR select FULL;
             DEFINE FIELD IF NOT EXISTS module ON {VERSION_TABLE} TYPE string;
             DEFINE FIELD IF NOT EXISTS version ON {VERSION_TABLE} TYPE int;
             DEFINE FIELD IF NOT EXISTS applied_at ON {VERSION_TABLE} TYPE datetime;
             DEFINE FIELD IF NOT EXISTS restored_from ON {VERSION_TABLE} TYPE option<int>;
             DEFINE FIELD IF NOT EXISTS definitions_version ON {VERSION_TABLE} TYPE option<int>;
             DEFINE FIELD IF NOT EXISTS index_format ON {VERSION_TABLE} TYPE option<int>;
             DEFINE FIELD IF NOT EXISTS upgrade_done ON {VERSION_TABLE} TYPE option<bool>;
             DEFINE FIELD IF NOT EXISTS backfill ON {VERSION_TABLE} TYPE option<int>;
             DEFINE FIELD IF NOT EXISTS backfill_epoch ON {VERSION_TABLE} TYPE option<int>;
             DEFINE FIELD IF NOT EXISTS fingerprint ON {VERSION_TABLE} TYPE option<string>;
             DEFINE TABLE IF NOT EXISTS _backfill_import SCHEMAFULL PERMISSIONS FOR select FULL;
             DEFINE FIELD IF NOT EXISTS started ON _backfill_import TYPE datetime;"
        ),
    )
    .await
}

/// Send definitions, and send them again when another process was defining at
/// the same moment.
///
/// Two processes bring one workspace forward together more often than it
/// sounds: a server for one workspace waits for it and applies its schema the
/// moment it appears, while the command that made it is applying the same
/// one; two servers start at once. SurrealDB 3.3.0 answers the second writer
/// on its catalogue with a conflict that 3.2 let pass, and the first deploy to
/// the hosted server was refused on it (spec 006). Every definition here is
/// `OVERWRITE` or `IF NOT EXISTS`, so sending it again is the same as sending
/// it once.
async fn define(handle: &Handle, text: &str) -> Result<()> {
    crate::db::define_again_on_conflict_for(handle.conn(), text, crate::db::SCHEMA_RETRY_FOR).await
}

/// A file's definitions, already bounded (`surql::decimals_bounded`), its
/// `DEFINE INDEX OVERWRITE` statements last and
/// each only if it needs it (spec 139, `index_build`): on SurrealDB 3.3.4 an
/// `OVERWRITE` rebuilds an index from every row even when nothing about it
/// changed. Sent after the rest, as a takeout's are (`surql::indexes_last`),
/// and before the recompute, which a UNIQUE index must already guard.
///
/// The fields `loose` names are let go here and stay so: the caller tightens
/// them once the recompute has run (`defaults::tighten`).
///
/// The caller starts the remaining builds after the file succeeds.
async fn define_with_indexes(
    handle: &Handle,
    module: &str,
    definitions: &str,
    plan: &mut defaults::Plan,
    upgrading: bool,
) -> Result<Vec<IndexStatement>> {
    let (rest, indexes) = crate::surql::overwritten_indexes(definitions);
    // The file's own statements on rows (an `UPDATE` that backfills one field)
    // wait until old rows have every new field's default: before, such a
    // statement was refused on an old row for the next new field it did not
    // write. Their order among themselves, and before the indexes, is kept.
    let (defines, rows) = defaults::rows_apart(&rest, std::mem::take(&mut plan.shown));
    define_unless_empty(handle, &defines).await?;
    defaults::prepare_fill(handle, plan).await?;
    defaults::loosen(handle, &plan.loose).await?;
    defaults::fill(handle, module, std::mem::take(&mut plan.pending)).await?;
    define_unless_empty(handle, &rows).await?;
    crate::index_build::send(handle, &indexes, upgrading).await
}

async fn define_unless_empty(handle: &Handle, text: &str) -> Result<()> {
    if text.trim().is_empty() || crate::surql::code_only(text).trim().is_empty() {
        return Ok(());
    }
    define(handle, text).await
}

// Only the first pass may hand off work. A repair repeats the whole file,
// including defaults and recompute, without starting a new retry budget.
async fn apply_file(
    handle: &Handle,
    module: &str,
    number: Option<u32>,
    surql: &str,
    by_code: &[(&str, &str)],
    resume: Option<(Work, u8)>,
) -> Result<bool> {
    let background = resume.is_some();
    let command = ONE_SHOT.try_with(|_| ()).is_ok();
    let (mut resume, repairs) = resume.unzip();
    let mut retries = repairs.unwrap_or(2);
    let mut repair = false;
    let started = Instant::now();
    let mut attempt = 0;
    loop {
        let turn = if resume.is_none() {
            Some(handle.turn().lock().await)
        } else {
            None
        };
        let mut work = if let Some(work) = resume.take() {
            work
        } else {
            let work = match prepare(handle, module, number, surql, by_code, repair).await {
                Ok(Some(work)) => work,
                Ok(None) => return Ok(false),
                Err(err)
                    if err.code == "db.busy" && started.elapsed() < crate::db::SCHEMA_RETRY_FOR =>
                {
                    attempt += 1;
                    tokio::time::sleep(crate::db::pause_before(attempt)).await;
                    continue;
                }
                Err(err) => return Err(err),
            };
            if !work.pending.is_empty() {
                let mut ready = work
                    .before
                    .clone()
                    .ok_or_else(|| AppError::busy("db.busy"))?;
                ready.definitions_version = Some(work.record.version);
                ready.upgrade_done = None;
                ready.backfill = None;
                match record_applied(handle, work.before.as_ref(), ready, "")
                    .await?
                    .as_str()
                {
                    "written" => {}
                    "newer" => return Ok(false),
                    _ if retries > 0 => {
                        retries -= 1;
                        continue;
                    }
                    _ => return Err(contended(handle, module)),
                }
                if !background && !command {
                    spawn(handle, (work, retries), number, surql, by_code);
                    return Ok(true);
                }
                if command {
                    eprintln!(
                        "Waiting for {} background index build(s) for {module}",
                        work.pending.len()
                    );
                }
            }
            work
        };
        if background {
            drop(turn);
        }
        let file = (module, work.record.version);
        match crate::index_build::build_behind(handle, file, work.pending).await {
            Err(e) if e.code == "db.index_superseded" => return Ok(false),
            result => result?,
        }
        if work
            .before
            .as_ref()
            .is_some_and(|r| r.index_format.is_none())
        {
            rebuild_indexes(handle, surql).await?;
        }
        work.record.applied_at = chrono::Utc::now();
        let outcome = record_applied(
            handle,
            work.before.as_ref(),
            work.record.current(),
            split_recompute(surql).0,
        )
        .await?;
        match outcome.as_str() {
            "written" => {
                crate::index_build::report(handle, module, false);
                return Ok(true);
            }
            "newer" => return Ok(false),
            _ if retries > 0 => {
                repair = outcome != "changed";
                retries -= 1;
            }
            "changed" => return Err(contended(handle, module)),
            name => return Err(changed(handle, name)),
        }
    }
}

fn contended(handle: &Handle, module: &str) -> AppError {
    crate::index_build::report(handle, module, true);
    AppError::busy("db.busy").with("module", module)
}

fn changed(handle: &Handle, name: &str) -> AppError {
    crate::index_build::report(handle, name, true);
    AppError::internal("db.index_changed").with("index", name)
}

fn spawn(
    handle: &Handle,
    resume: (Work, u8),
    number: Option<u32>,
    surql: &str,
    by_code: &[(&str, &str)],
) {
    let handle = handle.clone();
    let surql = surql.to_owned();
    let by_code: Vec<_> = by_code
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let module = resume.0.record.module.clone();
    tokio::spawn(async move {
        let fields: Vec<_> = by_code
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        if let Err(err) = apply_file(&handle, &module, number, &surql, &fields, Some(resume)).await
        {
            tracing::error!(database = handle.database(), error = %err, "could not finish schema");
        }
    });
}

/// Only identifiers from compiled schema files enter INFO statements. Bind
/// the canonical definitions, including defaults such as BM25 parameters.
async fn record_applied(
    handle: &Handle,
    before: Option<&StoredVersion>,
    record: StoredVersion,
    definitions: &str,
) -> Result<String> {
    let mut checks = String::new();
    let mut expected = Vec::new();
    // A later OVERWRITE in the same file replaces the earlier definition
    // (calendar_link_remote gained owner_key this way).
    let mut seen = std::collections::HashSet::new();
    for statement in crate::surql::statements(definitions).into_iter().rev() {
        let Some((name, table)) = crate::surql::defined_indexes(&statement).pop() else {
            continue;
        };
        if !seen.insert((table.clone(), name.clone())) {
            continue;
        }
        let i = expected.len();
        expected.push(
            crate::index_build::canonical(&statement)
                .ok_or_else(|| changed(handle, &format!("{table}.{name}")))?,
        );
        checks.push_str(&format!(
            "IF (INFO FOR TABLE {table}).indexes['{name}'] != $expected[{i}] OR
                (INFO FOR INDEX {name} ON {table}).building.status != 'ready' {{
                RETURN '{table}.{name}';
             }};"
        ));
    }
    // Name the table at the write too. With `UPSERT $key`, SurrealDB 4.1
    // plans for a write to any table and reads the whole workspace's
    // fields, events and views again for every schema file.
    crate::db::again_on_conflict_for(crate::db::SCHEMA_RETRY_FOR, || async {
        let mut response = handle.conn().query(format!(
            "IF true {{
                LET $key = type::record('{VERSION_TABLE}', $module);
                LET $version = $row.definitions_version ?? $row.version;
                IF ($key.version ?? 0) > $version OR ($key.definitions_version ?? 0) > $version {{ RETURN 'newer'; }};
                IF $key.version != $before.version OR $key.fingerprint != $before.fingerprint
                   OR $key.applied_at != $before.applied_at {{ RETURN 'changed'; }};
                {checks}
                UPSERT type::record('{VERSION_TABLE}', $module) CONTENT $row;
                RETURN 'written';
            }};"))
            .bind(("module", record.applied.module.clone()))
            .bind(("before", before.map(|r| r.applied.clone())))
            .bind(("row", record.clone()))
            .bind(("expected", expected.clone()))
            .await?.check()?;
        let answer: Option<String> = response.take(0)?;
        answer.ok_or_else(|| AppError::busy("db.busy"))
    }).await
}

/// A file in two halves: the definitions, and the recompute that follows the
/// marker line. A file with no marker is all definitions and no recompute.
///
/// The whole file is what the fingerprint is taken over, so editing either half
/// offers the file again.
///
/// The marker is a SurrealQL comment, so a file sent whole would run its
/// recompute anyway, in file order — which is worth knowing, because it means
/// this split is not what makes a key move. What the split buys is the three
/// things a convention alone does not: the recompute is a step with a name, so
/// it can be logged and pointed at; it is skipped on a workspace being created,
/// where there is nothing to bring up to date; and what is a definition and
/// what is a data statement stops being something every reader of these files
/// has to work out for itself.
fn split_recompute(surql: &str) -> (&str, &str) {
    let mut at = 0usize;
    for line in surql.split_inclusive('\n') {
        if line.trim() == RECOMPUTE_MARKER {
            return (&surql[..at], &surql[at + line.len()..]);
        }
        at += line.len();
    }
    (surql, "")
}

/// Run what the file asks for after its definitions, if it asks for anything.
///
/// `upgrading` is false for a database that did not carry this module before.
/// A recompute exists to move rows written under an older rule, and a workspace
/// being born has none: running it there would be a full table scan per module
/// on every provisioning, for nothing.
async fn recompute(
    handle: &Handle,
    module: &str,
    row_statements: &str,
    upgrading: bool,
) -> Result<()> {
    if !upgrading || row_statements.trim().is_empty() {
        return Ok(());
    }
    // A refusal here stops the apply, and the fingerprint is not written, so the
    // file is offered again on the next boot. That is the intended end of the
    // worst case: if the new fold makes two rows collide on a unique index,
    // the workspace refuses to come up to date and says which two rows, rather
    // than carrying a duplicate nobody can see.
    // The cause, not the first "was not executed" of a transaction that failed.
    let mut response = handle
        .conn()
        .query(row_statements.to_string())
        .await
        .map_err(AppError::from)?;
    let errors = response.take_errors();
    if !errors.is_empty() {
        return Err(crate::db::first_real_error(errors));
    }
    tracing::info!(
        module,
        database = handle.database(),
        "stored values brought up to the schema"
    );
    Ok(())
}

/// The file, as a name that changes when it does, or when what is added to it
/// does: a file with a decimal was applied without its bound before
/// `surql::decimals_bounded`, and is applied once more. The audit of values
/// already stored changes that name too for the same reason.
fn fingerprint(surql: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(surql.as_bytes());
    if surql.contains("decimal") {
        hasher.update(b"decimals bounded");
        hasher.update(b"stored decimals audited");
    }
    // Every file once more, for the step that gives old rows a new field's
    // default (`defaults`): a workspace already past a file's last change has
    // rows written before its fields, and only an apply looks at them.
    hasher.update(b"defaults filled");
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{Db, TenantId};

    #[tokio::test]
    async fn reset_upgrades_a_version_table_without_marks() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        handle
            .conn()
            .query(
                "DEFINE TABLE _schema_version SCHEMAFULL;
                 DEFINE FIELD module ON _schema_version TYPE string;
                 DEFINE FIELD version ON _schema_version TYPE int;
                 DEFINE FIELD applied_at ON _schema_version TYPE datetime;
                 CREATE _schema_version:old SET module = 'old', version = 2, applied_at = time::now();",
            )
            .await?
            .check()?;
        reset_backfills(&handle).await?;
        let row = stored_version(&handle, "old").await?.unwrap();
        assert_eq!(row.applied.version, 2);
        assert_eq!(row.backfill_epoch, Some(1));
        Ok(())
    }

    #[tokio::test]
    async fn a_pass_stays_due_through_both_import_exits() -> Result<()> {
        let db = Db::in_memory().await?;
        let id = TenantId::parse("acme")?;
        let handle = db.tenant(&id).await?;
        let peer = db.tenant_as_server(&id).await?;
        let module = crate::manifest()?;
        apply(&handle, &module.key, module.schema_version, "").await?;
        let mark = || async {
            stored_version(&peer, &module.key)
                .await
                .map(|row| row.unwrap().backfill)
        };
        for fail in [false, true] {
            let result = importing(&handle, async {
                backfill(&peer, &module, 1, async { Ok(()) }).await?;
                assert_eq!(mark().await?, None);
                let mut written = handle.guarded("CREATE thing; RETURN 42").run().await?;
                assert_eq!(written.answer::<Option<i64>>()?, Some(42));
                // No cleanup would run if the process stopped here.
                assert_eq!(mark().await?, None);
                backfill(&peer, &module, 1, async { Ok(()) }).await?;
                if fail {
                    return Err(AppError::new("imports.file_removed"));
                }
                Ok(())
            })
            .await;
            if fail {
                assert_eq!(result.unwrap_err().code, "imports.file_removed");
            } else {
                result?;
            }
            assert_eq!(mark().await?, None);
        }
        Ok(())
    }

    #[tokio::test]
    async fn one_dead_import_cannot_release_another_or_block_repairs_forever() -> Result<()> {
        let db = Db::in_memory().await?;
        let id = TenantId::parse("acme")?;
        let first = db.tenant(&id).await?;
        let second = db.tenant_as_server(&id).await?;
        let peer = db.tenant_as_server(&id).await?;
        let module = crate::manifest()?;
        apply(&first, &module.key, module.schema_version, "").await?;
        let pass = || backfill(&peer, &module, 1, async { Ok(()) });
        let state = || async {
            let row = stored_version(&peer, &module.key).await?.unwrap();
            Ok::<_, AppError>((row.backfill, row.backfill_epoch))
        };
        // Drop the first future after both batches have begun. Only the
        // second gets to close its own batch.
        importing(&second, async {
            let (started, wait) = tokio::sync::oneshot::channel();
            tokio::select! {
                result = importing(&first, async {
                    started.send(()).unwrap();
                    std::future::pending::<Result<()>>().await
                }) => panic!("unexpected exit: {result:?}"),
                ready = wait => ready.unwrap(),
            }
            pass().await?;
            assert_eq!(state().await?, (None, Some(2)));
            Ok(())
        })
        .await?;
        pass().await?;
        assert_eq!(state().await?, (None, Some(3)));
        peer.conn()
            .query("UPDATE _backfill_import SET started = time::now() - 25h")
            .await?
            .check()?;
        pass().await?;
        assert_eq!(state().await?, (Some(1), Some(4)));
        pass().await?;
        assert_eq!(state().await?, (Some(1), Some(4)));
        Ok(())
    }

    #[tokio::test]
    async fn a_new_pass_is_due_until_it_finishes_on_the_same_import() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        let module = crate::manifest()?;
        apply(&handle, &module.key, module.schema_version, "").await?;
        backfill(&handle, &module, 1, async { Ok(()) }).await?;
        let mut runs = 0;
        for version in [1, 2, 1, 2] {
            backfill(&handle, &module, version, async {
                runs += 1;
                Ok(())
            })
            .await?;
        }
        assert_eq!(runs, 1);
        // The pass started before an import. Its answer arrived afterwards.
        backfill(&handle, &module, 3, reset_backfills(&handle)).await?;
        backfill(&handle, &module, 3, async {
            runs += 1;
            Ok(())
        })
        .await?;
        assert_eq!(runs, 2);
        Ok(())
    }

    #[tokio::test]
    async fn a_late_record_cannot_replace_another_file_or_a_newer_version() -> Result<()> {
        let db = Db::in_memory().await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        for version in [1, 3] {
            let module = format!("late_{version}");
            apply(&handle, &module, 1, "").await?;
            let before = stored_version(&handle, &module)
                .await?
                .expect("first apply");
            let mut late = before.applied.clone();
            late.version = 2;
            apply(
                &handle,
                &module,
                version,
                "DEFINE TABLE OVERWRITE newer SCHEMALESS PERMISSIONS FOR select FULL;",
            )
            .await?;
            record_applied(&handle, Some(&before), late.current(), "").await?;
            let kept = stored_version(&handle, &module)
                .await?
                .expect("second apply");
            assert_eq!(kept.applied.version, version);
            assert_ne!(kept.applied.fingerprint, before.applied.fingerprint);
        }
        Ok(())
    }
}
