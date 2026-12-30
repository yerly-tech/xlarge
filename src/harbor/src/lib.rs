//! Harbor: the actions `xlarge` offers, with no terminal in them.
//!
//! Spec 147 and ADR 0044: the terminal UI, the command line and the MCP server
//! are three faces over this crate. Every action is a function that returns a
//! typed result, and the machine it talks to is behind two traits (`System`
//! and `Docker`), so a test needs no Docker daemon, no port and no Linux.

pub mod actions;
pub mod approval;
pub mod backup;
pub mod check;
pub mod docker;
pub mod doctor;
mod erasure_move;
// Tests only: the published package leaves the file out.
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod firewall;
pub mod fleet;
pub mod home;
pub mod https;
pub mod install;
pub mod macos_native;
pub mod manifest;
pub mod native;
pub mod office;
pub mod plan;
mod private;
pub mod release;
pub mod runtime;
pub mod secrets;
pub mod signature;
pub mod status;
pub mod store;
pub mod strings;
pub mod system;
pub mod transport;
pub mod update;
pub mod windows_native;
pub mod writes;

pub use backup::{
    Backup, BackupPlan, BackupRequest, Backups, RestorePlan, Restored, ScheduleKind, SchedulePlan,
    Scheduled,
};
pub use check::{Check, CheckReport, CheckRequest, Level};
pub use docker::{ContainerHealth, Docker, DockerVersion};
pub use firewall::{Firewall, FirewallKind, FirewallOutcome, Rule};
pub use install::{InstallPlan, Installed, install};
pub use manifest::{Images, PinnedImage, ReleaseManifest};
pub use plan::{Answers, Field, FieldError, Language};
pub use status::{ServiceStatus, StatusReport};
pub use system::{DiskInfo, MemoryInfo, OsInfo, RealSystem, System};
pub use transport::{
    Fake, Local, Ssh, Transport, VERSION, action_json, action_json_pretty, shares_release, ssh_argv,
};
pub use update::{
    HealthCheck, JOURNAL_FILE, ROLLBACK_KEEP, ReleaseSource, RollbackPlan, RollbackRequest,
    UpdatePlan, UpdateRequest, Updated, plan_rollback, resume, rollback, update,
};

/// The folder `xlarge` installs into when nothing else is said.
pub const DEFAULT_INSTALL_DIR: &str = if cfg!(windows) {
    windows_native::INSTALL_DIR
} else {
    "/opt/yerly-xl"
};

/// The folder backups are written to when nothing else is said.
pub const DEFAULT_BACKUP_DIR: &str = if cfg!(windows) {
    // Keep backups outside both trees that a native uninstall can purge.
    r"C:\ProgramData\Yerly XL Backups"
} else {
    "/var/backups/yerly-xl"
};

/// The address the wizard starts from. A person replaces it with their own.
pub const DEFAULT_DOMAIN: &str = "xl.example.com";

/// The address a certificate is registered to when nothing else is said.
pub const DEFAULT_EMAIL: &str = "admin@example.com";

/// Everything a face may see when something went wrong.
#[must_use]
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file this action reads or writes could not be used.
    #[error("{path}: {source}")]
    Io {
        /// The file the action was working with.
        path: std::path::PathBuf,
        /// What the filesystem said.
        #[source]
        source: std::io::Error,
    },
    /// A folder that has to be private is not one this account can keep so.
    #[error("{}", folder_words(plan::Language::En, .path, .code))]
    Folder {
        /// The folder that was refused, or what in it was.
        path: std::path::PathBuf,
        /// Why, as a dictionary code ([`strings::say`]).
        code: &'static str,
    },
    /// The release manifest is not JSON.
    #[error("the release manifest is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The release manifest parsed but says something this build cannot use.
    #[error("the release manifest is not usable: {0}")]
    Manifest(String),
    /// The install plan has an answer that cannot be used.
    #[error("the install plan is not usable: {0}")]
    Plan(String),
    /// Docker refused, or is not there.
    #[error("docker: {0}")]
    Docker(String),
    /// A release signature is missing or does not verify.
    #[error("the release signature is not valid: {0}")]
    Signature(String),
    /// A firewall refused a rule.
    #[error("the firewall: {0}")]
    Firewall(String),
    /// The machine refused a command Harbor runs on it, such as `systemctl`.
    #[error("the machine: {0}")]
    System(String),
    /// A restore stopped. The text names the copy taken first, and where it is.
    #[error("{0}")]
    Restore(String),
    /// The name is not one of [`actions::ACTIONS`].
    #[error("there is no action called {0}")]
    UnknownAction(String),
    /// The action was asked for something it cannot use.
    #[error("{0}")]
    Usage(String),
    /// The fleet file parsed, but says something this build cannot use.
    #[error("the fleet file is not usable: {0}")]
    Fleet(String),
    /// An argument that must not be sent. ssh joins the remote command into a
    /// shell string, so a token outside the safe set is refused here.
    #[error("the argument is not safe to send")]
    UnsafeArgument,
    /// ssh did not run the action.
    #[error("ssh: {0}")]
    Ssh(String),
}

impl Error {
    /// The error for a screen: in the person's language where the dictionary
    /// has it, and in the command line's English where it does not.
    pub fn words(&self, language: plan::Language) -> String {
        match self {
            Error::Folder { path, code } => folder_words(language, path, code),
            other => other.to_string(),
        }
    }
}

fn folder_words(language: plan::Language, path: &std::path::Path, code: &str) -> String {
    strings::say(language, code, &[("path", &path.display().to_string())])
}

/// How large something is, for a screen and for a check's detail.
pub fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut unit = 0;
    let mut whole = bytes;
    while whole >= 1024 && unit + 1 < UNITS.len() {
        whole /= 1024;
        unit += 1;
    }
    // Tenths, rounded, with integer arithmetic: a size is a count, and a
    // float is how a count stops being exact (the platform's numbers test).
    let divisor = 1024u128.pow(unit as u32);
    let tenths = (u128::from(bytes) * 10 + divisor / 2) / divisor;
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_read_the_way_a_person_says_them() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1023), "1023 B");
        assert_eq!(human_bytes(1024), "1.0 KiB");
        assert_eq!(human_bytes(4 * 1024 * 1024 * 1024), "4.0 GiB");
    }

    /// Spec 182 §9, task 12, first half. The file is the nightly and tag
    /// matrix. It is not the hand walk, and the checkbox stays open.
    #[test]
    fn the_nightly_matrix_names_three_machines_and_is_not_the_hand_walk() {
        let text = include_str!("../../../.github/workflows/harbor-everywhere.yml");
        for needle in [
            "workflow_dispatch:",
            "tags: [\"v*\"]",
            "\n  schedule:\n    - cron: \"0 2 * * *\"",
            "os: [ubuntu-latest, macos-latest, windows-latest]",
            "runs-on: ubuntu-latest",
            "if: runner.os == 'Linux'",
            "cargo check -p xlarge-server --bin xlarge-server",
            "cargo test -p xlarge-installer --lib --tests --no-fail-fast",
            "fake host",
            "not the hand walk",
            "self-host-drill.yml",
        ] {
            assert!(
                text.contains(needle),
                "the matrix file is missing `{needle}`"
            );
        }
    }
}
