use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::system::System;

use super::take::list;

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

    /// The first few names left alone, for a screen, or `None` when there are
    /// none. Whoever made the folder chose its name, so a character a terminal
    /// would act on is written out.
    pub fn left_alone_names(&self) -> Option<String> {
        const SHOWN: usize = 5;
        if self.left_alone.is_empty() {
            return None;
        }
        let mut names: Vec<String> = self
            .left_alone
            .iter()
            .take(SHOWN)
            .map(|name| name.escape_debug().to_string())
            .collect();
        if self.left_alone.len() > SHOWN {
            names.push(format!("… ({})", self.left_alone.len()));
        }
        Some(names.join(", "))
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
        crate::plan::check_folders(&request.install_dir, &request.backup_dir)?;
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
