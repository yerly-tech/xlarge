//! A workspace owner's own takeout (spec 082, KVKK and GDPR portability).
//!
//! The owner asks for the whole workspace from a screen and gets the same file
//! the operator's `tenant export` writes, the one `tenant import` restores:
//! made in the background, one at a time on a server, kept seven days, and
//! said on the bell and by mail when it is ready. What no takeout carries
//! stays out (`door::KEPT_OUT`).
//!
//! The rows are the platform's (`owner_takeout`), and the file lives in the
//! store under `takeouts/<workspace>/`, outside the workspace's own files: a
//! takeout kept among them would be carried by the next one, and brought back
//! by a restore. A workspace deleted takes its takeouts with it.
//!
//! One a workspace a day is a rule over several rows, kept by the unique index
//! on the workspace and its day: the second of two asks at once is refused by
//! the statement that writes it (`db.duplicate`, said as `takeout.today`). One
//! at a time follows: a takeout is made in minutes and asked for once a day.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::{Db, Handle};
use crate::error::{AppError, Result};
use crate::files::Store;

/// How long a takeout is kept once it is made.
pub const KEPT_DAYS: i64 = 7;

/// How long a server making a takeout holds it. Past this, the server is
/// taken to have stopped, and another one makes it.
const LEASE_HOURS: i64 = 2;

/// One takeout an owner asked for.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue, PartialEq)]
pub struct Takeout {
    pub id: String,
    pub tenant: String,
    /// The workspace's own day it was asked on.
    pub day: String,
    /// The account that asked, by its id.
    pub asked_by: String,
    pub asked_at: String,
    /// `waiting`, `making`, `ready`, `failed` or `gone`.
    pub state: String,
    /// The lease this server took it with; only its holder may finish it.
    pub lease_until: Option<String>,
    pub made_at: Option<String>,
    /// When the bell and the mail were sent, so a restart tells it again.
    pub told_at: Option<String>,
    /// When it is removed.
    pub until: Option<String>,
    pub bytes: Option<i64>,
    pub files: Option<i64>,
    pub downloads: i64,
}

const FIELDS: &str = "record::id(id) AS id, tenant, day, asked_by, \
     <string> asked_at AS asked_at, state, \
     IF lease_until = NONE THEN NONE ELSE <string> lease_until END AS lease_until, \
     IF made_at = NONE THEN NONE ELSE <string> made_at END AS made_at, \
     IF told_at = NONE THEN NONE ELSE <string> told_at END AS told_at, \
     IF until = NONE THEN NONE ELSE <string> until END AS until, \
     bytes, files, downloads";

/// Where a takeout's file is kept: by the workspace's key, outside its files.
pub fn key_of(tenant: &str, id: &str) -> String {
    format!("{}{id}.xlarge", prefix_of(tenant))
}

fn prefix_of(tenant: &str) -> String {
    format!("takeouts/{tenant}/")
}

/// Ask for a takeout of a workspace, on the workspace's own day: refused when
/// one was asked that day (`takeout.today`) or one is still being made
/// (`takeout.busy`).
pub async fn ask(
    platform: &Handle,
    tenant: &str,
    asked_by: &str,
    day: &str,
    now: DateTime<Utc>,
) -> Result<Takeout> {
    let mut committed = platform
        .guarded(asking())
        .bind("tenant", tenant)
        .bind("day", day)
        .bind("asked_by", asked_by)
        .bind("now", now)
        .run()
        .await
        .map_err(said_today)?;
    let made: Option<Takeout> = committed.answer()?;
    made.ok_or_else(|| AppError::internal("takeout.not_written"))
}

/// What `ask` runs, with `$tenant`, `$day`, `$asked_by` and `$now`: the two
/// checks a person is told about, and the row. The checks read, and a read
/// meets no other writer; the unique index on the workspace and its day is
/// what refuses the second of two at once (`tests/takeout.rs`).
pub fn asking() -> String {
    format!(
        "IF array::len(SELECT VALUE id FROM owner_takeout
                 WHERE tenant = $tenant AND day = $day) > 0 {{
             THROW '{{\"code\":\"takeout.today\"}}';
         }};
         IF array::len(SELECT VALUE id FROM owner_takeout
                 WHERE tenant = $tenant AND state IN ['waiting', 'making']) > 0 {{
             THROW '{{\"code\":\"takeout.busy\"}}';
         }};
         LET $made = CREATE owner_takeout SET tenant = $tenant, day = $day,
             asked_by = $asked_by, asked_at = <datetime>$now, state = 'waiting';
         RETURN (SELECT {FIELDS} FROM $made[0].id)[0];"
    )
}

/// The unique index's refusal, in the takeout's own words, and as the check
/// before it would have said it.
fn said_today(err: AppError) -> AppError {
    if err.code == "db.duplicate" {
        AppError::new("takeout.today")
    } else {
        err
    }
}

/// A workspace's takeouts, the newest first.
pub async fn list(platform: &Handle, tenant: &str) -> Result<Vec<Takeout>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {FIELDS}, asked_at AS at FROM owner_takeout
             WHERE tenant = $tenant ORDER BY at DESC LIMIT 30"
        ))
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One of a workspace's takeouts; another workspace's is not found.
pub async fn one(platform: &Handle, tenant: &str, id: &str) -> Result<Takeout> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('owner_takeout', $id) WHERE tenant = $tenant"
        ))
        .bind(("id", id.to_string()))
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let found: Option<Takeout> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("takeout.not_found"))
}

/// A ready takeout about to be downloaded: counted, and refused once it is
/// gone or past its days.
pub async fn opened(
    platform: &Handle,
    tenant: &str,
    id: &str,
    now: DateTime<Utc>,
) -> Result<Takeout> {
    let mut response = platform
        .conn()
        .query(format!(
            "LET $opened = UPDATE type::record('owner_takeout', $id)
                 SET downloads += 1
                 WHERE tenant = $tenant AND state = 'ready' AND until > <datetime>$now;
             SELECT {FIELDS} FROM $opened[0].id;"
        ))
        .bind(("id", id.to_string()))
        .bind(("tenant", tenant.to_string()))
        .bind(("now", now))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let found: Option<Takeout> = response.take(1).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("takeout.gone"))
}

/// Take the next takeout to make: the oldest waiting one, or one whose server
/// stopped while making it. Each is taken by a write that holds only while it
/// is still free, so of two servers one gets it.
pub async fn claim(platform: &Handle, now: DateTime<Utc>) -> Result<Option<Takeout>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM owner_takeout
             WHERE state = 'waiting' OR (state = 'making' AND lease_until < <datetime>$now)
             ORDER BY asked_at LIMIT 5",
        )
        .bind(("now", now))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let free: Vec<String> = response.take(0).map_err(AppError::from)?;
    for id in free {
        let mut response = platform
            .conn()
            .query(format!(
                "LET $taken = UPDATE type::record('owner_takeout', $id)
                     SET state = 'making', lease_until = <datetime>$now + {LEASE_HOURS}h
                     WHERE state = 'waiting'
                         OR (state = 'making' AND lease_until < <datetime>$now);
                 SELECT {FIELDS} FROM $taken[0].id;"
            ))
            .bind(("id", id))
            .bind(("now", now))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
        let taken: Option<Takeout> = response.take(1).map_err(AppError::from)?;
        if taken.is_some() {
            return Ok(taken);
        }
    }
    Ok(None)
}

/// The takeouts whose owner has not been told yet: ready or failed after a
/// server stopped between finishing one and saying so. The next round tells
/// them again.
pub async fn untold(platform: &Handle) -> Result<Vec<Takeout>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM owner_takeout
             WHERE state IN ['ready', 'failed'] AND told_at = NONE
             ORDER BY made_at LIMIT 50"
        ))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Say that the owner has been told about a takeout, so a restart does not
/// tell them again. Only an untold one is written, so two servers telling at
/// once leave one mark.
pub async fn told(platform: &Handle, id: &str, now: DateTime<Utc>) -> Result<()> {
    platform
        .conn()
        .query(
            "UPDATE type::record('owner_takeout', $id)
             SET told_at = <datetime>$now
             WHERE state IN ['ready', 'failed'] AND told_at = NONE",
        )
        .bind(("id", id.to_string()))
        .bind(("now", now))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Make a takeout this server claimed: the workspace written to a file on
/// this machine's disk, then put in the store a part at a time, then said to
/// be ready for its days. A takeout that could not be made is marked failed,
/// and answered as it now is either way; its half-written file is removed.
/// Only the server still holding the lease it was taken with may finish it
/// or remove its file; one whose lease ran out leaves the work to the server
/// that took it over.
pub async fn make(db: &Db, store: &Store, takeout: &Takeout) -> Result<Takeout> {
    let platform = db.platform().await?;
    let Some(lease) = takeout.lease_until.clone() else {
        // Not taken by `claim`: there is no lease to finish with.
        return one(&platform, &takeout.tenant, &takeout.id).await;
    };
    let part = std::env::temp_dir().join(format!(
        "xlarge-takeout-{}-{}.part",
        takeout.tenant, takeout.id
    ));
    let made = write(db, store, takeout, &part).await;
    let _ = std::fs::remove_file(&part);
    let now = db.clock().now();
    let (state, files, bytes) = match made {
        Ok((files, bytes)) => ("ready", Some(files), Some(bytes)),
        Err(err) => {
            tracing::error!(
                tenant = takeout.tenant,
                takeout = takeout.id,
                error = %err,
                "an owner's takeout could not be made"
            );
            ("failed", None, None)
        }
    };
    let mut response = platform
        .conn()
        .query(format!(
            "LET $made = UPDATE type::record('owner_takeout', $id)
                 SET state = $state, lease_until = NONE, made_at = <datetime>$now,
                     until = IF $state = 'ready' THEN <datetime>$now + {KEPT_DAYS}d ELSE NONE END,
                     files = $files, bytes = $bytes
                 WHERE state = 'making' AND lease_until = <datetime>$lease
                     AND lease_until > <datetime>$now;
             SELECT {FIELDS} FROM $made[0].id;"
        ))
        .bind(("id", takeout.id.clone()))
        .bind(("state", state))
        .bind(("now", now))
        .bind(("lease", lease))
        .bind(("files", files))
        .bind(("bytes", bytes))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let found: Option<Takeout> = response.take(1).map_err(AppError::from)?;
    let Some(found) = found else {
        tracing::warn!(
            tenant = takeout.tenant,
            takeout = takeout.id,
            "a takeout was finished by a server whose lease had gone"
        );
        return one(&platform, &takeout.tenant, &takeout.id).await;
    };
    if state == "failed" {
        let _ = store.delete(&key_of(&takeout.tenant, &takeout.id)).await;
    }
    Ok(found)
}

/// The file a takeout is written into, made by this call and read by nobody
/// else. One an earlier run left under that name is taken away, not opened and
/// emptied: a file that is there keeps its owner and its permissions.
pub fn new_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    match std::fs::remove_file(path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
        _ => {}
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// The file itself: the workspace's takeout into `part`, flushed to the disk,
/// and put in the store. Answers how many files it carried and its size.
async fn write(
    db: &Db,
    store: &Store,
    takeout: &Takeout,
    part: &std::path::Path,
) -> Result<(i64, i64)> {
    let unwritten = |err: std::io::Error| {
        tracing::error!(error = %err, path = %part.display(), "a takeout could not be written to the disk");
        AppError::internal("takeout.not_written")
    };
    let file = new_file(part).map_err(unwritten)?;
    let mut out = std::io::BufWriter::new(file);
    let files = crate::tenant::export_to(db, store, &takeout.tenant, &mut out).await?;
    let file = out
        .into_inner()
        .map_err(|err| unwritten(err.into_error()))?;
    file.sync_all().map_err(unwritten)?;
    drop(file);
    let bytes = store
        .put_file(&key_of(&takeout.tenant, &takeout.id), part)
        .await?;
    Ok((
        i64::try_from(files).unwrap_or(i64::MAX),
        i64::try_from(bytes).unwrap_or(i64::MAX),
    ))
}

/// Remove the takeouts past their days, and their files. Answers how many.
pub async fn sweep(db: &Db, store: &Store) -> Result<usize> {
    let platform = db.platform().await?;
    let now = db.clock().now();
    let mut response = platform
        .conn()
        .query(
            "SELECT record::id(id) AS id, tenant FROM owner_takeout
             WHERE state = 'ready' AND until <= <datetime>$now",
        )
        .bind(("now", now))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    #[derive(Deserialize, SurrealValue)]
    struct Past {
        id: String,
        tenant: String,
    }
    let past: Vec<Past> = response.take(0).map_err(AppError::from)?;
    for one in &past {
        store.delete(&key_of(&one.tenant, &one.id)).await?;
        platform
            .conn()
            .query("UPDATE type::record('owner_takeout', $id) SET state = 'gone'")
            .bind(("id", one.id.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    if !past.is_empty() {
        tracing::info!(
            takeouts = past.len(),
            "owners' takeouts past their days removed"
        );
    }
    Ok(past.len())
}

/// A workspace deleted: its takeouts' files and rows with it.
pub async fn forget(db: &Db, store: &Store, tenant: &str) -> Result<()> {
    store.delete_prefix(&prefix_of(tenant)).await?;
    db.platform()
        .await?
        .conn()
        .query("DELETE owner_takeout WHERE tenant = $tenant")
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}
