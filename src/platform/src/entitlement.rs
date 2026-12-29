//! What a tenant may use, and the rule that nothing is assumed.
//!
//! No row means denied. That is the whole design: a module nobody granted
//! cannot be called, whether the call arrives from a button, an agent or a
//! script, and a build that ships a new module does not quietly hand it to
//! every customer who already had a login.
//!
//! The rows live in the platform database rather than inside the tenant, so a
//! hosted customer cannot grant themselves what they have not paid for. A
//! self-hoster holds both databases and grants themselves everything with one
//! command, which is exactly the freedom the community edition promises.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::{Db, Handle};
use crate::error::{AppError, Result};

mod build;
pub(crate) use build::owner_among;
pub use build::{ModuleFact, ask_the_build};

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Entitlement {
    pub tenant: String,
    pub module: String,
    pub enabled: bool,
    /// Still open to read, and closed to every write (spec 145). A module
    /// the trial did not keep stays like this for ninety days.
    pub read_only: bool,
    pub note: Option<String>,
    pub until: Option<DateTime<Utc>>,
    pub granted_at: DateTime<Utc>,
}

impl Entitlement {
    /// Whether this row allows the module right now. A row that is switched off
    /// or has run out is a row, and it still means no.
    pub fn is_live(&self) -> bool {
        self.is_live_at(Utc::now())
    }

    /// Evaluate this grant at a specific instant without changing its term.
    pub fn is_live_at(&self, at: DateTime<Utc>) -> bool {
        self.enabled && self.until.is_none_or(|until| until > at)
    }
}

const FIELDS: &str =
    "tenant, module, enabled, read_only ?? false AS read_only, note, until, granted_at";
/// What a write returns: it has just set `read_only`, so the column is there.
const RETURNED: &str = "tenant, module, enabled, read_only, note, until, granted_at";

/// The names that belong to the platform itself rather than to a module.
///
/// Signing in, seeing who is here, and knowing what a code means are not things
/// a customer subscribes to. Without this a tenant with no rows at all could
/// not sign in to find out that it has no rows at all.
///
/// A name that is neither here nor a module in the build is an action refused
/// for everybody, for ever, complaining about a module nobody has heard of.
/// `events.drain` was exactly that for a night — written, registered, and never
/// run once. `every_action_in_this_build_belongs_to_something_a_workspace_can_be_granted`
/// is what says so now, at build time rather than in a log somebody has to be
/// reading.
pub const PLATFORM: [&str; 43] = [
    // A report somebody asks for is not one module's (spec 038): every
    // product's people ask, and its leaders answer.
    "reports",
    // A structured report a person asks for in words (spec 148, part D): the
    // sources are the modules', the action is every workspace's.
    "report",
    // The mail a workspace sends (spec 076): every product's, through one
    // outbox.
    "mail",
    // The chain read back (spec 008): every workspace has one (ADR 0011), and a
    // chain only the database could read would be one nobody could vouch for.
    "audit",
    "auth",
    "identity",
    "tenant",
    "platform",
    "notify",
    "alerts",
    "jobs",
    "series",
    "files",
    "shell",
    "events",
    // Approvals are the platform's, not a module's: every module that gates
    // anything gates it through the same primitive, and a workspace that could
    // be granted "products" and not "approvals" would be one where a policy
    // could be written and never enforced.
    "approvals",
    // Whose name is on the paper. Every printed page this product makes
    // carries it, whichever module produced the rows, so it is no more a
    // module's than the page size is.
    "branding",
    // Loading a spreadsheet is the platform's too: it acts through each
    // module's own form and action, so what a workspace may load is what it
    // may make by hand, and nothing more.
    "imports",
    // Webhooks carry whatever event a module writes to the outbox (spec 023);
    // what reaches an address is what the workspace's modules wrote.
    "webhooks",
    // A key acts as a person in whatever the workspace has (spec 023).
    "apikeys",
    // Erasing a person's data is one path for every module that holds any
    // (spec 030): a workspace that could be granted partners and not erasure
    // would hold people it had no way to let go of.
    "erasure",
    // Which model a workspace's agent talks to, and how much it is shown
    // (spec 033): the owner's settings, whatever modules the workspace has.
    "agents",
    // One month of every dated thing (spec 111): every module's dates,
    // whichever modules the workspace has, asked as the person.
    "calendar",
    // How to do things here (spec 036): every workspace reads the articles
    // for the modules it has, and the bubble's own words are nobody's module.
    "help",
    // Writing to yerly.tech's team, from any workspace whose server the
    // console reads (spec 036).
    "support",
    // People talking (spec 077): a record's conversation is for whoever may
    // read the record, and two people's for the two, in any workspace.
    "talk",
    // The workspace's own set-up (spec 081): which of the build's modules it
    // has, what kind of business it is, and its menu. Not a module, or a
    // workspace that switched it off could never switch anything on again.
    "workspace",
    // The owner's note on a module's screens (spec 131): on any module the
    // workspace has, so nobody's module itself.
    "module_notes",
    // Fields of the workspace's own on any kind of record, and the tables of
    // rules that answer them and the tiers (spec 134): on whichever modules
    // the workspace has, so nobody's module itself.
    "fields",
    "rules",
    // A workspace's own scripts (spec 135): the engine is a crate, the
    // actions are the platform's, off until the server says (`XLARGE_SCRIPTS`).
    "scripts",
    // A short link and how often it was opened (spec 178): every workspace's,
    // and not a module a customer is granted.
    "links",
    // A rating of a record (spec 178): a link in a mail, one score, a report.
    // Every workspace's, and not a module a customer is granted.
    "rating",
    // An activity on a record, and a person's own to-do (spec 178): every
    // workspace's, and not a module a customer is granted.
    "activities",
    // Grouping or pivoting a list the person may already read (spec 178):
    // every workspace's, and not a module a customer is granted.
    "views",
    // A filter one person saved, or one a manager shared (spec 178): every
    // workspace's, and not a module a customer is granted.
    "filters",
    // A dashboard of cards over lists the person may already read (spec 178):
    // every workspace's, and not a module a customer is granted. The ready
    // ones name modules, and that list lives in the server, not here.
    "dashboards",
    // A rule that runs an action when something happens (spec 178): every
    // workspace's, and not a module a customer is granted.
    "automation",
    // Who is here (spec 178): this process, for the session, not a module a
    // customer is granted.
    "presence",
    // Goals, challenges, badges and a leaderboard (spec 178): every
    // workspace's, and not a module a customer is granted.
    "gamification",
    // Asking a manager to turn a module on (spec 178): every workspace's,
    // and not a module a customer is granted. The modules screen stays the
    // owner's; this is only the request.
    "install",
    // A workspace's signing certificates (spec 178): PEM, the private key
    // sealed, not a module a customer is granted. PKCS#12 is not read.
    "certificate",
    // The words of every module (spec 195): every workspace's, and not a
    // module a customer is granted.
    "words",
];

pub fn is_platform(module: &str) -> bool {
    PLATFORM.contains(&module)
}

/// The module an action belongs to: everything before the first dot.
pub fn module_of(action: &str) -> &str {
    action.split('.').next().unwrap_or(action)
}

/// Modules this server holds back from every workspace, whatever it was
/// granted: set at boot from the server's settings (Yerly Tech, 2026-10-14:
/// the counter sale behind `XLARGE_POS`, off unless the server says).
static HELD_BACK: std::sync::RwLock<BTreeSet<String>> = std::sync::RwLock::new(BTreeSet::new());

/// Hold these modules back from every workspace, or give one back: a module
/// held back is not live anywhere, so its menu, its screens and its actions
/// are not there.
pub fn hold_back(module: &str, held: bool) {
    let mut set = HELD_BACK
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if held {
        set.insert(module.to_string());
    } else {
        set.remove(module);
    }
}

/// Whether this server holds a module back.
pub fn is_held_back(module: &str) -> bool {
    HELD_BACK
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(module)
}

fn held_now() -> BTreeSet<String> {
    HELD_BACK
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// What somebody who names a module this server holds back is told.
pub const NOT_OFFERED: &str = "workspace.not_offered";

/// Refuse a module this server holds back to somebody who names it.
pub fn offered(module: &str) -> Result<()> {
    if is_held_back(module) {
        return Err(AppError::forbidden(NOT_OFFERED).with("module", module));
    }
    Ok(())
}

/// What a write over several modules did.
#[derive(Debug)]
pub struct Written {
    /// The modules it wrote.
    pub wrote: Vec<String>,
    /// Those it left alone, because this server holds them back.
    pub left: Vec<String>,
}

/// The guard every write of a grant below passes, and only `restore` does not:
/// a module this server holds back keeps the row it has, or none, with its
/// terms. What was left alone is remembered for the workspace, so its plan is
/// settled on the day the module is offered (`waited`).
async fn leave_held(platform: &Handle, tenant: &str, modules: &[String]) -> Result<Written> {
    let (left, wrote): (Vec<String>, Vec<String>) =
        modules.iter().cloned().partition(|key| is_held_back(key));
    if !left.is_empty() {
        tracing::info!(tenant, ?left, "modules held back were left as they are");
        platform
            .guarded(
                "UPSERT type::record('entitlement_free', string::concat('waits__', $tenant))
                 SET modules = array::union(modules ?? [], $left);",
            )
            .bind("tenant", tenant)
            .bind("left", &left)
            .run()
            .await?;
    }
    Ok(Written { wrote, left })
}

/// The modules that were held back when this workspace's grants were last
/// decided, or at its last start. Kept beside the server's free list, in a row
/// of the workspace's own.
pub async fn waited(platform: &Handle, tenant: &str) -> Result<BTreeSet<String>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT VALUE modules
             FROM type::record('entitlement_free', string::concat('waits__', $tenant))",
        )
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Vec<String>> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().flatten().collect())
}

/// What waited here is settled, or the workspace has just begun: from now on
/// what this server holds back today waits, and nothing else.
pub async fn settled(platform: &Handle, tenant: &str) -> Result<()> {
    let held = held_now();
    if waited(platform, tenant).await? == held {
        return Ok(());
    }
    platform
        .guarded(
            "LET $row = type::record('entitlement_free', string::concat('waits__', $tenant));
             IF array::len($modules) = 0 { DELETE $row } ELSE { UPSERT $row SET modules = $modules };",
        )
        .bind("tenant", tenant)
        .bind("modules", held)
        .run()
        .await?;
    Ok(())
}

/// Which modules a tenant may use right now: those granted and live, less any
/// that needs one which is not, however many steps away, and less any this
/// server holds back. A module whose dependency's term has ended would
/// otherwise be offered with half of it refusing. Nothing is written for it:
/// the row keeps saying what was granted, and the module is back the moment
/// what it needs is.
///
/// A module held back is taken out by itself, whatever row the workspace has of
/// it: nobody can grant it there, so it is no missing need, and neither is what
/// only it needs. Loyalty names the till among its needs and serves orders,
/// quotes and the shop where the server has no till.
pub async fn live(db: &Db, tenant: &str) -> Result<BTreeSet<String>> {
    live_beside(db, tenant, &held_now()).await
}

/// What was live until this start, the first that offers `offered`.
pub async fn live_before(
    db: &Db,
    tenant: &str,
    offered: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let mut held = held_now();
    held.extend(offered.iter().cloned());
    live_beside(db, tenant, &held).await
}

async fn live_beside(db: &Db, tenant: &str, held: &BTreeSet<String>) -> Result<BTreeSet<String>> {
    let rows = list(db, tenant).await?;
    let mut live = build::with_all_they_need(granted(&rows), held)?;
    live.retain(|module| !held.contains(module));
    Ok(live)
}

/// The modules these rows give right now, each by itself: whether or not what
/// it needs is there too, and whether or not the server holds it back. It is
/// what a switch reads and writes (`switch_off_in`).
pub fn granted(rows: &[Entitlement]) -> BTreeSet<String> {
    rows.iter()
        .filter(|row| row.is_live())
        .map(|row| row.module.clone())
        .collect()
}

/// The live modules a write must not touch. The platform's own names are
/// never among them: a trial's takeout is a write, and it has to work.
pub async fn read_only(db: &Db, tenant: &str) -> Result<BTreeSet<String>> {
    let rows = list(db, tenant).await?;
    Ok(rows
        .into_iter()
        .filter(|row| row.is_live() && row.read_only && !is_platform(&row.module))
        .map(|row| row.module)
        .collect())
}

/// Every row for a tenant, live or not, for an operator to read.
pub async fn list(db: &Db, tenant: &str) -> Result<Vec<Entitlement>> {
    list_in(&db.platform().await?, tenant).await
}

/// `list`, through a handle on the platform's database a request already
/// holds (`Ctx::platform`): the owner's own screen reads it (spec 081).
pub async fn list_in(platform: &Handle, tenant: &str) -> Result<Vec<Entitlement>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM entitlement WHERE tenant = $tenant ORDER BY module ASC"
        ))
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Grant a module to a tenant, or change the grant it already has. Whoever
/// grants one module names it, so one this server holds back is refused.
pub async fn grant(
    db: &Db,
    tenant: &str,
    module: &str,
    note: Option<String>,
    until: Option<DateTime<Utc>>,
) -> Result<Entitlement> {
    grant_in(&db.platform().await?, tenant, module, note, until).await
}

/// `grant`, through a handle on the platform's database: the owner switching
/// a module on from a screen (spec 081).
pub async fn grant_in(
    platform: &Handle,
    tenant: &str,
    module: &str,
    note: Option<String>,
    until: Option<DateTime<Utc>>,
) -> Result<Entitlement> {
    offered(module)?;
    let mut response = platform
        .conn()
        .query(format!(
            "UPSERT type::record('entitlement', $id) SET
                 tenant = $tenant, module = $module, enabled = true,
                 read_only = false, note = $note, until = $until
             RETURN {RETURNED}"
        ))
        .bind(("id", key(tenant, module)))
        .bind(("tenant", tenant.to_string()))
        .bind(("module", module.to_string()))
        .bind(("note", note))
        .bind(("until", until))
        .await
        .map_err(AppError::from)?;
    let row: Option<Entitlement> = response.take(0).map_err(AppError::from)?;
    let row = row.ok_or_else(|| AppError::internal("entitlement.not_written"))?;
    tracing::info!(tenant, module, "module granted");
    Ok(row)
}

/// The restore's own door, and the one write a hold does not stop: the row as
/// the takeout says it was, with its terms, on or off. One this server holds
/// back is still not live here, and waits as the source's did.
pub async fn restore(
    db: &Db,
    tenant: &str,
    module: &str,
    enabled: bool,
    saved: crate::tenant::GrantDetails,
) -> Result<()> {
    db.platform()
        .await?
        .conn()
        .query(
            "UPSERT type::record('entitlement', $id) SET
                 tenant = $tenant, module = $module, enabled = $enabled,
                 read_only = $read_only, note = $note, until = $until",
        )
        .bind(("id", key(tenant, module)))
        .bind(("tenant", tenant.to_string()))
        .bind(("module", module.to_string()))
        .bind(("enabled", enabled))
        .bind(("read_only", saved.read_only))
        .bind(("note", saved.note))
        .bind(("until", saved.until))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// A row for modules that could not be given, so a later start does not take
/// one for a module that has just arrived.
pub async fn keep_off(platform: &Handle, tenant: &str, modules: &[String]) -> Result<Written> {
    let written = leave_held(platform, tenant, modules).await?;
    platform
        .conn()
        .query(
            "FOR $module IN $modules {
                 UPSERT type::record('entitlement', string::concat($tenant, '__', $module)) SET
                     tenant = $tenant, module = $module, enabled = false;
             };",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("modules", written.wrote.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(written)
}

/// Switch a module off for a tenant. The row stays, holding the note and the
/// date, because "this was taken away on that day" is a question with an answer.
pub async fn revoke(db: &Db, tenant: &str, module: &str) -> Result<()> {
    revoke_in(&db.platform().await?, tenant, module).await
}

/// `revoke`, through a handle on the platform's database (spec 081). Whoever
/// revokes one module names it.
pub async fn revoke_in(platform: &Handle, tenant: &str, module: &str) -> Result<()> {
    offered(module)?;
    revoke_each_in(platform, tenant, &[module.to_string()]).await?;
    Ok(())
}

/// Switch off every one of these: what a plan no longer covers.
pub async fn revoke_each_in(
    platform: &Handle,
    tenant: &str,
    modules: &[String],
) -> Result<Written> {
    let written = leave_held(platform, tenant, modules).await?;
    platform
        .conn()
        .query(
            "UPDATE entitlement SET enabled = false
             WHERE tenant = $tenant AND module IN $modules",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("modules", written.wrote.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    tracing::warn!(tenant, modules = ?written.wrote, "modules revoked");
    Ok(written)
}

/// Leave these modules open to read and closed to every write. A module with
/// no row is left alone: only one the workspace already has can be read-only.
pub async fn mark_read_only(
    platform: &Handle,
    tenant: &str,
    modules: &[String],
) -> Result<Written> {
    let written = leave_held(platform, tenant, modules).await?;
    platform
        .conn()
        .query(
            "UPDATE entitlement SET read_only = true
             WHERE tenant = $tenant AND module IN $modules",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("modules", written.wrote.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(written)
}

/// A plan that grants these modules writes in them again.
pub async fn clear_read_only_in(
    platform: &Handle,
    tenant: &str,
    modules: &[String],
) -> Result<Written> {
    let written = leave_held(platform, tenant, modules).await?;
    platform
        .conn()
        .query(
            "UPDATE entitlement SET read_only = false
             WHERE tenant = $tenant AND module IN $modules",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("modules", written.wrote.clone()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(written)
}

/// Keep the free list this server was started with (spec 084), or none: a
/// server of one's own, where every community module is free. Written by the
/// server at its boot and by nothing else, so the operator's commands read
/// what the server serves rather than what their own shell happened to hold.
pub async fn keep_free(db: &Db, modules: Option<&[String]>) -> Result<()> {
    let platform = db.platform().await?;
    match modules {
        Some(modules) => platform
            .conn()
            .query("UPSERT entitlement_free:server SET modules = $modules")
            .bind(("modules", modules.to_vec()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?,
        None => platform
            .conn()
            .query("DELETE entitlement_free:server")
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?,
    };
    Ok(())
}

/// The free list, where the server has one (spec 084).
pub async fn free(db: &Db) -> Result<Option<BTreeSet<String>>> {
    free_in(&db.platform().await?).await
}

/// `free`, through a handle on the platform's database a request holds.
pub async fn free_in(platform: &Handle) -> Result<Option<BTreeSet<String>>> {
    let mut response = platform
        .conn()
        .query("SELECT VALUE modules FROM entitlement_free:server")
        .await
        .map_err(AppError::from)?;
    // The one row's list, or no row at all.
    let rows: Vec<Vec<String>> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .next()
        .map(|modules| modules.into_iter().collect()))
}

/// The turn every switch of one workspace's modules takes first, in the
/// switch's own transaction (spec 081): a write to the workspace's one
/// `entitlement_turn` row. A read takes part in no conflict — measured again
/// on SurrealDB 3.3, `switching_a_module_off_while_another_needing_it_goes_on`
/// — so switching accounting off while somebody switched bank on, which needs
/// it, would pass the check on both sides and leave bank on with no books
/// under it. With this key both sides write, one of them goes again, and it
/// reads what the other did.
macro_rules! take_turn {
    () => {
        "UPSERT type::record('entitlement_turn', $tenant) SET turns = (turns ?? 0) + 1;\n"
    };
}

/// The turn, as `SWITCH_ON` and `SWITCH_OFF` begin with it.
pub const TAKE_TURN: &str = take_turn!();

/// Switching on: the turn, then what was not on yet is written, and answered.
pub const SWITCH_ON: &str = concat!(
    take_turn!(),
    "LET $was = (SELECT VALUE module FROM entitlement
        WHERE tenant = $tenant AND module IN $modules AND enabled = true
            AND (until = NONE OR until > time::now()));
    LET $now = array::complement($modules, $was);
    FOR $module IN $now {
        UPSERT type::record('entitlement', string::concat($tenant, '__', $module)) SET
            tenant = $tenant, module = $module, enabled = true, read_only = false,
            note = $note, until = NONE;
    };
    RETURN $now;"
);

/// Switching off: the turn, then a refusal while a module that is on depends
/// on it, naming the first.
pub const SWITCH_OFF: &str = concat!(
    take_turn!(),
    "LET $needing = (SELECT VALUE module FROM entitlement
        WHERE tenant = $tenant AND module IN $dependents AND enabled = true
            AND (until = NONE OR until > time::now())
        ORDER BY module);
    IF array::len($needing) > 0 {
        THROW string::concat('{\"code\":\"entitlement.needed_by\",',
            '\"params\":{\"module\":\"', $module, '\",\"by\":\"', $needing[0], '\"}}');
    };
    UPDATE type::record('entitlement', string::concat($tenant, '__', $module))
        SET enabled = false;"
);

/// Giving modules (spec 085): the turn, then each written on, those in
/// `$ending` until `$until` and the others for good, the note the console
/// gave. A module already on is written again, so a give changes the end of a
/// grant it already has.
pub const GIVE: &str = concat!(
    take_turn!(),
    "FOR $module IN $modules {
        UPSERT type::record('entitlement', string::concat($tenant, '__', $module)) SET
            tenant = $tenant, module = $module, enabled = true, read_only = false,
            note = $note,
            -- No end binds as null, which is falsy; an end as its text.
            until = IF $module INSIDE $ending AND $until THEN <datetime>$until ELSE NONE END;
    };
    RETURN $modules;"
);

/// Give modules to a workspace in one transaction (spec 085): what the
/// console asked for (`named`), which end at `until` when it is set, and the
/// free modules they need, which do not. The caller worked out the list from
/// the build; this writes it, or nothing where one it names is held back.
pub async fn give_in(
    platform: &Handle,
    tenant: &str,
    modules: &[String],
    named: &[String],
    until: Option<DateTime<Utc>>,
    note: &str,
) -> Result<Written> {
    for module in named {
        offered(module)?;
    }
    let written = leave_held(platform, tenant, modules).await?;
    let mut committed = platform
        .guarded(GIVE)
        .bind("tenant", tenant)
        .bind("modules", &written.wrote)
        .bind("ending", named)
        .bind("until", until)
        .bind("note", note)
        .run()
        .await?;
    let wrote: Vec<String> = committed.answer()?;
    tracing::info!(tenant, given = ?wrote, "modules given");
    Ok(Written { wrote, ..written })
}

/// Switch modules on for a workspace in one transaction (spec 081): a module
/// and everything it depends on, as the caller worked out from the build.
/// Answers the ones that were not on, which are the switches made; one on
/// already keeps its row, its note and its end date as they were.
pub async fn switch_on_in(
    platform: &Handle,
    tenant: &str,
    modules: &[String],
    note: &str,
) -> Result<Written> {
    let written = leave_held(platform, tenant, modules).await?;
    let mut committed = platform
        .guarded(SWITCH_ON)
        .bind("tenant", tenant)
        .bind("modules", &written.wrote)
        .bind("note", note)
        .run()
        .await?;
    let wrote: Vec<String> = committed.answer()?;
    tracing::info!(tenant, switched = ?wrote, "modules switched on");
    Ok(Written { wrote, ..written })
}

/// Switch one module off for a workspace, refused while a module that is on
/// depends on it (spec 081). `dependents` is every module of the build that
/// depends on it; which of them are on is read inside the transaction, after
/// the workspace's turn (`TAKE_TURN`).
pub async fn switch_off_in(
    platform: &Handle,
    tenant: &str,
    module: &str,
    dependents: &[String],
) -> Result<()> {
    offered(module)?;
    platform
        .guarded(SWITCH_OFF)
        .bind("tenant", tenant)
        .bind("module", module)
        .bind("dependents", dependents)
        .run()
        .await?;
    tracing::warn!(tenant, module, "module switched off");
    Ok(())
}

/// One deterministic record id per (tenant, module), so granting the same
/// module twice cannot make two rows that disagree.
fn key(tenant: &str, module: &str) -> String {
    format!("{tenant}__{module}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_is_whatever_comes_before_the_first_dot() {
        assert_eq!(module_of("partners.create"), "partners");
        assert_eq!(module_of("lab.samples.receive"), "lab");
        assert_eq!(module_of("nothing"), "nothing");
    }

    #[test]
    fn signing_in_is_not_something_a_customer_subscribes_to() {
        for action in [
            "auth.sign_in",
            "identity.list",
            "tenant.export",
            "notify.list",
            "alerts.evaluate",
            "jobs.list",
        ] {
            assert!(is_platform(module_of(action)), "{action}");
        }
        assert!(!is_platform("partners"));
        assert!(!is_platform("lab"));
    }

    #[test]
    fn a_grant_that_has_run_out_is_still_a_no() {
        let base = Entitlement {
            tenant: "acme".into(),
            module: "partners".into(),
            enabled: true,
            read_only: false,
            note: None,
            until: None,
            granted_at: Utc::now(),
        };
        assert!(base.is_live(), "no end date means it goes on");

        let expired = Entitlement {
            until: Some(Utc::now() - chrono::Duration::days(1)),
            ..base.clone()
        };
        assert!(!expired.is_live(), "a trial that ended has ended");

        let switched_off = Entitlement {
            enabled: false,
            ..base
        };
        assert!(!switched_off.is_live());
    }
}
