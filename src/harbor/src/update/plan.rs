use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::backup::{BackupPlan, BackupRequest};
use crate::manifest::ReleaseManifest;
use crate::signature::ReleaseKeys;
use crate::status::StatusReport;
use crate::system::System;

use super::release::{ReleaseSource, read_signed};

/// What an update is asked to do.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateRequest {
    /// The folder the stack lives in.
    pub install_dir: PathBuf,
    /// Where the backup taken before the attempt goes.
    pub backup_dir: PathBuf,
    /// Where the release manifest is.
    pub source: ReleaseSource,
    /// The keys the manifest's two signatures are checked against. The binary
    /// passes the ones it carries; a test passes its own.
    pub keys: ReleaseKeys,
}

impl UpdateRequest {
    /// A request for one install folder, checked against the built-in key.
    pub fn new(install_dir: PathBuf, backup_dir: PathBuf, source: ReleaseSource) -> Self {
        Self {
            install_dir,
            backup_dir,
            source,
            keys: ReleaseKeys::built_in(),
        }
    }
}

/// How long the stack is given to come up healthy before the update is rolled
/// back. A first pull can take minutes, so the answer is asked repeatedly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthCheck {
    /// How many times the stack is asked.
    pub tries: u32,
    /// How long between two asks.
    pub between: Duration,
}

impl Default for HealthCheck {
    fn default() -> Self {
        Self {
            tries: 30,
            between: Duration::from_secs(10),
        }
    }
}

impl HealthCheck {
    /// One ask, for a test that must not sleep.
    pub fn at_once() -> Self {
        Self {
            tries: 1,
            between: Duration::ZERO,
        }
    }
}

/// What an update will do, before it does it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdatePlan {
    /// What was asked.
    pub request: UpdateRequest,
    /// The release the stack runs now.
    pub from: ReleaseManifest,
    /// The release it would run.
    pub to: ReleaseManifest,
    /// `compose.yml` as it is, kept for the rollback and for a person to read.
    pub compose_before: String,
    /// `compose.yml` with the new digests, which is what the pull reads.
    pub compose_after: String,
    /// The backup taken before the first image is pulled.
    pub backup: BackupPlan,
    /// The release runs another major version of SurrealDB, so the database
    /// moves to a store of its own through that backup
    /// ([`crate::manifest::store_moves`]).
    pub moves_store: bool,
}

impl UpdatePlan {
    /// Read the release, check its signature, and plan the update. Nothing is
    /// pulled and nothing is written: a bad or missing signature stops here.
    pub fn new(request: &UpdateRequest, system: &dyn System) -> Result<Self, Error> {
        let dir = &request.install_dir;
        if request.keys.is_empty() {
            return Err(Error::Signature(
                "this build carries no release key, so it cannot check a release".into(),
            ));
        }
        let compose_path = dir.join("compose.yml");
        let compose_before =
            std::fs::read_to_string(&compose_path).map_err(|source| Error::Io {
                path: compose_path.clone(),
                source,
            })?;
        let release_path = dir.join("release.json");
        let from = ReleaseManifest::from_file(&release_path)?;

        let (to, _) = read_signed(&request.source, &request.keys, system)?;
        if to.version == from.version && to.images == from.images {
            return Err(Error::Plan(format!(
                "the stack already runs {}, which is what this release names",
                from.version
            )));
        }

        to.require_database_version()?;
        let moves_store = crate::manifest::store_moves(from.database(), to.database());
        let mut compose_after = retarget(&compose_before, &from, &to)?;
        if moves_store {
            compose_after = move_store(&compose_after, &from, &to)?;
        }
        let backup = BackupPlan::new(
            &BackupRequest::new(request.install_dir.clone(), request.backup_dir.clone()),
            system,
        )?;
        Ok(Self {
            request: request.clone(),
            from,
            to,
            compose_before,
            compose_after,
            backup,
            moves_store,
        })
    }

    /// The steps a person is shown before the release is taken.
    pub fn steps(&self) -> Vec<String> {
        if self.moves_store {
            return self.moving_steps();
        }
        vec![
            "turn maintenance on, so nothing is written during the backup".to_string(),
            format!("back the stack up first, as {}", self.backup.id()),
            "check that backup's checksum and its file count".to_string(),
            format!(
                "write the three digests of {} into compose.yml",
                self.to.version
            ),
            "pull those images by digest".to_string(),
            "bring the stack up and check every service".to_string(),
            format!(
                "if it does not come up healthy, restore {} and start {} again",
                self.backup.id(),
                self.from.version
            ),
            "turn maintenance off".to_string(),
        ]
    }

    /// The steps of an update that moves the database to another major
    /// version of SurrealDB: the old store is never opened by the new one.
    fn moving_steps(&self) -> Vec<String> {
        let from = self.from.database();
        let to = self.to.database();
        vec![
            "turn maintenance on, so nothing is written during the backup".to_string(),
            format!(
                "back the stack up first, as {}, on SurrealDB {from}",
                self.backup.id()
            ),
            "check that backup's checksum and its file count".to_string(),
            format!(
                "write the three digests of {} into compose.yml, and open the new store {} in place of {}, which is kept as it is",
                self.to.version,
                crate::manifest::compose_store(to),
                crate::manifest::compose_store(from)
            ),
            "pull those images by digest".to_string(),
            format!(
                "bring the stack up on SurrealDB {to} and import {} into the new store",
                self.backup.id()
            ),
            "check every service".to_string(),
            format!(
                "if any of that fails, start {} again on the SurrealDB {from} store it left, untouched",
                self.from.version
            ),
            "turn maintenance off".to_string(),
        ]
    }
}

/// What an update did.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Updated {
    /// The version the stack ran before.
    pub from: String,
    /// The version the release named.
    pub to: String,
    /// The backup taken before the attempt.
    pub backup: String,
    /// Whether the pre-update backup was restored.
    pub rolled_back: bool,
    /// Why it was put back, when it was.
    pub detail: Option<String>,
    /// The stack as it is now.
    pub health: StatusReport,
}

impl Updated {
    /// Whether the release runs and every service is healthy.
    pub fn healthy(&self) -> bool {
        !self.rolled_back && self.health.all_healthy()
    }
}

/// What `xlarge update --check` reports. The signature was checked. Nothing
/// was pulled and nothing was written.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseNote {
    /// The version the stack runs now.
    pub from: String,
    /// The version the signed manifest names.
    pub to: String,
    /// A different signed release is waiting.
    pub ready: bool,
}

/// Read a signed manifest and stop. A bad signature is refused here, before
/// a backup or an image pull.
pub fn check_only(request: &UpdateRequest, system: &dyn System) -> Result<ReleaseNote, Error> {
    let plan = UpdatePlan::new(request, system)?;
    Ok(ReleaseNote {
        from: plan.from.version,
        to: plan.to.version,
        ready: true,
    })
}

/// The compose file with the new release's digests in place of the old ones.
///
/// The file is written from a manifest by `install`, so the three references
/// and the version in its first line are exactly what the installed
/// `release.json` names. A file that does not name them is not this install's
/// compose file, and is refused rather than half rewritten.
pub fn retarget(
    compose: &str,
    from: &ReleaseManifest,
    to: &ReleaseManifest,
) -> Result<String, Error> {
    let mut text = compose.to_string();
    for (old, new) in [
        (&from.images.database, &to.images.database),
        (&from.images.server, &to.images.server),
        (&from.images.caddy, &to.images.caddy),
    ] {
        let old = old.reference();
        if !text.contains(&old) {
            return Err(Error::Plan(format!(
                "compose.yml does not name {old}, which {} was installed with",
                from.version
            )));
        }
        text = text.replace(&old, &new.reference());
    }
    let old_line = format!("for Yerly XL {}.", from.version);
    if text.contains(&old_line) {
        text = text.replace(&old_line, &format!("for Yerly XL {}.", to.version));
    }
    Ok(text)
}

/// The compose file with the store of the new release's SurrealDB in place of
/// the old one's. The old store is left in the volume as it is.
fn move_store(
    compose: &str,
    from: &ReleaseManifest,
    to: &ReleaseManifest,
) -> Result<String, Error> {
    let old = crate::manifest::compose_store(from.database());
    let new = crate::manifest::compose_store(to.database());
    if !compose.contains(&old) {
        return Err(Error::Plan(format!(
            "compose.yml does not open {old}, the store of SurrealDB {}; it is not moved by guess",
            from.database()
        )));
    }
    // Older Harbor files made Caddy wait for HTTP. Compose up would
    // never return control to the importer on an empty store.
    Ok(compose.replace(&old, &new).replace(
        "      server:\n        condition: service_healthy",
        "      server:\n        condition: service_started",
    ))
}
