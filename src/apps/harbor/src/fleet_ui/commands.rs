//! Commands and fleet writes: staging plans, confirmation, canary pauses and
//! audit logging for the fleet screen.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use xlarge_harbor::fleet;
use xlarge_harbor::strings::say;
use xlarge_harbor::transport;
use xlarge_harbor::writes::{self, UpdateRun};

use super::{Drill, FleetUi, Input, Kind, Pending, Place};

impl FleetUi {
    pub(super) fn run_command(&mut self) {
        let text = std::mem::take(&mut self.command);
        self.input = Input::Keys;
        let mut parts = text.split_whitespace();
        let Some(name) = parts.next() else {
            return;
        };
        let arg = parts.next();
        match name {
            "q" | "quit" => self.quit = true,
            "status" => self.open(Drill::Status),
            "logs" => self.open(Drill::Logs {
                service: arg.unwrap_or("server").to_string(),
            }),
            "backups" => self.open(Drill::Backups),
            "backup" => self.stage(Kind::Backup),
            "update" => {
                let Some(manifest) = arg else {
                    self.notice = Some(say(self.language, "harbor.fleet.need_manifest", &[]));
                    return;
                };
                if transport::check_argument(manifest).is_err() {
                    self.notice = Some(say(self.language, "harbor.fleet.unsafe", &[]));
                    return;
                }
                let pause = match parts.next() {
                    Some(text) => match writes::parse_pause(text) {
                        Ok(pause) => pause,
                        Err(error) => {
                            self.fail(&error.to_string());
                            return;
                        }
                    },
                    None => writes::DEFAULT_PAUSE,
                };
                self.stage(Kind::Update {
                    manifest: manifest.to_string(),
                    pause,
                });
            }
            "restore" => {
                let Some(id) = arg else {
                    self.notice = Some(say(self.language, "harbor.fleet.need_backup", &[]));
                    return;
                };
                if transport::check_argument(id).is_err() {
                    self.notice = Some(say(self.language, "harbor.fleet.unsafe", &[]));
                    return;
                }
                self.stage(Kind::Restore {
                    id: id.to_string(),
                    asked: false,
                });
            }
            other => {
                self.notice = Some(say(
                    self.language,
                    "harbor.fleet.unknown",
                    &[("command", other)],
                ));
            }
        }
    }

    /// The marked servers, in fleet-file order. The cursor's server when
    /// nothing is marked.
    fn selection_names(&self) -> Vec<String> {
        if self.selected.is_empty() {
            return self.target_name().into_iter().collect();
        }
        self.servers
            .iter()
            .filter(|server| self.selected.contains(&server.name))
            .map(|server| server.name.clone())
            .collect()
    }

    fn targets_for(&self, names: &[String]) -> Result<Vec<writes::Target>, xlarge_harbor::Error> {
        writes::choose(&self.servers, &self.transports, None, names)
    }

    fn audit_path(&self) -> Result<PathBuf, xlarge_harbor::Error> {
        match &self.log_path {
            Some(path) => Ok(path.clone()),
            None => writes::log_path(),
        }
    }

    fn stage(&mut self, kind: Kind) {
        let names = self.selection_names();
        if names.is_empty() {
            self.notice = Some(say(self.language, "harbor.fleet.no_match", &[]));
            return;
        }
        if matches!(kind, Kind::Restore { .. }) && names.len() != 1 {
            self.notice = Some(say(self.language, "harbor.fleet.one_server", &[]));
            return;
        }
        let targets = match self.targets_for(&names) {
            Ok(targets) => targets,
            Err(error) => {
                self.fail(&error.to_string());
                return;
            }
        };
        let plan = match &kind {
            Kind::Backup => writes::backup_plan(&targets),
            Kind::Update { manifest, pause } => {
                match writes::update_plan(&targets, manifest, *pause) {
                    Ok(plan) => plan,
                    Err(error) => {
                        self.fail(&error.to_string());
                        return;
                    }
                }
            }
            Kind::Restore { id, .. } => match writes::restore_plan(&targets, id) {
                Ok(plan) => plan,
                Err(error) => {
                    self.fail(&error.to_string());
                    return;
                }
            },
        };
        self.present(plan, kind);
    }

    fn present(&mut self, plan: writes::WritePlan, kind: Kind) {
        let order = plan.order.join(", ");
        let what = match &kind {
            Kind::Backup => say(self.language, "harbor.fleet.what.backup", &[]),
            Kind::Update { .. } => match &plan.pause {
                Some(pause) => say(
                    self.language,
                    "harbor.fleet.what.update",
                    &[("pause", pause)],
                ),
                None => say(self.language, "harbor.fleet.what.update_straight", &[]),
            },
            Kind::Restore { .. } => say(self.language, "harbor.fleet.what.restore", &[]),
        };
        self.notice = Some(say(
            self.language,
            "harbor.fleet.plan",
            &[("action", &plan.action), ("order", &order), ("what", &what)],
        ));
        self.pending = Some(Pending::Confirm {
            names: plan.order,
            kind,
        });
        self.stream = None;
        self.place = Place::Overview;
    }

    /// Enter on a plan. A pause is not skipped. A restore's first enter only
    /// asks again.
    pub(super) fn confirm_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        match pending {
            Pending::Pause { run, until } => {
                self.pending = Some(Pending::Pause { run, until });
            }
            Pending::Confirm {
                names,
                kind: Kind::Restore { id, asked: false },
            } => {
                let server = names.first().map(String::as_str).unwrap_or("");
                self.notice = Some(say(
                    self.language,
                    "harbor.fleet.restore_again",
                    &[("id", &id), ("server", server)],
                ));
                self.pending = Some(Pending::Confirm {
                    names,
                    kind: Kind::Restore { id, asked: true },
                });
            }
            Pending::Confirm {
                names,
                kind: Kind::Restore { id, asked: true },
            } => self.run_restore(&names, &id),
            Pending::Confirm {
                names,
                kind: Kind::Backup,
            } => self.run_backup(&names),
            Pending::Confirm {
                names,
                kind: Kind::Update { manifest, pause },
            } => self.start_update(&names, &manifest, pause),
        }
    }

    pub(super) fn cancel_pending(&mut self) {
        match self.pending.take() {
            Some(Pending::Pause { mut run, .. }) => {
                run.cancel();
                let report = run.report();
                self.show_report(&report);
            }
            Some(Pending::Confirm { .. }) => self.notice = None,
            None => {}
        }
    }

    fn run_backup(&mut self, names: &[String]) {
        let targets = match self.targets_for(names) {
            Ok(targets) => targets,
            Err(error) => {
                self.fail(&error.to_string());
                return;
            }
        };
        let Some((operator, log)) = self.audit() else {
            return;
        };
        let ctx = writes::Writer {
            operator: &operator,
            log: &log,
            now: SystemTime::now(),
            at_once: fleet::AT_ONCE,
        };
        let report = writes::run_backup(&targets, &ctx);
        self.show_report(&report);
    }

    fn run_restore(&mut self, names: &[String], id: &str) {
        let targets = match self.targets_for(names) {
            Ok(targets) => targets,
            Err(error) => {
                self.fail(&error.to_string());
                return;
            }
        };
        let Some((operator, log)) = self.audit() else {
            return;
        };
        let ctx = writes::Writer {
            operator: &operator,
            log: &log,
            now: SystemTime::now(),
            at_once: fleet::AT_ONCE,
        };
        match writes::run_restore(&targets, id, &ctx) {
            Ok(report) => self.show_report(&report),
            Err(error) => self.fail(&error.to_string()),
        }
    }

    fn start_update(&mut self, names: &[String], manifest: &str, pause: Duration) {
        let targets = match self.targets_for(names) {
            Ok(targets) => targets,
            Err(error) => {
                self.fail(&error.to_string());
                return;
            }
        };
        self.advance(UpdateRun::start(targets, manifest.to_string(), pause));
    }

    /// Run servers until the pause or the end. The pause is drawn; this does
    /// not sleep.
    pub(super) fn advance(&mut self, mut run: UpdateRun) {
        let Some((operator, log)) = self.audit() else {
            return;
        };
        let ctx = writes::Writer {
            operator: &operator,
            log: &log,
            now: SystemTime::now(),
            at_once: fleet::AT_ONCE,
        };
        loop {
            match run.step(&ctx) {
                writes::Step::Wait(pause) => {
                    let server = run.paused_after();
                    let pause_text = writes::format_pause(pause);
                    self.notice = Some(say(
                        self.language,
                        "harbor.fleet.pause",
                        &[("pause", &pause_text), ("server", &server)],
                    ));
                    self.pending = Some(Pending::Pause {
                        run,
                        until: Instant::now() + pause,
                    });
                    return;
                }
                writes::Step::Ran => {}
                writes::Step::Done => {
                    let report = run.report();
                    self.show_report(&report);
                    return;
                }
            }
        }
    }

    /// The operator and the laptop log. `None` means the path could not be
    /// chosen, and the screen already says so.
    fn audit(&mut self) -> Option<(String, PathBuf)> {
        let log = match self.audit_path() {
            Ok(path) => path,
            Err(error) => {
                self.fail(&error.to_string());
                return None;
            }
        };
        Some((self.operator.clone(), log))
    }

    fn show_report(&mut self, report: &writes::WriteReport) {
        let mut lines = Vec::new();
        for result in &report.results {
            if result.ok {
                lines.push(say(
                    self.language,
                    "harbor.fleet.result_ok",
                    &[("server", &result.server)],
                ));
            } else {
                lines.push(say(
                    self.language,
                    "harbor.fleet.result_bad",
                    &[("server", &result.server), ("detail", &result.detail)],
                ));
            }
        }
        for name in &report.skipped {
            lines.push(say(
                self.language,
                "harbor.fleet.result_skipped",
                &[("server", name)],
            ));
        }
        if report.stopped {
            lines.push(say(self.language, "harbor.fleet.stopped", &[]));
        }
        self.notice = Some(lines.join("\n"));
        self.pending = None;
        self.place = Place::Overview;
    }
}
