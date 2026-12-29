//! How often one caller may be turned away at the door.
//!
//! Every refused sign-in is an entry in the audit chain, which is append-only
//! and travels in every takeout, and every one of them made the server check a
//! password — argon2id, slow on purpose. The lockout did not stop a stranger:
//! it counts wrong passwords for one account, and somebody typing a new address
//! each time never reaches it. So the chain grew by one entry per request, for
//! as long as anybody cared to send them.
//!
//! The door now counts what it turns away **per caller**, in the workspace's
//! own database — a count kept in one process's memory is doubled by a second
//! server and cleared by a restart (ADR 0010). Past `REFUSALS` in a quarter of
//! an hour a caller is answered `auth.too_many_attempts`, with nothing checked
//! and nothing written, until the quarter turns.
//!
//! Per caller rather than per workspace, because a limit on the whole door is a
//! way for a stranger to keep everybody out of it. A caller is its address, and
//! the count keeps a digest of that rather than the address: it has to know the
//! same caller when it comes back, not who they are. The digest is an HMAC
//! under a secret the server works out from its own password and never
//! writes down, and the day (`Handle::door_digest`): a plain SHA-256 of an
//! IPv4 address is undone in minutes by trying every address, which made it
//! the address (yerly, 2026-10-05). A count lives for its quarter of an hour:
//! anything older is ignored and removed whenever the table is read or
//! written, and no takeout or nightly backup carries the table's rows
//! (`KEPT_OUT`).

use chrono::{DateTime, Utc};

use crate::db::{Handle, WeakHandle};
use crate::error::{AppError, Result};

/// How many times one caller may be turned away in one window. Above the
/// lockout's five, so that somebody locking themselves out is told that rather
/// than this; low enough that a stranger adds a few dozen entries an hour.
pub const REFUSALS: i64 = 20;

/// The window, in minutes: the lockout's own quarter of an hour.
pub const WINDOW_MINUTES: i64 = 15;

/// The window a moment falls in, as its first second.
pub fn window_of(now: DateTime<Utc>) -> DateTime<Utc> {
    let seconds = WINDOW_MINUTES * 60;
    let start = now.timestamp() - now.timestamp().rem_euclid(seconds);
    DateTime::from_timestamp(start, 0).unwrap_or(now)
}

/// The tables whose rows no takeout carries: counts of callers, which hold a
/// digest of somebody's address and mean nothing a quarter of an hour later,
/// the keys writes were sent with (`once.rs`), and a model provider's key,
/// sealed under this server's key and asked for again where a takeout is
/// restored (spec 033), and the calls a lending spent an hour, which mean
/// nothing an hour later. Their definitions travel; their rows do not.
pub const KEPT_OUT: [&str; 38] = [
    // A running import belongs to its source process, never a restored copy.
    "_backfill_import",
    // The row two owners who leave at once collide on. A copy needs none.
    "owner_leaving",
    "door_count",
    "call_count",
    // How many letters one sender handed this hour (spec 195). A digest of
    // an address, which means nothing an hour later.
    "inbound_count",
    // A forgotten-password token, and how often one was asked for. Both mean
    // nothing an hour later, and a restored copy must not keep a live token
    // (spec 178).
    "password_reset",
    "password_reset_count",
    // A passkey challenge is single-use and expires in five minutes (spec 206).
    "passkey_ceremony",
    "retry_key",
    "agent_key",
    "lending_use",
    // A single sign-on provider's client secret, sealed as a model's key is,
    // and the `state`s of the sign-ins that came back, which mean nothing ten
    // minutes later (spec 074).
    "sso_secret",
    "sso_spent",
    // The password of a mail server the owner entered, sealed the same way
    // (spec 076).
    "mail_secret",
    // A workspace mailbox password, sealed the same way (spec 178). A restore
    // elsewhere asks the owner for it again.
    "mail_box_secret",
    // A Gmail or Outlook refresh token, sealed the same way (spec 178, B45).
    "mail_oauth",
    // One person's refresh token, sealed the same way (spec 178). A restore
    // elsewhere asks them to connect again.
    "person_oauth",
    // A signing certificate's private key, sealed the same way (spec 178).
    // A restore elsewhere asks the owner to store the certificate again.
    "signing_certificate_secret",
    // A directory's service password, sealed the same way (spec 178, B53).
    "ldap_secret",
    // A Web Push signing key, and a browser's auth secret, sealed the same
    // way (spec 178, B47).
    "push_secret",
    "push_auth",
    // The digests of the links a workspace handed out (spec 076): a link
    // opens only while its digest is here, and a copy restored elsewhere,
    // under another server's secret, opens none of them anyway.
    "shared_link",
    // Two people's conversations (spec 077): messaging between employees,
    // which no takeout carries, so the business is never handed every one of
    // them at once (A33, under the KVKK Board's principle decision
    // 2026/2035). A record's conversation is the work's record, and goes.
    "chat",
    "chat_message",
    "chat_reader",
    // A group channel's messages (spec 178, B41): work between colleagues,
    // kept out of a takeout as two people's are, and gone past the retention
    // an admin set.
    "channel",
    "channel_message",
    "channel_member",
    // A person's conversations with the assistant and what it remembers of
    // them (spec 095): theirs alone, which an owner does not read, so no
    // takeout hands them over either.
    "agent_conversation",
    "agent_turn",
    "agent_memory",
    // The company model's counts (spec 148): shape only, and the company's,
    // not something a workspace carries away.
    "company_model_usage",
    // The leak guard's refusals (spec 148): which kind of value was found and
    // the day, never the value.
    "agent_incident",
    // The secret the door's pseudonyms are made with, which beside the
    // pseudonyms it made would undo them; a restored workspace makes its own
    // (a security audit, 2026-10-11).
    "door_key",
    // A secret being set up, which means nothing once its session ends
    // (spec 080).
    "authenticator_setup",
    // WhatsApp's access token, App Secret and verify token, sealed as a
    // mail password is (spec 175). The CRM module owns the table.
    "crm_whatsapp_secret",
    // An iyzico key and secret, sealed (spec 185). The payment module owns
    // the table. Definitions travel; the row does not.
    "payment_secret",
    // The alert reader's argon2 hash (spec 177). The table's definition
    // travels; a restore defines the record again from the server's password.
    "alert_reader",
];

/// One caller in one window: the window first, so that a day's worth sorts
/// together, and the caller as that day's digest.
fn key_of(handle: &Handle, client: &str, since: DateTime<Utc>) -> String {
    format!(
        "{}-{}",
        since.timestamp(),
        handle.door_digest(since.date_naive(), client)
    )
}

/// One more attempt by this caller, counted before it is checked, and
/// whether the caller is shut out: past `REFUSALS` in this window it is
/// refused here, before anything slow is done for it (spec 080). A right one
/// is taken back with `came_in`, given the same `now`; a wrong one stays
/// counted, as `turned_away` would have counted it.
///
/// `is_shut` reads the count before the slow check and `turned_away` writes it
/// after, so a burst from one caller was never turned away: two hundred wrong
/// codes at once in the console, none refused (a security audit,
/// 2026-10-11). Counted first, the twenty-first of them is.
pub async fn attempt(handle: &Handle, client: &str, now: DateTime<Utc>) -> Result<bool> {
    let since = window_of(now);
    let mut response = handle
        .guarded(
            "UPSERT type::record('door_count', $key)
                 SET since = type::datetime($since), refused = (refused ?? 0) + 1
                 RETURN VALUE refused",
        )
        .bind("key", key_of(handle, client, since))
        .bind("since", since.to_rfc3339())
        .run()
        .await?;
    counted_in(handle);
    let counted: Vec<i64> = response.take(0)?;
    Ok(counted.first().copied().unwrap_or(0) > REFUSALS)
}

/// A right attempt taken back: what `attempt` counted for it, in the window
/// of the same `now`. Twenty people behind one address signing in every
/// morning are not shut out by their own right passwords.
pub async fn came_in(handle: &Handle, client: &str, now: DateTime<Utc>) -> Result<()> {
    let since = window_of(now);
    handle
        .guarded(
            "UPDATE type::record('door_count', $key)
                 SET refused = math::max([0, (refused ?? 1) - 1])",
        )
        .bind("key", key_of(handle, client, since))
        .run()
        .await?;
    Ok(())
}

/// Whether this caller has been turned away `REFUSALS` times in this window.
/// It reads this window's row and nothing else: a row of a window gone by
/// has another key, so it is never counted, and it is never cleared here
/// either — a request writes only its own row (`sweep`).
///
/// With `turned_away` after the check, it does not hold under a burst: every
/// request of one reads the count before any of them writes it. A check
/// worth guessing at counts with `attempt` and `came_in` instead (spec 080);
/// these two stay for the products that call them.
pub async fn is_shut(handle: &Handle, client: &str, now: DateTime<Utc>) -> Result<bool> {
    let since = window_of(now);
    let mut response = handle
        .conn()
        .query("SELECT VALUE refused FROM type::record('door_count', $key)")
        .bind(("key", key_of(handle, client, since)))
        .await
        .map_err(AppError::from)?;
    let refused: Vec<i64> = response.take(0).map_err(AppError::from)?;
    counted_in(handle);
    Ok(refused.first().copied().unwrap_or(0) >= REFUSALS)
}

/// One more time this caller was turned away: its own row, and nothing else.
pub async fn turned_away(handle: &Handle, client: &str, now: DateTime<Utc>) -> Result<()> {
    let since = window_of(now);
    handle
        .guarded(
            "UPSERT type::record('door_count', $key)
                 SET since = type::datetime($since), refused = (refused ?? 0) + 1",
        )
        .bind("key", key_of(handle, client, since))
        .bind("since", since.to_rfc3339())
        .run()
        .await?;
    counted_in(handle);
    Ok(())
}

/// One more call by a caller the door counts every call of, and a refusal
/// when it is past `most` in this window (spec 032).
///
/// What `turned_away` is for refusals, this is for answers: a stranger reading
/// what a product opens to anybody, counted by address, and a guest at a
/// table, counted by their pass — never by address, because everybody at a
/// restaurant shares its Wi-Fi, and one guest tapping too fast must not shut
/// out the rest. `who` says which: `public:<address>` or `guest:<pass>`. Kept
/// as a digest, like the refusals, in the workspace's own database so that two
/// servers count together, and for its quarter of an hour.
pub async fn called(handle: &Handle, who: &str, most: u32, now: DateTime<Utc>) -> Result<()> {
    let since = window_of(now);
    let mut response = handle
        .guarded(
            "UPSERT type::record('call_count', $key)
                 SET since = type::datetime($since), calls = (calls ?? 0) + 1
                 RETURN VALUE calls",
        )
        .bind("key", key_of(handle, who, since))
        .bind("since", since.to_rfc3339())
        .run()
        .await?;
    counted_in(handle);
    let calls: Vec<i64> = response.take(0)?;
    if calls.first().copied().unwrap_or(0) > i64::from(most) {
        let left = WINDOW_MINUTES - (now - since).num_minutes();
        return Err(AppError::too_many("door.slow_down").with("minutes", left.max(1)));
    }
    Ok(())
}

/// How often a server clears the counts of windows gone by, in every
/// workspace it has counted in. With the window itself, the longest a count
/// is kept: well inside the day XL's, Yerly's and Plus's privacy pages
/// promise ("a counter that cannot be turned back into an address is kept at
/// most a day and goes in no backup").
pub const SWEEP_SECONDS: u64 = 15 * 60;

/// The workspaces this process has counted in, by connection and database,
/// for its sweeper. Weakly: the pool decides when a connection closes, and a
/// closed one is simply not swept (spec 209: a strong handle here kept every
/// test's in-memory database for the life of the process).
type Counted = std::collections::HashMap<(usize, String), WeakHandle>;
static COUNTED: std::sync::LazyLock<std::sync::Mutex<Counted>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Counted::new()));
static SWEEPER: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// Remember a workspace this process counts in, and start its one sweeper
/// the first time anything is counted.
///
/// The counts of windows gone by used to be deleted on every request's way,
/// in its own transaction: the delete reads the whole table, so a request
/// counting at the same moment as another was answered `db.conflict` before
/// it did anything — two people signing in together, guests at one table
/// asking together (Yerly, 2026-10-06, on its pin since 48573cc). A request
/// writes its own row now, and one task per server clears the rest.
/// Drop the handles this process kept for one database's door counts, so an
/// idle workspace's connection can actually close (spec 154). The next request
/// counts itself in again.
pub fn forget_counts(database: &str) {
    if let Ok(mut all) = COUNTED.lock() {
        all.retain(|(_, name), _| name != database);
    }
}

/// How many door-count handles this process still holds on an open
/// connection, which a test or a rehearsal counts (spec 151).
pub fn counted() -> usize {
    COUNTED
        .lock()
        .map(|all| all.values().filter(|kept| kept.is_open()).count())
        .unwrap_or(0)
}

/// How many of those handles are for one database.
pub fn counted_for(database: &str) -> usize {
    COUNTED
        .lock()
        .map(|all| {
            all.iter()
                .filter(|((_, name), kept)| name == database && kept.is_open())
                .count()
        })
        .unwrap_or(0)
}

pub(crate) fn counted_in(handle: &Handle) {
    if let Ok(mut all) = COUNTED.lock() {
        let key = (handle.connection_id(), handle.database().to_string());
        if !all.contains_key(&key) {
            // A new connection: the closed ones are let go here, once per
            // connection rather than once per request.
            all.retain(|_, kept| kept.is_open());
            all.insert(key, handle.downgrade());
        }
    }
    SWEEPER.get_or_init(|| {
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async {
                let every = std::time::Duration::from_secs(SWEEP_SECONDS);
                loop {
                    tokio::time::sleep(every).await;
                    let handles: Vec<Handle> = COUNTED
                        .lock()
                        .map(|all| all.values().filter_map(WeakHandle::upgrade).collect())
                        .unwrap_or_default();
                    for handle in handles {
                        if let Err(err) = sweep(&handle, Utc::now()).await {
                            tracing::debug!(
                                code = err.code,
                                "a sweep of the door's counts will run again"
                            );
                        }
                    }
                }
            });
        }
    });
}

/// The counts of every window before this one, and the retry keys older than
/// a day (`once.rs`), removed: the sweeper's work, never a request's. A sweep that collides with a request's count is simply
/// run again at the next turn.
///
/// The codes mailed to an outside learner are rows of the trainings module,
/// kept ten minutes and deleted when they are spent; one nobody answered is
/// taken here, so a stranger cannot grow that table by asking.
pub async fn sweep(handle: &Handle, now: DateTime<Utc>) -> Result<()> {
    let since = window_of(now);
    handle
        .conn()
        .query(
            "DELETE door_count WHERE since_ns < time::nano(type::datetime($since));
             DELETE call_count WHERE since_ns < time::nano(type::datetime($since));
             DELETE retry_key WHERE at_ns < time::nano(type::datetime($day_ago));
             -- A workspace as a connector (spec 036): a program nobody
             -- consented to within a day, requests and codes long past their
             -- end, refresh tokens past theirs or spent a day ago.
             DELETE oauth_client WHERE used_at = NONE AND created_at < type::datetime($day_ago);
             DELETE oauth_request WHERE expires_at < type::datetime($day_ago);
             DELETE oauth_code WHERE expires_at < type::datetime($day_ago);
             DELETE oauth_refresh WHERE expires_at < type::datetime($now)
                 OR (spent_at != NONE AND spent_at < type::datetime($day_ago));
             -- The `state`s of single sign-ins whose end is a day gone
             -- (spec 074).
             DELETE sso_spent WHERE expires_at < type::datetime($day_ago);",
        )
        .bind(("since", since.to_rfc3339()))
        .bind(("day_ago", (now - chrono::TimeDelta::days(1)).to_rfc3339()))
        .bind(("now", now.to_rfc3339()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    // The codes mailed to an outside learner (trainings, spec 179): ten
    // minutes each, deleted when they are spent, and this takes the ones
    // nobody answered. The table belongs to the module, so it is only there
    // where the module is on.
    if carries(handle, "course_learner_code").await? {
        handle
            .conn()
            .query("DELETE course_learner_code WHERE expires_at < type::datetime($now);")
            .bind(("now", now.to_rfc3339()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    }
    Ok(())
}

/// Whether this database carries a table. A table a module owns is there only
/// where the module is on, and a statement naming one that is not would fail the
/// whole sweep.
async fn carries(handle: &Handle, table: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("INFO FOR DB")
        .await
        .map_err(AppError::from)?;
    let info: Option<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    Ok(info
        .as_ref()
        .and_then(|info| info.get("tables"))
        .and_then(|tables| tables.get(table))
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn a_window_is_the_quarter_of_an_hour_a_moment_falls_in() {
        let at = |h, m, s| {
            Utc.with_ymd_and_hms(2026, 9, 23, h, m, s)
                .single()
                .expect("a moment")
        };
        assert_eq!(window_of(at(18, 44, 59)), at(18, 30, 0));
        assert_eq!(window_of(at(18, 45, 0)), at(18, 45, 0));
        assert_eq!(window_of(at(0, 0, 1)), at(0, 0, 0));
    }
}
