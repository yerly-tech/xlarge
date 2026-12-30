//! Check and install: the programs laid down, the service account, the services enabled.

use super::*;

impl Native<'_> {
    pub(super) fn check(&self, env: &Env) -> Result<check::CheckReport, Error> {
        match self.places.kind {
            OsKind::Linux => {
                let _ = env;
                Ok(check::run_native(
                    self.system,
                    &CheckRequest::new(self.places.install.clone()),
                ))
            }
            OsKind::Macos => Ok(check::run_managed(
                self.system,
                &CheckRequest::new(self.places.install.clone()).with_domain(env.domain.clone()),
                "launchd",
            )),
            OsKind::Windows => {
                let mut report = check::run_managed(
                    self.system,
                    &CheckRequest::new(self.places.install.clone()).with_domain(env.domain.clone()),
                    "Service Control Manager",
                );
                crate::windows_native::annotate_ports(&mut report, &self.port_holders());
                Ok(report)
            }
        }
    }

    fn port_holders(&self) -> Vec<crate::windows_native::WebPort> {
        [80, 443]
            .into_iter()
            .filter_map(|port| {
                self.system
                    .listener(port)
                    .map(|process| crate::windows_native::WebPort { port, process })
            })
            .collect()
    }

    pub(super) fn install(&self, env: &Env) -> Result<Installed, Error> {
        let manifest = install::read_manifest(
            &env.manifest,
            &env.release_keys,
            env.unsigned_manifest,
            self.system,
        )?;
        let pins = ordered(self.pins)?;
        // Every checksum before any folder, so a bad download leaves nothing.
        let bytes = fetch_all(self.fetch, &pins)?;
        let installed = self.lay_down(&manifest, &pins, &bytes, env, false)?;
        // An update lays the files down and restarts in its own step. Install
        // is the one that enables the units.
        let database = pins
            .iter()
            .find(|pin| pin.role == "database")
            .map(|pin| pin.version.clone())
            .unwrap_or_default();
        self.stamp_store(&database)?;
        self.enable_now()?;
        let password = owned_path(&self.places.install.join("secrets").join("admin_password"))?;
        self.admin_tenant(&[
            "create",
            "--tenant",
            crate::backup::TENANT,
            "--owner",
            &env.email,
            "--owner-password-file",
            &password,
        ])?;
        Ok(installed)
    }

    /// The programs, the settings and the secrets, in their folders.
    /// `installed` says that the services are there already: an update.
    pub(super) fn lay_down(
        &self,
        manifest: &ReleaseManifest,
        pins: &[&BinaryPin],
        bytes: &[Vec<u8>],
        env: &Env,
        installed: bool,
    ) -> Result<Installed, Error> {
        let install = &self.places.install;
        let data = &self.places.data;
        self.take_folders(env, installed)?;
        self.ensure_user()?;

        let version_dir = install.join("versions").join(&manifest.version);
        std::fs::create_dir_all(&version_dir).map_err(|source| Error::Io {
            path: version_dir.clone(),
            source,
        })?;
        let mut files = Vec::new();
        for (pin, program) in pins.iter().zip(bytes.iter()) {
            let path = version_dir.join(&pin.file_name);
            write_bytes(&path, program)?;
            make_executable(&path)?;
            publish(&self.places, &version_dir, &pin.file_name)?;
            files.push(path);
        }
        let pins_path = version_dir.join("pins.json");
        install::write(
            &pins_path,
            &(serde_json::to_string_pretty(pins)? + "\n"),
            false,
        )?;
        files.push(pins_path);

        let release_path = version_dir.join("release.json");
        let release_text = serde_json::to_string_pretty(manifest)? + "\n";
        install::write(&release_path, &release_text, false)?;
        install::write(&install.join("release.json"), &release_text, false)?;
        files.push(release_path);
        files.push(install.join("release.json"));
        install::write(
            &install.join("current"),
            &format!("{}\n", manifest.version),
            false,
        )?;
        files.push(install.join("current"));

        let secrets = install.join("secrets");
        let db_password = install::secret(&secrets.join("db_password"), 24, self.system)?;
        let namespace_password =
            install::secret(&secrets.join("namespace_password"), 24, self.system)?;
        let admin_password = install::secret(&secrets.join("admin_password"), 16, self.system)?;
        files.push(secrets.join("db_password"));
        files.push(secrets.join("namespace_password"));
        files.push(secrets.join("admin_password"));
        let namespace = format!(
            "USE NS yerly;\nDEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '{namespace_password}' ROLES OWNER;\n"
        );
        install::write(&secrets.join("namespace.surql"), &namespace, true)?;
        files.push(secrets.join("namespace.surql"));
        let database_env = format!("SURREAL_USER=root\nSURREAL_PASS={db_password}\n");
        install::write(&secrets.join("database.env"), &database_env, true)?;
        files.push(secrets.join("database.env"));

        let caddy = caddyfile(&env.domain, &env.email);
        install::write(&install.join("Caddyfile"), &caddy, false)?;
        files.push(install.join("Caddyfile"));

        let firewall = match self.places.kind {
            OsKind::Linux => {
                for (name, body) in unit_texts(&self.places, &env.domain)? {
                    let path = self.places.units.join(name);
                    install::write(&path, &body, false)?;
                    files.push(path);
                }
                let install_arg = owned_path(install)?;
                let data_arg = owned_path(data)?;
                self.host
                    .run(
                        "chown",
                        &[
                            "-R",
                            &format!("{SERVICE_USER}:{SERVICE_USER}"),
                            &install_arg,
                            &data_arg,
                        ],
                    )
                    .map_err(Error::System)?;
                firewall::plan(self.firewall, env.yes)?
            }
            OsKind::Macos => self.macos_daemons(&mut files, env, &db_password)?,
            OsKind::Windows => self.windows_firewall(&mut files, env.yes)?,
        };
        Ok(Installed {
            files,
            admin_password,
            firewall,
        })
    }

    /// Make the folders of the installation, and take the private ones before
    /// anything is written into them.
    fn take_folders(&self, env: &Env, installed: bool) -> Result<(), Error> {
        for (folder, holds) in folders(&self.places, &env.backup_dir) {
            match holds {
                Some(holds) => private::take(&folder, holds)?,
                None => std::fs::create_dir_all(&folder).map_err(|source| Error::Io {
                    path: folder,
                    source,
                })?,
            }
        }
        // Taking a folder leaves this account alone on its list. The database
        // may be running, so the services get theirs back at once. An install
        // does that when it has made them.
        if installed && self.places.kind == OsKind::Windows {
            self.grant_windows()?;
        }
        Ok(())
    }

    /// Refuse a private folder before an action begins, with nothing changed:
    /// an update puts a flag into the data before it takes the folders.
    pub(super) fn look_at_folders(&self, env: &Env) -> Result<(), Error> {
        for (folder, holds) in folders(&self.places, &env.backup_dir) {
            if let Some(holds) = holds {
                private::look(&folder, holds)?;
            }
        }
        Ok(())
    }

    fn windows_firewall(
        &self,
        files: &mut Vec<PathBuf>,
        yes: bool,
    ) -> Result<firewall::FirewallOutcome, Error> {
        let script = crate::windows_native::firewall_script(
            crate::windows_native::DEFAULT_FIREWALL_PROFILES,
        )
        .map_err(Error::Plan)?;
        let path = self.places.install.join("firewall-plan.ps1");
        install::write(&path, &script, false)?;
        files.push(path.clone());
        if !yes {
            return Ok(firewall::FirewallOutcome::Planned {
                kind: firewall::FirewallKind::Windows,
                rules: firewall::rules(),
            });
        }
        let file = path.display().to_string();
        self.host
            .run("powershell.exe", &["-NoProfile", "-File", &file])
            .map_err(Error::System)?;
        Ok(firewall::FirewallOutcome::Applied {
            kind: firewall::FirewallKind::Windows,
            rules: firewall::rules(),
        })
    }

    fn macos_daemons(
        &self,
        files: &mut Vec<PathBuf>,
        env: &Env,
        db_password: &str,
    ) -> Result<firewall::FirewallOutcome, Error> {
        let plists = crate::macos_native::service_plists(
            &self.places.install,
            &self.places.data,
            &env.domain,
            db_password,
        )
        .map_err(Error::Plan)?;
        for (name, body) in plists {
            let path = self.places.units.join(&name);
            let holds_root_password = name.ends_with(".database.plist");
            install::write(&path, &body, holds_root_password)?;
            files.push(path);
        }
        let install_arg = owned_path(&self.places.install)?;
        let data_arg = owned_path(&self.places.data)?;
        let owner = format!("{SERVICE_USER}:staff");
        self.host
            .run("chown", &["-R", &owner, &install_arg, &data_arg])
            .map_err(Error::System)?;
        firewall::plan(self.firewall, env.yes)
    }

    fn ensure_user(&self) -> Result<(), Error> {
        match self.places.kind {
            OsKind::Windows => {
                // The virtual service account appears when the service is created.
                // There is no user to add.
                Ok(())
            }
            OsKind::Linux => self.ensure_linux_user(),
            OsKind::Macos => self.ensure_macos_user(),
        }
    }

    fn ensure_linux_user(&self) -> Result<(), Error> {
        if self.host.run("id", &["-u", SERVICE_USER]).is_ok() {
            return Ok(());
        }
        let home = owned_path(&self.places.data)?;
        self.host
            .run(
                "useradd",
                &[
                    "--system",
                    "--no-create-home",
                    "--home-dir",
                    &home,
                    "--shell",
                    "/usr/sbin/nologin",
                    "--user-group",
                    SERVICE_USER,
                ],
            )
            .map_err(Error::System)?;
        Ok(())
    }

    fn ensure_macos_user(&self) -> Result<(), Error> {
        if self.host.run("id", &["-u", SERVICE_USER]).is_ok() {
            return Ok(());
        }
        let home = owned_path(&self.places.data)?;
        for args in crate::macos_native::account_steps(&home) {
            self.run_owned("dscl", &args)?;
        }
        Ok(())
    }

    fn enable_now(&self) -> Result<(), Error> {
        match self.places.kind {
            OsKind::Linux => self.enable_systemd(),
            OsKind::Macos => self.enable_macos(),
            OsKind::Windows => self.enable_windows(),
        }
    }

    pub(super) fn enable_macos(&self) -> Result<(), Error> {
        for (_, label, _) in crate::macos_native::SERVICES {
            let plist = owned_path(&self.places.units.join(format!("{label}.plist")))?;
            self.run_allow_existing_cmd(
                "launchctl",
                &["bootstrap".into(), "system".into(), plist],
            )?;
            let target = crate::macos_native::target(label);
            self.host
                .run("launchctl", &["enable", &target])
                .map_err(Error::System)?;
            self.host
                .run("launchctl", &["kickstart", "-k", &target])
                .map_err(Error::System)?;
        }
        Ok(())
    }

    fn enable_systemd(&self) -> Result<(), Error> {
        self.host
            .run("systemctl", &["daemon-reload"])
            .map_err(Error::System)?;
        for (unit, _, _) in UNITS {
            let name = format!("{unit}.service");
            self.host
                .run("systemctl", &["enable", "--now", &name])
                .map_err(Error::System)?;
        }
        Ok(())
    }

    fn enable_windows(&self) -> Result<(), Error> {
        for step in crate::windows_native::create_steps(&self.places.install, &self.places.data) {
            self.run_allow_existing(&step)?;
        }
        self.grant_windows()?;
        self.windows_environment()?;
        for step in crate::windows_native::failure_steps() {
            self.run_step(&step)?;
        }
        for step in crate::windows_native::start_steps() {
            self.run_step(&step)?;
        }
        Ok(())
    }

    pub(super) fn grant_windows(&self) -> Result<(), Error> {
        for step in crate::windows_native::acl_steps(&self.places.install, &self.places.data) {
            self.run_step(&step)?;
        }
        Ok(())
    }

    fn windows_environment(&self) -> Result<(), Error> {
        let database = read_env_file(&self.places.install.join("secrets").join("database.env"))?;
        let step = crate::windows_native::environment_step("xlarge-database", &database);
        self.run_step(&step)?;
        let server = crate::windows_native::server_environment(
            &self.places.install,
            &self.places.data,
            &self.server_domain(),
        );
        let step = crate::windows_native::environment_step("xlarge-server", &server);
        self.run_step(&step)
    }

    fn server_domain(&self) -> String {
        let path = self.places.install.join("Caddyfile");
        let Ok(text) = std::fs::read_to_string(&path) else {
            return crate::DEFAULT_DOMAIN.to_string();
        };
        // A site block is `name {` on its own line. The global block is `{`
        // and yields nothing after the brace is removed.
        for line in text.lines() {
            let Some(site) = line.trim().strip_suffix('{') else {
                continue;
            };
            let site = site.trim();
            if !site.is_empty() {
                return site.to_string();
            }
        }
        crate::DEFAULT_DOMAIN.to_string()
    }
}

/// Every folder of an installation in the order it is made, a private one with
/// what it holds. On Windows the data is private too: what the parent of a
/// folder there allows is not this tool's choice, so its owner says whether it
/// may be used. Elsewhere the data is handed to the service's user.
pub(super) fn folders(places: &Places, backup_dir: &Path) -> Vec<(PathBuf, Option<Holds>)> {
    let install = &places.install;
    let data = &places.data;
    let services = (places.kind == OsKind::Windows).then_some(Holds::Data);
    vec![
        (install.clone(), None),
        (install.join("bin"), None),
        (install.join("versions"), None),
        (install.join("secrets"), Some(Holds::Secrets)),
        (data.clone(), services),
        (data.join("database"), services),
        (data.join("files"), services),
        (data.join("caddy"), services),
        (data.join("logs"), None),
        (places.units.clone(), None),
        (backup_dir.to_path_buf(), Some(Holds::Backups)),
    ]
}
