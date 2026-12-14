//! Who signed up for the hosted service, and the limits on it (spec 084).
//!
//! A workspace made by sign-up leaves one row here, in the platform's
//! database: its key, the tax number, email domain, the version of the terms and the
//! privacy notice its owner accepted, when, and a pseudonym of the address
//! that signed up — never the address, which lives in the workspace as its
//! owner's account. The pseudonym is keyed with a secret of this database's
//! own, so a list of addresses cannot be tried against it elsewhere.
//!
//! The limits are rules over several rows: one workspace per address, a few
//! per company domain, a few new ones a day on the whole server. A read takes
//! part in no conflict, so two sign-ups at once would both count four and
//! both make the fifth. Guard: every reservation first writes the server's one
//! `sign_up_turn` row in its own transaction (as `entitlement::TAKE_TURN`
//! does for a workspace's modules), so of two at once one goes again and
//! counts what the other wrote. Measured in the platform's
//! `tests/sign_up.rs`, with a pause inside the transaction.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use surrealdb::types::SurrealValue;

use crate::db::{Db, Handle};
use crate::error::{AppError, Result};

/// How many workspaces one company domain may sign up for by itself; more
/// asks the team (spec 084).
pub const PER_DOMAIN: i64 = 3;

/// How many new workspaces one server makes in a day to start, a server
/// setting (`XLARGE_SIGN_UPS_PER_DAY`): each is a certificate, and Let's
/// Encrypt gives about fifty new ones a week for all of `yerly.app`.
pub const PER_DAY: i64 = 5;

/// How long the row of a workspace that was deleted is kept, so the day's
/// count still holds it: a day, and the sweep's next pass.
const DELETED_KEPT_DAYS: i64 = 2;

/// What one sign-up asks for.
#[derive(Debug, Clone)]
pub struct Asked {
    /// The new workspace's key.
    pub tenant: String,
    /// The address that signed up, lower case.
    pub email: String,
    /// The company's domain, the part of the address after `@`.
    pub domain: String,
    /// Validated number, with the original spelling for foreign VAT numbers.
    pub tax_number: String,
    pub free_mail: bool,
    pub plans: bool,
    /// The version of the terms and the privacy notice accepted.
    pub terms: String,
}

/// The limits a server keeps.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub per_day: i64,
    pub per_domain: i64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_day: PER_DAY,
            per_domain: PER_DOMAIN,
        }
    }
}

/// The checks, the same at the code and at the reservation: the name free,
/// the address and the domain within their limits, the day not full. A
/// workspace that was deleted frees its address and its place in the
/// domain's count, and stays in the day's.
macro_rules! checks {
    () => {
        "LET $gone = (SELECT VALUE key FROM tenant WHERE state = 'deleted');
         IF array::len(SELECT VALUE id FROM tenant WHERE key = $tenant) > 0
             OR array::len(SELECT VALUE id FROM sign_up WHERE tenant = $tenant) > 0 {
             THROW '{\"code\":\"sign_up.name_taken\",\"field\":\"workspace\"}';
         };
         IF array::len(SELECT VALUE id FROM sign_up
                 WHERE address = $address AND tenant NOTINSIDE $gone) > 0 {
             THROW '{\"code\":\"sign_up.address_taken\",\"field\":\"email\"}';
         };
         IF !$free_mail AND array::len(SELECT VALUE id FROM sign_up
                 WHERE domain = $domain AND tenant NOTINSIDE $gone) >= $per_domain {
             THROW string::concat('{\"code\":\"sign_up.domain_full\",\"field\":\"email\",',
                 '\"params\":{\"most\":\"', <string>$per_domain, '\"}}');
         };
         IF array::len(SELECT VALUE id FROM sign_up
                 WHERE at > <datetime>$now - 1d) >= $per_day {
             THROW '{\"code\":\"sign_up.day_full\"}';
         };
         LET $trial = $plans AND array::len(SELECT VALUE id FROM business_trial
             WHERE tax_key = $tax_key OR (!$free_mail AND domain = $domain) LIMIT 1) = 0;
        "
    };
}

/// Whether a sign-up could be made now: the checks, writing nothing.
const CHECK: &str = concat!(checks!(), "RETURN $trial;");

/// The server's turn, which every reservation takes first.
macro_rules! take_turn {
    () => {
        "UPSERT sign_up_turn:server SET turns = (turns ?? 0) + 1;\n"
    };
}

/// The turn, as `RESERVE` begins with it.
pub const TAKE_TURN: &str = take_turn!();

/// The server's turn, the checks, and the row: one transaction.
pub const RESERVE: &str = concat!(
    take_turn!(),
    checks!(),
    "CREATE sign_up SET tenant = $tenant, address = $address, domain = $domain,
         terms = $terms, at = <datetime>$now, tax_number = $tax_number;
     IF $trial {
         CREATE type::record('business_trial', $tenant) SET tax_key = $tax_key,
             domain = IF $free_mail { NONE } ELSE { $domain };
     };
     RETURN $trial;"
);

/// Whether this sign-up could be made now, before a code is sent: the same
/// checks the reservation makes, so a person hears "taken" before they wait
/// for a mail. A successful result says whether the trial is available.
pub async fn could(db: &Db, asked: &Asked, limits: Limits) -> Result<bool> {
    run(db, CHECK, asked, limits).await
}

/// Take the new workspace's place: the row written, in one transaction with
/// the checks, before the workspace is made. `release` gives it back when the
/// making fails. Returns whether this reservation claimed a trial.
pub async fn reserve(db: &Db, asked: &Asked, limits: Limits) -> Result<bool> {
    run(db, RESERVE, asked, limits).await
}

/// Run one of the bodies above with a sign-up's values.
async fn run(db: &Db, body: &str, asked: &Asked, limits: Limits) -> Result<bool> {
    let platform = db.platform().await?;
    let secret = server_secret(&platform).await?;
    let address = pseudonym(&secret, &asked.email);
    let normalized: String = asked
        .tax_number
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '.'))
        .collect();
    let tax_key = pseudonym(&secret, &format!("tax:{normalized}"));
    let now: DateTime<Utc> = db.clock().now();
    platform
        .guarded(body)
        .bind("tenant", &asked.tenant)
        .bind("address", address)
        .bind("domain", asked.domain.trim().to_lowercase())
        .bind("terms", &asked.terms)
        .bind("free_mail", asked.free_mail)
        .bind("plans", asked.plans)
        .bind("tax_number", &asked.tax_number)
        .bind("tax_key", tax_key)
        .bind("now", now)
        .bind("per_day", limits.per_day)
        .bind("per_domain", limits.per_domain)
        .run()
        .await?
        .answer::<Option<bool>>()?
        .ok_or_else(|| AppError::internal("db.unreachable"))
}

/// Give a place back: the workspace could not be made.
pub async fn release(db: &Db, tenant: &str) -> Result<()> {
    db.platform()
        .await?
        .guarded("DELETE sign_up WHERE tenant = $tenant; DELETE type::record('business_trial', $tenant);")
        .bind("tenant", tenant)
        .run().await?;
    Ok(())
}

/// How many new workspaces were made in the last day: the front page says
/// when the day is full before anybody fills the form.
pub async fn today(db: &Db) -> Result<i64> {
    let mut response = db
        .platform()
        .await?
        .conn()
        .query("RETURN array::len(SELECT VALUE id FROM sign_up WHERE at > <datetime>$now - 1d)")
        .bind(("now", db.clock().now()))
        .await
        .map_err(AppError::from)?;
    let count: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(count.unwrap_or(0))
}

/// The version of the terms a workspace's owner accepted when it signed up,
/// if it did.
pub async fn terms_of(db: &Db, tenant: &str) -> Result<Option<String>> {
    let mut response = db
        .platform()
        .await?
        .conn()
        .query("SELECT VALUE terms FROM sign_up WHERE tenant = $tenant LIMIT 1")
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?;
    let terms: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(terms.into_iter().next())
}

/// A workspace made by signing up, as the company door lists it (spec 085):
/// its key, when, and the terms accepted. Never the pseudonym, nor the
/// domain.
#[derive(Debug, Clone, Deserialize, SurrealValue)]
pub struct SignedUp {
    pub tenant: String,
    pub terms: String,
    pub at: DateTime<Utc>,
}

/// A page of sign-ups, newest first: those before `before` (when, and the
/// key to break a tie), `most` of them.
pub async fn page(
    db: &Db,
    before: Option<(DateTime<Utc>, String)>,
    most: usize,
) -> Result<Vec<SignedUp>> {
    let (at, tenant) = before.map_or((None, None), |(at, tenant)| (Some(at), Some(tenant)));
    let mut response = db
        .platform()
        .await?
        .conn()
        .query(
            "SELECT tenant, terms, at FROM sign_up
             WHERE $at = NONE OR at < <datetime>$at OR (at = <datetime>$at AND tenant > $tenant)
             ORDER BY at DESC, tenant ASC LIMIT $most",
        )
        .bind(("at", at))
        .bind(("tenant", tenant))
        .bind(("most", most))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Forget the rows of workspaces deleted more than a day ago: their address
/// and domain counted for nothing already, and the day's count is past them.
pub async fn sweep(db: &Db) -> Result<()> {
    db.platform()
        .await?
        .conn()
        .query(
            "LET $gone = (SELECT VALUE key FROM tenant WHERE state = 'deleted');
             DELETE sign_up WHERE tenant INSIDE $gone AND at < <datetime>$now - <duration>$kept;",
        )
        .bind(("now", db.clock().now()))
        .bind(("kept", format!("{DELETED_KEPT_DAYS}d")))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// Keyed comparison for an address or a normalized tax number.
fn pseudonym(secret: &str, value: &str) -> String {
    let keyed = [secret, "\n", value.trim().to_lowercase().as_str()].concat();
    ["a_", &crate::identity::digest_of(&keyed)[..32]].concat()
}

/// The server's key for those pseudonyms, made the first time it is asked for.
///
/// Read, and written only while it is missing. An `UPSERT` on every sign-up
/// wrote the one row each time, outside any retry, so two servers reserving
/// at once collided on it and a person was answered `db.conflict`: one of
/// eight in every round of `just rehearse sign-up` (2026-10-14, spec 137). Of
/// two servers making it at once, the second's `CREATE` finds the row there,
/// and it reads the first's.
async fn server_secret(platform: &Handle) -> Result<String> {
    for _ in 0..2 {
        let mut found = platform
            .conn()
            .query("SELECT VALUE secret FROM sign_up_key:server")
            .await
            .map_err(AppError::from)?;
        let found: Vec<String> = found.take(0).map_err(AppError::from)?;
        if let Some(secret) = found.into_iter().next() {
            return Ok(secret);
        }
        let (fresh, _) = crate::identity::new_link_secret();
        let made = platform
            .conn()
            .query("CREATE sign_up_key:server SET secret = $fresh RETURN VALUE secret")
            .bind(("fresh", fresh))
            .await
            .and_then(|response| response.check());
        if let Ok(mut made) = made {
            let made: Option<String> = made.take(0).map_err(AppError::from)?;
            if let Some(secret) = made {
                return Ok(secret);
            }
        }
    }
    Err(AppError::internal("sign_up.no_key"))
}
