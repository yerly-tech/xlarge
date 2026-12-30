//! Running services: restart, stop, status, logs, the trust store, uninstall and maintenance.

use super::*;

impl Native<'_> {
    pub(super) fn restart(&self) -> Result<(), Error> {
        match self.places.kind {
            OsKind::Linux => {
                self.host
                    .run("systemctl", &["daemon-reload"])
                    .map_err(Error::System)?;
                for (unit, _, _) in UNITS {
                    let name = format!("{unit}.service");
                    self.host
                        .run("systemctl", &["restart", &name])
                        .map_err(Error::System)?;
                }
                Ok(())
            }
            OsKind::Macos => self.enable_macos(),
            OsKind::Windows => {
                for step in crate::windows_native::stop_steps() {
                    let _ = self.run_step(&step);
                }
                // A run stopped while it took the folders left the services
                // out of them.
                self.grant_windows()?;
                for step in crate::windows_native::start_steps() {
                    self.run_step(&step)?;
                }
                Ok(())
            }
        }
    }

    /// Stop only the writer. The old database must remain up for the
    /// two exports, and the admin CLI runs independently of the service.
    pub(super) fn stop_writer(&self) -> Result<(), Error> {
        match self.places.kind {
            OsKind::Linux => {
                self.host
                    .run("systemctl", &["stop", "xlarge-server.service"])
                    .map_err(Error::System)?;
            }
            OsKind::Macos => {
                let target = crate::macos_native::target(crate::macos_native::SERVICES[1].1);
                self.host
                    .run("launchctl", &["bootout", &target])
                    .map_err(Error::System)?;
            }
            OsKind::Windows => {
                self.host
                    .run("sc.exe", &["stop", "xlarge-server"])
                    .map_err(Error::System)?;
                let state = self
                    .host
                    .run("sc.exe", &["query", "xlarge-server"])
                    .map_err(Error::System)?;
                if !state.contains("STOPPED") {
                    return Err(Error::Plan(
                        "xlarge-server is still stopping. No snapshot was taken".into(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn stop(&self) -> Result<(), Error> {
        self.stop_units(false)
    }
    pub(super) fn stop_except_writer(&self) -> Result<(), Error> {
        self.stop_units(true)
    }
    fn stop_units(&self, writer_stopped: bool) -> Result<(), Error> {
        match self.places.kind {
            OsKind::Linux => {
                for (unit, _, _) in UNITS {
                    if writer_stopped && *unit == "xlarge-server" {
                        continue;
                    }
                    let name = format!("{unit}.service");
                    self.host
                        .run("systemctl", &["stop", &name])
                        .map_err(Error::System)?;
                }
                Ok(())
            }
            OsKind::Macos => {
                for (unit, label, _) in crate::macos_native::SERVICES.iter().rev() {
                    if writer_stopped && *unit == "xlarge-server" {
                        continue;
                    }
                    let target = crate::macos_native::target(label);
                    self.host
                        .run("launchctl", &["bootout", &target])
                        .map_err(Error::System)?;
                }
                Ok(())
            }
            OsKind::Windows => {
                for step in crate::windows_native::stop_steps() {
                    if writer_stopped && step.args.iter().any(|arg| arg == "xlarge-server") {
                        continue;
                    }
                    self.run_step(&step)?;
                }
                Ok(())
            }
        }
    }

    pub(super) fn run_step(&self, step: &crate::windows_native::Step) -> Result<(), Error> {
        self.run_owned(step.program, &step.args).map(|_| ())
    }

    pub(super) fn run_allow_existing(
        &self,
        step: &crate::windows_native::Step,
    ) -> Result<(), Error> {
        self.run_allow_existing_cmd(step.program, &step.args)
    }

    pub(super) fn run_allow_existing_cmd(
        &self,
        program: &str,
        args: &[String],
    ) -> Result<(), Error> {
        match self.run_owned(program, args) {
            Ok(_) => Ok(()),
            Err(Error::System(message)) if service_exists(&message) => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(super) fn run_owned(&self, program: &str, args: &[String]) -> Result<String, Error> {
        let borrowed: Vec<&str> = args.iter().map(String::as_str).collect();
        self.host.run(program, &borrowed).map_err(Error::System)
    }

    pub(super) fn status_report(&self) -> Result<StatusReport, Error> {
        let version = read_current(&self.places.install).unwrap_or_default();
        let mut services = Vec::new();
        for (unit, service, _) in UNITS {
            let name = format!("{unit}.service");
            let active = match self.places.kind {
                OsKind::Linux => match self.host.run("systemctl", &["is-active", &name]) {
                    Ok(text) => text.trim() == "active",
                    Err(_) => false,
                },
                OsKind::Macos => {
                    let label = crate::macos_native::SERVICES
                        .iter()
                        .find(|(short, _, _)| *short == *unit)
                        .map(|(_, label, _)| *label)
                        .unwrap_or(unit);
                    let target = crate::macos_native::target(label);
                    match self.host.run("launchctl", &["print", &target]) {
                        Ok(text) => text.contains("state = running"),
                        Err(_) => false,
                    }
                }
                OsKind::Windows => {
                    let step = crate::windows_native::query_step(unit);
                    match self.run_owned(step.program, &step.args) {
                        Ok(text) => text.contains("RUNNING"),
                        Err(_) => false,
                    }
                }
            };
            services.push(crate::status::ServiceStatus {
                service: (*service).to_string(),
                state: if active { "running" } else { "inactive" }.to_string(),
                health: Some(if active { "healthy" } else { "unhealthy" }.to_string()),
                image: if version.is_empty() {
                    (*unit).to_string()
                } else {
                    format!("{unit} {version}")
                },
                healthy: active,
            });
        }
        Ok(StatusReport {
            install_dir: self.places.install.clone(),
            services,
            disk: self.system.disk(&self.places.install),
            memory: self.system.memory(),
            cpu_percent: self.system.cpu_percent(),
            error: None,
        })
    }

    pub(super) fn logs(&self, env: &Env) -> Result<serde_json::Value, Error> {
        let unit = UNITS
            .iter()
            .find(|(_, service, _)| *service == env.service)
            .map(|(unit, _, _)| *unit)
            .ok_or_else(|| {
                Error::Usage(format!(
                    "the service is database, server or caddy, not {}",
                    env.service
                ))
            })?;
        let lines = env.lines.to_string();
        let name = format!("{unit}.service");
        let text = match self.places.kind {
            OsKind::Linux => self
                .host
                .run(
                    "journalctl",
                    &["-u", &name, "-n", &lines, "--no-pager", "--output=cat"],
                )
                .map_err(Error::System)?,
            OsKind::Macos => {
                let path = self
                    .places
                    .data
                    .join("logs")
                    .join(format!("{}.log", env.service));
                // The daemon has not written yet. That is an empty log, not a
                // missing install.
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                last_lines(&text, env.lines)
            }
            OsKind::Windows => {
                let step = crate::windows_native::log_step(unit, env.lines);
                self.run_owned(step.program, &step.args)?
            }
        };
        Ok(serde_json::json!({
            "service": env.service,
            "logs": text,
        }))
    }

    /// Install a CA root into this machine's trust store. Windows runs
    /// `certutil -addstore Root`. Linux is a later task.
    pub fn trust_root(&self, cert: &Path) -> Result<(), Error> {
        match self.places.kind {
            OsKind::Windows => {
                let args = crate::windows_native::certutil_args(cert);
                self.run_owned("certutil.exe", &args).map(|_| ())
            }
            OsKind::Macos => {
                let args = crate::macos_native::trust_args(cert);
                self.run_owned("security", &args).map(|_| ())
            }
            OsKind::Linux => Err(Error::Plan(
                "the Linux trust store is update-ca-certificates, which is a later task".into(),
            )),
        }
    }

    pub(super) fn uninstall(&self, env: &Env) -> Result<serde_json::Value, Error> {
        match self.places.kind {
            OsKind::Linux => {
                for (unit, _, _) in UNITS {
                    let name = format!("{unit}.service");
                    let _ = self.host.run("systemctl", &["disable", "--now", &name]);
                    let path = self.places.units.join(&name);
                    if path.exists() {
                        std::fs::remove_file(&path).map_err(|source| Error::Io {
                            path: path.clone(),
                            source,
                        })?;
                    }
                }
                let _ = self.host.run("systemctl", &["daemon-reload"]);
            }
            OsKind::Macos => {
                for (_, label, _) in crate::macos_native::SERVICES.iter().rev() {
                    let target = crate::macos_native::target(label);
                    let _ = self.host.run("launchctl", &["bootout", &target]);
                    let path = self.places.units.join(format!("{label}.plist"));
                    if path.exists() {
                        std::fs::remove_file(&path).map_err(|source| Error::Io {
                            path: path.clone(),
                            source,
                        })?;
                    }
                }
            }
            OsKind::Windows => {
                for step in crate::windows_native::stop_steps() {
                    let _ = self.run_step(&step);
                }
                for step in crate::windows_native::delete_steps() {
                    let _ = self.run_step(&step);
                }
            }
        }
        for folder in [
            self.places.install.join("bin"),
            self.places.install.join("versions"),
        ] {
            if folder.exists() {
                std::fs::remove_dir_all(&folder).map_err(|source| Error::Io {
                    path: folder,
                    source,
                })?;
            }
        }
        let purged = env.purge;
        if purged {
            for folder in [self.places.data.clone(), self.places.install.clone()] {
                if folder.exists() {
                    std::fs::remove_dir_all(&folder).map_err(|source| Error::Io {
                        path: folder,
                        source,
                    })?;
                }
            }
        }
        Ok(serde_json::json!({
            "removed": ["bin", "versions", "units"],
            "data_kept": !purged,
            "data": self.places.data,
        }))
    }

    pub(super) fn maintenance(&self, on: bool) -> Result<(), Error> {
        let path = self.places.data.join("files").join("maintenance");
        if on {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|source| Error::Io {
                    path: parent.to_path_buf(),
                    source,
                })?;
            }
            install::write(&path, "updating, back in a minute\n", false)?;
        } else if path.exists() {
            std::fs::remove_file(&path).map_err(|source| Error::Io { path, source })?;
        }
        Ok(())
    }
}
