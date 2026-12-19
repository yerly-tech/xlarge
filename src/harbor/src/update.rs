//! Update: a signed release, backed up first, health-checked, rolled back when
//! it does not come up (spec 147, task 5; spec 182, ADR 0049).
//!
//! The release manifest is a file or an address; either way its detached
//! Minisign signature is checked against the key this binary carries before an
//! image is pulled (ADR 0044). Maintenance is on before the backup. The backup
//! is verified before any image changes. A release that does not come up
//! healthy is stopped, the pre-update backup is restored, and the old version
//! is started. A journal records each step, so a killed update is finished or
//! rolled back from that file and not from whatever happens to be on disk.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::backup::{self, BackupPlan, BackupRequest};
use crate::docker::Docker;
use crate::manifest::ReleaseManifest;
use crate::signature::{self, ReleaseKeys, Side, Signatures};
use crate::status::{self, StatusReport};
use crate::system::System;

/// The current Ed25519 (Minisign) public key a release's `.sig` is checked
/// against.
///
/// The four release keys are empty until the maintainer's key day (spec 234,
/// design 6), and an empty side refuses every release: a build that cannot
/// check a signature must not install one. The same key is what the get
/// scripts and a person's machine check the same `.sig` with
/// (`deploy/get/xlarge.pub`).
pub const RELEASE_PUBLIC_KEY: &str = "";

/// The standby Ed25519 key: a `.sig` made by it verifies too, so a lost or
/// stolen current key is replaced by a release (spec 234, design 7).
pub const RELEASE_STANDBY_PUBLIC_KEY: &str = "";

/// The current ML-DSA-87 public key a release's `.mldsa` is checked against,
/// the base64 of the raw 2,592-byte key (`deploy/get/xlarge.mldsa.pub`).
pub const RELEASE_MLDSA_PUBLIC_KEY: &str = "";

/// The standby ML-DSA-87 key.
pub const RELEASE_MLDSA_STANDBY_PUBLIC_KEY: &str = "";

/// Where a release manifest comes from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseSource {
    /// A file a person downloaded, with its `.sig` beside it.
    File(PathBuf),
    /// An address: the manifest, and its `.sig` at the same address with
    /// `.sig` after it.
    Url(String),
}

impl ReleaseSource {
    /// A file or an address, read the way a person writes it.
    pub fn parse(value: &str) -> Self {
        if value.starts_with("http://") || value.starts_with("https://") {
            ReleaseSource::Url(value.to_string())
        } else {
            ReleaseSource::File(PathBuf::from(value))
        }
    }

    /// What this source is, for a line a person reads.
    pub fn describe(&self) -> String {
        match self {
            ReleaseSource::File(path) => path.display().to_string(),
            ReleaseSource::Url(url) => url.clone(),
        }
    }

    /// The manifest's text and its two signatures' text. A signature that is
    /// not there is `None`, which [`signature::verify_release`] refuses by name.
    pub fn read(&self, system: &dyn System) -> Result<(String, Signatures), Error> {
        match self {
            ReleaseSource::File(path) => {
                let text = std::fs::read_to_string(path).map_err(|source| Error::Io {
                    path: path.clone(),
                    source,
                })?;
                Ok((text, Signatures::beside(path)))
            }
            // `curl` is the one program every Debian and Ubuntu has that speaks
            // https with the machine's own certificate store.
            ReleaseSource::Url(url) => {
                let text = system
                    .run("curl", &["-fsSL", "--max-time", "60", url])
                    .map_err(|error| {
                        Error::Plan(format!("the manifest could not be fetched: {error}"))
                    })?;
                let fetch = |side: Side| {
                    system
                        .run(
                            "curl",
                            &[
                                "-fsSL",
                                "--max-time",
                                "60",
                                &format!("{url}{}", side.suffix()),
                            ],
                        )
                        .ok()
                };
                Ok((
                    text,
                    Signatures {
                        ed25519: fetch(Side::Ed25519),
                        mldsa: fetch(Side::MlDsa87),
                    },
                ))
            }
        }
    }
}

/// Read a release manifest from `source` and check both of its detached
/// signatures, Ed25519 and ML-DSA-87, against `keys` (spec 234). A side with no
/// key refuses: a build that cannot check a signature must not take a release.
/// An update and an install both read a release through here (ADR 0044). The
/// manifest's text comes back with it.
pub fn read_signed(
    source: &ReleaseSource,
    keys: &ReleaseKeys,
    system: &dyn System,
) -> Result<(ReleaseManifest, String), Error> {
    if keys.is_empty() {
        return Err(Error::Signature(
            "this build carries no release key, so it cannot check a release".into(),
        ));
    }
    let (text, signatures) = source.read(system)?;
    signature::verify_release(text.as_bytes(), &signatures, keys)?;
    let manifest = ReleaseManifest::parse(&text)?;
    Ok((manifest, text))
}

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

/// How many updates `xlarge rollback` will still put back (ADR 0049).
pub const ROLLBACK_KEEP: usize = 5;

/// The journal of an update that has not finished. The next run reads this
/// and does not infer the step from the files beside it.
pub const JOURNAL_FILE: &str = "update-journal.json";

/// The last [`ROLLBACK_KEEP`] updates, newest first.
const HISTORY_FILE: &str = "updates.json";

/// The maintenance flag, inside the server container. The same file the door
/// reads from `XLARGE_FILES` (ADR 0049).
const MAINTENANCE: &str = "/srv/xlarge/files/maintenance";

/// Image steps. Once one of these has been started, a resume rolls back
/// unless the health check was marked done.
const IMAGE_STEPS: &[&str] = &["swap", "pull", "start", "carry", "health"];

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

/// Take the release a plan describes.
///
/// An open journal is finished or rolled back first. The new release is not
/// started on top of one that was killed (ADR 0049).
pub fn update(
    plan: &UpdatePlan,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Updated, Error> {
    if let Some(done) = resume(&plan.request.install_dir, docker, system, check)? {
        return Ok(done);
    }
    let mut journal = Journal::begin(plan);
    #[cfg(target_os = "linux")]
    if journal.moves_store {
        // Do this before maintenance, including for projects predating
        // group_add. The old file remains available for rollback.
        for compose in [&mut journal.compose_before, &mut journal.compose_after] {
            *compose = crate::install::grant_container_reads(
                &journal.install_dir, std::mem::take(compose),
            ).map_err(|e| Error::Plan(format!(
                "check the namespace, password and Caddyfile mounts before moving the store: {e}"
            )))?;
        }
    }
    journal.save()?;
    run(&mut journal, docker, system, check)
}

/// Finish or roll back an open journal. `None` when there is nothing open.
/// The next `xlarge` run calls this before the command it was asked for.
pub fn resume(
    install_dir: &Path,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Option<Updated>, Error> {
    let Some(mut journal) = Journal::load(install_dir)? else {
        return Ok(None);
    };
    if !journal.open {
        return Ok(None);
    }
    Ok(Some(run(&mut journal, docker, system, check)?))
}

/// What a hand rollback will do. Nothing is changed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollbackPlan {
    /// The backup that would be restored.
    pub backup: String,
    /// The version that backup was taken from.
    pub from_version: String,
    /// The version the update moved to.
    pub to_version: String,
    /// The steps, in order.
    pub steps: Vec<String>,
}

/// What `xlarge rollback` was asked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RollbackRequest {
    /// The folder the stack lives in.
    pub install_dir: PathBuf,
    /// Where backups go, when the history does not already say.
    pub backup_dir: PathBuf,
    /// A backup from the last [`ROLLBACK_KEEP`] updates. The newest, when
    /// nothing is named.
    pub id: Option<String>,
}

/// The plan for putting one of the last [`ROLLBACK_KEEP`] updates back.
pub fn plan_rollback(install_dir: &Path, id: Option<&str>) -> Result<RollbackPlan, Error> {
    let record = find_record(install_dir, id)?;
    Ok(RollbackPlan {
        backup: record.backup.clone(),
        from_version: record.from_version.clone(),
        to_version: record.to_version.clone(),
        steps: vec![
            "turn maintenance on".to_string(),
            "stop the stack".to_string(),
            format!("restore {}", record.backup),
            format!("start {} again", record.from_version),
            "check every service and turn maintenance off".to_string(),
        ],
    })
}

/// Put one of the last [`ROLLBACK_KEEP`] updates back, by hand.
pub fn rollback(
    request: &RollbackRequest,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Updated, Error> {
    if let Some(done) = resume(&request.install_dir, docker, system, check)? {
        return Ok(done);
    }
    let record = find_record(&request.install_dir, request.id.as_deref())?;
    let mut journal = Journal::rollback_of(&request.install_dir, &record);
    // Before the release is stopped, not after.
    backup::verify(&journal.backup_folder)?;
    journal.save()?;
    roll_back(&mut journal, docker, system, check)
}

fn run(
    journal: &mut Journal,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Updated, Error> {
    if journal.should_roll_back() {
        return roll_back(journal, docker, system, check);
    }
    if step(journal, "maintenance_on")? {
        maintenance(docker, &journal.install_dir, true)?;
        done(journal, "maintenance_on")?;
    }
    if journal.moves_store && !journal.done("health") {
        // A restart between snapshot and swap may have served the old
        // store again. Never carry a snapshot from a previous process.
        write(
            &journal.install_dir.join("compose.yml"),
            &journal.compose_before,
        )?;
        docker
            .admin_only(&journal.install_dir)
            .map_err(Error::Docker)?;
        if journal.done("backup") {
            backup::verify(&journal.backup_folder)?;
            journal
                .steps
                .retain(|step| !matches!(step.name.as_str(), "backup" | "verify"));
            journal.save()?;
        }
    }
    if step(journal, "backup")? {
        if let Err(error) = take_backup(journal, docker) {
            if journal.moves_store {
                return Err(abandon(journal, docker, error));
            }
            return Err(error);
        }
        done(journal, "backup")?;
    }
    if step(journal, "verify")? {
        if let Err(error) = backup::verify(&journal.backup_folder) {
            return Err(abandon(journal, docker, error));
        }
        done(journal, "verify")?;
    }
    if step(journal, "swap")? {
        write(
            &journal.install_dir.join("compose.yml"),
            &journal.compose_after,
        )?;
        write_manifest(&journal.install_dir, &journal.manifest_after)?;
        done(journal, "swap")?;
    }
    if step(journal, "pull")? {
        docker
            .compose_pull(&journal.install_dir)
            .map_err(Error::Docker)?;
        done(journal, "pull")?;
    }
    if step(journal, "start")? {
        if journal.moves_store {
            docker.admin_only(&journal.install_dir)
        } else {
            docker.compose_up(&journal.install_dir)
        }
        .map_err(Error::Docker)?;
        done(journal, "start")?;
    }
    if journal.moves_store && step(journal, "carry")? {
        if let Err(failure) = carry(journal, docker, system) {
            journal.failure = Some(failure);
            journal.phase = "rollback".to_string();
            journal.save()?;
            return roll_back(journal, docker, system, check);
        }
        done(journal, "carry")?;
    }
    if step(journal, "health")? {
        let health = wait_for_health(docker, system, &journal.install_dir, check);
        if !health.all_healthy() {
            journal.failure = Some(said(&health));
            journal.phase = "rollback".to_string();
            journal.save()?;
            return roll_back(journal, docker, system, check);
        }
        done(journal, "health")?;
    }
    if step(journal, "maintenance_off")? {
        maintenance(docker, &journal.install_dir, false)?;
        done(journal, "maintenance_off")?;
    }
    remember(journal)?;
    journal.open = false;
    journal.save()?;
    Ok(Updated {
        from: journal.from_version.clone(),
        to: journal.to_version.clone(),
        backup: journal.backup_id(),
        rolled_back: false,
        detail: None,
        health: status::run(docker, system, &journal.install_dir),
    })
}

fn roll_back(
    journal: &mut Journal,
    docker: &dyn Docker,
    system: &dyn System,
    check: HealthCheck,
) -> Result<Updated, Error> {
    journal.phase = "rollback".to_string();
    journal.save()?;
    // A manual rollback starts a new journal. The old and new servers
    // share this flag on the files volume, including across compose up.
    if step(journal, "maintenance_on")? {
        maintenance(docker, &journal.install_dir, true)?;
        done(journal, "maintenance_on")?;
    }
    // Stop first, so the new version cannot write again. The database import
    // needs a running server, so the old version is started and then the
    // pre-update backup is put back over it. The health check is of that
    // restored stack, not of the release that failed.
    if step(journal, "stop")? {
        docker
            .compose_stop(&journal.install_dir)
            .map_err(Error::Docker)?;
        done(journal, "stop")?;
    }
    if step(journal, "old_release")? {
        write(
            &journal.install_dir.join("compose.yml"),
            &journal.compose_before,
        )?;
        write_manifest(&journal.install_dir, &journal.manifest_before)?;
        done(journal, "old_release")?;
    }
    if step(journal, "start_old")? {
        docker
            .compose_up(&journal.install_dir)
            .map_err(Error::Docker)?;
        done(journal, "start_old")?;
    }
    // After a failed move the old store was never opened by the new SurrealDB:
    // the old release starts on it as it was. Putting the backup over it
    // would be the only write it saw.
    if !journal.moves_store && step(journal, "restore")? {
        if journal.started("restore_applied") {
            if !journal.done("restore_applied") {
                return Err(Error::Restore(format!(
                    "restore of {} was interrupted. Check the workspace and files before recovering manually. Maintenance is still on",
                    journal.backup_id()
                )));
            }
            backup::verify_live(&journal.install_dir, &journal.tenant, docker, system)?;
        } else {
            // Persist intent before deletion. A power cut after import but
            // before the receipt must never cause another destructive replay.
            step(journal, "restore_applied")?;
            backup::put_back(
                &journal.install_dir,
                &journal.backup_folder,
                &journal.tenant,
                docker,
                system,
            )?;
            done(journal, "restore_applied")?;
        }
        done(journal, "restore")?;
    }
    // The tenant receipt prevents a second destructive import. It says
    // nothing about the platform. Recheck before health on every resume,
    // including a manual rollback whose old store was removed.
    if !journal.done("maintenance_off") {
        if journal.moves_store
            || journal.move_backup
            || crate::erasure_move::has_ledger(&journal.backup_folder)
        {
            crate::erasure_move::recover(&journal.backup_folder, |query| {
                docker.platform_sql(&journal.install_dir, query)
            })?;
        } else {
            // Older history may lack the flag. A removed ledger must
            // still fail the sealed file count on resume.
            backup::verify(&journal.backup_folder)?;
        }
    }
    let health = if step(journal, "health_old")? {
        let health = wait_for_health(docker, system, &journal.install_dir, check);
        done(journal, "health_old")?;
        health
    } else {
        status::run(docker, system, &journal.install_dir)
    };
    if health.all_healthy() && step(journal, "maintenance_off")? {
        maintenance(docker, &journal.install_dir, false)?;
        done(journal, "maintenance_off")?;
    }
    let detail = match &journal.failure {
        Some(failure) if health.all_healthy() => failure.clone(),
        Some(failure) => format!(
            "{failure}; the previous version did not come up healthy either: {}",
            said(&health)
        ),
        None if health.all_healthy() => format!("restored {}", journal.backup_id()),
        None => said(&health),
    };
    remember(journal)?;
    journal.open = false;
    journal.failure = Some(detail.clone());
    journal.save()?;
    Ok(Updated {
        from: journal.from_version.clone(),
        to: journal.to_version.clone(),
        backup: journal.backup_id(),
        rolled_back: true,
        detail: Some(detail),
        health,
    })
}

/// `true` when this step still has to run. The step is written before it
/// runs. A test can stop there, which is the killed update the next run finds.
fn step(journal: &mut Journal, name: &str) -> Result<bool, Error> {
    if journal.done(name) {
        return Ok(false);
    }
    if !journal.started(name) {
        journal.steps.push(JournalStep {
            name: name.to_string(),
            done: false,
        });
        journal.save()?;
    }
    if halt_before(name) {
        return Err(Error::Plan(format!("stopped before {name}")));
    }
    Ok(true)
}

fn done(journal: &mut Journal, name: &str) -> Result<(), Error> {
    if let Some(found) = journal.steps.iter_mut().find(|step| step.name == name) {
        found.done = true;
    }
    journal.save()?;
    if halt_after(name) {
        return Err(Error::Plan(format!("stopped after {name}")));
    }
    Ok(())
}

/// The backup could not be verified, and no image step has started. Maintenance
/// goes off and the journal closes, so the next run does not guess at a
/// rollback of data that was not changed.
fn abandon(journal: &mut Journal, docker: &dyn Docker, error: Error) -> Error {
    if journal.moves_store
        && let Err(reason) = docker.compose_up(&journal.install_dir)
    {
        return Error::Docker(format!(
            "{error}. Cannot restart the previous release: {reason}"
        ));
    }
    let _ = maintenance(docker, &journal.install_dir, false);
    journal.open = false;
    journal.failure = Some(error.to_string());
    let _ = journal.save();
    error
}

pub(crate) fn maintenance(docker: &dyn Docker, dir: &Path, on: bool) -> Result<(), Error> {
    let command = if on {
        vec!["touch".to_string(), MAINTENANCE.to_string()]
    } else {
        vec!["rm".to_string(), "-f".to_string(), MAINTENANCE.to_string()]
    };
    docker
        .compose_exec(dir, "server", &command)
        .map(|_| ())
        .map_err(Error::Docker)
}

fn take_backup(journal: &Journal, docker: &dyn Docker) -> Result<(), Error> {
    let part = journal
        .backup_dir
        .join(format!(".{}.part", journal.backup_id()));
    if journal.backup_folder.exists() {
        std::fs::remove_dir_all(&journal.backup_folder).map_err(|source| Error::Io {
            path: journal.backup_folder.clone(),
            source,
        })?;
    }
    if part.exists() {
        std::fs::remove_dir_all(&part).ok();
    }
    let plan = backup::BackupPlan {
        request: backup::BackupRequest {
            install_dir: journal.install_dir.clone(),
            backup_dir: journal.backup_dir.clone(),
            tenant: journal.tenant.clone(),
            keep: backup::KEEP,
        },
        folder: journal.backup_folder.clone(),
        prune: journal.prune.clone(),
    };
    let taken = backup::backup(&plan, docker)?;
    if journal.moves_store {
        crate::erasure_move::save(&plan.folder, taken, |query| {
            docker.platform_sql(&journal.install_dir, query)
        })?;
    }
    Ok(())
}

/// Compose has waited for the database and started the server. Its HTTP
/// listener needs the tenant that this exec imports. Check health afterwards.
fn carry(journal: &Journal, docker: &dyn Docker, system: &dyn System) -> Result<(), String> {
    backup::put_back(
        &journal.install_dir,
        &journal.backup_folder,
        &journal.tenant,
        docker,
        system,
    )
    .map_err(|error| {
        format!(
            "the backup did not go into SurrealDB {}'s store: {error}",
            journal.manifest_after.database()
        )
    })?;
    crate::erasure_move::restore(&journal.backup_folder, |query| {
        docker.platform_sql(&journal.install_dir, query)
    })
    .map_err(|e| e.to_string())?;
    docker.compose_up(&journal.install_dir)
}

fn said(report: &StatusReport) -> String {
    format!("{}. logs: xlarge logs server", names(report))
}

pub(crate) fn wait_for_health(
    docker: &dyn Docker,
    system: &dyn System,
    dir: &Path,
    check: HealthCheck,
) -> StatusReport {
    let mut report = status::run(docker, system, dir);
    for _ in 1..check.tries.max(1) {
        if report.all_healthy() {
            return report;
        }
        std::thread::sleep(check.between);
        report = status::run(docker, system, dir);
    }
    report
}

/// The services that are not doing their job, as one line.
fn names(report: &StatusReport) -> String {
    if let Some(error) = &report.error {
        return error.clone();
    }
    let unhealthy = report
        .unhealthy()
        .iter()
        .map(|service| service.service.clone())
        .collect::<Vec<_>>();
    if unhealthy.is_empty() {
        "the stack answered nothing".to_string()
    } else {
        format!("not healthy: {}", unhealthy.join(", "))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    open: bool,
    phase: String,
    install_dir: PathBuf,
    backup_dir: PathBuf,
    backup_folder: PathBuf,
    tenant: String,
    prune: Vec<String>,
    from_version: String,
    to_version: String,
    compose_before: String,
    compose_after: String,
    manifest_before: ReleaseManifest,
    manifest_after: ReleaseManifest,
    steps: Vec<JournalStep>,
    failure: Option<String>,
    /// The update moves the database to a new store, and the old store is
    /// kept untouched for a rollback to start on.
    #[serde(default)]
    moves_store: bool,
    /// A manual rollback imports the tenant even after a store move.
    #[serde(default)]
    move_backup: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalStep {
    name: String,
    done: bool,
}

impl Journal {
    fn begin(plan: &UpdatePlan) -> Self {
        Self {
            open: true,
            phase: "forward".to_string(),
            install_dir: plan.request.install_dir.clone(),
            backup_dir: plan.request.backup_dir.clone(),
            backup_folder: plan.backup.folder.clone(),
            tenant: plan.backup.request.tenant.clone(),
            prune: plan.backup.prune.clone(),
            from_version: plan.from.version.clone(),
            to_version: plan.to.version.clone(),
            compose_before: plan.compose_before.clone(),
            compose_after: plan.compose_after.clone(),
            manifest_before: plan.from.clone(),
            manifest_after: plan.to.clone(),
            steps: Vec::new(),
            failure: None,
            moves_store: plan.moves_store,
            move_backup: plan.moves_store,
        }
    }

    fn rollback_of(install_dir: &Path, record: &Record) -> Self {
        Self {
            open: true,
            phase: "rollback".to_string(),
            install_dir: install_dir.to_path_buf(),
            backup_dir: record.backup_dir.clone(),
            backup_folder: record.backup_dir.join(&record.backup),
            tenant: backup::TENANT.to_string(),
            prune: Vec::new(),
            from_version: record.from_version.clone(),
            to_version: record.to_version.clone(),
            compose_before: record.compose.clone(),
            compose_after: String::new(),
            manifest_before: record.manifest.clone(),
            manifest_after: record.manifest.clone(),
            steps: Vec::new(),
            failure: Some(format!("restored {}", record.backup)),
            // A rollback by hand restores the backup over whatever store the
            // old release opens: that is what it promises.
            moves_store: false,
            move_backup: record.move_backup,
        }
    }

    fn backup_id(&self) -> String {
        self.backup_folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn path(&self) -> PathBuf {
        self.install_dir.join(JOURNAL_FILE)
    }

    fn load(install_dir: &Path) -> Result<Option<Self>, Error> {
        let path = install_dir.join(JOURNAL_FILE);
        if !path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
        Ok(Some(serde_json::from_str(&text)?))
    }

    fn save(&self) -> Result<(), Error> {
        let path = self.path();
        let text = serde_json::to_string_pretty(self)? + "\n";
        let tmp = path.with_extension("json.tmp");
        write(&tmp, &text)?;
        std::fs::rename(&tmp, &path).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })
    }

    fn started(&self, name: &str) -> bool {
        self.steps.iter().any(|step| step.name == name)
    }

    fn done(&self, name: &str) -> bool {
        self.steps.iter().any(|step| step.name == name && step.done)
    }

    /// Roll back when an image step was started and the new version was not
    /// marked healthy. The decision is the journal's, not the compose file's.
    fn should_roll_back(&self) -> bool {
        if self.phase == "rollback" || self.steps.iter().any(|step| step.name == "stop") {
            return true;
        }
        if self.done("health") {
            return false;
        }
        self.steps
            .iter()
            .any(|step| IMAGE_STEPS.contains(&step.name.as_str()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct History {
    entries: Vec<Record>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    move_backup: bool,
    backup: String,
    from_version: String,
    to_version: String,
    compose: String,
    manifest: ReleaseManifest,
    backup_dir: PathBuf,
}

fn history_path(install_dir: &Path) -> PathBuf {
    install_dir.join(HISTORY_FILE)
}

fn load_history(install_dir: &Path) -> Result<History, Error> {
    let path = history_path(install_dir);
    if !path.is_file() {
        return Ok(History::default());
    }
    let text = std::fs::read_to_string(&path).map_err(|source| Error::Io {
        path: path.clone(),
        source,
    })?;
    Ok(serde_json::from_str(&text)?)
}

fn remember(journal: &Journal) -> Result<(), Error> {
    let mut history = load_history(&journal.install_dir)?;
    let backup = journal.backup_id();
    if history
        .entries
        .first()
        .is_some_and(|entry| entry.backup == backup)
    {
        return Ok(());
    }
    history.entries.insert(
        0,
        Record {
            move_backup: journal.move_backup || journal.moves_store,
            backup,
            from_version: journal.from_version.clone(),
            to_version: journal.to_version.clone(),
            compose: journal.compose_before.clone(),
            manifest: journal.manifest_before.clone(),
            backup_dir: journal.backup_dir.clone(),
        },
    );
    history.entries.truncate(ROLLBACK_KEEP);
    let path = history_path(&journal.install_dir);
    let text = serde_json::to_string_pretty(&history)? + "\n";
    write(&path, &text)
}

fn find_record(install_dir: &Path, id: Option<&str>) -> Result<Record, Error> {
    let history = load_history(install_dir)?;
    let record = match id {
        Some(id) => history
            .entries
            .iter()
            .find(|entry| entry.backup == id)
            .ok_or_else(|| {
                Error::Plan(format!(
                    "{id} is not one of the last {ROLLBACK_KEEP} updates"
                ))
            })?,
        None => history
            .entries
            .first()
            .ok_or_else(|| Error::Plan("there is no update to roll back".to_string()))?,
    };
    Ok(record.clone())
}

#[cfg(test)]
thread_local! {
    static HALT_BEFORE: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
    static HALT_AFTER: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn halt_before(name: &str) -> bool {
    HALT_BEFORE.with(|cell| cell.get() == Some(name))
}

#[cfg(not(test))]
fn halt_before(_name: &str) -> bool {
    false
}

#[cfg(test)]
fn halt_after(name: &str) -> bool {
    HALT_AFTER.with(|cell| cell.get() == Some(name))
}

#[cfg(not(test))]
fn halt_after(_name: &str) -> bool {
    false
}

#[cfg(test)]
fn set_halt(before: Option<&'static str>, after: Option<&'static str>) {
    HALT_BEFORE.with(|cell| cell.set(before));
    HALT_AFTER.with(|cell| cell.set(after));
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

fn write(path: &Path, text: &str) -> Result<(), Error> {
    std::fs::write(path, text).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

fn write_manifest(dir: &Path, manifest: &ReleaseManifest) -> Result<(), Error> {
    let text = serde_json::to_string_pretty(manifest)? + "\n";
    write(&dir.join("release.json"), &text)
}

#[cfg(test)]
mod test_key;
#[cfg(test)]
pub(crate) use test_key::{sign, sign_beside, sign_with};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeDocker, FakeSystem};
    use crate::manifest::{Images, PinnedImage};

    /// The fixture the faces' tests check is what this key signs today.
    #[test]
    fn the_pinned_signed_manifest_is_what_the_test_key_signs() {
        let text =
            serde_json::to_string_pretty(&manifest("0.1.0", ['a', 'b', 'c'])).expect("json") + "\n";
        assert_eq!(text, crate::fake::SIGNED_MANIFEST);
        let (key, signature) = sign(text.as_bytes());
        assert_eq!(key, crate::fake::SIGNED_MANIFEST_KEY);
        assert_eq!(signature, crate::fake::SIGNED_MANIFEST_SIG);
    }

    fn manifest(version: &str, digests: [char; 3]) -> ReleaseManifest {
        let image = |name: &str, digest: char| PinnedImage {
            image: name.to_string(),
            digest: format!("sha256:{}", digest.to_string().repeat(64)),
        };
        ReleaseManifest {
            database_version: Some(crate::manifest::BEFORE_4.into()),
            version: version.to_string(),
            images: Images {
                database: image("surrealdb/surrealdb", digests[0]),
                server: image("ghcr.io/example/xlarge-server", digests[1]),
                caddy: image("caddy", digests[2]),
            },
        }
    }

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "harbor-update-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("install")).expect("install folder");
        folder
    }

    /// An install folder with the old release in it, and the new release
    /// written beside it: `(request, public keys, folder)`.
    fn prepared(name: &str, tamper: bool) -> (UpdateRequest, ReleaseKeys, PathBuf) {
        prepared_with(name, tamper, None)
    }

    /// `prepared`, with the new release naming the SurrealDB it runs.
    fn prepared_with(
        name: &str,
        tamper: bool,
        database: Option<&str>,
    ) -> (UpdateRequest, ReleaseKeys, PathBuf) {
        let folder = temp_folder(name);
        let install = folder.join("install");
        let old = manifest("0.1.0", ['a', 'b', 'c']);
        let mut new = manifest("0.2.0", ['d', 'e', 'f']);
        new.database_version = Some(database.unwrap_or(crate::manifest::BEFORE_4).into());
        std::fs::write(
            install.join("release.json"),
            serde_json::to_string_pretty(&old).expect("json"),
        )
        .expect("release.json");
        let plan = crate::InstallPlan::new(
            crate::Answers {
                install_dir: install.clone(),
                ..crate::Answers::default()
            },
            old,
        )
        .expect("plan");
        std::fs::write(
            install.join("compose.yml"),
            crate::install::compose_yaml(&plan),
        )
        .expect("compose.yml");

        if database.is_some() {
            // An installed 3.3.5 manifest predates database_version.
            let mut legacy = plan.manifest.clone();
            legacy.database_version = None;
            write_manifest(&install, &legacy).unwrap();
            let secrets = install.join("secrets");
            crate::install::private_folder(&secrets).unwrap();
            for path in ["namespace.surql", "admin_password", "namespace_password"] {
                crate::install::write(&secrets.join(path), "test", true).unwrap();
            }
            std::fs::write(install.join("Caddyfile"), "test").unwrap();
        }
        let mut text = serde_json::to_string_pretty(&new).expect("json") + "\n";
        if tamper {
            text = text.replace("0.2.0", "0.2.1");
        }
        let release = folder.join("release.json.new");
        std::fs::write(&release, &text).expect("manifest");
        let keys = if tamper {
            // Signed for the untampered text, so neither side may verify.
            sign_beside(
                &release,
                serde_json::to_string_pretty(&new).expect("json").as_bytes(),
            )
        } else {
            sign_beside(&release, text.as_bytes())
        };
        let request = UpdateRequest {
            install_dir: install,
            backup_dir: folder.join("backups"),
            source: ReleaseSource::File(release),
            keys,
        };
        let keys = request.keys.clone();
        (request, keys, folder)
    }

    #[test]
    fn update_check_reads_the_signature_and_writes_nothing() {
        let (request, _, folder) = prepared("check", false);
        let compose = folder.join("install").join("compose.yml");
        let before = std::fs::read(&compose).expect("compose");
        let note = check_only(&request, &FakeSystem::default()).expect("checked");
        assert_eq!(note.from, "0.1.0");
        assert_eq!(note.to, "0.2.0");
        assert!(note.ready);
        assert_eq!(std::fs::read(&compose).expect("compose"), before);
        assert!(!folder.join("backups").exists());
        let (bad, _, _) = prepared("check-bad", true);
        assert!(check_only(&bad, &FakeSystem::default()).is_err());
    }

    #[test]
    fn a_good_release_is_signed_read_and_pulled_by_digest() {
        let (request, _key, folder) = prepared("good", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        assert_eq!(plan.from.version, "0.1.0");
        assert_eq!(plan.to.version, "0.2.0");
        assert_eq!(plan.steps().len(), 8);
        assert!(
            plan.compose_after.contains(&format!(
                "ghcr.io/example/xlarge-server@sha256:{}",
                "e".repeat(64)
            )),
            "the new digest is in the compose file"
        );
        assert!(plan.compose_after.contains("for Yerly XL 0.2.0."));

        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(!updated.rolled_back);
        assert!(updated.healthy());
        assert_eq!(updated.from, "0.1.0");
        assert_eq!(updated.to, "0.2.0");
        assert_eq!(docker.pulls.get(), 1);
        assert_eq!(docker.ups.get(), 1);
        assert!(folder.join("backups").join(&updated.backup).is_dir());
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"d".repeat(64)),
            "compose.yml now names the release"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.2.0");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_signature_that_does_not_match_is_refused_before_anything_is_pulled() {
        let (request, _key, folder) = prepared("tampered", true);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let error = UpdatePlan::new(&request, &system).expect_err("refused");
        assert!(matches!(error, Error::Signature(_)), "{error:?}");
        assert_eq!(docker.pulls.get(), 0);
        assert!(
            !folder.join("backups").exists(),
            "nothing was backed up either"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_release_with_no_signature_beside_it_is_refused() {
        let (request, _key, folder) = prepared("lonely", false);
        let ReleaseSource::File(path) = &request.source else {
            panic!("a file");
        };
        std::fs::remove_file(format!("{}.sig", path.display())).expect("remove the signature");
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(matches!(error, Error::Signature(_)), "{error:?}");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_build_with_no_key_refuses_every_release() {
        let (mut request, _key, folder) = prepared("nokey", false);
        request.keys = ReleaseKeys::default();
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(matches!(error, Error::Signature(_)));
        // One side's keys alone is a build that cannot check a release either.
        request.keys = crate::fake::release_keys();
        request.keys.mldsa.clear();
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(
            error.to_string().contains("carries no release key"),
            "{error}"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_release_that_does_not_come_up_is_rolled_back_and_says_so() {
        let (request, _key, folder) = prepared("rollback", false);
        let system = FakeSystem::default();
        let docker = FakeDocker {
            unhealthy_ups: 1,
            ..FakeDocker::default()
        };
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.rolled_back);
        assert!(!updated.healthy());
        assert!(updated.health.all_healthy(), "the old version came back");
        let detail = updated.detail.as_deref().unwrap_or("");
        assert!(
            detail.contains("not healthy: server"),
            "the service that did not come up is named: {detail}"
        );
        assert!(
            detail.contains("xlarge logs server"),
            "the log is named: {detail}"
        );
        assert_eq!(docker.pulls.get(), 1, "the old images were kept");
        assert_eq!(docker.stops.get(), 1, "the new version was stopped");
        assert_eq!(docker.ups.get(), 2);
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"b".repeat(64)),
            "the old digest is back in the compose file"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0", "the old release is named again");
        assert!(folder.join("backups").join(&updated.backup).is_dir());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_version_it_already_runs_is_not_an_update() {
        let (request, _key, folder) = prepared("same", false);
        // Sign the release the stack already runs, and say it is the new one.
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        let text = serde_json::to_string_pretty(&installed).expect("json") + "\n";
        let ReleaseSource::File(path) = &request.source else {
            panic!("a file");
        };
        std::fs::write(path, &text).expect("manifest");
        sign_beside(path, text.as_bytes());
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("nothing to do");
        assert!(matches!(error, Error::Plan(_)));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_compose_file_of_another_install_is_refused() {
        let (request, _key, folder) = prepared("other", false);
        std::fs::write(
            folder.join("install").join("compose.yml"),
            "name: something-else\n",
        )
        .expect("compose.yml");
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(matches!(error, Error::Plan(_)));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn an_address_is_read_with_curl_and_its_signature_from_the_same_address() {
        let (request, _key, folder) = prepared("url", false);
        let ReleaseSource::File(path) = &request.source else {
            panic!("a file");
        };
        let text = std::fs::read_to_string(path).expect("manifest");
        let signature =
            std::fs::read_to_string(format!("{}.sig", path.display())).expect("signature");
        let source = ReleaseSource::Url("https://releases.example.com/release.json".into());
        let system = FakeSystem {
            program_answer: Ok(text),
            ..FakeSystem::default()
        };
        let (read, _) = source.read(&system).expect("fetched");
        assert!(read.contains("0.2.0"));
        let runs = system.runs.borrow();
        assert_eq!(runs[0].0, "curl");
        assert_eq!(
            runs[0].1.last().map(String::as_str),
            Some("https://releases.example.com/release.json")
        );
        // The signatures are asked for at the same address, `.sig` and
        // `.mldsa` after it.
        assert_eq!(
            runs[1].1.last().map(String::as_str),
            Some("https://releases.example.com/release.json.sig")
        );
        assert_eq!(
            runs[2].1.last().map(String::as_str),
            Some("https://releases.example.com/release.json.mldsa")
        );
        assert!(!signature.is_empty());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_source_is_a_file_or_an_address_as_a_person_writes_it() {
        assert_eq!(
            ReleaseSource::parse("https://example.com/r.json"),
            ReleaseSource::Url("https://example.com/r.json".into())
        );
        assert_eq!(
            ReleaseSource::parse("/tmp/release.json"),
            ReleaseSource::File(PathBuf::from("/tmp/release.json"))
        );
        assert_eq!(
            ReleaseSource::Url("https://example.com/r.json".into()).describe(),
            "https://example.com/r.json"
        );
    }

    #[test]
    fn a_release_that_fails_its_health_check_leaves_the_data_as_it_was_before_the_update() {
        use std::cell::RefCell;
        use std::collections::BTreeMap;
        let (request, _key, folder) = prepared("data", false);
        let system = FakeSystem::default();
        let docker = FakeDocker {
            unhealthy_ups: 1,
            workspace: RefCell::new(Some(crate::fake::WorkspaceBytes::new(
                b"rows-before\n".to_vec(),
                BTreeMap::from([("note.txt".into(), b"file-before\n".to_vec())]),
            ))),
            ..FakeDocker::default()
        };
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.rolled_back);
        let workspace = docker.workspace.borrow();
        let workspace = workspace.as_ref().expect("workspace");
        assert_eq!(workspace.database.as_slice(), b"rows-before\n");
        assert_eq!(
            workspace.files.get("note.txt").map(Vec::as_slice),
            Some(b"file-before\n".as_slice())
        );
        let execs = docker.execs.borrow();
        assert!(
            execs[0].starts_with("touch", &["/srv/xlarge/files/maintenance"]),
            "maintenance is on before the backup: {:?}",
            execs[0]
        );
        assert!(
            execs
                .iter()
                .any(|exec| exec.starts_with("xlarge-server", &["admin", "tenant", "export"])),
            "the backup is the server's own export"
        );
        assert!(
            execs
                .iter()
                .any(|exec| exec.starts_with("rm", &["-f", "/srv/xlarge/files/maintenance"])),
            "maintenance goes off after the old version is healthy"
        );
        let touch = execs
            .iter()
            .position(|exec| exec.starts_with("touch", &[]))
            .expect("touch");
        let export = execs
            .iter()
            .position(|exec| exec.command.iter().any(|word| word == "export"))
            .expect("export");
        assert!(touch < export, "maintenance is on before the backup");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A stack on SurrealDB 3.x, its workspace in the store compose.yml opens.
    fn on_3x(rows: &[u8]) -> FakeDocker {
        use std::cell::RefCell;
        use std::collections::BTreeMap;
        FakeDocker {
            workspace: RefCell::new(Some(crate::fake::WorkspaceBytes::new(
                rows.to_vec(),
                BTreeMap::from([("note.txt".into(), b"file-before\n".to_vec())]),
            ))),
            store: RefCell::new(Some(crate::manifest::compose_store("3.3.5"))),
            ..FakeDocker::default()
        }
    }

    fn position(execs: &[crate::fake::Exec], word: &str) -> Vec<usize> {
        execs
            .iter()
            .enumerate()
            .filter(|(_, exec)| exec.command.iter().any(|got| got == word))
            .map(|(at, _)| at)
            .collect()
    }

    /// Spec: an existing 3.x store reaches SurrealDB 4.1 one way. The backup is
    /// the old server's export on the old SurrealDB, the new release opens a
    /// new store, and the backup is imported into it. The 3.x store is never
    /// opened by 4.1.
    #[test]
    fn a_move_to_surrealdb_4_backs_up_on_3x_and_imports_into_a_new_store() {
        let (request, _key, folder) = prepared_with("move", false, Some("4.1.2"));
        let system = FakeSystem::default();
        let docker = on_3x(b"rows-before\n");
        let path = request.install_dir.join("compose.yml");
        let legacy = std::fs::read_to_string(&path)
            .expect("compose")
            .replace("service_started", "service_healthy");
        std::fs::write(path, legacy).expect("legacy compose");
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        assert!(
            plan.compose_after
                .contains("server:\n        condition: service_started")
        );
        assert!(plan.moves_store);
        assert!(
            plan.steps()
                .iter()
                .any(|step| step.contains("on SurrealDB 3.3.5")),
            "{:?}",
            plan.steps()
        );
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.healthy(), "{updated:?}");

        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        #[cfg(target_os = "linux")]
        assert_eq!(compose.matches("group_add:").count(), 3);
        assert!(
            compose.contains("surrealkv:///home/nonroot/xlarge-v4.db"),
            "{compose}"
        );
        assert!(
            !compose.contains("surrealkv:///home/nonroot/xlarge.db"),
            "{compose}"
        );
        let workspace = docker.workspace.borrow();
        assert_eq!(
            workspace.as_ref().expect("workspace").database.as_slice(),
            b"rows-before\n",
            "the 4.1 store holds what the 3.x store held"
        );
        assert_eq!(
            docker
                .stores
                .borrow()
                .get(&crate::manifest::compose_store("3.3.5")),
            Some(&(b"rows-before\n".to_vec(), false)),
            "the 3.x store is kept as it was"
        );
        let execs = docker.execs.borrow();
        let exports = position(&execs, "export");
        let imports = position(&execs, "import");
        assert_eq!(exports.len(), 1, "{execs:?}");
        assert_eq!(imports.len(), 1, "{execs:?}");
        assert!(exports[0] < imports[0], "the backup comes first");
        assert_eq!(docker.ups.get(), 1, "one start, on the new store");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A move that fails, here in the import, starts the old release again on
    /// the 3.x store as it was: nothing is restored over it, so the only
    /// writes it ever saw are its own.
    #[test]
    fn a_failed_move_starts_the_old_release_on_the_untouched_3x_store() {
        let (request, _key, folder) = prepared_with("move-fails", false, Some("4.1.2"));
        let system = FakeSystem::default();
        let docker = on_3x(b"rows-before\n");
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .expect("workspace")
            .failing_imports = 1;
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.rolled_back);
        assert!(updated.health.all_healthy(), "the old version came back");
        let detail = updated.detail.as_deref().unwrap_or("");
        assert!(detail.contains("SurrealDB 4.1.2"), "{detail}");

        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains("surrealkv:///home/nonroot/xlarge.db"),
            "{compose}"
        );
        assert!(
            compose.contains(&"b".repeat(64)),
            "the old server is named again"
        );
        let workspace = docker.workspace.borrow();
        assert_eq!(
            workspace.as_ref().expect("workspace").database.as_slice(),
            b"rows-before\n",
            "the old release runs on the 3.x store as it was"
        );
        assert_eq!(
            docker
                .stores
                .borrow()
                .get(&crate::manifest::compose_store("4.1.2"))
                .map(|(rows, _)| rows.as_slice()),
            Some(b"half".as_slice()),
            "the half import stayed in the new store"
        );
        let execs = docker.execs.borrow();
        assert_eq!(
            position(&execs, "import").len(),
            1,
            "nothing restored over it: {execs:?}"
        );
        assert!(
            execs
                .iter()
                .any(|exec| exec.starts_with("rm", &["-f", "/srv/xlarge/files/maintenance"])),
            "maintenance goes off once the old version is healthy"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A move killed after its import is rolled back by the next run, on the
    /// 3.x store, without the backup restored over it.
    #[test]
    fn a_move_killed_before_it_was_healthy_is_rolled_back_onto_the_3x_store() {
        let (request, _key, folder) = prepared_with("move-killed", false, Some("4.1.2"));
        let system = FakeSystem::default();
        let docker = on_3x(b"rows-before\n");
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(None, Some("carry"));
        let stopped = update(&plan, &docker, &system, HealthCheck::at_once());
        set_halt(None, None);
        assert!(stopped.is_err(), "the update was killed");
        let updated = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("resume")
        .expect("an open journal");
        assert!(updated.rolled_back);
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains("surrealkv:///home/nonroot/xlarge.db"),
            "{compose}"
        );
        let workspace = docker.workspace.borrow();
        assert_eq!(
            workspace.as_ref().expect("workspace").database.as_slice(),
            b"rows-before\n"
        );
        assert_eq!(position(&docker.execs.borrow(), "import").len(), 1);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_compose_file_that_does_not_open_the_3x_store_is_not_moved_by_guess() {
        let (request, _key, folder) = prepared_with("move-unknown", false, Some("4.1.2"));
        let compose = folder.join("install").join("compose.yml");
        let text = std::fs::read_to_string(&compose).expect("compose");
        std::fs::write(&compose, text.replace("xlarge.db", "elsewhere.db")).expect("write");
        let error = UpdatePlan::new(&request, &FakeSystem::default()).expect_err("refused");
        assert!(error.to_string().contains("not moved by guess"), "{error}");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_move_checks_the_platform_ledger_before_opening_the_new_store() {
        let (request, _, folder) = prepared_with("ledger", false, Some("4.1.2"));
        let system = FakeSystem::default();
        let mut docker = on_3x(b"before\n");
        docker.lose_erasures = true;
        let plan = UpdatePlan::new(&request, &system).unwrap();
        let result = update(&plan, &docker, &system, HealthCheck::at_once()).unwrap();
        assert!(result.rolled_back);
        assert!(
            result
                .detail
                .as_ref()
                .unwrap()
                .contains("erasure records differ"),
            "{result:?}"
        );
        assert_eq!(
            docker.workspace.borrow().as_ref().unwrap().database,
            b"before\n"
        );
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn a_move_cannot_leave_a_late_commit_on_the_old_store() {
        let (request, _, folder) = prepared_with("late", false, Some("4.1.2"));
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let plan = UpdatePlan::new(&request, &system).unwrap();
        set_halt(None, Some("backup"));
        let stopped = update(&plan, &docker, &system, HealthCheck::at_once());
        set_halt(None, None);
        assert!(stopped.is_err());
        // Even if the old release was started again during the interruption,
        // a resumed move may never install the stale snapshot.
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .unwrap()
            .database
            .extend_from_slice(b"late\n");
        let result = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        );
        assert!(result.unwrap().unwrap().healthy());
        assert_eq!(
            docker.workspace.borrow().as_ref().unwrap().database,
            b"before\nlate\n"
        );
        std::fs::remove_dir_all(folder).ok();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_move_checks_legacy_mounts_before_maintenance() {
        let (request, _, folder) = prepared_with("mounts", false, Some("4.1.2"));
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let plan = UpdatePlan::new(&request, &system).unwrap();
        let secrets = request.install_dir.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        crate::install::write(&secrets.join("namespace.surql"), "private", true).unwrap();
        std::fs::remove_file(secrets.join("admin_password")).unwrap();
        let result = update(&plan, &docker, &system, HealthCheck::at_once());
        assert!(result.is_err(), "missing server mounts must be refused");
        assert!(docker.execs.borrow().is_empty());
        assert_eq!(docker.stops.get(), 0);
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn a_bad_backup_is_refused_before_any_image_changes() {
        let (request, _key, folder) = prepared("checksum", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(None, Some("backup"));
        let error = update(&plan, &docker, &system, HealthCheck::at_once()).expect_err("halted");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        set_halt(None, None);
        let journal =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        let value: serde_json::Value = serde_json::from_str(&journal).expect("json");
        let backup = value["backup_folder"].as_str().expect("folder");
        let mut bytes =
            std::fs::read(PathBuf::from(backup).join("database.xlarge")).expect("export");
        bytes.push(b'x');
        std::fs::write(PathBuf::from(backup).join("database.xlarge"), bytes).expect("tamper");
        let error = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect_err("the checksum does not match");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        assert_eq!(docker.pulls.get(), 0, "no image was pulled");
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"b".repeat(64)),
            "the old digest is untouched"
        );
        let closed =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        assert!(closed.contains("\"open\": false"));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_killed_update_is_resumed_from_the_journal() {
        let (request, _key, folder) = prepared("killed", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(Some("swap"), None);
        let error = update(&plan, &docker, &system, HealthCheck::at_once()).expect_err("killed");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        set_halt(None, None);
        let journal =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        assert!(journal.contains("\"name\": \"swap\""));
        assert!(
            journal.contains("\"done\": false"),
            "the step was written before it ran: {journal}"
        );
        let compose =
            std::fs::read_to_string(folder.join("install").join("compose.yml")).expect("compose");
        assert!(
            compose.contains(&"b".repeat(64)),
            "swap had not been marked done"
        );
        let updated = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("resumed")
        .expect("an open journal");
        assert!(
            updated.rolled_back,
            "an image step had started, so it rolls back"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0");
        let closed =
            std::fs::read_to_string(folder.join("install").join(JOURNAL_FILE)).expect("journal");
        assert!(closed.contains("\"open\": false"));
        assert!(
            resume(
                &request.install_dir,
                &docker,
                &system,
                HealthCheck::at_once()
            )
            .expect("quiet")
            .is_none(),
            "a closed journal is not run again"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_killed_update_that_was_already_healthy_is_finished() {
        let (request, _key, folder) = prepared("finish", false);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        set_halt(None, Some("health"));
        let error = update(&plan, &docker, &system, HealthCheck::at_once()).expect_err("killed");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        set_halt(None, None);
        assert_eq!(docker.stops.get(), 0, "it is not rolled back");
        let updated = resume(
            &request.install_dir,
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("resumed")
        .expect("open");
        assert!(!updated.rolled_back);
        assert!(updated.healthy());
        assert_eq!(docker.pulls.get(), 1, "the release was not pulled again");
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.2.0");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn compose_rollback_recovers_erasures_before_reopening() {
        let (request, _, folder) = prepared_with("rollback-ledger", false, Some("4.1.2"));
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let copies = vec![serde_json::json!({"tenant":"acme","entry":"one","number":1})];
        docker.ledger.rows.replace(copies.clone());
        let plan = UpdatePlan::new(&request, &system).unwrap();
        let check = HealthCheck::at_once();
        update(&plan, &docker, &system, check).expect("move");
        docker.stores.borrow_mut().clear();
        docker.ledger.rows.borrow_mut().clear();
        docker.ledger.discard.set(true);
        let hand = RollbackRequest {
            install_dir: request.install_dir.clone(),
            backup_dir: request.backup_dir.clone(),
            id: None,
        };
        let failure = rollback(&hand, &docker, &system, check).expect_err("missing ledger");
        assert!(failure.to_string().contains("erasure"), "{failure}");
        assert!(docker.workspace.borrow().as_ref().unwrap().maintenance());
        let count = docker.execs.borrow().len();
        docker.ledger.discard.set(false);
        rollback(&hand, &docker, &system, check).expect("resume");
        assert!(position(&docker.execs.borrow()[count..], "import").is_empty());
        assert_eq!(*docker.ledger.rows.borrow(), copies);
        assert!(!docker.workspace.borrow().as_ref().unwrap().maintenance());
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn compose_rollback_guards_the_old_stack_and_never_replays_a_returned_import() {
        for command in ["update", "rollback"] {
            let (request, _key, _folder) =
                prepared_with(&format!("guard-{command}"), false, Some("4.1.2"));
            let system = FakeSystem::default();
            let docker = on_3x(b"before\n");
            let plan = UpdatePlan::new(&request, &system).expect("plan");
            let check = HealthCheck::at_once();
            update(&plan, &docker, &system, check).expect("move");
            let hand = RollbackRequest {
                install_dir: request.install_dir.clone(),
                backup_dir: request.backup_dir.clone(),
                id: None,
            };
            set_halt(Some("restore"), None);
            let _ = rollback(&hand, &docker, &system, check).expect_err("before restore");
            set_halt(None, None);
            assert!(docker.workspace.borrow().as_ref().unwrap().maintenance());
            set_halt(None, Some("restore_applied"));
            let _ = rollback(&hand, &docker, &system, check).expect_err("after import");
            set_halt(None, None);
            let count = docker.execs.borrow().len();
            docker.workspace.borrow_mut().as_mut().unwrap().database = b"later\n".to_vec();
            if command == "update" {
                update(&plan, &docker, &system, check).expect("resume");
            } else {
                rollback(&hand, &docker, &system, check).expect("resume");
            }
            let calls = docker.execs.borrow();
            for word in ["delete", "import"] {
                assert!(position(&calls[count..], word).is_empty());
            }
            for word in ["export", "restore-check"] {
                assert_eq!(position(&calls[count..], word).len(), 1);
            }
            let workspace = docker.workspace.borrow();
            let live = workspace.as_ref().unwrap();
            assert_eq!(live.database, b"later\n");
            assert!(!live.maintenance());
        }
    }

    #[test]
    fn compose_rollback_keeps_an_uncertain_import_in_maintenance() {
        let (request, _key, _folder) = prepared("uncertain", false);
        let system = FakeSystem::default();
        let docker = on_3x(b"before\n");
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let check = HealthCheck::at_once();
        update(&plan, &docker, &system, check).expect("update");
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .unwrap()
            .failing_imports = 1;
        let hand = RollbackRequest {
            install_dir: request.install_dir.clone(),
            backup_dir: request.backup_dir.clone(),
            id: None,
        };
        assert!(rollback(&hand, &docker, &system, check).is_err());
        assert!(update(&plan, &docker, &system, check).is_err());
        assert!(rollback(&hand, &docker, &system, check).is_err());
        assert_eq!(position(&docker.execs.borrow(), "import").len(), 1);
        assert!(docker.workspace.borrow().as_ref().unwrap().maintenance());
    }

    #[test]
    fn rollback_by_hand_restores_one_of_the_last_updates_and_refuses_an_older_one() {
        use std::cell::RefCell;
        use std::collections::BTreeMap;
        let (request, _key, folder) = prepared("hand", false);
        let system = FakeSystem::default();
        let docker = FakeDocker {
            workspace: RefCell::new(Some(crate::fake::WorkspaceBytes::new(
                b"rows-before\n".to_vec(),
                BTreeMap::from([("note.txt".into(), b"file-before\n".to_vec())]),
            ))),
            ..FakeDocker::default()
        };
        let plan = UpdatePlan::new(&request, &system).expect("plan");
        let updated = update(&plan, &docker, &system, HealthCheck::at_once()).expect("update");
        assert!(updated.healthy());
        docker
            .workspace
            .borrow_mut()
            .as_mut()
            .expect("workspace")
            .database = b"rows-after\n".to_vec();
        let rolled = rollback(
            &RollbackRequest {
                install_dir: request.install_dir.clone(),
                backup_dir: request.backup_dir.clone(),
                id: None,
            },
            &docker,
            &system,
            HealthCheck::at_once(),
        )
        .expect("rollback");
        assert!(rolled.rolled_back);
        assert_eq!(rolled.backup, updated.backup);
        assert_eq!(
            docker
                .workspace
                .borrow()
                .as_ref()
                .expect("workspace")
                .database
                .as_slice(),
            b"rows-before\n"
        );
        let installed =
            ReleaseManifest::from_file(&folder.join("install").join("release.json")).expect("read");
        assert_eq!(installed.version, "0.1.0");

        let mut history = load_history(&request.install_dir).expect("history");
        let kept = history.entries[0].clone();
        history.entries = (0..ROLLBACK_KEEP)
            .map(|index| {
                let mut record = kept.clone();
                record.backup = format!("only-five-{index}");
                record
            })
            .collect();
        std::fs::write(
            folder.join("install").join("updates.json"),
            serde_json::to_string_pretty(&history).expect("json"),
        )
        .expect("history");
        let error =
            plan_rollback(&request.install_dir, Some(&updated.backup)).expect_err("too old");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        let plan = plan_rollback(&request.install_dir, None).expect("the newest of the five");
        assert_eq!(plan.backup, "only-five-0");
        std::fs::remove_dir_all(&folder).ok();
    }
}
