//! Core action execution and plan building for the MCP face.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use xlarge_harbor::backup::{self, BackupPlan, BackupRequest, RestorePlan};
use xlarge_harbor::check::{self, CheckRequest};
use xlarge_harbor::firewall::SystemFirewall;
use xlarge_harbor::install;
use xlarge_harbor::update::{self, HealthCheck, ReleaseSource, UpdatePlan, UpdateRequest};
use xlarge_harbor::{Answers, InstallPlan, Language};

use super::{Draft, Server, pretty, required, text, unsigned_manifest};

impl Server {
    /// Do one action. Each is the same function the command line calls.
    pub(super) fn perform(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<String, String> {
        match name {
            "check" => {
                let mut request = CheckRequest::new(self.install_dir.clone());
                if let Some(domain) = text(arguments, "domain") {
                    request = request.with_domain(domain);
                }
                let report = check::run(self.system.as_ref(), self.docker.as_ref(), &request);
                pretty(&report)
            }
            "status" => {
                let report = xlarge_harbor::status::run(
                    self.docker.as_ref(),
                    self.system.as_ref(),
                    &self.install_dir,
                );
                pretty(&report)
            }
            "logs" => {
                let service = required(arguments, "service")?;
                let lines = arguments
                    .get("lines")
                    .and_then(Value::as_u64)
                    .unwrap_or(200) as usize;
                let logs = self
                    .docker
                    .logs(&self.install_dir, &service, lines)
                    .map_err(|error| error.to_string())?;
                pretty(&serde_json::json!({
                    "service": service,
                    "logs": logs,
                }))
            }
            "backup_list" => {
                let backups =
                    backup::list(&self.backup_dir(arguments)).map_err(|error| error.to_string())?;
                pretty(&backups)
            }
            "install" => {
                let plan = self.install_plan(arguments)?;
                let installed = xlarge_harbor::install(
                    &plan,
                    self.docker.as_ref(),
                    self.system.as_ref(),
                    &SystemFirewall,
                    true,
                )
                .map_err(|error| error.to_string())?;
                pretty(&installed)
            }
            "backup" => {
                let plan = self.backup_plan(arguments)?;
                let taken = backup::backup(&plan, self.docker.as_ref())
                    .map_err(|error| error.to_string())?;
                pretty(&taken)
            }
            "restore" => {
                let plan = self.restore_plan(arguments)?;
                let restored = backup::restore(&plan, self.docker.as_ref(), self.system.as_ref())
                    .map_err(|error| error.to_string())?;
                pretty(&restored)
            }
            "update" => {
                let plan = self.update_plan(arguments)?;
                let updated = update::update(
                    &plan,
                    self.docker.as_ref(),
                    self.system.as_ref(),
                    HealthCheck::default(),
                )
                .map_err(|error| error.to_string())?;
                pretty(&updated)
            }
            "rollback" => {
                let request = update::RollbackRequest {
                    install_dir: self.install_dir.clone(),
                    backup_dir: self.backup_dir(arguments),
                    id: text(arguments, "id"),
                };
                let updated = update::rollback(
                    &request,
                    self.docker.as_ref(),
                    self.system.as_ref(),
                    HealthCheck::default(),
                )
                .map_err(|error| error.to_string())?;
                pretty(&updated)
            }
            other => Err(format!("no tool named {other}")),
        }
    }

    /// What a write would do. The core's planning functions read and change
    /// nothing.
    pub(super) fn draft(
        &self,
        name: &str,
        arguments: &Map<String, Value>,
    ) -> Result<Draft, String> {
        match name {
            "install" => {
                let plan = self.install_plan(arguments)?;
                let mut steps = Vec::new();
                if unsigned_manifest(arguments) {
                    let manifest = required(arguments, "manifest")?;
                    steps.push(install::unsigned_notice(Path::new(&manifest)));
                }
                steps.extend([
                    "write compose.yml, release.json and the secrets below the install folder"
                        .to_string(),
                    "bring the three services up and wait for them to be healthy".into(),
                    "offer the firewall rules on 80 and 443".into(),
                ]);
                Ok(Draft {
                    steps,
                    changes: format!(
                        "version {} is written under {}",
                        plan.manifest.version,
                        plan.answers.install_dir.display()
                    ),
                    undo: "uninstall keeps the data unless purge is asked".into(),
                    risk: "files in the install folder are replaced".into(),
                })
            }
            "backup" => {
                let plan = self.backup_plan(arguments)?;
                Ok(Draft {
                    steps: vec![
                        "export the database into the backup folder".into(),
                        "copy the data folder beside the export".into(),
                        "move the folder into place only when both parts are there".into(),
                    ],
                    changes: format!("a new folder at {}", plan.folder.display()),
                    undo:
                        "deleting that folder removes the backup; the running stack is not changed"
                            .into(),
                    risk: "the database and the data folder are read".into(),
                })
            }
            "restore" => {
                let plan = self.restore_plan(arguments)?;
                Ok(Draft {
                    steps: plan.steps(),
                    changes: format!("the stack is replaced by backup {}", plan.backup.id),
                    undo: "a backup of the stack as it is is taken first".into(),
                    risk: "rows written after that backup are not in it".into(),
                })
            }
            "update" => {
                let plan = self.update_plan(arguments)?;
                Ok(Draft {
                    steps: plan.steps(),
                    changes: format!(
                        "the images move from {} to {}",
                        plan.from.version, plan.to.version
                    ),
                    undo: "rollback restores the pre-update backup".into(),
                    risk: "the stack is in maintenance while it runs".into(),
                })
            }
            "rollback" => {
                let id = text(arguments, "id");
                let plan = update::plan_rollback(&self.install_dir, id.as_deref())
                    .map_err(|error| error.to_string())?;
                Ok(Draft {
                    steps: plan.steps,
                    changes: format!(
                        "the stack returns from {} to {}",
                        plan.from_version, plan.to_version
                    ),
                    undo: "the backup taken before the rollback".into(),
                    risk: "rows written since that backup are not in it".into(),
                })
            }
            other => Err(format!("no tool named {other}")),
        }
    }

    fn install_plan(&self, arguments: &Map<String, Value>) -> Result<InstallPlan, String> {
        let manifest = required(arguments, "manifest")?;
        let manifest = install::read_manifest(
            Path::new(&manifest),
            &self.release_keys,
            unsigned_manifest(arguments),
            self.system.as_ref(),
        )
        .map_err(|error| error.to_string())?;
        let defaults = Answers::default();
        let answers = Answers {
            domain: text(arguments, "domain").unwrap_or(defaults.domain),
            email: text(arguments, "email").unwrap_or(defaults.email),
            install_dir: self.install_dir.clone(),
            backup_dir: self.backup_dir(arguments),
            language: match text(arguments, "language") {
                Some(code) => Language::parse(&code)
                    .ok_or_else(|| format!("the language is `en` or `tr`, not `{code}`"))?,
                None => defaults.language,
            },
        };
        InstallPlan::new(answers, manifest).map_err(|error| error.to_string())
    }

    fn backup_plan(&self, arguments: &Map<String, Value>) -> Result<BackupPlan, String> {
        let mut request = BackupRequest::new(self.install_dir.clone(), self.backup_dir(arguments));
        if let Some(keep) = arguments.get("keep").and_then(Value::as_u64) {
            request.keep = keep as usize;
        }
        if let Some(tenant) = text(arguments, "tenant") {
            request.tenant = tenant;
        }
        BackupPlan::new(&request, self.system.as_ref()).map_err(|error| error.to_string())
    }

    fn restore_plan(&self, arguments: &Map<String, Value>) -> Result<RestorePlan, String> {
        let id = required(arguments, "id")?;
        let request = BackupRequest::new(self.install_dir.clone(), self.backup_dir(arguments));
        RestorePlan::new(&request, &id, self.system.as_ref()).map_err(|error| error.to_string())
    }

    fn update_plan(&self, arguments: &Map<String, Value>) -> Result<UpdatePlan, String> {
        let source = required(arguments, "manifest")?;
        let mut request = UpdateRequest::new(
            self.install_dir.clone(),
            self.backup_dir(arguments),
            ReleaseSource::parse(&source),
        );
        request.keys = self.release_keys.clone();
        UpdatePlan::new(&request, self.system.as_ref()).map_err(|error| error.to_string())
    }

    fn backup_dir(&self, arguments: &Map<String, Value>) -> PathBuf {
        arguments
            .get("backup_dir")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .unwrap_or_else(|| self.backup_dir.clone())
    }
}
