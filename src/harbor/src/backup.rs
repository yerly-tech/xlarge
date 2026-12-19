//! Backups, restores and the night's schedule (spec 147, task 4).
//!
//! A backup is the takeout the server already offers (`xlarge-server admin tenant
//! export`, the one `deploy/server/backup.sh` writes every night) plus the data
//! folder, in one folder named by the moment it was taken, and the newest N are
//! kept. A restore takes a backup of the stack as it is first, and only then
//! puts the older one back. The schedule is a systemd timer where systemd runs
//! the machine, and a cron line printed where it does not.
//!
//! The folder a backup is written to is one of the wizard's answers, so the
//! command line, the terminal UI and the MCP server all pass the same one.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::docker::Docker;
use crate::status::StatusReport;
use crate::system::System;
use crate::update::{self, HealthCheck};

/// How many backups are kept when nothing else is said. The same fourteen the
/// server's own nightly takeout keeps (`deploy/server/backup.sh`).
pub const KEEP: usize = 14;

/// The workspace a Harbor stack serves. `install` writes it into `compose.yml`
/// as `XLARGE_TENANT`.
pub const TENANT: &str = "acme";

/// Where the data folder is mounted in the server container.
pub const DATA_DIR: &str = "/srv/xlarge/files";

/// Where the export is written inside the server container before it is
/// copied out; it is removed again in the same run.
pub const EXPORT_IN_CONTAINER: &str = "/tmp/xlarge-backup.xlarge";

/// The folder a restore's file is copied into, made by the server's own user.
const RESTORE_DIR: &str = "/tmp/xlarge-restore";

/// Where a restore's file is copied in before it is replayed.
pub const RESTORE_IN_CONTAINER: &str = "/tmp/xlarge-restore/database.xlarge";

/// The timer's and the unit's name, so `systemctl` can be named by hand.
pub const TIMER: &str = "xlarge-backup";

/// The file a backup's checksum and file count are written to, beside
/// `backup.json`. An update reads it back before it changes an image
/// (ADR 0049).
pub const CHECKSUM_FILE: &str = "checksum";

/// When the night's backup runs, in systemd's own words.
pub const ON_CALENDAR: &str = "*-*-* 03:30:00";

/// The same moment as cron writes it.
pub const CRON_TIME: &str = "30 3 * * *";

/// Where systemd's units live on the machine.
pub const UNIT_DIR: &str = "/etc/systemd/system";

/// The timer's body, the same on every machine but for the service it starts.
const TIMER_UNIT: &str = "[Unit]\n\
     Description=Yerly XL backup, nightly (Harbor)\n\
     \n\
     [Timer]\n\
     OnCalendar=*-*-* 03:30:00\n\
     Persistent=true\n\
     RandomizedDelaySec=15m\n\
     \n\
     [Install]\n\
     WantedBy=timers.target\n";

/// What a backup takes out, where it goes, and how many are kept.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupRequest {
    /// The folder the stack's `compose.yml` and secrets are in.
    pub install_dir: PathBuf,
    /// The folder the backups are written to.
    pub backup_dir: PathBuf,
    /// The workspace whose database is exported.
    pub tenant: String,
    /// How many backups are kept, this one included.
    pub keep: usize,
}

impl BackupRequest {
    /// A request for one install folder, with the tenant and the count Harbor
    /// uses when nothing else is said.
    pub fn new(install_dir: PathBuf, backup_dir: PathBuf) -> Self {
        Self {
            install_dir,
            backup_dir,
            tenant: TENANT.to_string(),
            keep: KEEP,
        }
    }
}

/// One backup on disk, as `backup list` reads it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Backup {
    /// The folder's name: the moment it was taken, `20260601T120000Z`.
    pub id: String,
    /// That moment, written out for a person.
    pub time: String,
    /// The product version the stack was running, when it said.
    pub version: Option<String>,
    /// The workspace whose database it carries.
    pub tenant: String,
    /// Everything it wrote, in bytes.
    pub bytes: u64,
    /// How many files that is.
    pub files: u64,
}

impl Backup {
    /// The folder this backup lives in, under `backup_dir`.
    pub fn folder(&self, backup_dir: &Path) -> PathBuf {
        backup_dir.join(&self.id)
    }
}

/// The backups in one folder, newest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Backups {
    /// The folder they were read from.
    pub folder: PathBuf,
    /// Newest first.
    pub entries: Vec<Backup>,
}

impl Backups {
    /// Whether there is nothing to restore.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The backup with this id, if the folder has it.
    pub fn find(&self, id: &str) -> Option<&Backup> {
        self.entries.iter().find(|backup| backup.id == id)
    }
}

/// What a backup is about to do, before it does it. A face that writes asks
/// its person first, and an MCP client that did not confirm gets this back.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupPlan {
    /// What is taken out.
    pub request: BackupRequest,
    /// The folder this backup will be, named by the moment it starts.
    pub folder: PathBuf,
    /// The older backups this one pushes past `keep`, oldest first.
    pub prune: Vec<String>,
}

impl BackupPlan {
    /// Plan a backup for the moment `system`'s clock says.
    pub fn new(request: &BackupRequest, system: &dyn System) -> Result<Self, Error> {
        if !request.backup_dir.is_absolute() || !request.install_dir.is_absolute() {
            return Err(Error::Plan(
                "the install and backup folders must be full paths".into(),
            ));
        }
        let id = moment(system);
        let mut older: Vec<String> = list(&request.backup_dir)?
            .entries
            .into_iter()
            .map(|backup| backup.id)
            .filter(|existing| existing != &id)
            .collect();
        // Newest first, so what falls past `keep` is the tail.
        older.sort_unstable_by(|a, b| b.cmp(a));
        let room = request.keep.saturating_sub(1);
        let prune = older.into_iter().skip(room).collect();
        Ok(Self {
            request: request.clone(),
            folder: request.backup_dir.join(&id),
            prune,
        })
    }

    /// What this backup is called.
    pub fn id(&self) -> String {
        self.folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// Take the backup a plan describes: the database's export and the data
/// folder, together in one folder that only appears when it is whole.
pub fn backup(plan: &BackupPlan, docker: &dyn Docker) -> Result<Backup, Error> {
    let request = &plan.request;
    let id = plan.id();
    crate::install::private_folder(&request.backup_dir)?;
    // Under a temporary name, moved into place only when every part is there,
    // so `backup list` and a restore never pick up half a backup.
    let part = request.backup_dir.join(format!(".{id}.part"));
    if plan.folder.exists() {
        return Err(Error::Plan(format!(
            "{} is already a backup; two backups in one second would overwrite one",
            plan.folder.display()
        )));
    }
    if part.exists() {
        std::fs::remove_dir_all(&part).map_err(|source| Error::Io {
            path: part.clone(),
            source,
        })?;
    }
    crate::install::private_folder(&part)?;

    let result = write_backup(plan, docker, &part, &id);
    match result {
        Ok(taken) => {
            std::fs::rename(&part, &plan.folder).map_err(|source| Error::Io {
                path: part.clone(),
                source,
            })?;
            // The count in the file is what `backup list` reads, so it is
            // written once more with what the folder holds. Native seals a
            // backup the same way, so the checksum means the same thing.
            let taken = seal(&plan.folder, taken)?;
            restrict_tree(&plan.folder)?;
            for old in &plan.prune {
                let folder = request.backup_dir.join(old);
                if folder.is_dir() {
                    std::fs::remove_dir_all(&folder).map_err(|source| Error::Io {
                        path: folder.clone(),
                        source,
                    })?;
                }
            }
            Ok(taken)
        }
        Err(error) => {
            std::fs::remove_dir_all(&part).ok();
            Err(error)
        }
    }
}

fn write_backup(
    plan: &BackupPlan,
    docker: &dyn Docker,
    folder: &Path,
    id: &str,
) -> Result<Backup, Error> {
    let request = &plan.request;
    let dir = &request.install_dir;
    docker
        .compose_exec(
            dir,
            "server",
            &[
                "xlarge-server".to_string(),
                "admin".to_string(),
                "tenant".to_string(),
                "export".to_string(),
                "--tenant".to_string(),
                request.tenant.clone(),
                "--out".to_string(),
                EXPORT_IN_CONTAINER.to_string(),
            ],
        )
        .map_err(Error::Docker)?;
    docker
        .compose_copy_from(
            dir,
            &format!("server:{EXPORT_IN_CONTAINER}"),
            &folder.join("database.xlarge"),
        )
        .map_err(Error::Docker)?;
    // Best effort: a leftover file in /tmp is not a reason to lose the backup.
    let _ = docker.compose_exec(
        dir,
        "server",
        &[
            "rm".to_string(),
            "-f".to_string(),
            EXPORT_IN_CONTAINER.to_string(),
        ],
    );
    docker
        .compose_copy_from(dir, &format!("server:{DATA_DIR}"), &folder.join("files"))
        .map_err(Error::Docker)?;

    let taken = Backup {
        id: id.to_string(),
        time: written_out(id),
        version: installed_version(dir),
        tenant: request.tenant.clone(),
        bytes: 0,
        files: 0,
    };
    write_metadata(folder, &taken)?;
    Ok(taken)
}

fn write_metadata(folder: &Path, backup: &Backup) -> Result<(), Error> {
    let path = folder.join("backup.json");
    let text = serde_json::to_string_pretty(backup)? + "\n";
    crate::install::write(&path, &text, true)
}

/// Keep every copied export and uploaded file as private as the folder itself.
pub(crate) fn restrict_tree(folder: &Path) -> Result<(), Error> {
    let mut paths = vec![folder.to_path_buf()];
    while let Some(path) = paths.pop() {
        let metadata = std::fs::symlink_metadata(&path).map_err(|source| Error::Io {
            path: path.clone(),
            source,
        })?;
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            crate::install::private_folder(&path)?;
            for entry in std::fs::read_dir(&path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })? {
                paths.push(
                    entry
                        .map_err(|source| Error::Io {
                            path: path.clone(),
                            source,
                        })?
                        .path(),
                );
            }
        } else {
            crate::install::private_file(&path)?;
        }
    }
    Ok(())
}

/// Compose copies into a container as root. Let the server read the copy while
/// its private parent keeps other host users out, then seal the source again.
fn with_server_read_access<T>(
    path: &Path,
    copy: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut paths = vec![path.to_path_buf()];
        while let Some(path) = paths.pop() {
            let metadata = std::fs::symlink_metadata(&path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
            if metadata.file_type().is_symlink() {
                continue;
            }
            let mode = if metadata.is_dir() { 0o755 } else { 0o644 };
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).map_err(
                |source| Error::Io {
                    path: path.clone(),
                    source,
                },
            )?;
            if metadata.is_dir() {
                for entry in std::fs::read_dir(&path).map_err(|source| Error::Io {
                    path: path.clone(),
                    source,
                })? {
                    paths.push(
                        entry
                            .map_err(|source| Error::Io {
                                path: path.clone(),
                                source,
                            })?
                            .path(),
                    );
                }
            }
        }
    }
    let copied = copy();
    let sealed = restrict_tree(path);
    match (copied, sealed) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), _) => Err(error),
        (Ok(_), Err(error)) => Err(error),
    }
}

/// The backups in one folder, newest first. A folder that is not there yet is
/// a folder with no backups, which is what a first `backup list` should say.
pub fn list(backup_dir: &Path) -> Result<Backups, Error> {
    let mut entries = Vec::new();
    let Ok(folder) = std::fs::read_dir(backup_dir) else {
        return Ok(Backups {
            folder: backup_dir.to_path_buf(),
            entries,
        });
    };
    for entry in folder.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !path.is_dir() || name.starts_with('.') {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path.join("backup.json")) else {
            continue;
        };
        if let Ok(backup) = serde_json::from_str::<Backup>(&text) {
            entries.push(backup);
        }
    }
    entries.sort_unstable_by(|a, b| b.id.cmp(&a.id));
    Ok(Backups {
        folder: backup_dir.to_path_buf(),
        entries,
    })
}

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
        let backup = backups.find(id).cloned().ok_or_else(|| {
            Error::Plan(format!(
                "{} has no backup called {id}",
                request.backup_dir.display()
            ))
        })?;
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

/// Left in the backup folder while a workspace is being replaced, naming the
/// copy taken first. A restore that finds it, after a power cut say, does not
/// take the half workspace for the one that copy holds.
const RESTORING: &str = ".restoring";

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

/// Put a backup back: proved first, then with the server refusing writes and
/// everybody signed out, and only after a copy of what is there. A restore that
/// stops after that puts the copy back by itself and names it.
pub(crate) fn restore_stack(plan: &RestorePlan, stack: &dyn Stack) -> Result<Restored, Error> {
    let tenant = plan.request.tenant.as_str();
    let folder = plan.backup.folder(&plan.request.backup_dir);
    let marker = plan.request.backup_dir.join(RESTORING);
    prove(stack, &folder)?;

    let state = state_of(stack, tenant)?;
    let unfinished = std::fs::read_to_string(&marker).ok();
    let copied = match (state.as_deref(), unfinished) {
        (Some("deleted" | "suspended"), Some(earlier)) => stack.maintenance(true).map(|()| earlier),
        (Some("deleted"), None) => stack.maintenance(true).map(|()| NO_COPY.to_string()),
        _ => stack
            .maintenance(true)
            .and_then(|()| stack.tenant(&["end-sessions", "--tenant", tenant]))
            .and_then(|_| stack.back_up(&plan.safety))
            .map(|taken| taken.id),
    };
    let ready = copied.and_then(|safety| {
        std::fs::write(&marker, &safety).map_err(|source| Error::Io {
            path: marker.clone(),
            source,
        })?;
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
    prove(stack, folder)?;
    swap(stack, folder, tenant)
}

/// Read a backup's checksum file and its file count, and refuse it when either
/// no longer matches the folder. An update does this before it changes an image.
pub fn verify(folder: &Path) -> Result<(), Error> {
    let recorded =
        std::fs::read_to_string(folder.join(CHECKSUM_FILE)).map_err(|source| Error::Io {
            path: folder.join(CHECKSUM_FILE),
            source,
        })?;
    let metadata =
        std::fs::read_to_string(folder.join("backup.json")).map_err(|source| Error::Io {
            path: folder.join("backup.json"),
            source,
        })?;
    let backup: Backup = serde_json::from_str(&metadata)?;
    let (hex, count) = parse_checksum(&recorded).ok_or_else(|| {
        Error::Plan(format!(
            "{} has a checksum that cannot be read",
            folder.display()
        ))
    })?;
    let (got_hex, got_count) = checksum_of(folder)?;
    if got_hex != hex || got_count != count || got_count != backup.files {
        return Err(Error::Plan(format!(
            "{} does not match its checksum or its file count",
            folder.display()
        )));
    }
    Ok(())
}

fn write_checksum(folder: &Path, files: u64) -> Result<(), Error> {
    let (hex, count) = checksum_of(folder)?;
    if count != files {
        return Err(Error::Plan(format!(
            "{} counted {count} files and its record says {files}",
            folder.display()
        )));
    }
    let path = folder.join(CHECKSUM_FILE);
    crate::install::write(&path, &format!("{hex} {count}\n"), true)
}

fn parse_checksum(text: &str) -> Option<(String, u64)> {
    let mut words = text.split_whitespace();
    let hex = words.next()?.to_string();
    let count: u64 = words.next()?.parse().ok()?;
    if words.next().is_some() || hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some((hex, count))
}

/// The sha256 of every file except the checksum file itself, and how many
/// files that is. Paths are hashed in order, so two folders with the same
/// bytes in a different arrangement are not the same backup.
fn checksum_of(folder: &Path) -> Result<(String, u64), Error> {
    let mut files = Vec::new();
    collect(folder, folder, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (name, bytes) in &files {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        hasher.update(bytes);
        hasher.update([0]);
    }
    Ok((hex::encode(hasher.finalize()), files.len() as u64))
}

fn collect(root: &Path, dir: &Path, into: &mut Vec<(String, Vec<u8>)>) -> Result<(), Error> {
    let entries = std::fs::read_dir(dir).map_err(|source| Error::Io {
        path: dir.to_path_buf(),
        source,
    })?;
    for entry in entries {
        let entry = entry.map_err(|source| Error::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        if path.file_name().is_some_and(|name| name == CHECKSUM_FILE) {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, into)?;
            continue;
        }
        let name = path
            .strip_prefix(root)
            .map_err(|error| Error::Plan(error.to_string()))?
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(&path).map_err(|source| Error::Io { path, source })?;
        into.push((name, bytes));
    }
    Ok(())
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

/// Which of the two ways a nightly run is written.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleKind {
    /// A systemd service and timer, written and (with a yes) turned on.
    Systemd,
    /// A cron line, printed for the person to add.
    Cron,
}

impl ScheduleKind {
    /// The word a screen and a report use.
    pub fn code(self) -> &'static str {
        match self {
            ScheduleKind::Systemd => "systemd",
            ScheduleKind::Cron => "cron",
        }
    }
}

/// What the nightly backup will be, before it is written.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SchedulePlan {
    /// What the nightly run takes out and where it keeps it.
    pub request: BackupRequest,
    /// The `xlarge` the timer runs.
    pub program: String,
    /// Where systemd's units are written.
    pub unit_dir: PathBuf,
    /// Which way this machine writes a nightly run.
    pub kind: ScheduleKind,
}

impl SchedulePlan {
    /// Plan the schedule this machine can carry: a timer where systemd runs the
    /// services, a cron line where it does not.
    pub fn new(request: &BackupRequest, system: &dyn System) -> Self {
        Self {
            request: request.clone(),
            program: std::env::current_exe()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| "xlarge".to_string()),
            unit_dir: PathBuf::from(UNIT_DIR),
            kind: if system.has_systemd() {
                ScheduleKind::Systemd
            } else {
                ScheduleKind::Cron
            },
        }
    }

    /// The command a nightly run executes.
    pub fn command(&self) -> String {
        format!(
            "{} --install-dir \"{}\" backup --backup-dir \"{}\" --keep {} --json",
            self.program,
            self.request.install_dir.display(),
            self.request.backup_dir.display(),
            self.request.keep
        )
    }

    /// The service systemd runs.
    pub fn service_unit(&self) -> String {
        format!(
            "[Unit]\n\
             Description=Yerly XL backup (Harbor)\n\
             \n\
             [Service]\n\
             Type=oneshot\n\
             ExecStart={}\n",
            self.command()
        )
    }

    /// The timer that starts it every night.
    pub fn timer_unit(&self) -> String {
        TIMER_UNIT.to_string()
    }

    /// The line a person adds to their crontab.
    pub fn cron_line(&self) -> String {
        format!("{CRON_TIME} {}", self.command())
    }
}

/// What the schedule left behind.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Scheduled {
    /// Which way it was written.
    pub kind: ScheduleKind,
    /// The files written: the two units, or nothing for a printed cron line.
    pub files: Vec<PathBuf>,
    /// The units' text, or the cron line.
    pub text: String,
    /// Whether it will run: a timer that was turned on, never a cron line.
    pub enabled: bool,
}

/// Write the schedule. The timer's files are written either way; it is turned
/// on only with `yes`, the way the firewall rules are applied only with it.
pub fn schedule(plan: &SchedulePlan, system: &dyn System, yes: bool) -> Result<Scheduled, Error> {
    match plan.kind {
        ScheduleKind::Cron => Ok(Scheduled {
            kind: ScheduleKind::Cron,
            files: Vec::new(),
            text: plan.cron_line(),
            enabled: false,
        }),
        ScheduleKind::Systemd => {
            let service = plan.unit_dir.join(format!("{TIMER}.service"));
            let timer = plan.unit_dir.join(format!("{TIMER}.timer"));
            for (path, text) in [
                (service.clone(), plan.service_unit()),
                (timer.clone(), plan.timer_unit()),
            ] {
                std::fs::create_dir_all(&plan.unit_dir).map_err(|source| Error::Io {
                    path: plan.unit_dir.clone(),
                    source,
                })?;
                std::fs::write(&path, text).map_err(|source| Error::Io {
                    path: path.clone(),
                    source,
                })?;
            }
            let mut enabled = false;
            if yes {
                system
                    .run("systemctl", &["daemon-reload"])
                    .map_err(Error::System)?;
                system
                    .run("systemctl", &["enable", "--now", &format!("{TIMER}.timer")])
                    .map_err(Error::System)?;
                enabled = true;
            }
            Ok(Scheduled {
                kind: ScheduleKind::Systemd,
                files: vec![service, timer],
                text: format!(
                    "{}\n{}",
                    plan.service_unit().trim_end(),
                    plan.timer_unit().trim_end()
                ),
                enabled,
            })
        }
    }
}

/// The moment a backup is named by, to the second, in UTC: `20260601T120000Z`.
/// A name in this shape sorts by time, which is what `backup list` reads.
pub fn moment(system: &dyn System) -> String {
    let now: DateTime<Utc> = system.clock().into();
    now.format("%Y%m%dT%H%M%SZ").to_string()
}

/// The same moment as a person reads it. A name that is not one is shown as it
/// is, because a wrong name is easier to see than a blank line.
pub(crate) fn moment_text(id: &str) -> String {
    written_out(id)
}

fn written_out(id: &str) -> String {
    DateTime::parse_from_str(id, "%Y%m%dT%H%M%SZ")
        .map(|time| time.with_timezone(&Utc).to_rfc3339())
        .unwrap_or_else(|_| id.to_string())
}

/// Write the size, the file count and the checksum once the folder is complete.
///
/// `backup.json` has to be in the folder before the count is taken, because
/// the count is of the folder a restore will read, checksum file aside.
pub(crate) fn seal(folder: &Path, mut taken: Backup) -> Result<Backup, Error> {
    if !folder.join("backup.json").is_file() {
        write_metadata(folder, &taken)?;
    }
    let (bytes, files) = measure(folder);
    taken.bytes = bytes;
    taken.files = files;
    write_metadata(folder, &taken)?;
    write_checksum(folder, taken.files)?;
    Ok(taken)
}

/// The version the stack in `dir` runs, when its `release.json` says.
pub(crate) fn installed_version(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("release.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    value
        .get("version")
        .and_then(|version| version.as_str())
        .map(str::to_string)
}

/// Everything a folder holds, in bytes, and how many files that is.
fn measure(folder: &Path) -> (u64, u64) {
    let mut bytes = 0;
    let mut files = 0;
    let mut stack = vec![folder.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            // The checksum is written after this count, and `checksum_of` leaves
            // it out. A later seal (a sealed secret) must use the same count.
            if path.file_name().is_some_and(|name| name == CHECKSUM_FILE) {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(path),
                Ok(_) => {
                    files += 1;
                    bytes += entry.metadata().map(|meta| meta.len()).unwrap_or(0);
                }
                Err(_) => {}
            }
        }
    }
    (bytes, files)
}

#[cfg(test)]
mod tests {
    use std::cell::{RefCell, RefMut};
    use std::collections::BTreeMap;

    use super::*;
    use crate::fake::{FakeDocker, FakeSystem, WorkspaceBytes, at};
    use crate::manifest::{Images, PinnedImage, ReleaseManifest};

    fn temp_folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "harbor-backup-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("temp folder");
        folder
    }

    fn stack(folder: &Path) -> BackupRequest {
        let install = folder.join("install");
        std::fs::create_dir_all(&install).expect("install folder");
        let manifest = ReleaseManifest {
            database_version: Some(crate::manifest::BEFORE_4.into()),
            version: "0.1.0".into(),
            images: Images {
                database: PinnedImage {
                    image: "surrealdb/surrealdb".into(),
                    digest: format!("sha256:{}", "a".repeat(64)),
                },
                server: PinnedImage {
                    image: "ghcr.io/example/xlarge-server".into(),
                    digest: format!("sha256:{}", "b".repeat(64)),
                },
                caddy: PinnedImage {
                    image: "caddy".into(),
                    digest: format!("sha256:{}", "c".repeat(64)),
                },
            },
        };
        std::fs::write(
            install.join("release.json"),
            serde_json::to_string_pretty(&manifest).expect("json"),
        )
        .expect("release.json");
        BackupRequest::new(install, folder.join("backups"))
    }

    /// A backup folder with `count` older backups in it, a day apart.
    fn older_backups(request: &BackupRequest, count: usize) -> Vec<String> {
        let mut ids = Vec::new();
        for day in 1..=count {
            let id = format!("202605{day:02}T120000Z");
            let folder = request.backup_dir.join(&id);
            std::fs::create_dir_all(&folder).expect("backup folder");
            std::fs::write(folder.join("database.xlarge"), "rows").expect("export");
            let backup = Backup {
                id: id.clone(),
                time: written_out(&id),
                version: Some("0.1.0".into()),
                tenant: TENANT.into(),
                bytes: 4,
                files: 1,
            };
            seal(&folder, backup).expect("seal");
            ids.push(id);
        }
        ids
    }

    #[test]
    fn a_backup_writes_the_export_and_the_data_folder_under_one_name() {
        let folder = temp_folder("take");
        let request = stack(&folder);
        let system = FakeSystem::default();
        let docker = FakeDocker::default();
        let plan = BackupPlan::new(&request, &system).expect("plan");
        let taken = backup(&plan, &docker).expect("backup");

        let id = moment(&system);
        assert_eq!(taken.id, id);
        assert_eq!(taken.version.as_deref(), Some("0.1.0"));
        assert_eq!(taken.tenant, TENANT);
        let folder_of = request.backup_dir.join(&id);
        assert!(folder_of.join("backup.json").is_file());
        assert!(folder_of.join("database.xlarge").is_file());
        assert!(
            folder_of.join("files").is_dir(),
            "the data folder is copied"
        );
        assert!(!request.backup_dir.join(format!(".{id}.part")).exists());

        let execs = docker.execs.borrow();
        assert!(
            execs[0].starts_with(
                "xlarge-server",
                &["admin", "tenant", "export", "--tenant", TENANT]
            ),
            "the export the server already offers is reused: {:?}",
            execs[0]
        );
        let copies = docker.copies.borrow();
        assert!(
            copies
                .iter()
                .any(|(from, _)| from == "server:/tmp/xlarge-backup.xlarge")
        );
        assert!(
            copies
                .iter()
                .any(|(from, _)| from == "server:/srv/xlarge/files")
        );

        let listed = list(&request.backup_dir).expect("list");
        assert_eq!(listed.entries.len(), 1);
        assert_eq!(listed.entries[0].id, id);
        assert!(listed.entries[0].files >= 2);
        verify(&folder_of).expect("the backup matches its checksum and its count");
        let mut bytes = std::fs::read(folder_of.join("database.xlarge")).expect("export");
        bytes.push(b'x');
        std::fs::write(folder_of.join("database.xlarge"), bytes).expect("tamper");
        let error = verify(&folder_of).expect_err("a changed byte is refused");
        assert!(matches!(error, Error::Plan(_)), "{error:?}");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_backup_and_everything_in_it_is_private_even_when_the_folder_already_exists() {
        use std::os::unix::fs::PermissionsExt;

        let folder = temp_folder("private");
        let request = stack(&folder);
        std::fs::create_dir_all(&request.backup_dir).expect("backup folder");
        std::fs::set_permissions(&request.backup_dir, std::fs::Permissions::from_mode(0o777))
            .expect("world-readable backup folder");
        let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
        backup(&plan, &FakeDocker::default()).expect("backup");

        let mut paths = vec![request.backup_dir.clone()];
        while let Some(path) = paths.pop() {
            let metadata = std::fs::metadata(&path).expect("metadata");
            let expected = if metadata.is_dir() { 0o700 } else { 0o600 };
            assert_eq!(
                metadata.permissions().mode() & 0o777,
                expected,
                "{} is readable by another local user",
                path.display()
            );
            if metadata.is_dir() {
                for entry in std::fs::read_dir(&path).expect("entries") {
                    paths.push(entry.expect("entry").path());
                }
            }
        }
        std::fs::remove_dir_all(&folder).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_compose_restore_reads_files_without_leaving_them_readable() {
        use std::os::unix::fs::PermissionsExt;

        let folder = temp_folder("restore-modes");
        let backup = folder.join("backup");
        std::fs::create_dir_all(&backup).expect("backup");
        let export = backup.join("database.xlarge");
        std::fs::write(&export, "rows").expect("export");
        restrict_tree(&folder).expect("private");
        with_server_read_access(&backup, || {
            for (path, expected) in [(&backup, 0o755), (&export, 0o644)] {
                assert_eq!(
                    std::fs::metadata(path)
                        .expect("metadata")
                        .permissions()
                        .mode()
                        & 0o777,
                    expected
                );
            }
            Ok(())
        })
        .expect("copy");
        for path in [&backup, &export] {
            let metadata = std::fs::metadata(path).expect("metadata");
            let expected = if metadata.is_dir() { 0o700 } else { 0o600 };
            assert_eq!(metadata.permissions().mode() & 0o777, expected);
        }
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_newest_are_kept_and_the_rest_go() {
        let folder = temp_folder("keep");
        let mut request = stack(&folder);
        request.keep = 3;
        let old = older_backups(&request, 3);
        let system = FakeSystem::default();
        let plan = BackupPlan::new(&request, &system).expect("plan");
        assert_eq!(plan.prune, vec![old[0].clone()], "the oldest goes");
        let taken = backup(&plan, &FakeDocker::default()).expect("backup");
        let listed = list(&request.backup_dir).expect("list");
        assert_eq!(listed.entries.len(), 3);
        assert_eq!(listed.entries[0].id, taken.id);
        assert!(listed.find(&old[0]).is_none());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_folder_with_nothing_in_it_is_a_list_with_nothing_in_it() {
        let folder = temp_folder("empty");
        let listed = list(&folder.join("nowhere")).expect("list");
        assert!(listed.is_empty());
        std::fs::write(folder.join("stray.txt"), "not a backup").expect("file");
        std::fs::create_dir_all(folder.join("not-a-backup")).expect("folder");
        assert!(list(&folder).expect("list").is_empty());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_docker_that_refuses_leaves_no_half_backup() {
        let folder = temp_folder("refused");
        let request = stack(&folder);
        let system = FakeSystem::default();
        let plan = BackupPlan::new(&request, &system).expect("plan");
        let docker = FakeDocker {
            refuse: Some("permission denied".into()),
            ..FakeDocker::default()
        };
        let error = backup(&plan, &docker).expect_err("refused");
        assert!(matches!(error, Error::Docker(_)));
        assert!(list(&request.backup_dir).expect("list").is_empty());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_restore_takes_a_backup_of_the_stack_as_it_is_first() {
        let folder = temp_folder("restore");
        let request = stack(&folder);
        let system = FakeSystem {
            clock: at(2026)
                .checked_add(std::time::Duration::from_secs(86_400))
                .expect("a day"),
            ..FakeSystem::default()
        };
        let docker = FakeDocker::default();
        let old = older_backups(&request, 1);
        let plan = RestorePlan::new(&request, &old[0], &system).expect("plan");
        assert_eq!(plan.steps().len(), 5);
        let restored = restore(&plan, &docker, &system).expect("restore");

        assert_eq!(restored.from, old[0]);
        assert_eq!(restored.safety, moment(&system));
        assert!(restored.healthy());
        let listed = list(&request.backup_dir).expect("list");
        assert!(
            listed.find(&restored.safety).is_some(),
            "the safety backup is kept"
        );

        let execs = docker.execs.borrow();
        assert!(
            execs
                .iter()
                .any(|exec| exec.starts_with("xlarge-server", &["admin", "tenant", "import"])),
            "the export is replayed"
        );
        assert!(docker.ups.get() >= 1);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_backup_that_is_not_there_cannot_be_restored() {
        let folder = temp_folder("unknown");
        let request = stack(&folder);
        let error = RestorePlan::new(&request, "20990101T000000Z", &FakeSystem::default())
            .expect_err("refused");
        assert!(matches!(error, Error::Plan(_)));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_timer_is_written_and_turned_on_only_with_yes() {
        let folder = temp_folder("timer");
        let request = stack(&folder);
        let system = FakeSystem::default();
        let mut plan = SchedulePlan::new(&request, &system);
        plan.unit_dir = folder.join("systemd");
        plan.program = "/usr/local/bin/xlarge".into();

        let planned = schedule(&plan, &system, false).expect("written");
        assert_eq!(planned.kind, ScheduleKind::Systemd);
        assert!(!planned.enabled);
        assert_eq!(planned.files.len(), 2);
        for file in &planned.files {
            assert!(file.is_file(), "{} is written", file.display());
        }
        assert!(planned.text.contains(ON_CALENDAR));
        assert!(system.runs.borrow().is_empty(), "nothing was turned on");

        let on = schedule(&plan, &system, true).expect("enabled");
        assert!(on.enabled);
        let runs = system.runs.borrow();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].0, "systemctl");
        assert_eq!(runs[1].1, vec!["enable", "--now", "xlarge-backup.timer"]);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn without_systemd_a_cron_line_is_printed() {
        let folder = temp_folder("cron");
        let request = stack(&folder);
        let system = FakeSystem {
            systemd: false,
            ..FakeSystem::default()
        };
        let mut plan = SchedulePlan::new(&request, &system);
        plan.unit_dir = folder.join("systemd");
        plan.program = "/usr/local/bin/xlarge".into();
        let printed = schedule(&plan, &system, true).expect("printed");
        assert_eq!(printed.kind, ScheduleKind::Cron);
        assert!(printed.files.is_empty());
        assert!(!printed.enabled);
        assert!(printed.text.starts_with(CRON_TIME));
        assert!(
            printed.text.contains("--backup-dir"),
            "it names the command"
        );
        assert!(printed.text.contains("/usr/local/bin/xlarge"));
        assert!(!plan.unit_dir.exists(), "a cron machine gets no units");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_report_is_json_a_script_can_read() {
        let folder = temp_folder("json");
        let request = stack(&folder);
        let system = FakeSystem::default();
        let plan = BackupPlan::new(&request, &system).expect("plan");
        let taken = backup(&plan, &FakeDocker::default()).expect("backup");
        let value = serde_json::to_value(&taken).expect("json");
        assert_eq!(value["tenant"], TENANT);
        assert_eq!(value["version"], "0.1.0");
        assert!(value["bytes"].is_number());
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A stack whose server holds a workspace, and the moment a day later.
    fn lived_in(database: &str) -> FakeDocker {
        FakeDocker {
            workspace: RefCell::new(Some(WorkspaceBytes::new(
                database.as_bytes().to_vec(),
                BTreeMap::from([("note.txt".to_string(), b"file-alpha\n".to_vec())]),
            ))),
            ..FakeDocker::default()
        }
    }

    fn workspace(docker: &FakeDocker) -> RefMut<'_, WorkspaceBytes> {
        RefMut::map(docker.workspace.borrow_mut(), |slot| {
            slot.as_mut().expect("a workspace")
        })
    }

    fn days_later(days: u64) -> FakeSystem {
        FakeSystem {
            clock: at(2026)
                .checked_add(std::time::Duration::from_secs(days * 86_400))
                .expect("a day"),
            ..FakeSystem::default()
        }
    }

    fn ran(docker: &FakeDocker, word: &str) -> bool {
        docker
            .execs
            .borrow()
            .iter()
            .any(|exec| exec.command.iter().any(|got| got == word))
    }

    /// Spec 147: backup then restore brings a workspace back. The export and
    /// the data file are changed after the backup, and the restore puts the
    /// first bytes back. The safety copy keeps what was there in between.
    #[test]
    fn a_backup_then_a_restore_brings_the_workspace_back() {
        let folder = temp_folder("roundtrip");
        let request = stack(&folder);
        let docker = lived_in("workspace-alpha\n");
        let system = FakeSystem::default();
        let plan = BackupPlan::new(&request, &system).expect("plan");
        let taken = backup(&plan, &docker).expect("backup");
        let kept = request.backup_dir.join(&taken.id);
        assert_eq!(
            std::fs::read(kept.join("database.xlarge")).expect("export"),
            b"workspace-alpha\n"
        );
        assert_eq!(
            std::fs::read(kept.join("files").join("note.txt")).expect("file"),
            b"file-alpha\n"
        );

        workspace(&docker).database = b"workspace-beta\n".to_vec();
        workspace(&docker)
            .files
            .insert("note.txt".into(), b"file-beta\n".to_vec());

        let later = days_later(1);
        let restore_plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
        let restored = restore(&restore_plan, &docker, &later).expect("restore");
        assert_eq!(restored.from, taken.id);
        assert!(restored.healthy());
        assert_eq!(workspace(&docker).database, b"workspace-alpha\n");
        assert_eq!(workspace(&docker).files["note.txt"], b"file-alpha\n");
        assert!(!workspace(&docker).maintenance());
        let safety = request.backup_dir.join(&restored.safety);
        assert_eq!(
            std::fs::read(safety.join("database.xlarge")).expect("safety export"),
            b"workspace-beta\n"
        );
        assert_eq!(
            std::fs::read(safety.join("files").join("note.txt")).expect("safety file"),
            b"file-beta\n"
        );
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A byte changed on the disk, and a takeout that was already cut short when
    /// its backup was sealed. Neither costs anybody anything.
    #[test]
    fn a_backup_that_is_not_good_is_refused_before_anything_is_touched() {
        for (name, sealed_again) in [("corrupt", false), ("truncated", true)] {
            let folder = temp_folder(name);
            let request = stack(&folder);
            let docker = lived_in("workspace-alpha\n");
            let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
            let taken = backup(&plan, &docker).expect("backup");
            std::fs::write(plan.folder.join("database.xlarge"), "workspace-al").expect("cut");
            if sealed_again {
                seal(&plan.folder, taken.clone()).expect("seal");
            }
            workspace(&docker).database = b"workspace-beta\n".to_vec();

            let later = days_later(1);
            let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
            let _refused = restore(&plan, &docker, &later).expect_err("a bad backup is refused");
            assert!(!ran(&docker, "delete"), "{name}: the workspace was deleted");
            assert_eq!(workspace(&docker).database, b"workspace-beta\n", "{name}");
            assert!(!workspace(&docker).maintenance(), "{name}");
            assert!(
                !plan.safety.folder.exists(),
                "{name}: the server was paused"
            );
            std::fs::remove_dir_all(&folder).ok();
        }
    }

    /// Somebody writes the whole time, and the restore stops half way. Every row
    /// the server took is there afterwards: none was taken between the copy and
    /// the moment the copy went back.
    #[test]
    fn a_write_during_a_restore_is_refused_and_none_is_lost() {
        let folder = temp_folder("busy");
        let request = stack(&folder);
        let docker = lived_in("workspace-alpha\n");
        let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
        let taken = backup(&plan, &docker).expect("backup");

        workspace(&docker).busy = true;
        workspace(&docker).failing_imports = 1;
        let later = days_later(1);
        let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
        let _stopped = restore(&plan, &docker, &later).expect_err("stopped half way");

        let now = workspace(&docker);
        let there = String::from_utf8_lossy(&now.database)
            .matches("a row")
            .count();
        assert!(now.written > 0, "nobody wrote, so this proved nothing");
        assert_eq!(there, now.written, "a row the server took was lost");
        drop(now);
        assert!(ran(&docker, "end-sessions"), "everybody is signed out");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// A step before the swap fails, and turning maintenance off fails too.
    /// The error names both, says the server still refuses writes, and names
    /// the command that ends it.
    #[test]
    fn a_restore_that_cannot_leave_maintenance_says_both_failures() {
        struct Stuck {
            on: std::cell::Cell<bool>,
        }
        impl Stack for Stuck {
            fn tenant(&self, args: &[&str]) -> Result<String, Error> {
                Ok(match args.first().copied() {
                    Some("list") => "acme                 active\n".into(),
                    _ => String::new(),
                })
            }
            fn stage(&self, _export: &Path) -> Result<String, Error> {
                Ok(RESTORE_IN_CONTAINER.into())
            }
            fn maintenance(&self, on: bool) -> Result<(), Error> {
                if on {
                    self.on.set(true);
                    Ok(())
                } else {
                    Err(Error::Docker("the container is gone".into()))
                }
            }
            fn back_up(&self, _plan: &BackupPlan) -> Result<Backup, Error> {
                Err(Error::Docker("the export could not be taken".into()))
            }
            fn copy_in(&self, _entry: &Path) -> Result<(), Error> {
                Ok(())
            }
            fn restart(&self) -> Result<StatusReport, Error> {
                unreachable!("a restore that never swapped must not restart")
            }
        }

        let folder = temp_folder("stuck");
        let request = stack(&folder);
        let old = older_backups(&request, 1);
        let plan = RestorePlan::new(&request, &old[0], &FakeSystem::default()).expect("plan");
        let stack = Stuck {
            on: std::cell::Cell::new(false),
        };
        let said = restore_stack(&plan, &stack)
            .expect_err("stopped before the swap")
            .to_string();
        assert!(said.contains("the export could not be taken"), "{said}");
        assert!(said.contains("the container is gone"), "{said}");
        assert!(said.contains("still refuses writes"), "{said}");
        assert!(
            said.contains(&format!("xlarge restore {} --yes", old[0])),
            "{said}"
        );
        assert!(stack.on.get(), "the test stack stopped refusing writes");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_restore_that_stops_half_way_puts_the_safety_copy_back_by_itself() {
        let folder = temp_folder("half");
        let request = stack(&folder);
        let docker = lived_in("workspace-alpha\n");
        let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
        let taken = backup(&plan, &docker).expect("backup");
        workspace(&docker).database = b"workspace-beta\n".to_vec();

        workspace(&docker).failing_imports = 1;
        let later = days_later(1);
        let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
        let error = restore(&plan, &docker, &later).expect_err("stopped half way");
        let said = error.to_string();
        assert!(said.contains(&plan.safety.id()), "{said}");
        assert!(said.contains("the database went away"), "{said}");
        assert_eq!(workspace(&docker).database, b"workspace-beta\n");
        assert!(!workspace(&docker).maintenance(), "people can work again");

        // The undo stops too: the copy is named, nobody writes into the half
        // workspace, and restoring that copy by hand still works.
        workspace(&docker).failing_imports = 2;
        let later = days_later(2);
        let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
        let said = restore(&plan, &docker, &later)
            .expect_err("both stopped")
            .to_string();
        assert!(said.contains(&format!("xlarge restore {}", plan.safety.id())));
        assert!(workspace(&docker).maintenance());
        let later = days_later(3);
        let by_hand = RestorePlan::new(&request, &plan.safety.id(), &later).expect("plan");
        restore(&by_hand, &docker, &later).expect("by hand");
        assert_eq!(workspace(&docker).database, b"workspace-beta\n");
        assert!(!workspace(&docker).maintenance());
        std::fs::remove_dir_all(&folder).ok();
    }

    /// The state every failed restore left behind before 2026-12-04: the
    /// workspace is deleted, so there is nothing to copy first.
    #[test]
    fn a_workspace_that_is_already_deleted_is_put_back() {
        let folder = temp_folder("gone");
        let request = stack(&folder);
        let docker = lived_in("workspace-alpha\n");
        let plan = BackupPlan::new(&request, &FakeSystem::default()).expect("plan");
        let taken = backup(&plan, &docker).expect("backup");
        workspace(&docker).database.clear();
        workspace(&docker).deleted = true;
        let later = days_later(1);
        let plan = RestorePlan::new(&request, &taken.id, &later).expect("plan");
        restore(&plan, &docker, &later).expect("restore");
        assert_eq!(workspace(&docker).database, b"workspace-alpha\n");
        std::fs::remove_dir_all(&folder).ok();
    }

    /// The copy taken first pushes the oldest backup out, and the oldest may be
    /// the one being restored.
    #[test]
    fn restoring_the_oldest_backup_does_not_delete_it() {
        let folder = temp_folder("oldest");
        let mut request = stack(&folder);
        request.keep = 3;
        let old = older_backups(&request, 3);
        let plan = RestorePlan::new(&request, &old[0], &FakeSystem::default()).expect("plan");
        assert!(plan.safety.prune.is_empty(), "{:?}", plan.safety.prune);
        restore(&plan, &FakeDocker::default(), &FakeSystem::default()).expect("restore");
        assert!(old.iter().all(|id| request.backup_dir.join(id).is_dir()));
        std::fs::remove_dir_all(&folder).ok();
    }
}
