use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::docker::Docker;
use crate::private::{self, Holds};
use crate::status::StatusReport;
use crate::system::System;
use crate::update::{self, HealthCheck};

use super::model::Backup;
use super::model::BackupPlan;
use super::model::BackupRequest;
use super::model::DATA_DIR;
use super::model::RESTORE_DIR;
use super::model::RESTORE_IN_CONTAINER;
use super::model::RESTORING;
use super::take::backup;
use super::take::list;
use super::take::with_server_read_access;
use super::verify::verify;

/// What a restore is about to do, before it does it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestorePlan {
    /// What is restored, and from where.
    pub request: BackupRequest,
    /// The backup to put back.
    pub backup: Backup,
    /// The backup taken of the stack as it is now, before anything is changed.
    pub safety: BackupPlan,
}

impl RestorePlan {
    /// Find one backup and plan its restore. Nothing is changed here.
    pub fn new(request: &BackupRequest, id: &str, system: &dyn System) -> Result<Self, Error> {
        let backups = list(&request.backup_dir)?;
        let backup = backups.named(id)?.clone();
        let folder = backup.folder(&request.backup_dir);
        if !folder.join("database.xlarge").is_file() {
            return Err(Error::Plan(format!(
                "{} has no database export",
                folder.display()
            )));
        }
        let mut safety = BackupPlan::new(request, system)?;
        // The copy taken first must not push out the backup being restored.
        safety.prune.retain(|old| old != id);
        safety.spare = Some(id.to_string());
        Ok(Self {
            request: request.clone(),
            backup,
            safety,
        })
    }

    /// The steps a person is shown before saying yes.
    pub fn steps(&self) -> Vec<String> {
        vec![
            format!(
                "check {}, and replay it under a throwaway name",
                self.backup.id
            ),
            "turn maintenance on and sign everybody out".to_string(),
            format!("back the stack up, as {}", self.safety.id()),
            format!(
                "put {} back over {}; if that stops, {} goes back by itself",
                self.backup.id,
                self.request.tenant,
                self.safety.id()
            ),
            "start the stack again and check every service".to_string(),
        ]
    }
}

/// What a restore did.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Restored {
    /// The backup that was put back.
    pub from: String,
    /// The backup taken of the stack before it was touched, or `-` when the
    /// workspace was already deleted and there was nothing to take.
    pub safety: String,
    /// The stack as it is now.
    pub health: StatusReport,
}

impl Restored {
    /// Whether every service came back healthy.
    pub fn healthy(&self) -> bool {
        self.health.all_healthy()
    }
}

/// What a restore asks of a stack, whichever runtime keeps it. The order of the
/// steps, and what a failure does, is [`restore_stack`]'s alone.
pub(crate) trait Stack {
    /// `xlarge-server admin tenant …` on this stack.
    fn tenant(&self, args: &[&str]) -> Result<String, Error>;
    /// Put an export where that command can read it, and say where that is.
    fn stage(&self, export: &Path) -> Result<String, Error>;
    /// Take the staged export away again.
    fn unstage(&self) {}
    /// Refuse writes, or take them again.
    fn maintenance(&self, on: bool) -> Result<(), Error>;
    /// Take the backup a plan describes.
    fn back_up(&self, plan: &BackupPlan) -> Result<Backup, Error>;
    /// Copy one file or folder into the top of the data folder.
    fn copy_in(&self, entry: &Path) -> Result<(), Error>;
    /// Start every service again, and say how each one is.
    fn restart(&self) -> Result<StatusReport, Error>;
}

/// What the server itself keeps in the data folder. The workspace's files come
/// back with its export, written by the server: a copy made from outside is not
/// the server's to change, and every later upload would be refused.
const THE_SERVERS_OWN: [&str; 3] = ["tenants", "takeouts", "maintenance"];

/// What a restore says in place of a safety copy when the workspace was already
/// deleted: there was nothing to copy.
const NO_COPY: &str = "-";

/// Whether a backup can be put back: its checksum, and then its export replayed
/// under a throwaway name, which the server removes again. Nothing of the
/// workspace's is touched.
fn prove(stack: &dyn Stack, folder: &Path) -> Result<(), Error> {
    verify(folder)?;
    let file = stack.stage(&folder.join("database.xlarge"))?;
    let replayed = stack.tenant(&["restore-check", "--file", &file]);
    stack.unstage();
    replayed.map(|_| ())
}

/// Delete the workspace and put a backup in its place.
fn swap(stack: &dyn Stack, folder: &Path, tenant: &str) -> Result<(), Error> {
    let _held = private::hold(folder)?;
    private::whole(folder)?;
    let file = stack.stage(&folder.join("database.xlarge"))?;
    // A workspace that is not there is nothing to delete, and one that could
    // not be deleted is refused by the import.
    let deleted = stack.tenant(&["delete", "--tenant", tenant, "--yes"]);
    let import = [
        "import",
        "--tenant",
        tenant,
        "--file",
        &file,
        "--over-deleted",
    ];
    let imported = stack.tenant(&import);
    stack.unstage();
    imported.map_err(|error| match deleted {
        Ok(_) => error,
        Err(first) => Error::Restore(format!("{first}; {error}")),
    })?;
    let Ok(entries) = std::fs::read_dir(folder.join("files")) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if !THE_SERVERS_OWN.iter().any(|own| entry.file_name() == *own) {
            stack.copy_in(&entry.path())?;
        }
    }
    Ok(())
}

/// The state the server gives a workspace, when it knows it.
fn state_of(stack: &dyn Stack, tenant: &str) -> Result<Option<String>, Error> {
    Ok(stack.tenant(&["list"])?.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some(tenant)).then(|| words.next().unwrap_or_default().to_string())
    }))
}

/// The copy an unfinished restore names is a backup of this folder, or it is
/// not put back: the name comes from a file.
fn a_copy_here(backup_dir: &Path, marker: &Path, named: &str) -> Result<(), Error> {
    if named == NO_COPY || list(backup_dir)?.find(named).is_some() {
        return Ok(());
    }
    Err(Error::Restore(format!(
        "an earlier restore did not finish, and {} names no backup in {}. Nothing was changed. See which backup holds the workspace, then remove that file and run the restore again",
        marker.display(),
        backup_dir.display()
    )))
}

/// Put a backup back: proved first, then with the server refusing writes and
/// everybody signed out, and only after a copy of what is there. A restore that
/// stops after that puts the copy back by itself and names it.
pub(crate) fn restore_stack(plan: &RestorePlan, stack: &dyn Stack) -> Result<Restored, Error> {
    let tenant = plan.request.tenant.as_str();
    let folder = plan.backup.folder(&plan.request.backup_dir);
    let marker = plan.request.backup_dir.join(RESTORING);
    // Before the backup is read, where a folder's own list keeps others out.
    if cfg!(windows) {
        private::take(&plan.request.backup_dir, Holds::Backups)?;
    }
    private::entry(&marker)?;
    // From the proof until it is back, it is the same folder.
    let _held = private::hold(&folder)?;
    prove(stack, &folder)?;

    let state = state_of(stack, tenant)?;
    let unfinished = match std::fs::read_to_string(&marker) {
        Err(source) if source.kind() != std::io::ErrorKind::NotFound => {
            return Err(Error::Io {
                path: marker,
                source,
            });
        }
        read => read.ok(),
    };
    let copied = match (state.as_deref(), unfinished) {
        (Some("deleted" | "suspended"), Some(earlier)) => {
            a_copy_here(&plan.request.backup_dir, &marker, &earlier)?;
            stack.maintenance(true).map(|()| earlier)
        }
        (Some("deleted"), None) => stack.maintenance(true).map(|()| NO_COPY.to_string()),
        _ => stack
            .maintenance(true)
            .and_then(|()| stack.tenant(&["end-sessions", "--tenant", tenant]))
            .and_then(|_| stack.back_up(&plan.safety))
            .map(|taken| taken.id),
    };
    let ready = copied.and_then(|safety| {
        crate::install::replace_private(&marker, safety.as_bytes())?;
        Ok(safety)
    });
    let safety = match ready {
        Ok(safety) => safety,
        Err(error) => {
            // Nothing was deleted, so people go on working - unless the server
            // cannot be brought out of maintenance. Then it is still refusing
            // writes, and the operator needs both failures.
            return Err(match stack.maintenance(false) {
                Ok(()) => error,
                Err(off) => Error::Restore(format!(
                    "{error}. Turning maintenance off also failed: {off}. The server still refuses writes; the command that ends it is: xlarge restore {} --yes",
                    plan.backup.id
                )),
            });
        }
    };

    if let Err(error) = swap(stack, &folder, tenant) {
        return Err(undo(plan, stack, &safety, &marker, error));
    }
    let health = open_again(stack, &marker).map_err(|error| {
        Error::Restore(format!(
            "{} is back, but the stack did not start again: {error}. The stack before it is {safety}",
            plan.backup.id
        ))
    })?;
    Ok(Restored {
        from: plan.backup.id.clone(),
        safety,
        health,
    })
}

/// Maintenance goes off before the restart: a stack that does not start again
/// must not be left refusing writes once somebody has repaired it.
fn open_again(stack: &dyn Stack, marker: &Path) -> Result<StatusReport, Error> {
    let _ = std::fs::remove_file(marker);
    stack.maintenance(false)?;
    // The server kept connections to the database that was removed.
    stack.restart()
}

/// Put the copy taken first back, and say what happened and what it is called.
fn undo(plan: &RestorePlan, stack: &dyn Stack, safety: &str, marker: &Path, error: Error) -> Error {
    let id = &plan.backup.id;
    if safety == NO_COPY {
        return Error::Restore(format!(
            "{id} was not restored: {error}. The workspace was already deleted, so there was no copy to put back"
        ));
    }
    let folder = plan.request.backup_dir.join(safety);
    if let Err(again) = swap(stack, &folder, &plan.request.tenant) {
        return Error::Restore(format!(
            "{id} was not restored: {error}. The copy taken first, {safety}, did not go back either: {again}. It is kept, and the server refuses writes until it is back: xlarge restore {safety} --yes"
        ));
    }
    let started = match open_again(stack, marker) {
        Ok(_) => String::new(),
        Err(again) => format!(", but the stack did not start again: {again}"),
    };
    Error::Restore(format!(
        "{id} was not restored: {error}. The copy taken first, {safety}, was put back{started}"
    ))
}

/// A stack Compose keeps.
struct Composed<'a> {
    dir: &'a Path,
    docker: &'a dyn Docker,
    system: &'a dyn System,
}

impl Composed<'_> {
    fn exec(&self, command: &[&str]) -> Result<String, Error> {
        let command: Vec<String> = command.iter().map(|word| (*word).to_string()).collect();
        self.docker
            .compose_exec(self.dir, "server", &command)
            .map_err(Error::Docker)
    }
}

impl Stack for Composed<'_> {
    fn tenant(&self, args: &[&str]) -> Result<String, Error> {
        self.exec(&[&["xlarge-server", "admin", "tenant"], args].concat())
    }

    fn stage(&self, export: &Path) -> Result<String, Error> {
        // In a folder of the server's own: what a copy leaves in `/tmp` itself
        // is not the server's to remove (measured on Docker 29.5.2).
        self.exec(&["mkdir", "-p", RESTORE_DIR])?;
        with_server_read_access(export, || {
            self.docker
                .compose_copy_to(self.dir, export, &format!("server:{RESTORE_IN_CONTAINER}"))
                .map_err(Error::Docker)
        })?;
        Ok(RESTORE_IN_CONTAINER.to_string())
    }

    fn unstage(&self) {
        let _ = self.exec(&["rm", "-f", RESTORE_IN_CONTAINER]);
    }

    fn maintenance(&self, on: bool) -> Result<(), Error> {
        update::maintenance(self.docker, self.dir, on)
    }

    fn back_up(&self, plan: &BackupPlan) -> Result<Backup, Error> {
        backup(plan, self.docker)
    }

    fn copy_in(&self, entry: &Path) -> Result<(), Error> {
        with_server_read_access(entry, || {
            self.docker
                .compose_copy_to(self.dir, entry, &format!("server:{DATA_DIR}"))
                .map_err(Error::Docker)
        })
    }

    fn restart(&self) -> Result<StatusReport, Error> {
        self.docker.compose_stop(self.dir).map_err(Error::Docker)?;
        self.docker.compose_up(self.dir).map_err(Error::Docker)?;
        Ok(update::wait_for_health(
            self.docker,
            self.system,
            self.dir,
            HealthCheck::default(),
        ))
    }
}

/// Put one backup back over the running stack, once it is proved good.
///
/// No safety copy is taken here. `restore` takes one first; an update's
/// rollback already holds the pre-update backup and must not replace it
/// with a copy of the failed release (ADR 0049). The server has to be
/// running: the export is replayed by `xlarge-server admin`.
pub fn put_back(
    dir: &Path,
    backup_folder: &Path,
    tenant: &str,
    docker: &dyn Docker,
    system: &dyn System,
) -> Result<(), Error> {
    let stack = Composed {
        dir,
        docker,
        system,
    };
    put_back_on(&stack, backup_folder, tenant)
}

/// After an interrupted rollback, prove the workspace as it is now.
/// Checking the original backup would say nothing about the live store.
pub(crate) fn verify_live(
    dir: &Path,
    tenant: &str,
    docker: &dyn Docker,
    system: &dyn System,
) -> Result<(), Error> {
    let stack = Composed {
        dir,
        docker,
        system,
    };
    let path = "/tmp/xlarge-rollback-check.xlarge";
    let checked = stack
        .tenant(&["export", "--tenant", tenant, "--out", path])
        .and_then(|_| stack.tenant(&["restore-check", "--file", path]));
    let removed = stack.exec(&["rm", "-f", path]);
    checked?;
    removed.map(|_| ())
}

pub(crate) fn put_back_on(stack: &dyn Stack, folder: &Path, tenant: &str) -> Result<(), Error> {
    let _held = private::hold(folder)?;
    prove(stack, folder)?;
    swap(stack, folder, tenant)
}

/// Put a backup back, after proving it and taking one of the stack as it is.
pub fn restore(
    plan: &RestorePlan,
    docker: &dyn Docker,
    system: &dyn System,
) -> Result<Restored, Error> {
    let stack = Composed {
        dir: &plan.request.install_dir,
        docker,
        system,
    };
    restore_stack(plan, &stack)
}
