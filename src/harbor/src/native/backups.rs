//! Backup and restore of the data folder and the database.

use super::*;
use crate::backup::Stack;

impl Native<'_> {
    pub(super) fn backup(&self, env: &Env) -> Result<Backup, Error> {
        let request = BackupRequest::new(self.places.install.clone(), env.backup_dir.clone());
        let plan = BackupPlan::new(&request, self.system)?;
        self.write_backup(&plan)
    }

    fn write_backup(&self, plan: &BackupPlan) -> Result<Backup, Error> {
        let id = plan.id();
        install::private_folder(&plan.request.backup_dir)?;
        let part = plan.request.backup_dir.join(format!(".{id}.part"));
        if plan.folder.exists() {
            return Err(Error::Plan(format!(
                "{} is already a backup",
                plan.folder.display()
            )));
        }
        if part.exists() {
            std::fs::remove_dir_all(&part).map_err(|source| Error::Io {
                path: part.clone(),
                source,
            })?;
        }
        install::private_folder(&part)?;
        let result = self.copy_backup(&part, &id);
        match result {
            Ok(taken) => {
                std::fs::rename(&part, &plan.folder).map_err(|source| Error::Io {
                    path: part.clone(),
                    source,
                })?;
                let taken = backup::seal(&plan.folder, taken)?;
                backup::restrict_tree(&plan.folder)?;
                for old in &plan.prune {
                    let folder = plan.request.backup_dir.join(old);
                    if folder.is_dir() {
                        std::fs::remove_dir_all(&folder).map_err(|source| Error::Io {
                            path: folder,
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

    fn copy_backup(&self, folder: &Path, id: &str) -> Result<Backup, Error> {
        let files = self.places.data.join("files");
        if files.is_dir() {
            copy_tree(&files, &folder.join("files"))?;
        } else {
            std::fs::create_dir_all(folder.join("files")).map_err(|source| Error::Io {
                path: folder.join("files"),
                source,
            })?;
        }
        let dest = owned_path(&folder.join("database.xlarge"))?;
        self.admin_tenant(&["export", "--tenant", backup::TENANT, "--out", &dest])?;
        Ok(Backup {
            id: id.to_string(),
            time: backup::moment_text(id),
            version: backup::installed_version(&self.places.install),
            tenant: backup::TENANT.to_string(),
            bytes: 0,
            files: 0,
        })
    }

    pub(super) fn restore(&self, env: &Env) -> Result<serde_json::Value, Error> {
        let request = BackupRequest::new(self.places.install.clone(), env.backup_dir.clone());
        let id = env
            .backup_id
            .as_deref()
            .ok_or_else(|| Error::Usage("the backup's name is needed".into()))?;
        let plan = backup::RestorePlan::new(&request, id, self.system)?;
        if !env.yes {
            return stamped(&plan);
        }
        stamped(&backup::restore_stack(&plan, self)?)
    }

    /// The server's `admin tenant` command, against the database and the files
    /// the service itself uses: the service reads them from its unit, and this
    /// command has no unit.
    pub(super) fn admin_tenant(&self, args: &[&str]) -> Result<String, Error> {
        let install = &self.places.install;
        let bin = owned_path(&install.join("bin").join("xlarge-server"))?;
        let password = owned_path(&install.join("secrets").join("namespace_password"))?;
        let files = owned_path(&self.places.data.join("files"))?;
        let as_the_service = [
            "--db-user",
            "xlarge",
            "--db-pass-file",
            &password,
            "--db-level",
            "namespace",
            "--files",
            &files,
            "admin",
            "tenant",
        ];
        self.host
            .run(&bin, &[&as_the_service[..], args].concat())
            .map_err(Error::System)
    }

    /// Harbor writes as root. What it wrote in the data folder is the service's.
    fn give_the_data_to_the_service(&self) -> Result<(), Error> {
        let group = match self.places.kind {
            OsKind::Linux => SERVICE_USER,
            OsKind::Macos => "staff",
            OsKind::Windows => return Ok(()),
        };
        let files = owned_path(&self.places.data.join("files"))?;
        let owner = format!("{SERVICE_USER}:{group}");
        self.host
            .run("chown", &["-R", &owner, &files])
            .map(|_| ())
            .map_err(Error::System)
    }

    /// Put one backup back, once it is proved good. No safety copy is taken:
    /// a rollback already holds the pre-update backup.
    pub(super) fn restore_folder(
        &self,
        folder: &Path,
        applied: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        backup::put_back_on(self, folder, backup::TENANT)?;
        applied()?;
        self.give_the_data_to_the_service()
    }

    /// Prove a fresh export of the live workspace under a throwaway name.
    /// The original backup cannot prove the running store is readable.
    pub(super) fn verify_restored_store(&self, backup_dir: &Path) -> Result<(), Error> {
        let path = backup_dir.join(".rollback-check.xlarge");
        let file = owned_path(&path)?;
        let checked = self
            .admin_tenant(&["export", "--tenant", backup::TENANT, "--out", &file])
            .and_then(|_| self.admin_tenant(&["restore-check", "--file", &file]));
        let removed = std::fs::remove_file(&path);
        checked?;
        removed.map_err(|source| Error::Io { path, source })?;
        self.give_the_data_to_the_service()
    }
}

impl Stack for Native<'_> {
    fn tenant(&self, args: &[&str]) -> Result<String, Error> {
        self.admin_tenant(args)
    }

    fn stage(&self, export: &Path) -> Result<String, Error> {
        owned_path(export)
    }

    fn maintenance(&self, on: bool) -> Result<(), Error> {
        Native::maintenance(self, on)
    }

    fn back_up(&self, plan: &BackupPlan) -> Result<Backup, Error> {
        self.write_backup(plan)
    }

    fn copy_in(&self, entry: &Path) -> Result<(), Error> {
        let files = self.places.data.join("files");
        let dest = files.join(entry.file_name().unwrap_or_default());
        if entry.is_dir() {
            return copy_tree(entry, &dest);
        }
        std::fs::copy(entry, &dest)
            .map(|_| ())
            .map_err(|source| Error::Io { path: dest, source })
    }

    fn restart(&self) -> Result<StatusReport, Error> {
        self.give_the_data_to_the_service()?;
        Native::restart(self)?;
        self.status_report()
    }
}
