use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::system::System;

use super::take::own_names;

/// How a backup is named: the moment it was taken, to the second, in UTC.
const MOMENT: &str = "%Y%m%dT%H%M%SZ";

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
pub(super) const RESTORE_DIR: &str = "/tmp/xlarge-restore";

/// Where a restore's file is copied in before it is replayed.
pub const RESTORE_IN_CONTAINER: &str = "/tmp/xlarge-restore/database.xlarge";

/// Left in the backup folder while a workspace is being replaced, naming the
/// copy taken first. A restore that finds it, after a power cut say, does not
/// take the half workspace for the one that copy holds.
pub(super) const RESTORING: &str = ".restoring";

/// The private folder a rollback writes the live workspace into, to prove it.
pub(crate) const ROLLBACK_CHECK: &str = ".rollback-check";

/// What an earlier version wrote that export into, under its two names.
pub(crate) const ROLLBACK_CHECK_FILES: [&str; 2] =
    [".rollback-check.xlarge", ".rollback-check.xlarge.part"];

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
pub(super) const TIMER_UNIT: &str = "[Unit]\n\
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

    /// Whether this is what the folder called `name` holds. The folder's name
    /// is what a backup is called, so a record that says another one is not
    /// its record.
    pub(super) fn is_in(&self, name: &str) -> bool {
        is_name(name) && self.id == name
    }
}

/// The backups in one folder, newest first.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Backups {
    /// The folder they were read from.
    pub folder: PathBuf,
    /// Newest first.
    pub entries: Vec<Backup>,
    /// The other folders and links in it, by name. They are not backups of
    /// this tool: never restored, never counted and never removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_alone: Vec<String>,
    /// Folders named by a moment whose `backup.json` is there and cannot be
    /// read. They are not restored, counted or removed either.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<String>,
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

    /// The backup with this id, or why it cannot be used.
    pub(crate) fn named(&self, id: &str) -> Result<&Backup, Error> {
        if let Some(backup) = self.find(id) {
            return Ok(backup);
        }
        // One left alone for its owner says so, and what to do.
        if self.left_alone.iter().any(|name| name == id) {
            crate::private::whole(&self.folder.join(id))?;
        }
        Err(Error::Plan(
            if self.unreadable.iter().any(|name| name == id) {
                format!(
                    "{} cannot be read, so this backup was not used",
                    self.folder.join(id).join("backup.json").display()
                )
            } else {
                format!("{} has no backup called {id}", self.folder.display())
            },
        ))
    }

    /// The first few names left alone, for a screen, or `None` when there are
    /// none. Whoever made the folder chose its name, so a character a terminal
    /// would act on is written out.
    pub fn left_alone_names(&self) -> Option<String> {
        first_few(&self.left_alone)
    }

    /// The same for those whose `backup.json` cannot be read.
    pub fn unreadable_names(&self) -> Option<String> {
        first_few(&self.unreadable)
    }
}

fn first_few(all: &[String]) -> Option<String> {
    const SHOWN: usize = 5;
    if all.is_empty() {
        return None;
    }
    let mut names: Vec<String> = all
        .iter()
        .take(SHOWN)
        .map(|name| name.escape_debug().to_string())
        .collect();
    if all.len() > SHOWN {
        names.push(format!("… ({})", all.len()));
    }
    Some(names.join(", "))
}

/// What a backup is about to do, before it does it. A face that writes asks
/// its person first, and an MCP client that did not confirm gets this back.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BackupPlan {
    /// What is taken out.
    pub request: BackupRequest,
    /// The folder this backup will be, named by the moment it starts.
    pub folder: PathBuf,
    /// The older backups this one pushes past `keep`, as the folder is now.
    /// What is removed is chosen again once the new backup is in place.
    pub prune: Vec<String>,
    /// A backup that is not removed whatever its turn: the one a restore is
    /// putting back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spare: Option<String>,
}

impl BackupPlan {
    /// Plan a backup for the moment `system`'s clock says.
    pub fn new(request: &BackupRequest, system: &dyn System) -> Result<Self, Error> {
        crate::plan::check_folders(&request.install_dir, &request.backup_dir)?;
        let id = moment(system);
        let there = own_names(&request.backup_dir)?;
        let mut plan = Self {
            request: request.clone(),
            folder: request.backup_dir.join(&id),
            prune: Vec::new(),
            spare: None,
        };
        plan.prune = plan.past_keep(there.into_iter());
        Ok(plan)
    }

    /// Which of this account's backups that are `there` this one pushes past
    /// `keep`.
    pub(super) fn past_keep(&self, there: impl Iterator<Item = String>) -> Vec<String> {
        let id = self.id();
        let mut older: Vec<String> = there.filter(|existing| *existing != id).collect();
        // Newest first, so what falls past `keep` is the tail.
        older.sort_unstable_by(|a, b| b.cmp(a));
        older
            .into_iter()
            .skip(self.request.keep.saturating_sub(1))
            .filter(|old| self.spare.as_ref() != Some(old))
            .collect()
    }

    /// What this backup is called.
    pub fn id(&self) -> String {
        self.folder
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The moment a backup is named by, to the second, in UTC: `20260601T120000Z`.
/// A name in this shape sorts by time, which is what `backup list` reads.
pub fn moment(system: &dyn System) -> String {
    let now: DateTime<Utc> = system.clock().into();
    now.format(MOMENT).to_string()
}

/// Whether `name` is one [`moment`] gives, digit for digit.
pub fn is_name(name: &str) -> bool {
    NaiveDateTime::parse_from_str(name, MOMENT)
        .is_ok_and(|time| time.format(MOMENT).to_string() == name)
}

/// Whether `name` is one this tool gives in a backup folder: a backup's, or
/// that of its own work in progress. Nothing else there is this tool's. A
/// backup is called exactly that; the others are opened by their names, and
/// Windows and macOS open them in any case.
pub(crate) fn is_own(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let of_a_moment = |rest: &str| is_name(&rest.to_ascii_uppercase());
    is_name(name)
        || [RESTORING, ".restoring.part", ROLLBACK_CHECK].contains(&lower.as_str())
        || ROLLBACK_CHECK_FILES.contains(&lower.as_str())
        || lower.strip_prefix(".verify-").is_some_and(of_a_moment)
        || lower
            .strip_prefix('.')
            .and_then(|rest| rest.strip_suffix(".part"))
            .is_some_and(of_a_moment)
}

/// The same moment as a person reads it. A name that is not one is shown as it
/// is, because a wrong name is easier to see than a blank line.
pub(crate) fn moment_text(id: &str) -> String {
    written_out(id)
}

pub(super) fn written_out(id: &str) -> String {
    DateTime::parse_from_str(id, "%Y%m%dT%H%M%SZ")
        .map(|time| time.with_timezone(&Utc).to_rfc3339())
        .unwrap_or_else(|_| id.to_string())
}
