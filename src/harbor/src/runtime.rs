//! Compose and native, behind one list of actions (spec 182, ADR 0049).
//!
//! `xlarge` installs either a Compose stack or, on Linux, systemd units. The
//! steps are the same words either way: check, install, status, logs, backup,
//! restore, update, rollback, uninstall. A test walks that list on both.
//!
//! Uninstall is on this list and not on [`crate::actions::ACTIONS`]. The
//! command line, the MCP tools and the golden files require that list to stay
//! exactly the actions those faces already ship. Wiring uninstall into the
//! faces is a later task.

use std::path::PathBuf;

use serde::Serialize;

use crate::backup::{self, BackupRequest};
use crate::check::{self, CheckRequest};
use crate::docker::Docker;
use crate::firewall::Firewall;
use crate::install::{self, InstallPlan};
use crate::native::BinaryPin;
use crate::plan::{Answers, Language};
use crate::signature::ReleaseKeys;
use crate::system::System;
use crate::update::{self, ReleaseSource, RollbackRequest, UpdateRequest};
use crate::{Error, transport::stamped};

/// The actions a runtime performs, in the order spec 182 names them.
pub const RUNTIME_ACTIONS: &[&str] = &[
    "check",
    "install",
    "status",
    "logs",
    "backup",
    "restore",
    "update",
    "rollback",
    "uninstall",
];

/// What one action was asked, for either runtime.
///
/// Native reads its folders from [`crate::native::Places`], not from
/// `install_dir`. Compose reads `install_dir`.
#[derive(Debug, Clone)]
pub struct Env {
    /// The compose project. Native does not install here.
    pub install_dir: PathBuf,
    /// Where backups are written.
    pub backup_dir: PathBuf,
    /// The name Caddy serves.
    pub domain: String,
    /// The address the certificate is registered to.
    pub email: String,
    /// The release an install writes.
    pub manifest: PathBuf,
    /// The signed release an update reads.
    pub update_manifest: PathBuf,
    /// The public keys, Ed25519 and ML-DSA-87, that signed
    /// [`Self::manifest`] and [`Self::update_manifest`].
    pub release_keys: ReleaseKeys,
    /// `--unsigned-manifest`: install reads [`Self::manifest`] without checking
    /// a signature. An update never skips the check.
    pub unsigned_manifest: bool,
    /// `database`, `server` or `caddy`. Logs read this one.
    pub service: String,
    /// A backup's name. Restore reads it. Rollback reads it when it is one of
    /// the last updates; otherwise the newest update.
    pub backup_id: Option<String>,
    /// Apply a restore, a rollback and the firewall. Without it, those return
    /// the plan.
    pub yes: bool,
    /// Uninstall also removes the data. Without it, the data and the backups
    /// stay.
    pub purge: bool,
    /// How many log lines to read.
    pub lines: usize,
    /// How an update decides the release came up.
    pub health: update::HealthCheck,
    /// The three binaries the next native release installs. Compose ignores
    /// them: its release is the signed manifest.
    pub next_pins: Vec<BinaryPin>,
}

/// Compose or native. The same word runs on either.
pub trait Runtime {
    /// Run one action from [`RUNTIME_ACTIONS`].
    fn perform(&self, action: &str, env: &Env) -> Result<serde_json::Value, Error>;
}

/// The Docker path that spec 147 already ships, reached through [`Runtime`].
pub struct Compose<'a> {
    /// The daemon.
    pub docker: &'a dyn Docker,
    /// The machine the stack is installed on.
    pub system: &'a dyn System,
    /// Ports, opened only with a yes.
    pub firewall: &'a dyn Firewall,
}

impl Runtime for Compose<'_> {
    fn perform(&self, action: &str, env: &Env) -> Result<serde_json::Value, Error> {
        match action {
            "check" => stamped(&check::run(
                self.system,
                self.docker,
                &CheckRequest::new(env.install_dir.clone()).with_domain(env.domain.clone()),
            )),
            "install" => stamped(&self.install(env)?),
            "status" => stamped(&crate::status::run(
                self.docker,
                self.system,
                &env.install_dir,
            )),
            "logs" => stamped(&self.logs(env)?),
            "backup" => stamped(&self.backup(env)?),
            "restore" => self.restore(env),
            "update" => self.update(env),
            "rollback" => self.rollback(env),
            "uninstall" => stamped(&self.uninstall(env)?),
            other => Err(Error::UnknownAction(other.to_string())),
        }
    }
}

impl Compose<'_> {
    fn install(&self, env: &Env) -> Result<install::Installed, Error> {
        let manifest = install::read_manifest(
            &env.manifest,
            &env.release_keys,
            env.unsigned_manifest,
            self.system,
        )?;
        let plan = InstallPlan::new(
            Answers {
                domain: env.domain.clone(),
                email: env.email.clone(),
                install_dir: env.install_dir.clone(),
                backup_dir: env.backup_dir.clone(),
                language: Language::En,
            },
            manifest,
        )?;
        install::install(&plan, self.docker, self.system, self.firewall, env.yes)
    }

    fn logs(&self, env: &Env) -> Result<Logs, Error> {
        let text = self
            .docker
            .logs(&env.install_dir, &env.service, env.lines)
            .map_err(Error::Docker)?;
        Ok(Logs {
            service: env.service.clone(),
            logs: text,
        })
    }

    fn backup(&self, env: &Env) -> Result<backup::Backup, Error> {
        let request = BackupRequest::new(env.install_dir.clone(), env.backup_dir.clone());
        let plan = backup::BackupPlan::new(&request, self.system)?;
        backup::backup(&plan, self.docker)
    }

    fn restore(&self, env: &Env) -> Result<serde_json::Value, Error> {
        let request = BackupRequest::new(env.install_dir.clone(), env.backup_dir.clone());
        let id = env
            .backup_id
            .as_deref()
            .ok_or_else(|| Error::Usage("the backup's name is needed".into()))?;
        let plan = backup::RestorePlan::new(&request, id, self.system)?;
        if !env.yes {
            return stamped(&plan);
        }
        stamped(&backup::restore(&plan, self.docker, self.system)?)
    }

    fn update(&self, env: &Env) -> Result<serde_json::Value, Error> {
        // `UpdateRequest::new` fills the key this binary carries, which a
        // development build leaves empty. The caller names the key that
        // signed the file.
        let mut request = UpdateRequest::new(
            env.install_dir.clone(),
            env.backup_dir.clone(),
            ReleaseSource::File(env.update_manifest.clone()),
        );
        request.keys = env.release_keys.clone();
        let plan = update::UpdatePlan::new(&request, self.system)?;
        stamped(&update::update(
            &plan,
            self.docker,
            self.system,
            env.health,
        )?)
    }

    fn rollback(&self, env: &Env) -> Result<serde_json::Value, Error> {
        if !env.yes {
            return stamped(&update::plan_rollback(
                &env.install_dir,
                env.backup_id.as_deref(),
            )?);
        }
        let request = RollbackRequest {
            install_dir: env.install_dir.clone(),
            backup_dir: env.backup_dir.clone(),
            id: env.backup_id.clone(),
        };
        stamped(&update::rollback(
            &request,
            self.docker,
            self.system,
            env.health,
        )?)
    }

    fn uninstall(&self, env: &Env) -> Result<Removed, Error> {
        // Stop, and leave the volumes. The data is the volume, and uninstall
        // keeps it unless asked to purge. The trait has no volume-delete.
        self.docker
            .compose_stop(&env.install_dir)
            .map_err(Error::Docker)?;
        if env.purge {
            if env.install_dir.exists() {
                std::fs::remove_dir_all(&env.install_dir).map_err(|source| Error::Io {
                    path: env.install_dir.clone(),
                    source,
                })?;
            }
        } else {
            for name in ["compose.yml", "Caddyfile"] {
                let path = env.install_dir.join(name);
                if path.exists() {
                    std::fs::remove_file(&path).map_err(|source| Error::Io {
                        path: path.clone(),
                        source,
                    })?;
                }
            }
        }
        Ok(Removed {
            removed: vec!["compose.yml".into(), "Caddyfile".into()],
            secrets_kept: !env.purge,
            data_kept: !env.purge,
        })
    }
}

/// What `logs` returns on Compose. Native returns the same two fields.
#[derive(Debug, Serialize)]
struct Logs {
    service: String,
    logs: String,
}

/// What uninstall removed, and what it left.
#[derive(Debug, Serialize)]
struct Removed {
    removed: Vec<String>,
    secrets_kept: bool,
    data_kept: bool,
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::fake::{FakeDocker, FakeSystem};
    use crate::firewall::NoFirewall;
    use crate::manifest::{Images, PinnedImage, ReleaseManifest};
    use crate::native::{self, FakeHost, MapFetch, Native};
    use crate::transport::VERSION;
    use crate::update::sign_beside;

    struct Desk {
        root: PathBuf,
        compose_dir: PathBuf,
        compose_backups: PathBuf,
        native_backups: PathBuf,
        manifest: PathBuf,
        update_manifest: PathBuf,
        keys: ReleaseKeys,
        places: native::Places,
        pins: Vec<BinaryPin>,
        next_pins: Vec<BinaryPin>,
        fetch: MapFetch,
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn digest(mark: char) -> String {
        format!("sha256:{}", mark.to_string().repeat(64))
    }

    fn manifest(version: &str, marks: [char; 3]) -> ReleaseManifest {
        let image = |name: &str, mark: char| PinnedImage {
            image: name.to_string(),
            digest: digest(mark),
        };
        ReleaseManifest {
            database_version: Some(crate::manifest::BEFORE_4.into()),
            version: version.to_string(),
            images: Images {
                database: image("surrealdb/surrealdb", marks[0]),
                server: image("ghcr.io/example/xlarge-server", marks[1]),
                caddy: image("caddy", marks[2]),
            },
        }
    }

    fn pin(role: &str, file_name: &str, version: &str, bytes: &[u8]) -> BinaryPin {
        BinaryPin {
            role: role.to_string(),
            file_name: file_name.to_string(),
            version: version.to_string(),
            sha256: native::content_sha256(bytes),
        }
    }

    fn desk() -> Desk {
        let root = std::env::temp_dir().join(format!(
            "harbor-runtime-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("root");
        let old = manifest("0.1.0", ['a', 'b', 'c']);
        let new = manifest("0.2.0", ['d', 'e', 'f']);
        let manifest_path = root.join("0.1.0.json");
        let update_path = root.join("0.2.0.json");
        let old_text = serde_json::to_string_pretty(&old).expect("json") + "\n";
        std::fs::write(&manifest_path, &old_text).expect("manifest");
        sign_beside(&manifest_path, old_text.as_bytes());
        let text = serde_json::to_string_pretty(&new).expect("json") + "\n";
        std::fs::write(&update_path, &text).expect("update manifest");
        let keys = sign_beside(&update_path, text.as_bytes());

        let surreal = b"surreal-bytes";
        let server = b"server-1";
        let caddy = b"caddy-bytes";
        let next_server = b"server-2";
        let pins = vec![
            pin("database", "surreal", native::SURREAL_VERSION, surreal),
            pin("server", "xlarge-server", "0.1.0", server),
            pin("caddy", "caddy", "fixture", caddy),
        ];
        let next_pins = vec![
            pins[0].clone(),
            pin("server", "xlarge-server", "0.2.0", next_server),
            pins[2].clone(),
        ];
        let mut fetch = MapFetch::new();
        fetch.insert(pins[0].artifact(), surreal.to_vec());
        fetch.insert(pins[1].artifact(), server.to_vec());
        fetch.insert(pins[2].artifact(), caddy.to_vec());
        fetch.insert(next_pins[1].artifact(), next_server.to_vec());
        Desk {
            compose_dir: root.join("compose"),
            compose_backups: root.join("compose-backups"),
            native_backups: root.join("native-backups"),
            places: native::Places::under(&root),
            manifest: manifest_path,
            update_manifest: update_path,
            keys,
            pins,
            next_pins,
            fetch,
            root,
        }
    }

    fn env_for(desk: &Desk, install_dir: PathBuf, backup_dir: PathBuf) -> Env {
        Env {
            install_dir,
            backup_dir,
            domain: "xl.example.com".into(),
            email: "admin@example.com".into(),
            manifest: desk.manifest.clone(),
            update_manifest: desk.update_manifest.clone(),
            release_keys: desk.keys.clone(),
            unsigned_manifest: false,
            service: "server".into(),
            backup_id: None,
            yes: true,
            purge: false,
            lines: 50,
            health: update::HealthCheck::at_once(),
            next_pins: desk.next_pins.clone(),
        }
    }

    /// A backup id is the clock's second. The next backup-creating action needs
    /// a later second, or it refuses to overwrite the one just taken.
    fn later(clock: &mut SystemTime) {
        *clock += Duration::from_secs(60);
    }

    fn note(action: &str, value: &serde_json::Value, env: &mut Env) {
        assert!(value.is_object(), "{action} returned {value}");
        assert_eq!(value["harbor"], VERSION, "{action}");
        if action == "backup" {
            env.backup_id = Some(
                value["id"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{action} named no id: {value}"))
                    .to_string(),
            );
        }
        if action == "update" {
            env.backup_id = Some(
                value["backup"]
                    .as_str()
                    .unwrap_or_else(|| panic!("{action} named no backup: {value}"))
                    .to_string(),
            );
        }
    }

    /// Install checks the manifest's signature on either runtime before a
    /// file is written; only `unsigned_manifest` skips it.
    #[test]
    fn install_refuses_a_forged_manifest_on_compose_and_on_native() {
        let world = desk();
        let forged = std::fs::read_to_string(&world.manifest)
            .expect("manifest")
            .replace("0.1.0", "0.1.1");
        std::fs::write(&world.manifest, forged).expect("forged");
        let docker = FakeDocker::default();
        let system = FakeSystem::default();
        let mut env = env_for(
            &world,
            world.compose_dir.clone(),
            world.compose_backups.clone(),
        );
        let compose = Compose {
            docker: &docker,
            system: &system,
            firewall: &NoFirewall,
        };
        let refused = compose.perform("install", &env).expect_err("forged");
        assert!(matches!(refused, Error::Signature(_)), "{refused}");
        assert!(!world.compose_dir.exists(), "nothing is written");

        let host = FakeHost::default();
        let native_env = env_for(
            &world,
            world.places.install.clone(),
            world.native_backups.clone(),
        );
        let refused = Native {
            host: &host,
            fetch: &world.fetch,
            system: &system,
            firewall: &NoFirewall,
            pins: &world.pins,
            places: world.places.clone(),
        }
        .perform("install", &native_env)
        .expect_err("forged");
        assert!(matches!(refused, Error::Signature(_)), "{refused}");
        assert!(!world.places.install.exists(), "nothing is written");

        env.unsigned_manifest = true;
        compose
            .perform("install", &env)
            .expect("the named flag installs it unchecked");
    }

    #[test]
    fn every_runtime_action_runs_on_compose_and_on_native() {
        assert_eq!(
            RUNTIME_ACTIONS,
            [
                "check",
                "install",
                "status",
                "logs",
                "backup",
                "restore",
                "update",
                "rollback",
                "uninstall",
            ]
        );
        let world = desk();

        let docker = FakeDocker::default();
        let mut system = FakeSystem::default();
        let mut env = env_for(
            &world,
            world.compose_dir.clone(),
            world.compose_backups.clone(),
        );
        for action in RUNTIME_ACTIONS {
            if matches!(*action, "restore" | "update" | "rollback") {
                later(&mut system.clock);
            }
            let value = Compose {
                docker: &docker,
                system: &system,
                firewall: &NoFirewall,
            }
            .perform(action, &env)
            .unwrap_or_else(|error| panic!("compose {action} failed: {error}"));
            note(action, &value, &mut env);
        }
        assert!(
            !world.compose_dir.join("compose.yml").exists(),
            "uninstall removes the project"
        );
        assert!(
            !world.compose_dir.join("Caddyfile").exists(),
            "uninstall removes Caddy"
        );
        assert!(
            world
                .compose_dir
                .join("secrets")
                .join("admin_password")
                .is_file(),
            "the admin password stays unless purged"
        );
        assert!(docker.stops.get() >= 1, "uninstall stops the stack");
        let unknown = Compose {
            docker: &docker,
            system: &system,
            firewall: &NoFirewall,
        }
        .perform("retire", &env)
        .expect_err("unknown");
        assert!(matches!(unknown, Error::UnknownAction(_)), "{unknown}");

        let host = FakeHost::default();
        let mut native_system = FakeSystem::default();
        let mut native_env = env_for(
            &world,
            world.places.install.clone(),
            world.native_backups.clone(),
        );
        for action in RUNTIME_ACTIONS {
            if matches!(*action, "restore" | "update" | "rollback") {
                later(&mut native_system.clock);
            }
            let value = Native {
                host: &host,
                fetch: &world.fetch,
                system: &native_system,
                firewall: &NoFirewall,
                pins: &world.pins,
                places: world.places.clone(),
            }
            .perform(action, &native_env)
            .unwrap_or_else(|error| panic!("native {action} failed: {error}"));
            note(action, &value, &mut native_env);
        }
        assert!(
            !world.places.units.join("xlarge-database.service").exists(),
            "uninstall removes the units"
        );
        assert!(
            world.places.data.join("files").is_dir(),
            "uninstall keeps the data"
        );
        assert!(
            host.commands()
                .iter()
                .any(|(program, _)| program == "useradd"),
            "install creates the xlarge user"
        );
        let unknown = Native {
            host: &host,
            fetch: &world.fetch,
            system: &native_system,
            firewall: &NoFirewall,
            pins: &world.pins,
            places: world.places.clone(),
        }
        .perform("retire", &native_env)
        .expect_err("unknown");
        assert!(matches!(unknown, Error::UnknownAction(_)), "{unknown}");
        let _ = Path::new(&world.root);
    }
}
