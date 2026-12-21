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

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::backup;
use crate::docker::Docker;
use crate::manifest::ReleaseManifest;
use crate::status::{self, StatusReport};
use crate::system::System;

mod execute;
mod plan;
mod release;
#[cfg(test)]
mod tests;

pub use execute::ROLLBACK_KEEP;
pub use execute::RollbackPlan;
pub use execute::RollbackRequest;
pub use execute::plan_rollback;
pub use execute::resume;
pub use execute::rollback;
pub use execute::update;
pub use plan::HealthCheck;
pub use plan::ReleaseNote;
pub use plan::UpdatePlan;
pub use plan::UpdateRequest;
pub use plan::Updated;
pub use plan::check_only;
pub use plan::retarget;
pub use release::ReleaseSource;
pub use release::read_signed;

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
