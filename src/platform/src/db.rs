//! The database seam: one SurrealDB database per tenant, plus one for the
//! platform itself (ADR 0007, decision board).
//!
//! Isolation is structural. A handle is opened against exactly one tenant's
//! database, so a query cannot name another tenant's rows: there is no filter
//! to forget on one endpoint. That is the difference from the previous system,
//! where isolation was a predicate repeated 243 times and wrong in 26 of them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use surrealdb::Surreal;
use surrealdb::engine::any::Any;
use tokio::sync::Mutex;

use crate::error::{AppError, Result};

mod conn;
mod connect;
mod databases;
mod guarded;
mod handle;
mod line;
mod pool;
mod sign_in;
#[cfg(test)]
mod tests;

pub use conn::Conn;
pub(crate) use guarded::first_real_error;
use guarded::use_database;
pub use guarded::{Committed, Guarded, READ_DEADLINE, TEST_BUDGET, read_timeout_clause, spent};
pub(crate) use guarded::{
    SCHEMA_RETRY_FOR, again_on_conflict, again_on_conflict_for, define_again_on_conflict,
    pause_before, worth_another_try,
};
#[cfg(feature = "test-support")]
pub use guarded::{conflict_once, lost_after, reply_lost, stopped_after};
use guarded::{refuse_early_return, refuse_own_transaction};
pub(crate) use line::writing;
pub use line::{goes_on, of_this_request};
use sign_in::{SigningIn, http_twin, open};

/// A tenant's identity. Also the suffix of its database name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct TenantId(String);

impl TenantId {
    /// Tenant ids reach us from URLs and tokens, so the shape is checked here
    /// rather than trusted: a database name is not a place for surprises.
    pub fn parse(raw: impl Into<String>) -> Result<Self> {
        let raw = raw.into();
        let ok = !raw.is_empty()
            && raw.len() <= 40
            && raw
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if ok {
            Ok(Self(raw))
        } else {
            Err(AppError::new("tenant.invalid_id")
                .with("id", raw)
                .on_field("tenant"))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The database that holds this tenant's data.
    pub fn database(&self) -> String {
        format!("t_{}", self.0)
    }
}

/// The name of the database that holds what belongs to no tenant: the tenant
/// registry, entitlements, support.
pub const PLATFORM_DB: &str = "platform";

/// How long a workspace with no request sits before its connections are let
/// go. A follow, a bell or a turn holds them (`Busy`). `XLARGE_WORKSPACE_IDLE_SECS`
/// overrides it; anything under a second is read as one.
pub fn workspace_idle_after() -> Duration {
    let secs = std::env::var("XLARGE_WORKSPACE_IDLE_SECS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .unwrap_or(15 * 60)
        .max(1);
    Duration::from_secs(secs)
}

/// Who is opening a connection now, and when the last try of those waiting
/// for it failed and how: one frozen server is waited for once, not once each.
type Opening = HashMap<(String, As), std::sync::Weak<Mutex<Option<(Instant, AppError)>>>>;

/// Which workspaces this process has opened, and which still have a follow,
/// a bell or a turn. The pool is the connection; this is the clock and the
/// count, so an in-memory database is never dropped from here.
struct Live {
    opening: std::sync::Mutex<Opening>,
    last_used: std::sync::Mutex<HashMap<String, Instant>>,
    listeners: std::sync::Mutex<HashMap<String, usize>>,
    /// How much of a workspace's list-row allowance is being read now (spec
    /// 176). A workspace's sixteen requests are one bound; this is the other,
    /// so sixteen maximum pages cannot put three thousand rows in the process
    /// at once.
    list_rows: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Semaphore>>>,
}

fn fresh_live() -> Arc<Live> {
    Arc::new(Live {
        opening: std::sync::Mutex::new(HashMap::new()),
        last_used: std::sync::Mutex::new(HashMap::new()),
        listeners: std::sync::Mutex::new(HashMap::new()),
        list_rows: std::sync::Mutex::new(HashMap::new()),
    })
}

fn live_lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A request opened this workspace, or a follow, a bell or a turn just ended.
fn note_used(live: &Live, database: &str) {
    if !database.starts_with("t_") {
        return;
    }
    live_lock(&live.last_used).insert(database.to_string(), Instant::now());
}

/// Held for as long as a workspace has a follow, a bell or a turn. The quiet
/// period starts when this drops.
pub struct Busy {
    live: Arc<Live>,
    database: String,
}

impl Drop for Busy {
    fn drop(&mut self) {
        if !self.database.starts_with("t_") {
            return;
        }
        let mut listeners = live_lock(&self.live.listeners);
        if let Some(count) = listeners.get_mut(&self.database) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                listeners.remove(&self.database);
            }
        }
        drop(listeners);
        note_used(&self.live, &self.database);
    }
}

fn hold(live: &Arc<Live>, database: &str) -> Busy {
    if database.starts_with("t_") {
        *live_lock(&live.listeners)
            .entry(database.to_string())
            .or_insert(0) += 1;
    }
    Busy {
        live: Arc::clone(live),
        database: database.to_string(),
    }
}

/// Workspaces whose last request is older than `quiet_for` and that have no
/// follow, bell or turn. Names come back sorted so a test can pin them.
pub(crate) fn quiet_databases(
    last_used: &HashMap<String, Instant>,
    listeners: &HashMap<String, usize>,
    now: Instant,
    quiet_for: Duration,
) -> Vec<String> {
    let mut names: Vec<String> = last_used
        .iter()
        .filter(|(name, at)| {
            name.starts_with("t_")
                && listeners.get(*name).copied().unwrap_or(0) == 0
                && now.saturating_duration_since(**at) >= quiet_for
        })
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}
/// Ask the system allocator to return pages it is no longer using. macOS
/// keeps them until something asks; glibc returns them from `malloc_trim`;
/// the MSVC heap returns them from `_heapmin`. musl has no such call, so
/// that build returns 0. The bytes that matter there are the ones never
/// allocated (spec 154). None of these calls report a byte count except
/// macOS, so the others return 0 after asking.
// unsafe_code: returning free pages to the system is a C call into the allocator.
#[allow(unsafe_code)]
fn release_unused_pages() -> usize {
    // The host build, unless `just check-linux` is typechecking the glibc path
    // in its place. That path is `target_env = "gnu"`, which neither the development machine
    // nor the musl image compiles.
    #[cfg(all(target_os = "macos", not(xlarge_check_linux_gnu)))]
    // SAFETY: a null zone is the process's default malloc zone. A goal of 0
    // asks it to return every free page it can, and the call returns how many
    // bytes it released.
    unsafe {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        malloc_zone_pressure_relief(std::ptr::null_mut(), 0)
    }
    // A plain extern. `#[linkage = "extern_weak"]` is nightly (E0658), and the
    // server image is `x86_64-unknown-linux-musl` on stable. `just check-linux`
    // compiles this block on the host, where nothing is linked, so a nightly
    // attribute here fails before an image is built.
    #[cfg(any(all(target_os = "linux", target_env = "gnu"), xlarge_check_linux_gnu))]
    // SAFETY: this block is compiled only for glibc (and for `just check-linux`,
    // which does not link). `malloc_trim` is that allocator. A pad of 0 asks
    // it to return every free page. The musl image does not compile this.
    unsafe {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        malloc_trim(0);
        0
    }
    // `_heapmin` is the MSVC heap's trim. Its return is only success or
    // failure, so this reports 0 the way `malloc_trim` does, after the call.
    #[cfg(all(target_os = "windows", not(xlarge_check_linux_gnu)))]
    // SAFETY: `_heapmin` is the process CRT heap. It takes no pointer. This
    // block is compiled only for Windows, where that symbol is the heap.
    unsafe {
        unsafe extern "C" {
            fn _heapmin() -> i32;
        }
        _heapmin();
        0
    }
    #[cfg(all(
        not(xlarge_check_linux_gnu),
        not(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", target_env = "gnu"),
        )),
    ))]
    {
        0
    }
}

/// Bytes the default allocator still calls in use, and bytes it still
/// reserves. Logged beside the relief call so a rehearsal can tell a live
/// leak from pages the allocator kept after free (spec 154). A rehearsal
/// reads the pair at after-idle next to RSS (spec 151).
#[must_use]
// unsafe_code: the allocator and Windows memory counters are C calls; std has neither.
#[allow(unsafe_code)]
pub fn allocator_held() -> (usize, usize) {
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        struct Stats {
            blocks_in_use: u32,
            size_in_use: usize,
            max_size_in_use: usize,
            size_allocated: usize,
        }
        unsafe extern "C" {
            fn malloc_default_zone() -> *mut std::ffi::c_void;
            fn malloc_zone_statistics(zone: *mut std::ffi::c_void, stats: *mut Stats);
        }
        // SAFETY: `malloc_default_zone` returns the process zone, and
        // `stats` is a live zeroed `Stats` of the layout that call writes.
        unsafe {
            let mut stats = Stats {
                blocks_in_use: 0,
                size_in_use: 0,
                max_size_in_use: 0,
                size_allocated: 0,
            };
            malloc_zone_statistics(malloc_default_zone(), &mut stats);
            (stats.size_in_use, stats.size_allocated)
        }
    }
    // Working set and its peak. The peak is the high-water mark Windows
    // keeps for the process, which is the pair a rehearsal can put next to RSS.
    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct Counters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            quota_peak_paged_pool_usage: usize,
            quota_paged_pool_usage: usize,
            quota_peak_non_paged_pool_usage: usize,
            quota_non_paged_pool_usage: usize,
            pagefile_usage: usize,
            peak_pagefile_usage: usize,
        }
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn K32GetProcessMemoryInfo(
                process: *mut std::ffi::c_void,
                counters: *mut Counters,
                cb: u32,
            ) -> i32;
        }
        // SAFETY: `GetCurrentProcess` is a pseudo-handle and is not closed.
        // `counters` is a live `Counters` whose `cb` is the size the call
        // writes. A zero return means the counters were not filled.
        unsafe {
            let mut counters = Counters {
                cb: std::mem::size_of::<Counters>() as u32,
                page_fault_count: 0,
                peak_working_set_size: 0,
                working_set_size: 0,
                quota_peak_paged_pool_usage: 0,
                quota_paged_pool_usage: 0,
                quota_peak_non_paged_pool_usage: 0,
                quota_non_paged_pool_usage: 0,
                pagefile_usage: 0,
                peak_pagefile_usage: 0,
            };
            let wrote = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb);
            if wrote == 0 {
                (0, 0)
            } else {
                (counters.working_set_size, counters.peak_working_set_size)
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        (0, 0)
    }
}
/// A connection factory. Cheap to clone; every clone shares the same pool.
///
/// One datastore per database. A connection carries the current database in
/// its own session, so sharing one between tenants would mean a handle
/// following whichever tenant was opened last: the isolation would be a
/// timing accident rather than a property. This cost one ignored test in phase
/// 0 and is the first thing phase 1 fixed. A server that signs in keeps up to
/// three sessions on that one datastore: itself, the workspace's request user,
/// and the alert reader (spec 177). In memory with nobody to sign in as, those
/// three are the one connection, because a second `connect` would be a second
/// datastore.
#[derive(Clone)]
pub struct Db {
    endpoint: String,
    namespace: String,
    credentials: Option<Credentials>,
    pool: Arc<Mutex<HashMap<(String, As), Pooled>>>,
    /// Which tenant databases have been opened, and which still have a
    /// follow, a bell or a turn (spec 154). Shared with every handle.
    live: Arc<Live>,
    /// Where every context opened on this database gets its time from. The
    /// machine's clock, except in a test or a rehearsal that says otherwise.
    clock: Arc<std::sync::RwLock<crate::clock::Clock>>,
    /// What the door's counts are keyed with (`door.rs`): never in the
    /// database, and the same for every server signed in with the same
    /// password.
    door_secret: Arc<[u8; 32]>,
}

/// The secret the door's counts are keyed with: worked out from the server's
/// own password and namespace, like a workspace's user's (`request_password`),
/// so that it is in no database, no takeout and no log, and two servers of one
/// installation count one caller as one. A database the server never signs
/// in to — every test's, in memory — gets one drawn for this process.
fn door_secret(credentials: Option<&Credentials>, namespace: &str) -> Arc<[u8; 32]> {
    use sha2::Digest;
    let mut secret = [0u8; 32];
    match credentials {
        Some(credentials) => {
            let mut hash = sha2::Sha256::new();
            hash.update(b"xlarge/door-count/v1\0");
            hash.update(credentials.password.as_bytes());
            hash.update(b"\0");
            hash.update(namespace.as_bytes());
            secret.copy_from_slice(&hash.finalize());
        }
        None => getrandom::fill(&mut secret).expect("the operating system has a random source"),
    }
    Arc::new(secret)
}

/// One open database: its connection, the turn its handles share, and when the
/// connection last answered.
type Pooled = (Arc<Surreal<Any>>, Arc<Mutex<()>>, Arc<line::Heard>);
/// Who the server is when it talks to the database.
///
/// A database started the way `deploy/` starts it refuses anybody who has not
/// signed in, which is how a database should be started. A server that never
/// signed in could only ever talk to one started with authentication turned
/// off, and the phase-end audit found exactly that: the documented install
/// could not reach its own database.
#[derive(Clone)]
pub struct Credentials {
    pub username: String,
    pub password: String,
    /// Where the user is defined. A namespace user is enough, and is the better
    /// choice: it can make and remove the workspaces' databases and can reach
    /// nothing outside the product's own namespace.
    pub level: Level,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Root,
    Namespace,
}

/// Who a handle talks to the database as.
///
/// **The server** is the user in `XLARGE_DB_USER`: it can make and remove the
/// workspaces' databases, define what is in them and take them out. Schema,
/// provisioning, takeouts and the command line are its work.
///
/// **A workspace** is a user defined inside that workspace's own database, and
/// is what a request runs as. The database then refuses the rest of the
/// namespace for it: signing in against another workspace's database fails,
/// and `USE DB` inside one query stack — which a namespace user is not stopped
/// from doing — reads nothing and writes nothing. Measured on surrealdb 3.2.4,
/// with `REMOVE DATABASE`, `INFO FOR NS` and `DEFINE USER` refused outright.
///
/// **The alert reader** is one record in that same database, signed in through
/// the `alert` access method. A rule's `SELECT` runs as it, so table
/// permissions are what a rule can see (spec 177). Writes and notifications
/// stay on the workspace handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum As {
    Server,
    Workspace,
    Alert,
}

/// The user every workspace's database is given, which a request signs in as.
pub const REQUEST_USER: &str = "request";

/// The access method a rule's read signs in through. One record, `alert_reader:reader`.
const ALERT_ACCESS: &str = "alert";
impl std::fmt::Debug for Credentials {
    // Never the password, not even in a debug print somebody adds while
    // chasing something else.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("username", &self.username)
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}
/// Which companies one request may see (spec 189).
///
/// The company boundary is kept by the application. A database parameter
/// would sit on the connection, and one connection answers many requests at
/// once, so the scope lives on the handle. A handle fresh from the pool is
/// open: it sees every company. The door narrows a person's handle to the
/// companies they belong to. Cloning a handle shares this scope; a new
/// handle does not.
#[derive(Debug, Clone)]
pub struct CompanyScope {
    /// When false, a company-tagged read is not filtered and a write may
    /// name any company. The machine, a stranger, a guest and a portal stay
    /// open. A person, an agent, a stream, a scheduled draw and an API key
    /// are narrowed.
    pub restricted: bool,
    /// Company ids this request belongs to, in the order `companies_of`
    /// returns them. Empty when the request is open, and empty when a person
    /// belongs to none.
    pub companies: Vec<String>,
    /// The company this request is working in, when it has one.
    pub current: Option<String>,
    /// None on a maintenance handle. A request carries the modules it may
    /// read, narrowed to the handler's own module during dispatch.
    pub(crate) approval_modules: Option<Arc<std::collections::BTreeSet<String>>>,
}

impl CompanyScope {
    /// Sees every company. What a handle starts as, before the door narrows it.
    pub fn open() -> Self {
        Self {
            restricted: false,
            companies: Vec::new(),
            current: None,
            approval_modules: None,
        }
    }
}

fn fresh_scope() -> Arc<std::sync::Mutex<CompanyScope>> {
    Arc::new(std::sync::Mutex::new(CompanyScope::open()))
}

fn fresh_company_session() -> Arc<std::sync::Mutex<Option<Arc<Surreal<Any>>>>> {
    Arc::new(std::sync::Mutex::new(None))
}
/// A handle that does not keep its connection open: what a table kept for the
/// whole process holds, so that only the pool decides when a connection
/// closes. Holding a [`Handle`] there kept every workspace's connection — on
/// `mem://`, its whole database — for as long as the process ran: each test of
/// the server crate left its database behind, and 502 of them in one process
/// did not fit in 8 GB (spec 209).
///
/// The person's record session and the request's companies are not kept: a
/// handle brought back from here is the machine's, on the editor connection.
#[derive(Clone)]
pub(crate) struct WeakHandle {
    conn: std::sync::Weak<Surreal<Any>>,
    namespace: String,
    database: String,
    turn: Arc<Mutex<()>>,
    door_secret: Arc<[u8; 32]>,
    clock: Arc<std::sync::RwLock<crate::clock::Clock>>,
    live: Arc<Live>,
}

impl WeakHandle {
    /// The handle again, while its connection is still open somewhere else.
    pub(crate) fn upgrade(&self) -> Option<Handle> {
        Some(Handle {
            conn: self.conn.upgrade()?.into(),
            namespace: self.namespace.clone(),
            database: self.database.clone(),
            turn: self.turn.clone(),
            door_secret: self.door_secret.clone(),
            clock: self.clock.clone(),
            live: self.live.clone(),
            companies: fresh_scope(),
            company_session: fresh_company_session(),
        })
    }

    /// Whether the connection is still open somewhere else.
    pub(crate) fn is_open(&self) -> bool {
        self.conn.strong_count() > 0
    }
}
/// A connection already pointed at one database. Nothing here can name another.
#[derive(Clone)]
pub struct Handle {
    /// Shared, never cloned. Cloning the driver's client opens a new session
    /// on the database server, and the driver sets that session up with
    /// messages it does not wait for: a query sent straight after can arrive
    /// before the session has a namespace. Two servers saving a hundred
    /// partners at once had eight saves refused with "Specify a namespace to
    /// use". A handle was cloned for every request, so every request paid for
    /// a session and ran that race.
    conn: Conn,
    namespace: String,
    database: String,
    /// Shared by every handle on the same database in this process.
    turn: Arc<Mutex<()>>,
    /// The `Db`'s, for the door's counts.
    door_secret: Arc<[u8; 32]>,
    /// The database's clock, shared with the `Db` this handle was opened
    /// from. `Db::set_clock` moves it. A `Db` rebuilt with `with_clock` is a
    /// different clock, and a handle opened before that keeps the old one.
    clock: Arc<std::sync::RwLock<crate::clock::Clock>>,
    /// The `Db`'s. A follow, a bell or a turn holds a [`Busy`] from it.
    live: Arc<Live>,
    /// This request's companies. Not the connection's: the pool keeps the
    /// connection and builds a new handle, with a new scope, for each use.
    companies: Arc<std::sync::Mutex<CompanyScope>>,
    /// The person's record session, when this request has attached one
    /// (spec 189). Absent until then, so a machine's handle and a handle
    /// just taken from the pool keep the editor connection.
    company_session: Arc<std::sync::Mutex<Option<Arc<Surreal<Any>>>>>,
}
/// The same definition, given a longer wait than a person's write: a schema
/// application is not a request somebody is holding open, and the other writer
/// may be a whole boot behind. It is still bounded, so a catalogue that stays
/// broken does not wait for ever.
pub(crate) async fn define_again_on_conflict_for(
    conn: &Surreal<Any>,
    text: &str,
    wait: Duration,
) -> Result<()> {
    again_on_conflict_for(wait, || async move {
        // The cause is what decides whether to try again.
        every_statement_ran(conn.query(text.to_string()).await.map_err(AppError::from)?)
    })
    .await
}

/// What `check` says, with the cause: in a transaction that failed, every
/// other statement answers with an error too, "was not executed", and `check`
/// takes the first.
pub(crate) fn every_statement_ran(mut response: surrealdb::IndexedResults) -> Result<()> {
    let errors = response.take_errors();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(first_real_error(errors))
    }
}

impl Guarded<'_> {
    pub async fn run(self) -> Result<Committed> {
        self.run_inner(None).await
    }

    /// Bind one clock reading for the whole transaction, refreshed on each retry.
    pub async fn run_with_now(self, key: &str) -> Result<Committed> {
        self.run_inner(Some(key)).await
    }

    async fn run_inner(self, now_key: Option<&str>) -> Result<Committed> {
        // Literals and comments blanked first, so the word COMMIT inside a
        // string is data rather than a statement.
        let code = crate::surql::code_only(&self.body);
        refuse_own_transaction(&code)?;
        refuse_early_return(&code)?;

        let body = self.body.trim().trim_end_matches(';');
        let statement = format!("BEGIN;\n{body};\nCOMMIT;");
        // An outbox row names `$script_depth`. The run that is writing binds
        // it here when the caller did not, so a books entry and an erasure
        // keep that run's depth instead of the column's default of zero. A
        // caller that already bound it keeps that value.
        let supplies_depth = self.body.contains("$script_depth")
            && !self.binds.iter().any(|(key, _)| key == "script_depth");
        let started = std::time::Instant::now();
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            let mut query = self.handle.conn().query(statement.clone());
            for (key, value) in &self.binds {
                query = query.bind((key.clone(), value.clone()));
            }
            if supplies_depth {
                query = query.bind((
                    "script_depth".to_string(),
                    serde_json::json!(i64::from(crate::event::script_depth())),
                ));
            }
            if let Some(key) = now_key {
                query = query.bind((key.to_owned(), serde_json::json!(self.handle.now())));
            }
            let execute = async {
                #[cfg(feature = "test-support")]
                guarded::inject_conflict(&self.body)?;
                query.await.map_err(AppError::from)
            };
            let checked = match execute.await {
                Err(err) => Err(err),
                Ok(mut results) => {
                    let statements = results.num_statements();
                    // Not `check()`. When a transaction fails, SurrealDB marks
                    // every one of its statements "The query was not executed due
                    // to a failed transaction" except the one that actually failed,
                    // and `check()` hands back the lowest-numbered error — which is
                    // almost always one of those placeholders. The caller then sees
                    // `db.unexpected` and a 500 instead of the code the body threw,
                    // and a write conflict is never recognised as one, so the retry
                    // below was dead code. Measured 50 times out of 50.
                    let errors = results.take_errors();
                    if errors.is_empty() {
                        Ok(Committed {
                            results,
                            statements,
                        })
                    } else {
                        Err(first_real_error(errors))
                    }
                }
            };
            match checked {
                Ok(committed) => {
                    #[cfg(feature = "test-support")]
                    guarded::interrupt(&self.body).await?;
                    return Ok(committed);
                }
                // The pause is between two transactions, each sent whole as
                // `BEGIN … COMMIT`: while this writer waits it holds nothing,
                // and the one that beat it has already committed.
                Err(err)
                    if err.code == "db.conflict"
                        && attempt < self.attempts
                        && worth_another_try(attempt, started) =>
                {
                    tracing::debug!(attempt, "two writers collided; running the body again");
                    tokio::time::sleep(pause_before(attempt)).await;
                }
                // A transaction whose answer never came may have committed.
                Err(err) => return Err(spent(err).of_a_write()),
            }
        }
    }
}
