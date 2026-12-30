//! Native, with no container: systemd on Linux, launchd on macOS, and the
//! Service Control Manager on Windows (spec 182, ADR 0049).
//!
//! The three programs live in a versioned folder. On Linux that is
//! `/opt/yerly-xl` and the data is `/var/lib/yerly-xl`. On macOS the programs
//! are `/usr/local/yerly-xl` and the data is
//! `/Library/Application Support/yerly-xl`. On Windows the programs are
//! `C:\Program Files\Yerly XL` and the data is `C:\ProgramData\Yerly XL`.
//! The services run as the user `xlarge` on Linux and macOS, and as a virtual
//! service account on Windows. A test supplies a fake host and a fake
//! download, so none of this needs root, a service, or a network.
//!
//! SurrealDB's version is the `surrealdb` row of `docs/upstream.toml`. The
//! checksum is on the pin, and a download that does not match it is not
//! written. Caddy has no row in that file, so its version is not invented
//! here: it is whatever pin the release carries, checked the same way.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backup::{self, Backup, BackupPlan, BackupRequest};
use crate::check::{self, CheckRequest};
use crate::firewall::{self, Firewall};
use crate::install::{self, Installed};
use crate::manifest::ReleaseManifest;
use crate::private::{self, Holds};
use crate::runtime::{Env, Runtime};
use crate::status::StatusReport;
use crate::system::System;
use crate::update::{self, ReleaseSource, RollbackPlan, Updated};
use crate::{Error, transport::stamped};

mod backups;
#[cfg(any(test, feature = "fake"))]
mod fake_host;
mod helpers;
mod services;
mod setup;
mod updates;

#[cfg(any(test, feature = "fake"))]
pub use fake_host::FakeHost;
use helpers::*;

/// The SurrealDB server this product runs. `docs/upstream.toml`, the
/// `surrealdb` row.
pub const SURREAL_VERSION: &str = "4.1.5";

/// The account the three services run as. It is not a person.
pub const SERVICE_USER: &str = "xlarge";

/// Where the programs, the units' configuration and the secrets go.
pub const INSTALL_DIR: &str = "/opt/yerly-xl";

/// Where the database and the server's files go.
pub const DATA_DIR: &str = "/var/lib/yerly-xl";

/// Where systemd reads unit files.
pub const UNIT_DIR: &str = "/etc/systemd/system";

/// Which operating system's service manager this install talks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OsKind {
    /// systemd, `useradd`, `/opt` and `/var`.
    Linux,
    /// launchd, `dscl`, `/usr/local` and `/Library`.
    Macos,
    /// `sc.exe`, virtual service accounts, Program Files and ProgramData.
    Windows,
}

/// The three units, and the service name a log line uses.
const UNITS: &[(&str, &str, &str)] = &[
    ("xlarge-database", "database", "surreal"),
    ("xlarge-server", "server", "xlarge-server"),
    ("xlarge-caddy", "caddy", "caddy"),
];

/// The history of native updates, newest first. Compose keeps its own file;
/// the two installs do not share a folder.
const HISTORY_FILE: &str = "native-updates.json";

/// One program a native release installs. The checksum is SHA-256 of the
/// program bytes, lowercase hex, not of a tarball around them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BinaryPin {
    /// `database`, `server` or `caddy`.
    pub role: String,
    /// The file name inside the version folder.
    pub file_name: String,
    /// That program's own version. SurrealDB's is [`SURREAL_VERSION`].
    pub version: String,
    /// SHA-256 of the program bytes.
    pub sha256: String,
}

impl BinaryPin {
    /// The name a [`Fetch`] is asked for: `surreal-4.1.5`.
    pub fn artifact(&self) -> String {
        format!("{}-{}", self.file_name, self.version)
    }
}

/// SHA-256 of the bytes a pin is checked against, lowercase hex.
pub fn content_sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The three folders a native install uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// Programs and secrets.
    pub install: PathBuf,
    /// Database and files.
    pub data: PathBuf,
    /// systemd unit files, or launchd plists. On Windows this folder is
    /// unused: the Service Control Manager keeps the service in its own
    /// database.
    pub units: PathBuf,
    /// Which service manager these folders belong to.
    pub kind: OsKind,
}

impl Places {
    /// The folders spec 182 names for Linux.
    pub fn linux() -> Self {
        Self {
            install: PathBuf::from(INSTALL_DIR),
            data: PathBuf::from(DATA_DIR),
            units: PathBuf::from(UNIT_DIR),
            kind: OsKind::Linux,
        }
    }

    /// The same layout under `root`, so a test writes nothing in `/opt`.
    pub fn under(root: &Path) -> Self {
        Self {
            install: root.join("opt/yerly-xl"),
            data: root.join("var/lib/yerly-xl"),
            units: root.join("etc/systemd/system"),
            kind: OsKind::Linux,
        }
    }

    /// The folders spec 182 names for macOS.
    pub fn macos() -> Self {
        Self {
            install: PathBuf::from(crate::macos_native::INSTALL_DIR),
            data: PathBuf::from(crate::macos_native::DATA_DIR),
            units: PathBuf::from(crate::macos_native::DAEMON_DIR),
            kind: OsKind::Macos,
        }
    }

    /// The macOS layout under `root`, so a test writes nothing in `/usr/local`
    /// or `/Library`.
    pub fn macos_under(root: &Path) -> Self {
        Self {
            install: root.join("usr/local/yerly-xl"),
            data: root.join("Library/Application Support/yerly-xl"),
            units: root.join("Library/LaunchDaemons"),
            kind: OsKind::Macos,
        }
    }

    /// The folders spec 182 names for Windows.
    pub fn windows() -> Self {
        Self {
            install: PathBuf::from(crate::windows_native::INSTALL_DIR),
            data: PathBuf::from(crate::windows_native::DATA_DIR),
            units: PathBuf::from(crate::windows_native::DATA_DIR),
            kind: OsKind::Windows,
        }
    }

    /// The Windows layout under `root`, so a test writes nothing in
    /// `C:\Program Files`.
    pub fn windows_under(root: &Path) -> Self {
        Self {
            install: root.join("Program Files").join("Yerly XL"),
            data: root.join("ProgramData").join("Yerly XL"),
            units: root.join("ProgramData").join("Yerly XL"),
            kind: OsKind::Windows,
        }
    }
}

/// What this machine is asked to run. The real one starts the program. A test's
/// answers `systemctl` and `useradd` without being root.
pub trait Host {
    /// Run a fixed ledger query without exposing credentials in arguments.
    fn platform_sql(&self, _install: &Path, _query: &str) -> Result<String, String> {
        Err("the platform ledger cannot be read".into())
    }
    /// Run `program` with `args` and return its standard output.
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String>;
}

/// The programs on this machine.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealHost;

impl Host for RealHost {
    fn platform_sql(&self, install: &Path, query: &str) -> Result<String, String> {
        let mut cmd = std::process::Command::new(install.join("bin").join("surreal"));
        let env = read_env_file(&install.join("secrets").join("database.env"))
            .map_err(|e| e.to_string())?;
        cmd.envs(env);
        crate::erasure_move::sql(cmd, query)
    }
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        crate::docker::run_program(program, args)
    }
}

/// Where a program's bytes come from. A test keeps them in memory. A real
/// install reads a folder of files it already checked; nothing here opens a
/// connection.
pub trait Fetch {
    /// The program bytes published under `name` ([`BinaryPin::artifact`]).
    fn get(&self, name: &str) -> Result<Vec<u8>, String>;
}

/// Bytes kept in memory, one artifact name at a time.
#[derive(Debug, Default, Clone)]
pub struct MapFetch {
    files: BTreeMap<String, Vec<u8>>,
}

impl MapFetch {
    /// An empty download.
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember `bytes` as `name`.
    pub fn insert(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.files.insert(name.into(), bytes);
    }
}

impl Fetch for MapFetch {
    fn get(&self, name: &str) -> Result<Vec<u8>, String> {
        self.files
            .get(name)
            .cloned()
            .ok_or_else(|| format!("no published file called {name}"))
    }
}

/// A folder of program files, already on disk. The name is the file's name.
#[derive(Debug, Clone)]
pub struct DirFetch {
    /// The folder.
    pub dir: PathBuf,
}

impl Fetch for DirFetch {
    fn get(&self, name: &str) -> Result<Vec<u8>, String> {
        std::fs::read(self.dir.join(name)).map_err(|error| error.to_string())
    }
}

/// Linux native, borrowed for one action. `pins` are the binaries an install
/// writes. An update reads the next ones from [`Env::next_pins`].
pub struct Native<'a> {
    /// systemd and the account.
    pub host: &'a dyn Host,
    /// The program bytes.
    pub fetch: &'a dyn Fetch,
    /// Disk, clock, systemd's presence.
    pub system: &'a dyn System,
    /// Ports, opened only with a yes.
    pub firewall: &'a dyn Firewall,
    /// The three binaries this install pins.
    pub pins: &'a [BinaryPin],
    /// Install, data and unit folders.
    pub places: Places,
}

impl Runtime for Native<'_> {
    fn perform(&self, action: &str, env: &Env) -> Result<serde_json::Value, Error> {
        // Check before an install creates folders or an update enters maintenance.
        if cfg!(windows) && matches!(action, "install" | "update" | "restore" | "backup") {
            crate::plan::check_folders(&self.places.install, &env.backup_dir)?;
        }
        if matches!(
            action,
            "install" | "update" | "restore" | "backup" | "rollback"
        ) {
            self.look_at_folders(env)?;
        }
        match action {
            "check" => stamped(&self.check(env)?),
            "install" => stamped(&self.install(env)?),
            "status" => stamped(&self.status_report()?),
            "logs" => stamped(&self.logs(env)?),
            "backup" => stamped(&self.backup(env, false)?),
            "restore" => self.restore(env),
            "update" => self.update(env),
            "rollback" => self.rollback(env),
            "uninstall" => stamped(&self.uninstall(env)?),
            other => Err(Error::UnknownAction(other.to_string())),
        }
    }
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
thread_local! {
    static HALT_AFTER: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn set_halt(after: Option<&'static str>) {
    HALT_AFTER.with(|cell| cell.set(after));
}

#[cfg(test)]
mod tests;
