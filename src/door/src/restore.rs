//! A workspace put back from its takeout, ready to use, by whichever product
//! serves it (spec 080).
//!
//! It was the server's own command, written beside xlarge's modules, so a
//! product built on the door could import a takeout and leave it suspended,
//! with no way to finish: the console could not put a takeout back
//! (a security audit, 2026-10-11). The steps are the platform's and the
//! door's; what only the product knows — its modules' schemas, how they are
//! brought up to date, what a restored workspace is given, and what is
//! somebody's personal data — it says through `Product`, whose defaults are
//! a product with no modules of its own.

use std::collections::{BTreeMap, BTreeSet};

use xlarge_platform::audit;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::erasure;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity;
use xlarge_platform::schema;
use xlarge_platform::second_step;
use xlarge_platform::tenant::{self, Tenant};

use crate::Product;

/// Bring one workspace's database up to what this build expects: the
/// platform's own tables first, then each module this workspace has been
/// given (spec 154).
///
/// Run when a server starts and when an operator asks. Before this, a server
/// started against a database from an earlier build applied the modules'
/// schemas and never the platform's, so a platform change reached new
/// workspaces and no existing one.
pub async fn bring_up_to_date(product: &dyn Product, handle: &Handle) -> Result<usize> {
    apply_and_reconcile(product, handle, Moment::Boot).await
}

// Restores need all the removals a boot makes and the extra checks for
// untrusted fields and indexes. Choose the stricter pass directly so the
// database only has to describe every table once after the upgrade.
async fn apply_and_reconcile(
    product: &dyn Product,
    handle: &Handle,
    moment: Moment,
) -> Result<usize> {
    let platform = usize::from(identity::migrate(handle).await?);
    let modules = product.bring_up(handle).await?;
    // OVERWRITE leaves definitions the file no longer names. These must
    // be checked even on a boot where no schema version changed.
    remove_what_this_build_does_not_define(product, handle, moment).await?;
    Ok(platform + modules)
}

/// The events, functions and parameters this build defines in a workspace,
/// read out of the files the binary carries and the rules the platform writes.
pub fn defined_by_this_build(product: &dyn Product) -> BTreeSet<(&'static str, String)> {
    // A manifest that does not parse has stopped the build before this; the
    // removal below asks again and stops on it.
    defined_with(product, &taken_back_rules(product).unwrap_or_default())
}

/// What the platform puts behind a module's file (`[[taken_back]]`): the
/// product's own modules, and those it mounts or carries.
fn taken_back_rules(product: &dyn Product) -> Result<String> {
    let mut rules: String = product
        .manifests()?
        .iter()
        .map(|manifest| manifest.taken_back_rules())
        .collect();
    if let Some(mount) = product.mount() {
        rules.push_str(&mount.taken_back_rules()?);
    }
    Ok(rules)
}

fn defined_with(product: &dyn Product, rules: &str) -> BTreeSet<(&'static str, String)> {
    use xlarge_platform::scan::{Token, surql_tokens};
    let word = |token: Option<&Token>, w: &str| matches!(token, Some(Token::Ident(found)) if found.eq_ignore_ascii_case(w));
    // Named for a table of the ledger's: without the ledger it defines nothing.
    let waits = xlarge_platform::books::wait_notices_rule();
    let mut texts = vec![identity::SCHEMA, &waits];
    texts.extend(product.schema_texts());
    texts.push(rules);
    let mut out = BTreeSet::new();
    for text in texts {
        let tokens = surql_tokens(text);
        for at in 0..tokens.len() {
            if !word(tokens.get(at), "DEFINE") {
                continue;
            }
            let mut name = at + 2;
            while ["OVERWRITE", "IF", "NOT", "EXISTS"]
                .iter()
                .any(|w| word(tokens.get(name), w))
            {
                name += 1;
            }
            if (word(tokens.get(at + 1), "TABLE"))
                && let Some(Token::Ident(table)) = tokens.get(name)
            {
                out.insert(("table", table.clone()));
            } else if (word(tokens.get(at + 1), "FIELD") || word(tokens.get(at + 1), "INDEX"))
                && let Some(Token::Ident(defined)) = tokens.get(name)
            {
                let on = if word(tokens.get(name + 2), "TABLE") {
                    name + 3
                } else {
                    name + 2
                };
                if let Some(Token::Ident(table)) = tokens.get(on) {
                    let kind = if word(tokens.get(at + 1), "FIELD") {
                        "field"
                    } else {
                        "index"
                    };
                    out.insert((kind, format!("{table}.{defined}")));
                }
            } else if word(tokens.get(at + 1), "EVENT")
                && let Some(Token::Ident(event)) = tokens.get(name)
            {
                let on = if word(tokens.get(name + 2), "TABLE") {
                    name + 3
                } else {
                    name + 2
                };
                if let Some(Token::Ident(table)) = tokens.get(on) {
                    out.insert(("event", format!("{table}.{event}")));
                }
            } else if word(tokens.get(at + 1), "FUNCTION") && word(tokens.get(name), "fn") {
                let mut parts = Vec::new();
                let mut cursor = name + 1;
                while matches!(tokens.get(cursor), Some(Token::Punct(p)) if p == "::") {
                    if let Some(Token::Ident(part)) = tokens.get(cursor + 1) {
                        parts.push(part.clone());
                    }
                    cursor += 2;
                }
                out.insert(("function", parts.join("::")));
            } else if word(tokens.get(at + 1), "PARAM")
                && let Some(Token::Param(param)) = tokens.get(name)
            {
                out.insert(("param", param.clone()));
            }
        }
    }
    out
}

/// When the removal runs, which decides how much it may take.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    /// Every boot: events, functions and parameters this build is answerable
    /// for and no longer defines.
    Boot,
    /// After a restore: the same, and every field and index on this build's
    /// tables that the build does not define — a takeout is where hostile
    /// definitions arrive.
    Restore,
}

/// A name read back out of the database that may go into a statement: ASCII
/// letters, digits and underscore, and `::` in a function's.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.split("::").all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

fn not_ours() -> AppError {
    AppError::new("tenant.export_not_safe").with(
        "because",
        "it defines something under a name this build could not have written",
    )
}

fn keys_of(value: &serde_json::Value) -> Vec<String> {
    value
        .as_object()
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default()
}

async fn described(handle: &Handle, what: String) -> Result<serde_json::Value> {
    let info: Option<serde_json::Value> = handle
        .conn()
        .query(what)
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(info.unwrap_or_default())
}

async fn run_removals(handle: &Handle, removals: &[String]) -> Result<()> {
    if removals.is_empty() {
        return Ok(());
    }
    handle
        .conn()
        .query(removals.join("\n"))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Every event, function and parameter in the workspace, whatever it is
/// called, and the version table — the first step of a restore, before
/// anything writes.
async fn strip_the_code_a_takeout_carried(handle: &Handle) -> Result<Vec<(String, Option<u32>)>> {
    let info = described(handle, "INFO FOR DB".into()).await?;
    // Keep module names even when the version is missing or malformed.
    // Only one-time migrations consult the number, bounded by their own build.
    let mut carried = Vec::new();
    if keys_of(&info["tables"])
        .iter()
        .any(|table| table == schema::VERSION_TABLE)
    {
        let rows: Vec<serde_json::Value> = handle
            .conn()
            .query(format!(
                "SELECT module, IF type::is_int(version) THEN version ELSE NONE END AS version FROM {}",
                schema::VERSION_TABLE
            ))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        for row in rows {
            let module = row["module"]
                .as_str()
                .filter(|name| plain(name))
                .ok_or_else(not_ours)?;
            let version = row["version"].as_u64().and_then(|v| u32::try_from(v).ok());
            carried.push((module.to_owned(), version));
        }
    }
    let mut removals = vec![format!("REMOVE TABLE IF EXISTS {};", schema::VERSION_TABLE)];
    for function in keys_of(&info["functions"]) {
        let name = function
            .strip_prefix("fn::")
            .unwrap_or(&function)
            .to_string();
        if !plain(&name) {
            return Err(not_ours());
        }
        removals.push(format!("REMOVE FUNCTION fn::{name};"));
    }
    for param in keys_of(&info["params"]) {
        let name = param.trim_start_matches('$').to_string();
        if !plain(&name) {
            return Err(not_ours());
        }
        removals.push(format!("REMOVE PARAM ${name};"));
    }
    for table in keys_of(&info["tables"]) {
        if !plain(&table) {
            return Err(not_ours());
        }
        if table == schema::VERSION_TABLE {
            continue;
        }
        let about = described(handle, format!("INFO FOR TABLE {table}")).await?;
        for event in keys_of(&about["events"]) {
            if !plain(&event) {
                return Err(not_ours());
            }
            removals.push(format!("REMOVE EVENT {event} ON TABLE {table};"));
        }
    }
    run_removals(handle, &removals).await?;
    Ok(carried)
}

/// Table names defined by one schema file.
pub(crate) fn tables_in(text: &str) -> Vec<String> {
    use xlarge_platform::scan::{Token, surql_tokens};
    let word = |token: Option<&Token>, w: &str| matches!(token, Some(Token::Ident(found)) if found.eq_ignore_ascii_case(w));
    let tokens = surql_tokens(text);
    let mut out = Vec::new();
    for at in 0..tokens.len() {
        if !word(tokens.get(at), "DEFINE") || !word(tokens.get(at + 1), "TABLE") {
            continue;
        }
        let mut name = at + 2;
        while ["OVERWRITE", "IF", "NOT", "EXISTS"]
            .iter()
            .any(|w| word(tokens.get(name), w))
        {
            name += 1;
        }
        if let Some(Token::Ident(table)) = tokens.get(name) {
            out.push(table.clone());
        }
    }
    out
}

/// Modules (and `"identity"` for the platform) whose stored schema version in
/// this workspace is higher than this build's, mapped to `(stored, build)`.
async fn newer_than_this_build(
    handle: &Handle,
    info: &serde_json::Value,
    build_versions: &BTreeMap<String, u32>,
) -> Result<BTreeMap<String, (u64, u32)>> {
    if !keys_of(&info["tables"])
        .iter()
        .any(|table| table == schema::VERSION_TABLE)
    {
        return Ok(BTreeMap::new());
    }
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(format!(
            "SELECT module, version, definitions_version FROM {}",
            schema::VERSION_TABLE
        ))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let mut newer = BTreeMap::new();
    for row in rows {
        let Some(module) = row["module"].as_str() else {
            continue;
        };
        let Some(stored) = row["version"]
            .as_u64()
            .max(row["definitions_version"].as_u64())
        else {
            continue;
        };
        if let Some(&build) = build_versions.get(module)
            && stored > u64::from(build)
        {
            newer.insert(module.to_string(), (stored, build));
        }
    }
    Ok(newer)
}

/// Remove what the workspace carries and this build does not define.
///
/// Only on this build's own tables: a table the build does not define belongs
/// to another edition or to history, and its rows and rules are not this
/// build's to judge. At boot, only events named for their table or for a
/// module this build carries — an event another edition added to one of this
/// build's tables is named for a module this build has never heard of, and is
/// left for that build. Also at boot, anything belonging to a module (or to
/// the platform, `"identity"`) whose stored schema version is newer than this
/// build's is left alone, so rolling back to an older server never drops a
/// newer guard. After a restore, every stranger goes: the strip before it
/// removed `_schema_version` and every event, function and parameter, and a
/// field or index the build does not define is what a takeout adds.
///
/// Names come out of the database and go into a `REMOVE` statement, so each is
/// checked by `plain` first, and a workspace carrying anything else is refused
/// whole. A field whose name has a path in it — `a.b`, `a[*]` — is one the
/// database makes for itself under a typed array, and is left alone.
pub async fn remove_what_this_build_does_not_define(
    product: &dyn Product,
    handle: &Handle,
    moment: Moment,
) -> Result<usize> {
    let defined = defined_with(product, &taken_back_rules(product)?);
    let manifests = product.manifests()?;
    let keys: Vec<String> = manifests.iter().map(|m| m.key.clone()).collect();
    let info = described(handle, "INFO FOR DB".into()).await?;
    let mut table_owner = BTreeMap::<String, String>::new();
    let mut newer = BTreeMap::<String, (u64, u32)>::new();
    if moment == Moment::Boot {
        let mut build_versions = BTreeMap::new();
        build_versions.insert("identity".to_string(), identity::SCHEMA_VERSION);
        for manifest in &manifests {
            build_versions.insert(manifest.key.clone(), manifest.schema_version);
        }
        let schemas = product.module_schemas()?;
        for (key, version, _) in &schemas {
            build_versions.insert(key.clone(), *version);
        }
        newer = newer_than_this_build(handle, &info, &build_versions).await?;
        // Only a rollback needs a second scan to find each table's owner.
        if !newer.is_empty() {
            for table in tables_in(identity::SCHEMA) {
                table_owner.insert(table, "identity".to_string());
            }
            for (key, _, text) in schemas {
                for table in tables_in(text) {
                    table_owner.insert(table, key.clone());
                }
            }
        }
        for (module, (stored, build)) in &newer {
            tracing::warn!(
                module = %module,
                stored,
                build,
                database = handle.database(),
                "stored schema version is newer than this build; leaving its definitions alone"
            );
        }
    }
    let platform_is_newer = newer.contains_key("identity");
    let any_module_is_newer = newer.keys().any(|k| k != "identity");
    let mut removals = Vec::new();
    for function in keys_of(&info["functions"]) {
        let name = function
            .strip_prefix("fn::")
            .unwrap_or(&function)
            .to_string();
        if !plain(&name) {
            return Err(not_ours());
        }
        if moment == Moment::Boot
            && (platform_is_newer
                || newer.keys().any(|key| {
                    name.starts_with(&format!("{key}_")) || name.starts_with(&format!("{key}::"))
                }))
        {
            continue;
        }
        if !defined.contains(&("function", name.clone())) {
            removals.push(format!("REMOVE FUNCTION fn::{name};"));
        }
    }
    for param in keys_of(&info["params"]) {
        let name = param.trim_start_matches('$').to_string();
        if !plain(&name) {
            return Err(not_ours());
        }
        if moment == Moment::Boot
            && (platform_is_newer || newer.keys().any(|key| name.starts_with(&format!("{key}_"))))
        {
            continue;
        }
        if !defined.contains(&("param", name.clone())) {
            removals.push(format!("REMOVE PARAM ${name};"));
        }
    }
    for table in keys_of(&info["tables"]) {
        if !plain(&table) {
            return Err(not_ours());
        }
        if !defined.contains(&("table", table.clone())) {
            continue;
        }
        if moment == Moment::Boot {
            let owned_by_newer = match table_owner.get(&table) {
                Some(owner) => newer.contains_key(owner),
                // A product that does not implement `module_schemas` still
                // names its modules in `manifests()`. When any module is
                // newer, leave unattributed module tables alone so a newer
                // guard on a table whose name does not carry the module key
                // is never dropped.
                None => any_module_is_newer,
            };
            if owned_by_newer {
                continue;
            }
        }
        let about = described(handle, format!("INFO FOR TABLE {table}")).await?;
        for event in keys_of(&about["events"]) {
            if !plain(&event) {
                return Err(not_ours());
            }
            if moment == Moment::Boot
                && newer
                    .keys()
                    .any(|key| event.starts_with(&format!("{key}_")))
            {
                continue;
            }
            let answerable = moment == Moment::Restore
                || event.starts_with(&table)
                || keys.iter().any(|key| event.starts_with(&format!("{key}_")));
            if answerable && !defined.contains(&("event", format!("{table}.{event}"))) {
                removals.push(format!("REMOVE EVENT {event} ON TABLE {table};"));
            }
        }
        if moment == Moment::Restore {
            for (kind, found) in [
                ("field", keys_of(&about["fields"])),
                ("index", keys_of(&about["indexes"])),
            ] {
                for name in found {
                    if name.contains('.') || name.contains('[') {
                        continue;
                    }
                    if !plain(&name) {
                        return Err(not_ours());
                    }
                    if !defined.contains(&(kind, format!("{table}.{name}"))) {
                        let what = if kind == "field" { "FIELD" } else { "INDEX" };
                        removals.push(format!("REMOVE {what} {name} ON TABLE {table};"));
                    }
                }
            }
        }
    }
    let removed = removals.len();
    if removed > 0 {
        tracing::warn!(
            removed,
            "a workspace carried definitions this build does not have; removed"
        );
    }
    run_removals(handle, &removals).await?;
    Ok(removed)
}

/// What the operator needs to know about the destination's module choices.
#[derive(Debug, Default)]
pub struct GrantReport {
    /// Includes expired grants and modules blocked by a missing dependency.
    pub not_granted: Vec<String>,
    /// Modules enabled here only because another one needs them: switched off
    /// at the source, or not in its list.
    pub required: Vec<String>,
    pub expired: Vec<String>,
    /// Each blocked module and a direct dependency that prevented its grant.
    pub blocked_by: BTreeMap<String, String>,
}

impl GrantReport {
    pub fn is_empty(&self) -> bool {
        self.not_granted.is_empty() && self.required.is_empty() && self.expired.is_empty()
    }
}

/// Put a workspace back from its takeout, ready to use.
///
/// The takeout carries the original grants. The destination product
/// decides which modules can run here and reports changes to the operator.
/// Bring the tables up to date even if the takeout is from an older build.
///
/// The takeout is opened as often as the restore needs rather than read whole,
/// so a large one is never held (spec 012).
pub async fn restore_from<R, F>(
    product: &dyn Product,
    db: &Db,
    store: &Store,
    key: &str,
    name: &str,
    open: F,
    from: &str,
) -> Result<(Tenant, GrantReport)>
where
    R: std::io::BufRead,
    F: Fn() -> std::io::Result<R>,
{
    let to = tenant::Landing {
        key,
        name,
        over_deleted: false,
    };
    restore_onto(product, db, store, to, open, from).await
}

/// `restore_from`, onto the key of a workspace deleted for this restore
/// (`Landing::over_deleted`). Everybody signs in again: the takeout carries the
/// sessions that were open when it was taken, and one ended since must not open
/// again.
pub async fn restore_onto<R, F>(
    product: &dyn Product,
    db: &Db,
    store: &Store,
    to: tenant::Landing<'_>,
    open: F,
    from: &str,
) -> Result<(Tenant, GrantReport)>
where
    R: std::io::BufRead,
    F: Fn() -> std::io::Result<R>,
{
    // Which workspace this was taken from, and when: the erasures made there
    // since are put back below (spec 030).
    let origin = tenant::origin(open().map_err(|_| AppError::new("tenant.export_not_readable"))?)?;
    // Created suspended: nobody signs in to it until every step below is done.
    let record = tenant::import_onto(db, store, to, open).await?;
    // A restore rewrites what the workspace is made of — events, functions,
    // fields, indexes — which is the server's to define, not a workspace's.
    let handle = db.tenant_as_server(&record.id()?).await?;
    let finished = async {
        // First, before anything writes: every event, function and parameter
        // the takeout carried goes — the build's own names included, because a
        // takeout can carry the build's guard rewritten to `WHEN false` — and
        // the version table with them. An event the takeout put on
        // `_schema_version` would otherwise fire on every write the next step
        // makes, and a `VALUE` clause on its `version` could have frozen this
        // workspace's schema for good.
        let carried = strip_the_code_a_takeout_carried(&handle).await?;
        schema::carried_versions(&handle, carried).await?;
        apply_and_reconcile(product, &handle, Moment::Restore).await?;
        // The rows came back unchecked; an account this build refuses keeps
        // the workspace suspended.
        identity::check_restored_users(&handle).await?;
        // Every erasure made in the workspace this was taken from after it
        // was taken, put back while nobody can sign in (spec 030): a takeout
        // is not a way to bring back somebody who asked to be forgotten.
        erasure::reapply(
            db,
            &handle,
            store,
            product.personal()?,
            &origin.tenant,
            origin.taken_at,
        )
        .await?;
        // An app sealed under another server's key is one nobody can open
        // here: taken away, so its account sets one up at its next sign-in,
        // as spec 031 promised and nothing did until spec 080.
        if let Some(key) = product.sealing_key() {
            second_step::after_restore(&handle, key).await?;
        }
        if to.over_deleted {
            identity::end_every_session(&handle).await?;
        }
        let report = product
            .grant_restored(db, &handle, &record.key, &origin)
            .await?;
        noted(
            &handle,
            &record.key,
            "tenant.import",
            serde_json::json!({ "from": from }),
        )
        .await?;
        Result::Ok(report)
    };
    match finished.await {
        Ok(report) => {
            let record = tenant::set_state(db, &record.key, tenant::State::Active).await?;
            Ok((record, report))
        }
        Err(err) => {
            // Left suspended, so the half-restored workspace refuses every
            // door; an operator removes it or runs the restore again.
            tracing::error!(tenant = %record.key, code = %err.code, "the restore stopped; the workspace stays suspended");
            Err(err)
        }
    }
}

/// What the restore did, written to the restored workspace's chain: not an
/// action of anybody's, and named for the machine.
async fn noted(
    handle: &Handle,
    tenant: &str,
    action: &str,
    input: serde_json::Value,
) -> Result<()> {
    audit::write(
        handle,
        audit::Record {
            // Not about one record of a module's (spec 008).
            subject: None,
            tenant,
            action,
            principal: &identity::Principal::system(),
            input: Some(input),
            before: None,
            after: None,
        },
    )
    .await
    .map(|_| ())
}
