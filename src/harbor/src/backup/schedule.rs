use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::system::System;

use super::model::{BackupRequest, CRON_TIME, TIMER, TIMER_UNIT, UNIT_DIR};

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
