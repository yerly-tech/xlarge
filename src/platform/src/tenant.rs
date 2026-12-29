//! The tenant registry: how a customer comes into existence, and how it leaves.
//!
//! The previous system had no code path that created a real tenant.
//! `OrgRepo::create_org` had zero callers outside tests, customers were made by
//! hand against the database, and a fresh organisation had no units, no tax
//! rates and no chart of accounts until somebody clicked three separate buttons
//! (the private legacy gaps notes, 2.6). Meanwhile the demo sandbox was 1,910 lines
//! of coherent seed data. The sandbox was better cared for than the customer.
//!
//! Here creating a tenant is one call, it is idempotent, and it ends with a
//! tenant that can be used.

use std::collections::{BTreeMap, BTreeSet};
#[cfg(test)]
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::{Db, Handle, TenantId};
use crate::error::{AppError, Result};

/// The schema of the platform database itself.
pub const SCHEMA: &str = include_str!("../schema/platform.surql");
/// Raised with every change to `platform.surql` (checked by `tests/schema_versions.rs`).
pub const SCHEMA_VERSION: u32 = 22;

/// Where a tenant is in its life. The database enforces which move is allowed;
/// this type only names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Registered interest, no database yet.
    Prospect,
    /// Using the product on a clock.
    Trial,
    /// Paying, or self-hosting, and working.
    Active,
    /// Still here, temporarily refused. Data untouched.
    Suspended,
    /// Taken out whole. The last stop before deletion.
    Exported,
    /// Gone: database and files removed.
    Deleted,
}

impl State {
    /// Every state, in the order a tenant meets them. Used where a list of the
    /// legal words has to be shown rather than guessed at.
    pub const ALL: [State; 6] = [
        State::Prospect,
        State::Trial,
        State::Active,
        State::Suspended,
        State::Exported,
        State::Deleted,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            State::Prospect => "prospect",
            State::Trial => "trial",
            State::Active => "active",
            State::Suspended => "suspended",
            State::Exported => "exported",
            State::Deleted => "deleted",
        }
    }

    /// Whether a tenant in this state may be served. Read it as the one
    /// question a request asks about a tenant.
    pub fn serves_requests(self) -> bool {
        matches!(self, State::Trial | State::Active)
    }
}

impl std::fmt::Display for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for State {
    type Err = AppError;

    /// The database stores the state as a word, and an operator types one. Both
    /// arrive here, so the unknown word is refused in exactly one place.
    fn from_str(raw: &str) -> Result<Self> {
        State::ALL
            .into_iter()
            .find(|state| state.as_str() == raw)
            .ok_or_else(|| {
                AppError::new("tenant.unknown_state")
                    .with("state", raw)
                    .on_field("state")
            })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Tenant {
    pub key: String,
    pub name: String,
    pub state: String,
    pub timezone: String,
    pub base_currency: String,
    /// The country package this workspace chose (spec 186). Empty until it
    /// chooses. Absent on a record written before the field existed.
    #[serde(default)]
    pub country: Option<String>,
    #[serde(default, skip_serializing)]
    pub demo_pending: Option<bool>,
    pub version: i64,
}

impl Tenant {
    pub fn id(&self) -> Result<TenantId> {
        TenantId::parse(self.key.clone())
    }

    pub fn state(&self) -> Result<State> {
        self.state.parse()
    }
}

/// What a caller may set when registering a tenant.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewTenant {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub base_currency: Option<String>,
    /// A tenant that pays or self-hosts starts active; one that is trying the
    /// product starts on the clock.
    #[serde(default)]
    pub state: Option<State>,
}

const FIELDS: &str = "key, name, state, timezone, base_currency, country, demo_pending, version";

/// Bring the platform database up to date. Idempotent, like a module's schema.
pub async fn migrate(db: &Db) -> Result<bool> {
    let handle = db.platform().await?;
    // Version 22 separates demo preparation from the visitor clock.
    // Version 21 remembers tax numbers and trial claims for hosted sign-up.
    // Version 20 keeps when this server saw a custom domain's proof (spec 179).
    // A host from before has none, and is no site until it is proved. The
    // statements add the field and the rule; nothing stored is changed.
    // Version 19 keeps the country package on the tenant (spec 186): empty
    // until the workspace chooses, and tr is the only package stored. The
    // statements add the field; a database that already has it is unchanged.
    // Version 18 keeps which public host is a workspace's site (spec 179):
    // the workspace it names, and whether the domain is proved. The statements
    // add the table; a database that already has it is unchanged, and an
    // older binary leaves the new table alone.
    // Version 17 records the distance contract on its own box, beside the
    // pre-information form, on a card payment and a transfer ask (spec 171).
    // The statements add the field; a database that already has it is unchanged.
    // Version 16 keeps the one row `/health` overwrites, so a database that
    // answers a read and refuses a write is down. The statements add the
    // table; a database that already has it is unchanged.
    // Version 15 keeps the two consents on a card payment and a transfer
    // ask (spec 171): when, and the text version. The statements add the
    // fields; a database that already has them is unchanged.
    // Version 14 is paying by card (spec 171): hosted_payment, and the
    // period percentages gone from the price list.
    // Version 13 is the price list (spec 146): versions, lines, what a
    // workspace pays, and the day an app was turned on. Seats go. A database
    // already at 13 is unchanged; an older binary leaves the new tables alone.
    // Version 12 keeps a trial on the plan: the days it runs, the language
    // its mail speaks, and whether a module left behind is read-only
    // (spec 145). The statements add the fields; a database that already
    // has them is unchanged, and the recompute fills the bools.
    // Version 11 keeps a workspace's plan and its paid-until day (spec 145).
    // The statements add the table; a database that already has it is unchanged.
    // Version 10 keeps groups of workspaces (spec 083).
    // Version 9 keeps the owners' own takeouts (spec 082).
    // Version 8 keeps the hosted service's free modules and its sign-ups
    // (spec 084).
    // Version 7 keeps where answers to a workspace's mail go (spec 076).
    // Version 6 counts the mail the whole server sends in a day (spec 076).
    // Version 5 keeps a copy of every erasure's log entry (spec 030).
    // Version 4 kept the addresses demo visitors give (spec 011).
    // Version 3 gave a workspace a last day, for sandboxes (ADR 0026).
    // Version 2 added the entitlement table. The number is what tells a
    // database that has been running since last week to take the new
    // statements; the statements themselves are written so that applying them
    // twice changes nothing.
    crate::schema::apply(&handle, "platform", SCHEMA_VERSION, SCHEMA).await
}

/// Reserve a fresh demo slot before any of its slow work begins. Unlike
/// ordinary provisioning, this must never return an existing workspace.
pub async fn reserve_demo(db: &Db, key: &TenantId, name: String) -> Result<()> {
    if !key.as_str().starts_with("demo_") {
        return Err(AppError::new("tenant.name_reserved"));
    }
    db.platform()
        .await?
        .conn()
        .query(
            "CREATE type::record('tenant', $key) SET key = $key, name = $name,
             state = 'trial', demo_pending = true",
        )
        .bind(("key", key.as_str().to_owned()))
        .bind(("name", name))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Publish a prepared demo exactly once. Both the initial clock and any
/// later extension count from this handoff, even after the server restarts.
pub async fn start_demo(
    db: &Db,
    key: &TenantId,
    at: chrono::DateTime<chrono::Utc>,
    ends: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    let mut response = db
        .platform()
        .await?
        .conn()
        .query(
            "UPDATE type::record('tenant', $key)
             SET demo_pending = NONE, demo_started_at = type::datetime($at),
                 expires_at = type::datetime($ends), version += 1
             WHERE state = 'trial' AND demo_pending = true RETURN key",
        )
        .bind(("key", key.as_str().to_owned()))
        .bind(("at", at.to_rfc3339()))
        .bind(("ends", ends.to_rfc3339()))
        .await
        .map_err(AppError::from)?;
    let updated: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    updated.ok_or_else(|| AppError::conflict("tenant.stale"))?;
    Ok(())
}

/// Give a workspace a last day. After it, the sweep on a server that serves
/// many removes the workspace the way `delete` does (ADR 0026).
pub async fn expire_at(db: &Db, key: &str, at: chrono::DateTime<chrono::Utc>) -> Result<()> {
    let platform = db.platform().await?;
    platform
        .conn()
        .query(
            "UPDATE type::record('tenant', $key)
             SET expires_at = type::datetime($at), version += 1",
        )
        .bind(("key", key.to_string()))
        .bind(("at", at.to_rfc3339()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// The workspaces whose last day has passed and that are still there.
pub async fn expired(db: &Db, now: chrono::DateTime<chrono::Utc>) -> Result<Vec<String>> {
    let platform = db.platform().await?;
    let mut response = platform
        .conn()
        .query(
            "SELECT VALUE key FROM tenant
             WHERE expires_ns != NONE AND expires_ns <= time::nano(type::datetime($now))
                   AND state != 'deleted'",
        )
        .bind(("now", now.to_rfc3339()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Addresses held by live visitors and in-progress or ready demo workspaces.
pub async fn sandboxes(db: &Db) -> Result<Vec<String>> {
    let platform = db.platform().await?;
    let mut response = platform
        .conn()
        .query(
            "SELECT VALUE key FROM tenant
             WHERE (expires_at != NONE OR demo_pending = true) AND state IN ['trial', 'active']",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The visitor's start and end, falling back to creation for older sandboxes.
pub async fn lifetime_of(
    db: &Db,
    key: &str,
) -> Result<Option<(chrono::DateTime<chrono::Utc>, chrono::DateTime<chrono::Utc>)>> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Span {
        created_at: chrono::DateTime<chrono::Utc>,
        expires_at: Option<chrono::DateTime<chrono::Utc>>,
    }
    let platform = db.platform().await?;
    let mut response = platform
        .conn()
        .query(
            "SELECT (demo_started_at ?? created_at) AS created_at, expires_at FROM type::record('tenant', $key)
             WHERE state IN ['trial', 'active']",
        )
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Span> = response.take(0).map_err(AppError::from)?;
    Ok(found.and_then(|span| span.expires_at.map(|end| (span.created_at, end))))
}

/// Give a removed sandbox's key back (spec 011). A deleted workspace keeps
/// its record so its key is never handed to somebody else — right for a
/// business, and wrong for a demo whose few addresses are known in advance
/// and taken in turn. Only a removed sandbox or discarded preparation goes:
/// a business's deleted workspace is never touched here.
pub async fn release_sandbox(db: &Db, key: &str) -> Result<()> {
    let platform = db.platform().await?;
    // The grants live outside the workspace database. A new visitor must
    // never inherit the last one's choices when this address is reused.
    // Older versions could already have removed a demo's tenant record
    // without deleting its grants. Clear those only on a vacant demo key.
    platform
        .guarded(
            "LET $gone = (DELETE tenant WHERE id = type::record('tenant', $key)
                 AND (expires_at != NONE OR demo_pending = true) AND state = 'deleted'
                 RETURN BEFORE);
             IF array::len($gone) > 0 OR
                 ($demo AND record::exists(type::record('tenant', $key)) = false) {
                 DELETE entitlement WHERE tenant = $key;
                 DELETE type::record('entitlement_turn', $key);
                 DELETE type::record('entitlement_free', string::concat('waits__', $key));
                 DELETE type::record('workspace_plan', $key);
             };",
        )
        .bind("key", key)
        .bind("demo", key.starts_with("demo_"))
        .run()
        .await?;
    Ok(())
}

/// How many workspaces with a last day are open now: the sandboxes, counted
/// so that a server can refuse the next one past its cap.
pub async fn sandboxes_open(db: &Db) -> Result<usize> {
    let platform = db.platform().await?;
    let mut response = platform
        .conn()
        .query(
            "RETURN count(SELECT id FROM tenant
                          WHERE expires_at != NONE AND state IN ['trial', 'active'])",
        )
        .await
        .map_err(AppError::from)?;
    let counted: Option<usize> = response.take(0).map_err(AppError::from)?;
    Ok(counted.unwrap_or(0))
}

/// Register a tenant and give it a database.
///
/// Safe to run twice: a tenant that is already registered is returned as it is,
/// and its schemas are applied again, which changes nothing. An operator should
/// never have to check first.
/// Names no workspace is created under by an operator (ADR
/// 0026): `demo` and `demo_N` are the demo's sandboxes, reached as
/// `demo-N.<domain>`, and `www`, `api` and `admin` are the hosted service's
/// own addresses.
pub fn name_reserved(key: &str) -> bool {
    ["www", "api", "admin", "demo"].contains(&key) || key.starts_with("demo_")
}

/// Refused, in words, when a name is one of those.
pub fn refuse_reserved(key: &str) -> Result<()> {
    if name_reserved(key) {
        return Err(AppError::new("tenant.name_reserved")
            .with("tenant", key)
            .on_field("tenant"));
    }
    Ok(())
}

pub async fn create(db: &Db, input: NewTenant) -> Result<Tenant> {
    let id = TenantId::parse(input.key.clone())?;
    migrate(db).await?;
    let platform = db.platform().await?;

    if let Some(existing) = find(&platform, id.as_str()).await? {
        // A deleted workspace keeps its record so its key is never handed to
        // somebody else. Creating it again would make a new empty database under
        // a record the lifecycle can never reopen: a workspace nobody can use,
        // with a name nobody can take.
        if existing.state()? == State::Deleted {
            return Err(AppError::conflict("tenant.deleted").with("tenant", id.as_str()));
        }
        db.define_database(&id.database()).await?;
        return Ok(existing);
    }

    // This is the one place a workspace's timezone is set, so it is the one
    // place a name nobody recognises can be refused. Everything downstream is
    // handed this string with no way to ask again: `today()` falls back to UTC
    // and counts a laboratory's night in the wrong day, and the browser is
    // given it raw, where `Intl.DateTimeFormat` throws rather than falls back.
    // A workspace has no verb to change it afterwards either, so a typo here
    // lasts until somebody takes the workspace out and puts it back.
    let timezone = input.timezone.unwrap_or_else(|| "Europe/Istanbul".into());
    known_timezone(&timezone)?;

    let mut response = platform
        .conn()
        .query(format!(
            "CREATE type::record('tenant', $key) SET
                 key = $key, name = $name, state = $state,
                 timezone = $timezone, base_currency = $currency
             RETURN {FIELDS}"
        ))
        .bind(("key", id.as_str().to_string()))
        .bind(("name", input.name.trim().to_string()))
        .bind((
            "state",
            input.state.unwrap_or(State::Active).as_str().to_string(),
        ))
        .bind(("timezone", timezone))
        .bind((
            "currency",
            input.base_currency.unwrap_or_else(|| "TRY".into()),
        ))
        .await
        .map_err(AppError::from)?;
    let tenant: Option<Tenant> = response.take(0).map_err(AppError::from)?;
    let tenant = tenant.ok_or_else(|| AppError::internal("tenant.not_created"))?;

    // The database exists only after the record does, so a half-made tenant is
    // a database without a record rather than a record nobody can reach.
    db.define_database(&id.database()).await?;
    tracing::info!(tenant = id.as_str(), "tenant created");
    Ok(tenant)
}

fn known_timezone(timezone: &str) -> Result<()> {
    if timezone.parse::<chrono_tz::Tz>().is_err() {
        return Err(AppError::new("tenant.unknown_timezone")
            .with("timezone", timezone)
            .on_field("timezone"));
    }
    Ok(())
}

/// One tenant, by key.
pub async fn get(db: &Db, key: &str) -> Result<Tenant> {
    let platform = db.platform().await?;
    find(&platform, key)
        .await?
        .ok_or_else(|| AppError::not_found("tenant.not_found").with("tenant", key))
}

/// The tenant a context belongs to.
///
/// Read from the platform database by the key the context was opened with, so
/// nothing has to be passed around and nothing can name another workspace.
pub async fn get_by_handle(ctx: &crate::context::Ctx) -> Result<Tenant> {
    let platform = ctx.platform().await?;
    find(&platform, ctx.tenant().as_str())
        .await?
        .ok_or_else(|| {
            AppError::not_found("tenant.not_found").with("tenant", ctx.tenant().as_str())
        })
}

/// Whether this workspace is a sandbox, one with a lifetime — the demo's.
pub async fn is_sandbox(ctx: &crate::context::Ctx) -> Result<bool> {
    let platform = ctx.platform().await?;
    let mut response = platform
        .conn()
        .query("SELECT VALUE expires_at != NONE FROM type::record('tenant', $key)")
        .bind(("key", ctx.tenant().as_str().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<bool> = response.take(0).map_err(AppError::from)?;
    Ok(found.first().copied().unwrap_or(false))
}

/// Every tenant, oldest first.
pub async fn list(db: &Db) -> Result<Vec<Tenant>> {
    let platform = db.platform().await?;
    let mut response = platform
        .conn()
        .query(format!("SELECT {FIELDS} FROM tenant ORDER BY key ASC"))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Move a tenant to another state. The database refuses a move that the
/// lifecycle does not allow, so this cannot invent one.
pub async fn set_state(db: &Db, key: &str, state: State) -> Result<Tenant> {
    let current = get(db, key).await?;
    if current.state()? == state {
        return Ok(current);
    }
    let platform = db.platform().await?;
    let mut response = platform
        .conn()
        .query(format!(
            "UPDATE type::record('tenant', $key)
             SET state = $state, version += 1
             WHERE version = $version RETURN {FIELDS}"
        ))
        .bind(("key", key.to_string()))
        .bind(("state", state.as_str().to_string()))
        .bind(("version", current.version))
        .await
        .map_err(AppError::from)?;
    let tenant: Option<Tenant> = response.take(0).map_err(AppError::from)?;
    tenant.ok_or_else(|| AppError::conflict("tenant.stale").on_field("version"))
}

#[cfg(test)]
tokio::task_local! {
    static FORCED_STALE_COUNTRY_WRITES: AtomicU32;
}

/// Run `body` while the next `set_country` calls on this task miss the
/// version `times` times. A test on another task is not affected.
#[cfg(test)]
pub(crate) async fn with_forced_stale_country_writes<T>(
    times: u32,
    body: impl std::future::Future<Output = T>,
) -> T {
    FORCED_STALE_COUNTRY_WRITES
        .scope(AtomicU32::new(times), body)
        .await
}

#[cfg(test)]
fn take_forced_stale() -> bool {
    FORCED_STALE_COUNTRY_WRITES
        .try_with(|left| {
            let remaining = left.load(Ordering::SeqCst);
            if remaining == 0 {
                false
            } else {
                left.fetch_sub(1, Ordering::SeqCst);
                true
            }
        })
        .unwrap_or(false)
}

/// How many times a moved version is read again. The two sides of a choice
/// live in different databases, so this check is the transaction they can have.
const COUNTRY_WRITES: u32 = 4;

/// Remember the country package on the platform record (spec 186). The same
/// id is what `country::accept` allows. Choosing the package the record
/// already has does not move the version. A version that moved between the
/// read and the update is read again.
pub async fn set_country(platform: &Handle, key: &str, id: &str) -> Result<Tenant> {
    let package = crate::country::accept(id)?;
    let mut attempt = 0u32;
    let result = loop {
        attempt += 1;
        match set_country_once(platform, key, &package).await {
            Ok(tenant) => break Ok(tenant),
            Err(err) if err.code == "tenant.stale" && attempt < COUNTRY_WRITES => {}
            Err(err) => break Err(err),
        }
    };
    #[cfg(test)]
    {
        let _ = FORCED_STALE_COUNTRY_WRITES.try_with(|left| left.store(0, Ordering::SeqCst));
    }
    result
}

async fn set_country_once(platform: &Handle, key: &str, package: &str) -> Result<Tenant> {
    let current = find(platform, key)
        .await?
        .ok_or_else(|| AppError::not_found("tenant.not_found").with("tenant", key))?;
    if current.country.as_deref() == Some(package) {
        return Ok(current);
    }
    let version = current.version;
    #[cfg(test)]
    let version = if take_forced_stale() {
        version - 1
    } else {
        version
    };
    let mut response = platform
        .conn()
        .query(format!(
            "UPDATE type::record('tenant', $key)
             SET country = $country, version += 1
             WHERE version = $version RETURN {FIELDS}"
        ))
        .bind(("key", key.to_string()))
        .bind(("country", package.to_string()))
        .bind(("version", version))
        .await
        .map_err(AppError::from)?;
    let tenant: Option<Tenant> = response.take(0).map_err(AppError::from)?;
    tenant.ok_or_else(|| AppError::conflict("tenant.stale").on_field("version"))
}

/// A tenant, taken out whole: every row and every file, in one file.
///
/// One file rather than a folder, because a takeout that arrives in pieces is a
/// takeout somebody loses half of. The rows travel as the database writes them
/// and the bytes travel beside them, which is why this is an envelope rather
/// than a plain dump.
///
/// This is the shape takeouts had until spec 012: one JSON document, every file
/// in it. It is still read — a takeout written before is still a takeout — and
/// no longer written: holding it meant holding every file about three times
/// over (63 MB of files peaked at 211 MB, Yerly's audit of 2026-09-29), and the
/// nightly takeout ran in 256 MiB. It is 512 MiB since 2026-10-27.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Takeout {
    /// What made it, so a file found in three years can be read at all.
    pub product: String,
    pub version: String,
    pub tenant: String,
    pub taken_at: chrono::DateTime<chrono::Utc>,
    /// Where the workspace keeps its days, and the money it counts in. They
    /// live on the tenant's record in the platform's database, not in the rows
    /// below, so without these a workspace restored from Tokyo would judge
    /// "overdue" by Istanbul's day. Absent from a takeout written before they
    /// were carried, and then the defaults apply as they always did.
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub base_currency: Option<String>,
    /// The country package, absent from a takeout written before spec 186.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// Every row, as SurrealQL.
    pub rows: String,
    /// Every file: its key, and its bytes in base64.
    pub files: Vec<TakeoutFile>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoutFile {
    pub key: String,
    pub bytes: String,
}

/// What the first line of a takeout says of itself (spec 012).
pub const FORMAT: &str = "xlarge-takeout/2";

/// Information about an existing grant, never permission to create one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrantDetails {
    pub note: Option<String>,
    pub until: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    pub read_only: bool,
}

/// A takeout as it is written since spec 012: a line saying what it is — the
/// workspace, its rows and how many files follow — and then each file on a line
/// of its own, `{"key": …, "bytes": …}`, written as it is read and read back the
/// same way, so one file at a time is ever held. The count is what tells a whole
/// takeout from one cut short.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TakeoutHeader {
    pub format: String,
    pub product: String,
    pub version: String,
    pub tenant: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub grants: BTreeMap<String, GrantDetails>,
    pub taken_at: chrono::DateTime<chrono::Utc>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub base_currency: Option<String>,
    /// The country package, absent from a takeout written before spec 186.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// The modules with a live grant, any the server holds back included. The
    /// destination decides what it can grant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switched_on: Option<Vec<String>>,
    /// Explicitly inactive grants. A missing row may arrive in a later build.
    #[serde(default)]
    pub switched_off: Vec<String>,
    /// Every row, as SurrealQL.
    pub rows: String,
    /// How many file lines follow this one.
    pub files: usize,
}

fn not_written(err: std::io::Error) -> AppError {
    tracing::error!(error = %err, "a takeout could not be written");
    AppError::internal("tenant.export_not_written")
}

/// The bytes of a takeout's first line up to and including the opening quote
/// of `rows`. Built from the same struct serde writes, with a sentinel where
/// the rows will be, so the timestamp and the optional fields stay in the
/// shape a restore reads. The rows follow, escaped as they arrive, and then
/// the file count.
fn header_prefix(header: &TakeoutHeader) -> Result<Vec<u8>> {
    let probe = TakeoutHeader {
        format: header.format.clone(),
        product: header.product.clone(),
        version: header.version.clone(),
        tenant: header.tenant.clone(),
        name: header.name.clone(),
        grants: header.grants.clone(),
        taken_at: header.taken_at,
        timezone: header.timezone.clone(),
        base_currency: header.base_currency.clone(),
        country: header.country.clone(),
        switched_on: header.switched_on.clone(),
        switched_off: header.switched_off.clone(),
        rows: "\u{0000}".into(),
        files: 0,
    };
    let json = serde_json::to_string(&probe).map_err(|err| not_written(err.into()))?;
    let needle = serde_json::to_string("\u{0000}").map_err(|err| not_written(err.into()))?;
    let at = json.rfind(&needle).ok_or_else(|| {
        tracing::error!("a takeout header was not where its rows belong");
        AppError::internal("tenant.export_not_written")
    })?;
    Ok(json.as_bytes()[..=at].to_vec())
}

fn rows_failed(err: std::io::Error) -> AppError {
    if err.kind() == std::io::ErrorKind::InvalidData {
        AppError::internal("tenant.export_not_text")
    } else {
        not_written(err)
    }
}

/// Take a tenant out whole into `out`, one file at a time. This is the takeout
/// promise; `import` is the half that makes it true. Answers how many files it
/// carried.
///
/// The rows are written as the database sends them. Read whole, they were
/// copied once by each pass that drops the database user, drops the tables a
/// takeout does not carry and moves each index to the end, and `code_only`
/// holds the text as a vector of characters. On 2026-10-27 that killed the
/// nightly takeout of `yerly` at 251 MB, over a file of about 40 MB. An index
/// statement is the only piece held back, so it can be written after the rows.
pub async fn export_to<W: std::io::Write>(
    db: &Db,
    store: &crate::files::Store,
    key: &str,
    out: &mut W,
) -> Result<usize> {
    use std::io::Write as _;

    let tenant = get(db, key).await?;
    let id = tenant.id()?;
    // A delegation whose end is due lapses here, so the takeout carries the
    // clear and the one lapse entry (spec 149). One that still holds is left.
    let workspace = db.tenant(&id).await?;
    crate::identity::lapse_due_delegations(&workspace).await?;
    let handle = db.backup(&id.database()).await?;
    let mut backup = handle.conn().export(()).await.map_err(AppError::from)?;

    let mut grants = BTreeMap::new();
    let mut switched_on = Vec::new();
    let mut switched_off = Vec::new();
    for row in crate::entitlement::list(db, key).await? {
        // What this server holds back is the workspace's all the same.
        if row.is_live() {
            switched_on.push(row.module.clone());
        } else {
            switched_off.push(row.module.clone());
        }
        grants.insert(
            row.module,
            GrantDetails {
                note: row.note,
                until: row.until,
                read_only: row.read_only,
            },
        );
    }
    let header = TakeoutHeader {
        format: FORMAT.into(),
        product: "Yerly XL".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        tenant: tenant.key.clone(),
        name: Some(tenant.name),
        grants,
        taken_at: chrono::Utc::now(),
        timezone: Some(tenant.timezone.clone()),
        base_currency: Some(tenant.base_currency.clone()),
        country: tenant.country.clone(),
        switched_on: Some(switched_on),
        switched_off,
        rows: String::new(),
        files: 0,
    };
    out.write_all(&header_prefix(&header)?)
        .map_err(not_written)?;
    {
        // Every index after the rows it indexes, so a restore builds each one
        // once rather than keeping it up to date through every insert. And
        // without the user a request signs in as: it is the server's, not this
        // workspace's, and the workspace this is restored into is given one of
        // its own. Nor with the door's counts of callers and the keys of
        // writes, which are nobody's to carry (`door::KEPT_OUT`).
        let tables = crate::door::KEPT_OUT.as_slice();
        let mut json = crate::rows_out::JsonStringWriter::new(&mut *out);
        let mut rows = crate::rows_out::TakeoutRows::new(&mut json, tables);
        while let Some(chunk) = futures::StreamExt::next(&mut backup).await {
            let chunk = chunk.map_err(AppError::from)?;
            rows.push(&chunk).map_err(rows_failed)?;
        }
        rows.finish().map_err(rows_failed)?;
    }

    // The files are listed from the store rather than from the rows, so a file
    // whose row was lost still leaves with its tenant. Listed after the rows,
    // so the count can close the first line the rows were just written into.
    let keys = store.keys(&crate::files::prefix_of(&id)).await?;
    write!(out, "\",\"files\":{}}}", keys.len()).map_err(not_written)?;
    out.write_all(b"\n").map_err(not_written)?;

    for file_key in &keys {
        let bytes = store.get(file_key).await?;
        // The key as JSON, then the bytes encoded as they are written: never a
        // second copy of the file, in base64 or otherwise.
        let key = serde_json::to_string(file_key).map_err(|err| not_written(err.into()))?;
        out.write_all(format!("{{\"key\":{key},\"bytes\":\"").as_bytes())
            .map_err(not_written)?;
        {
            let mut encoder = base64::write::EncoderWriter::new(
                &mut *out,
                &base64::engine::general_purpose::STANDARD,
            );
            encoder.write_all(&bytes).map_err(not_written)?;
            encoder.finish().map_err(not_written)?;
        }
        out.write_all(b"\"}\n").map_err(not_written)?;
    }
    out.flush().map_err(not_written)?;
    Ok(keys.len())
}

/// A takeout as text, for a caller that wants it whole: a test, or a workspace
/// small enough to hold. A takeout to a file is `export_to`.
pub async fn export(db: &Db, store: &crate::files::Store, key: &str) -> Result<String> {
    let mut out = Vec::new();
    export_to(db, store, key, &mut out).await?;
    String::from_utf8(out).map_err(|_| AppError::internal("tenant.export_not_text"))
}

fn not_readable(why: &str) -> AppError {
    tracing::debug!(why, "that file is not a takeout");
    AppError::new("tenant.export_not_readable")
}

/// What a restore needs to reapply erasures and recover module choices.
pub struct Origin {
    pub grants: BTreeMap<String, GrantDetails>,
    pub tenant: String,
    pub taken_at: chrono::DateTime<chrono::Utc>,
    pub switched_on: Option<Vec<String>>,
    pub switched_off: Vec<String>,
}

pub fn origin<R: std::io::BufRead>(reader: R) -> Result<Origin> {
    let carried = read_carried(reader)?;
    Ok(Origin {
        grants: carried.grants,
        tenant: carried.tenant,
        taken_at: carried.taken_at,
        switched_on: carried.switched_on,
        switched_off: carried.switched_off,
    })
}

/// What a takeout carries, read either way it may have been written.
struct Carried {
    name: Option<String>,
    grants: BTreeMap<String, GrantDetails>,
    tenant: String,
    taken_at: chrono::DateTime<chrono::Utc>,
    timezone: Option<String>,
    base_currency: Option<String>,
    country: Option<String>,
    switched_on: Option<Vec<String>>,
    switched_off: Vec<String>,
    rows: String,
    /// The whole of it, for a takeout written before spec 012; `None` for one
    /// whose files are lines, read again from the source when they are wanted.
    files: Option<Vec<TakeoutFile>>,
    count: usize,
}

/// The first line, and what the takeout is.
fn read_carried<R: std::io::BufRead>(mut reader: R) -> Result<Carried> {
    let mut first = String::new();
    reader
        .read_line(&mut first)
        .map_err(|_| not_readable("the first line could not be read"))?;
    if let Ok(header) = serde_json::from_str::<TakeoutHeader>(first.trim_end()) {
        if header.format != FORMAT {
            return Err(not_readable(
                "a takeout of a format this build does not know",
            ));
        }
        return Ok(Carried {
            name: header.name,
            grants: header.grants,
            tenant: header.tenant,
            taken_at: header.taken_at,
            timezone: header.timezone,
            base_currency: header.base_currency,
            country: header.country,
            switched_on: header.switched_on,
            switched_off: header.switched_off,
            rows: header.rows,
            files: None,
            count: header.files,
        });
    }
    // One document, as takeouts were written before spec 012.
    let mut rest = first;
    reader
        .read_to_string(&mut rest)
        .map_err(|_| not_readable("the file could not be read"))?;
    let takeout: Takeout =
        serde_json::from_str(&rest).map_err(|_| not_readable("neither shape of a takeout"))?;
    Ok(Carried {
        name: None,
        grants: BTreeMap::new(),
        tenant: takeout.tenant,
        taken_at: takeout.taken_at,
        timezone: takeout.timezone,
        base_currency: takeout.base_currency,
        country: takeout.country,
        switched_on: None,
        switched_off: Vec::new(),
        rows: takeout.rows,
        count: takeout.files.len(),
        files: Some(takeout.files),
    })
}

/// A file line as it is read: borrowed from the line rather than copied out
/// of it, so a file's base64 is held once, in the line.
#[derive(serde::Deserialize)]
struct FileLine<'a> {
    #[serde(borrow)]
    key: std::borrow::Cow<'a, str>,
    #[serde(borrow)]
    bytes: std::borrow::Cow<'a, str>,
}

/// Each file a takeout carries, one at a time: from the document it was, or
/// read again from its lines into one buffer used for every line. A buffer per
/// line cost nothing the allocator counted and a great deal the machine did:
/// 120 MB of files put back held 365 MB, because every line grew a new buffer
/// of about 16 MB and a freed one is not handed back to the machine.
enum Files<'a, R> {
    Whole(std::slice::Iter<'a, TakeoutFile>),
    Lines { reader: R, line: Vec<u8> },
}

impl<'a, R: std::io::BufRead> Files<'a, R> {
    fn of(whole: Option<&'a [TakeoutFile]>, open: impl FnOnce() -> Result<R>) -> Result<Self> {
        Ok(match whole {
            Some(files) => Files::Whole(files.iter()),
            None => {
                let mut reader = open()?;
                let mut line = Vec::new();
                // The first line says what the takeout is; it was read already.
                reader
                    .read_until(b'\n', &mut line)
                    .map_err(|_| not_readable("the first line could not be read"))?;
                Files::Lines { reader, line }
            }
        })
    }

    /// The next file: its key, and its bytes in base64.
    fn next(&mut self) -> Result<Option<FileLine<'_>>> {
        match self {
            Files::Whole(files) => Ok(files.next().map(|file| FileLine {
                key: std::borrow::Cow::Borrowed(file.key.as_str()),
                bytes: std::borrow::Cow::Borrowed(file.bytes.as_str()),
            })),
            Files::Lines { reader, line } => {
                loop {
                    line.clear();
                    let read = reader
                        .read_until(b'\n', line)
                        .map_err(|_| not_readable("a line could not be read"))?;
                    if read == 0 {
                        return Ok(None);
                    }
                    if !line.iter().all(u8::is_ascii_whitespace) {
                        break;
                    }
                }
                serde_json::from_slice(line.trim_ascii_end())
                    .map(Some)
                    .map_err(|_| not_readable("a file line is not a file"))
            }
        }
    }
}

/// Replay a takeout into a new tenant. The key is new; everything else comes
/// from the file, files included, re-keyed under the new tenant so that two
/// copies of the same workspace never share a byte.
pub async fn import(
    db: &Db,
    store: &crate::files::Store,
    key: &str,
    name: &str,
    text: &str,
) -> Result<Tenant> {
    import_from(db, store, key, name, || {
        Ok(std::io::Cursor::new(text.as_bytes()))
    })
    .await
}

/// Where a takeout lands.
#[derive(Debug, Clone, Copy)]
pub struct Landing<'a> {
    pub key: &'a str,
    /// An explicit override. Empty keeps the saved name or the legacy fallback.
    pub name: &'a str,
    /// The operator asked for this workspace to be put back, so the takeout may
    /// also land on a key whose workspace is deleted. Never on one that is
    /// alive. Anything else that imports leaves this off: a deleted workspace's
    /// key is not handed to somebody else.
    pub over_deleted: bool,
}

/// `import`, reading the takeout from a source it may open twice: once to check
/// every line before anything is written, once to write — so a takeout cut
/// short, or carrying a file of another workspace's, is refused whole and never
/// leaves half a workspace behind, while one file at a time is ever held.
pub async fn import_from<R, F>(
    db: &Db,
    store: &crate::files::Store,
    key: &str,
    name: &str,
    open: F,
) -> Result<Tenant>
where
    R: std::io::BufRead,
    F: Fn() -> std::io::Result<R>,
{
    let to = Landing {
        key,
        name,
        over_deleted: false,
    };
    import_onto(db, store, to, open).await
}

/// `import_from`, onto a key whose workspace was deleted when the operator
/// asked for that (`Landing::over_deleted`).
pub async fn import_onto<R, F>(
    db: &Db,
    store: &crate::files::Store,
    to: Landing<'_>,
    open: F,
) -> Result<Tenant>
where
    R: std::io::BufRead,
    F: Fn() -> std::io::Result<R>,
{
    use base64::Engine;

    let Landing {
        key,
        name,
        over_deleted,
    } = to;

    let source = || open().map_err(|_| not_readable("the file could not be opened"));
    let carried = read_carried(source()?)?;
    // The key is new. `create` is idempotent on purpose — provisioning must
    // never have to check first — but here that idempotence would hand back a
    // live workspace, drop the Suspended this asks for, and replay somebody
    // else's rows into it, accounts included, one flag typo away from the
    // documented rehearsal. So a restore does its own check, and a record that
    // is there refuses the whole file before anything is written, whatever
    // state it is in. A deleted one is the exception, and only for a restore
    // the operator asked for.
    migrate(db).await?;
    let platform = db.platform().await?;
    let id = TenantId::parse(key.to_string())?;
    let previous = match find(&platform, id.as_str()).await? {
        None => None,
        Some(existing) if over_deleted && existing.state()? == State::Deleted => {
            Some(existing.name)
        }
        Some(_) => {
            return Err(AppError::conflict("tenant.exists")
                .with("tenant", id.as_str())
                .on_field("tenant"));
        }
    };

    // A takeout's file keys belong to the workspace it was taken from. One that
    // does not is a takeout that lies about itself, and writing it would land
    // bytes inside another workspace's space — `store.put` overwrites, so the
    // file that was there is gone. The separator is part of the prefix: without
    // it `tenants/acme2/x` passes as `acme`'s and is re-keyed to
    // `tenants/newco2/x`, outside the restored workspace as well.
    let old_prefix = format!("tenants/{}/", carried.tenant);
    // Where a file line's key lands under its workspace. Every line goes
    // through here twice, once to be checked and once to be written, so a line
    // the second pass would stop on stops the first.
    let rest_of = |key: &str| -> Result<String> {
        if key.contains("..") || key.starts_with('/') {
            return Err(AppError::new("tenant.export_not_safe")
                .with("because", "a file key leaves its folder"));
        }
        key.strip_prefix(&old_prefix)
            .map(str::to_string)
            .ok_or_else(|| {
                AppError::new("tenant.export_not_safe")
                    .with("because", "a file key is not this takeout's workspace's")
            })
    };
    let decode = |file: &FileLine<'_>, into: &mut Vec<u8>| -> Result<()> {
        into.clear();
        base64::engine::general_purpose::STANDARD
            .decode_vec(file.bytes.as_bytes(), into)
            .map_err(|err| {
                tracing::error!(error = %err, key = %file.key, "a file in the takeout is not readable");
                AppError::new("tenant.export_not_readable")
            })
    };
    // Every file line read once, before anything is created: each one checked,
    // and as many of them as the first line said. A takeout cut short — a disk
    // that filled, a copy that stopped — is refused rather than half restored.
    let mut seen = 0usize;
    let mut checked = Vec::new();
    let mut file_keys = BTreeSet::new();
    let mut files = Files::of(carried.files.as_deref(), source)?;
    while let Some(file) = files.next()? {
        rest_of(&file.key)?;
        decode(&file, &mut checked)?;
        file_keys.insert(file.key.to_string());
        seen += 1;
    }
    drop((files, checked));
    if seen != carried.count {
        return Err(AppError::new("tenant.export_not_whole")
            .with("expected", carried.count)
            .with("found", seen));
    }

    // Before anything is created, and kept next to the replay it guards. A
    // takeout is SurrealQL somebody else wrote, and replayed as it stands it
    // could switch database and write into another workspace on the same
    // server. Refused whole, so there is never half a restored workspace for
    // somebody to sign in to.
    crate::surql::safe_to_replay(&carried.rows)?;

    // `create` hands this record back as it is, and gives it its database.
    let name = if name.is_empty() {
        carried
            .name
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .or(previous.as_deref())
            .unwrap_or(key)
    } else {
        name
    };
    if previous.is_some() {
        reopen(&platform, id.as_str(), name, &carried).await?;
    }
    let tenant = create(
        db,
        NewTenant {
            key: key.to_string(),
            name: name.to_string(),
            timezone: carried.timezone.clone(),
            base_currency: carried.base_currency.clone(),
            // Suspended until whoever called this has finished with it: a
            // restore still has to take this build's rules, remove the ones
            // the takeout carried, and grant what the workspace may use. It
            // was created active, so a restore that failed half way left a
            // workspace somebody could sign in to with the takeout's rules
            // still in it. The caller activates it as its last step.
            state: Some(State::Suspended),
        },
    )
    .await?;
    if let Some(country) = &carried.country {
        let platform = db.platform().await?;
        set_country(&platform, key, country).await?;
    }
    let id = tenant.id()?;
    // The server's own hand: a takeout is a whole database being written back,
    // and what it defines is not a workspace's to define.
    let handle = db.tenant_as_server(&id).await?;
    // Without the events it carried: none fires under `OPTION IMPORT`, the
    // restore removes them all next, and one an older SurrealDB wrote can be
    // refused by this one (`surql::without_events`).
    handle
        .conn()
        .query(crate::surql::without_events(&carried.rows))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let new_prefix = crate::files::prefix_of(&id);
    let own_prefix = format!("{new_prefix}/");
    // An attachment row travels in the rows, and its key names the file it
    // read there. Only the keys this takeout carried as file lines are its
    // own; anything else would point into the workspace it came from, or into
    // a third one, and is refused before a byte is written.
    let mut response = handle
        .conn()
        .query("SELECT VALUE key FROM attachment WHERE key != NONE")
        .await
        .map_err(AppError::from)?;
    let carried_keys: Vec<String> = response.take(0).map_err(AppError::from)?;
    for attachment_key in &carried_keys {
        if attachment_key.starts_with(&own_prefix) || file_keys.contains(attachment_key) {
            continue;
        }
        return Err(AppError::new("tenant.export_not_safe").with(
            "because",
            "an attachment names a file this takeout did not carry",
        ));
    }

    let mut written = 0usize;
    let mut files = Files::of(carried.files.as_deref(), source)?;
    while let Some(file) = files.next()? {
        let key = format!("{new_prefix}/{}", rest_of(&file.key)?);
        let mut bytes = Vec::new();
        decode(&file, &mut bytes)?;
        store.put(&key, bytes).await?;
        // The row that mentions it travelled with the rows, and it still holds
        // the old key. It is pointed at the new one here, in the database that
        // now owns it.
        handle
            .conn()
            .query("UPDATE attachment SET key = $new WHERE key = $old")
            .bind(("new", key))
            .bind(("old", file.key.into_owned()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
        written += 1;
    }

    // Every attachment the workspace kept now names its own folder. A key a
    // file line did not rewrite would still be the source's, so it is refused
    // rather than left to point at bytes this workspace does not own.
    let mut response = handle
        .conn()
        .query("SELECT VALUE key FROM attachment WHERE key != NONE")
        .await
        .map_err(AppError::from)?;
    let keys: Vec<String> = response.take(0).map_err(AppError::from)?;
    for attachment_key in keys {
        if !attachment_key.starts_with(&own_prefix) {
            return Err(AppError::new("tenant.export_not_safe").with(
                "because",
                "an attachment would name a file outside the restored workspace",
            ));
        }
    }

    tracing::info!(tenant = key, files = written, "tenant imported");
    Ok(tenant)
}

/// Make a deleted workspace's record again, suspended, for the takeout about to
/// be replayed under its key. The lifecycle has no way out of deleted, so the
/// old record goes and a new one is made in the same transaction: the key is
/// free for nobody in between.
async fn reopen(platform: &Handle, key: &str, name: &str, carried: &Carried) -> Result<()> {
    if let Some(timezone) = &carried.timezone {
        known_timezone(timezone)?;
    }
    platform
        .guarded(
            r#"LET $was = (SELECT * FROM ONLY type::record('tenant', $key));
               IF $was.state != 'deleted' {
                   THROW '{"code":"tenant.exists","field":"tenant"}'
               };
               DELETE entitlement WHERE tenant = $key;
               DELETE type::record('entitlement_turn', $key);
               DELETE type::record('entitlement_free', string::concat('waits__', $key));
               DELETE type::record('workspace_plan', $key);
               DELETE type::record('tenant', $key);
               CREATE type::record('tenant', $key) SET
                   key = $key, name = $name, state = 'suspended',
                   timezone = $timezone ?? $was.timezone,
                   base_currency = $currency ?? $was.base_currency,
                   reply_to = $was.reply_to,
                   created_at = $was.created_at,
                   version = $was.version + 1"#,
        )
        .bind("key", key)
        .bind("name", name.trim())
        .bind("timezone", &carried.timezone)
        .bind("currency", &carried.base_currency)
        .run()
        .await?;
    tracing::warn!(tenant = key, "a deleted tenant is being put back");
    Ok(())
}

/// Remove a tenant's database and mark the record deleted.
///
/// The record stays, holding the key and the date, so that the key cannot be
/// taken by someone else and so that "this tenant was deleted on that day" has
/// an answer. Everything the tenant owned is gone.
pub async fn delete(db: &Db, store: &crate::files::Store, key: &str) -> Result<Tenant> {
    let tenant = get(db, key).await?;
    let id = tenant.id()?;
    // The files first: a database that is gone cannot tell anybody which files
    // belonged to it, and "we deleted your data" has to include the bytes.
    let files = store.delete_prefix(&crate::files::prefix_of(&id)).await?;
    // And the takeouts its owner asked for, kept outside its own files, and
    // its place in a group.
    crate::takeout::forget(db, store, key).await?;
    crate::group::forget(&db.platform().await?, key).await?;
    // And its custom domain, which its owner may now prove for another.
    crate::site_host::forget_all(db, key).await?;
    // A workspace's own user may not remove its database (measured); this is
    // the server ending it.
    let handle = db.tenant_as_server(&id).await?;
    handle
        .conn()
        .query(format!("REMOVE DATABASE {}", id.database()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    drop(handle);
    crate::index_build::forget(&id.database());
    db.forget(&id.database()).await;
    let gone = set_state(db, key, State::Deleted).await?;
    tracing::warn!(
        tenant = key,
        files,
        "tenant deleted, database and files removed"
    );
    Ok(gone)
}

async fn find(platform: &Handle, key: &str) -> Result<Option<Tenant>> {
    let mut response = platform
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('tenant', $key)"))
        .bind(("key", key.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[cfg(test)]
mod takeout_header {
    use std::io::Write;

    use super::*;

    #[test]
    fn the_first_line_is_the_header_serde_would_write() {
        for (timezone, base_currency, files) in [
            (
                Some("Europe/Istanbul".to_string()),
                Some("TRY".to_string()),
                2,
            ),
            (None, None, 0),
        ] {
            let header = TakeoutHeader {
                format: FORMAT.into(),
                product: "Yerly XL".into(),
                version: "0.1.0".into(),
                tenant: "yerly".into(),
                name: Some("Orchard bees".into()),
                grants: BTreeMap::new(),
                taken_at: chrono::DateTime::parse_from_rfc3339("2026-10-27T12:14:00Z")
                    .unwrap()
                    .with_timezone(&chrono::Utc),
                timezone,
                base_currency,
                country: None,
                switched_on: Some(vec!["campaigns".into()]),
                switched_off: vec!["pos".into()],
                rows: "DEFINE TABLE note;\nINSERT [{ text: \"a\\\\b\" }];\n".into(),
                files,
            };
            let mut out = Vec::new();
            out.extend(header_prefix(&header).unwrap());
            crate::rows_out::write_json_string(&mut out, header.rows.as_bytes()).unwrap();
            write!(out, "\",\"files\":{}}}", header.files).unwrap();
            let want = serde_json::to_string(&header).unwrap();
            assert_eq!(std::str::from_utf8(&out).unwrap(), want);
        }
    }
}

#[cfg(test)]
mod reserved_names {
    use super::*;

    #[test]
    fn the_demo_s_and_the_service_s_names_are_nobody_s_workspace() {
        for taken in ["www", "api", "admin", "demo", "demo_1", "demo_10"] {
            assert!(name_reserved(taken), "{taken}");
            assert_eq!(
                refuse_reserved(taken).expect_err(taken).code,
                "tenant.name_reserved"
            );
        }
        for free in ["acme", "demolab", "administration", "apiary"] {
            assert!(!name_reserved(free), "{free}");
        }
    }
}
