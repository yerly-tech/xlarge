//! Bringing a workspace's database up to date, and turning one module on.

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The part of `modules_in_this_build!` that migrates and enables.
macro_rules! bring_up_in_this_build {
    ($($module:ident),* $(,)?) => {
        /// Bring one tenant's database up to date for every module this
        /// workspace has been given (spec 154). A module's tables wait until
        /// it is turned on; one database per workspace stays.
        pub async fn migrate_all(handle: &Handle) -> Result<usize> {
            // A module this build carries under a new key: what the workspace
            // kept under its earlier key moves first. `modules_on` reads the
            // marks under the key now, and would not find the module on.
            move_renamed(handle).await?;
            let (on, granted) = modules_on(handle).await?;
            let mut applied = 0;
            // Each module's work is boxed where it is awaited. The macro
            // below writes one call per module into this function; unboxed, a
            // debug build's poll frame held every call's temporaries at once
            // and grew past a 2 MiB thread's stack, which is what aborted the
            // restore check's walk (a debug server's worker too). The futures
            // are small; boxing keeps them off this frame. Measured:
            // `migrate_all`'s state fell from 4,584 to 2,168 bytes.
            $(
                if on.contains($module::manifest()?.key.as_str())
                    && Box::pin($module::migrate(handle)).await?
                {
                    applied += 1;
                }
            )*
            // Then what each module adds to the others' tables, in a second
            // pass. Order is the whole reason there are two: an addition has to
            // land after the owner's `DEFINE TABLE OVERWRITE`, and in one pass
            // a module earlier in the list would be adding to a table that does
            // not exist yet.
            $(
                if on.contains($module::manifest()?.key.as_str())
                    && Box::pin($module::extend(handle)).await?
                {
                    applied += 1;
                }
            )*
            for extra in crate::extras::all() {
                let key = extra.manifest()?.key;
                if on.contains(key.as_str()) {
                    if Box::pin(extra.migrate(handle)).await? {
                        applied += 1;
                    }
                    if Box::pin(extra.extend(handle)).await? {
                        applied += 1;
                    }
                }
            }
            // The vectors behind `.similar` (spec 148, part E): a platform
            // table, so it is made by the server and not by a person's own
            // database user.
            xlarge_platform::similar::migrate(handle).await?;
            // Who decides an erasure, unless the workspace has said, and the
            // monthly job that asks for what is past its time (spec 030).
            xlarge_platform::erasure::prepare(handle).await?;
            // Then, for every module this workspace has been given, what that
            // module declares and does not own: the work it runs by itself,
            // which is how a job gets corrected. A job is a declaration, like a
            // schema, and this is the pass that re-applies it — without it a
            // module's scheduled work was frozen at the first grant, because
            // the only thing that ever asked a module for it was `enable`.
            //
            // `seed` is what is asked, because it is the entry every module
            // has. It sows nothing a second time — `seed::once` is a no-op once
            // the workspace has the note — so what runs here is exactly what a
            // module put outside it, and that is the declaration.
            //
            // Not counted in `applied`, which is the number of schemas an
            // operator is told about.
            $(
                if granted.contains($module::manifest()?.key.as_str()) {
                    Box::pin($module::seed(handle)).await?;
                }
            )*
            for extra in crate::extras::all() {
                if granted.contains(extra.manifest()?.key.as_str()) {
                    Box::pin(extra.seed(handle)).await?;
                }
            }
            Ok(applied)
        }

        /// Make one module usable on one workspace: its tables, its starting
        /// data once ever, and the work it runs by itself.
        ///
        /// Granting used to write a row in the platform database and touch the
        /// workspace's not at all, so a module enabled on a workspace that
        /// predated it had its actions unlocked and nothing to act on. Spec
        /// 154: the tables are defined here, when the workspace turns the
        /// module on, rather than at boot for every module in the build.
        ///
        /// Returns whether this build carries the module at all, so a grant for
        /// a name nobody compiled in can say so rather than succeeding quietly.
        pub async fn enable(handle: &Handle, key: &str) -> Result<bool> {
            let handle = handle.clone();
            let key = key.to_string();
            Box::pin(async move {
                // The work of each module is boxed where it is awaited, and
                // the whole branch of a matching module is boxed too. The
                // macro writes one branch per module into this block; in a
                // debug build the poll frame held every branch temporaries
                // at once and a walk that switched a module overflowed a
                // 2 MiB test thread stack. Measured with size_of_val: the
                // block state fell from 4,648 to 1,312 bytes once each call
                // was boxed.
                $(
                    if $module::manifest()?.key == key {
                        let handle = handle.clone();
                        let key = key.clone();
                        return Box::pin(async move {
                            Box::pin($module::migrate(&handle)).await?;
                            Box::pin($module::extend(&handle)).await?;
                            // `seed` brings both halves: the rows, once ever, and the
                            // work the module runs by itself, which is a declaration
                            // and is applied again here and at every boot.
                            Box::pin($module::seed(&handle)).await?;
                            // Accounting, tax and invoice skip their Turkish seeds
                            // once a country is chosen. Granting one after the
                            // country seed has run would otherwise wait for the
                            // next country seed (spec 186). The call lives in
                            // `admin`, so this file still names each module once.
                            crate::admin::load_country_package_after_grant(&handle, &key).await?;
                            remember_granted(&handle, &key).await?;
                            Ok(true)
                        })
                        .await;
                    }
                )*
                for extra in crate::extras::all() {
                    if extra.manifest()?.key == key {
                        let handle = handle.clone();
                        let key = key.clone();
                        return Box::pin(async move {
                            Box::pin(extra.migrate(&handle)).await?;
                            Box::pin(extra.extend(&handle)).await?;
                            Box::pin(extra.seed(&handle)).await?;
                            remember_granted(&handle, &key).await?;
                            Ok(true)
                        })
                        .await;
                    }
                }
                Ok(false)
            })
            .await
        }

        /// A module its owner switched on from a screen (spec 081): its
        /// tables, its starting rows once ever, and the work it runs by itself.
        /// The handle is the server's (`tenant_as_server`): a schema file may
        /// carry a `DEFINE SEQUENCE`, which a workspace's own EDITOR is
        /// refused (ADR 0023).
        pub async fn switched_on(handle: &Handle, key: &str) -> Result<bool> {
            enable(handle, key).await
        }
    };
}
pub(super) use bring_up_in_this_build;

// ─────────────────── the work a module runs by itself ────────────────
//
// A module's scheduled work is a declaration, like its schema, and the two
// functions below are what let `migrate_all` re-apply it without handing a
// workspace something it was never given.
//
// This is not a tenth extension point (ADR 0024). Nothing is added to
// `module.toml`, no new per-module function is dispatched, and the primitive is
// the same `jobs::ensure` a module already called. What changed is *where* a
// module calls it: outside `seed::once` rather than inside it, so that the one
// entry every module already has re-applies it.

/// Every job this workspace runs, by key.
///
/// Read once per pass rather than per module: it is one question, and the
/// answer is the same for all of them.
async fn jobs_in_this_workspace(handle: &Handle) -> Result<Vec<String>> {
    Ok(xlarge_platform::jobs::list(handle)
        .await?
        .into_iter()
        .map(|job| job.key)
        .collect())
}

/// Module names in one bookkeeping table. A table that has never been defined
/// is an empty list: a new workspace has neither mark yet. Any other failure
/// is returned, so a boot does not skip schemas that are on.
async fn modules_named(handle: &Handle, table: &str) -> Result<Vec<String>> {
    // Two literals. A variable here is a query body the tenant scan cannot see
    // was written in this function, and `.take::<T>` hides the look from the
    // source scan, which only recognises `.take(`.
    let response = if table == "_seeded" {
        handle.conn().query("SELECT module FROM _seeded").await
    } else {
        handle
            .conn()
            .query("SELECT module FROM _schema_version")
            .await
    };
    let mut response = match response {
        Ok(response) => response,
        Err(err) if missing_table(&err, table) => return Ok(Vec::new()),
        Err(err) => return Err(AppError::from(err)),
    };
    let rows: Vec<serde_json::Value> = match response.take(0) {
        Ok(rows) => rows,
        Err(err) if missing_table(&err, table) => return Ok(Vec::new()),
        Err(err) => return Err(AppError::from(err)),
    };
    Ok(rows
        .into_iter()
        .filter_map(|row| row["module"].as_str().map(str::to_string))
        .collect())
}

fn missing_table(err: &impl std::fmt::Display, table: &str) -> bool {
    let gone = format!("The table '{table}' does not exist");
    err.to_string().contains(&gone)
}

/// Modules this workspace already carries, as its own database records them
/// (spec 154).
///
/// The first set is tables that are already defined (a schema version, a seed
/// note, or a job). The second is modules the grant left a mark for, which is
/// what a boot may re-declare jobs for — a schema row without a mark is a
/// leftover from an older build that applied every module, entitled or not.
pub(super) async fn modules_on(
    handle: &Handle,
) -> Result<(
    std::collections::BTreeSet<String>,
    std::collections::BTreeSet<String>,
)> {
    let mut granted = std::collections::BTreeSet::new();
    if let Ok(running) = jobs_in_this_workspace(handle).await {
        for job in running {
            if let Some((key, _)) = job.split_once('.') {
                granted.insert(key.to_string());
            }
        }
    }
    for module in modules_named(handle, "_seeded").await? {
        granted.insert(module);
    }
    let mut on = granted.clone();
    for module in modules_named(handle, "_schema_version").await? {
        on.insert(module.trim_end_matches("__extends").to_string());
    }
    Ok((on, granted))
}

/// What a module this build carries under a new key kept under its earlier
/// one in a workspace's database: its tables, people's grants, jobs and marks.
/// Before `modules_on`, and outside every schema apply (each move takes the
/// handle's turn, which an apply holds too).
pub(super) async fn move_renamed(handle: &Handle) -> Result<()> {
    xlarge_module_erp_import::move_earlier_key(handle).await?;
    Ok(())
}

/// The key a module has now, for a key an earlier build gave it. What was
/// written under the earlier key and is never rewritten (the audit chain)
/// still counts for the module it was written by. Any other key is itself.
pub(crate) fn key_now(key: &str) -> Result<String> {
    if key == xlarge_module_erp_import::EARLIER_KEY {
        return Ok(xlarge_module_erp_import::manifest()?.key);
    }
    Ok(key.to_string())
}

/// The platform's half, for one workspace: its grant, its app days, what it
/// pays for, and the server's free list. `migrate_all` holds only the
/// workspace's handle, so a boot runs this where it first reads the
/// workspace's grants (`workspace::arrivals`), before reading them.
pub(crate) async fn move_renamed_grants(db: &xlarge_platform::db::Db, tenant: &str) -> Result<()> {
    let platform = db.platform().await?;
    xlarge_module_erp_import::move_earlier_grants(&platform, tenant).await
}

/// The modules `enable` has finished here, by the mark it leaves last.
pub(crate) async fn brought_up(handle: &Handle) -> Result<Vec<String>> {
    modules_named(handle, "_seeded").await
}

/// Leave the mark `modules_on` reads, even when the module sows nothing
/// and runs no job: a boot then still finds it on, and defines its tables.
pub(super) async fn remember_granted(handle: &Handle, key: &str) -> Result<()> {
    if xlarge_platform::seed::already(handle, key).await? {
        return Ok(());
    }
    xlarge_platform::seed::once(handle, key, || async { Ok(0) }).await?;
    Ok(())
}
