//! The install plan, the files it writes, and the one word that opens a port.
//!
//! The wizard's five answers become an `InstallPlan`; `install` writes the
//! compose project, the Caddyfile, the release manifest and the secrets under
//! the install folder, brings the stack up through the `Docker` trait, and
//! shows the firewall rules. Only `--yes` applies them (spec 147, task 3).

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::docker::Docker;
use crate::firewall::{self, Firewall, FirewallOutcome};
use crate::manifest::ReleaseManifest;
use crate::plan::Answers;
use crate::private::{self, Holds};
use crate::signature::ReleaseKeys;
use crate::system::System;
use crate::update;

/// The five answers and the release they install.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstallPlan {
    /// What the person said.
    pub answers: Answers,
    /// What they install.
    pub manifest: ReleaseManifest,
}

impl InstallPlan {
    /// Make a plan from answers and a release, refusing answers that cannot
    /// be used.
    pub fn new(answers: Answers, manifest: ReleaseManifest) -> Result<Self, Error> {
        manifest.validate()?;
        manifest.require_database_version()?;
        let errors = answers.validate();
        if !errors.is_empty() {
            let said = errors
                .iter()
                .map(|error| error.code.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Error::Plan(said));
        }
        Ok(Self {
            answers: answers.trimmed(),
            manifest,
        })
    }
}

/// What an install left behind.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Installed {
    /// Every file written, in the order it was written.
    pub files: Vec<PathBuf>,
    /// The admin account's first password. Shown once and never again.
    pub admin_password: String,
    /// What the firewall was asked to do, and whether it did it.
    pub firewall: FirewallOutcome,
}

/// The flag that installs a release manifest without checking its signature:
/// for a manifest a person built themselves. Over MCP it is the
/// `unsigned_manifest` argument.
pub const UNSIGNED_MANIFEST_FLAG: &str = "--unsigned-manifest";

/// Read the release an install writes. Its two detached signatures
/// (`<manifest>.sig` and `<manifest>.mldsa`, beside the file) are checked
/// against `keys` by the same code and the same keys an update uses
/// ([`update::read_signed`]); a missing or forged signature on either side,
/// or a build that carries no key, refuses it before anything is written. `unsigned` is the person's explicit
/// [`UNSIGNED_MANIFEST_FLAG`]: no signature is read, and the face shows
/// [`unsigned_notice`].
pub fn read_manifest(
    path: &Path,
    keys: &ReleaseKeys,
    unsigned: bool,
    system: &dyn System,
) -> Result<ReleaseManifest, Error> {
    if unsigned {
        return ReleaseManifest::from_file(path);
    }
    let source = update::ReleaseSource::File(path.to_path_buf());
    match update::read_signed(&source, keys, system) {
        Ok((manifest, _)) => Ok(manifest),
        Err(Error::Signature(why)) => Err(Error::Signature(format!(
            "{why}; {} was not installed and nothing was written. A manifest you built yourself installs with {UNSIGNED_MANIFEST_FLAG}, which skips this check",
            path.display()
        ))),
        Err(other) => Err(other),
    }
}

/// What `--unsigned-manifest` skips, in the words a face prints.
pub fn unsigned_notice(path: &Path) -> String {
    format!(
        "{UNSIGNED_MANIFEST_FLAG}: the signature of {} was not checked, so nothing proves who wrote this release; install it only if you built it yourself",
        path.display()
    )
}

/// Write the stack, bring it up, and offer the firewall rules.
pub fn install(
    plan: &InstallPlan,
    docker: &dyn Docker,
    system: &dyn System,
    firewall: &dyn Firewall,
    yes: bool,
) -> Result<Installed, Error> {
    let dir = &plan.answers.install_dir;
    let secrets = dir.join("secrets");
    std::fs::create_dir_all(dir).map_err(|source| Error::Io {
        path: dir.clone(),
        source,
    })?;
    private::take(&secrets, Holds::Secrets)?;
    private::take(&plan.answers.backup_dir, Holds::Backups)?;

    let mut files = Vec::new();
    let db_password = secret(&secrets.join("db_password"), 24, system)?;
    let namespace_password = secret(&secrets.join("namespace_password"), 24, system)?;
    let admin_password = secret(&secrets.join("admin_password"), 16, system)?;
    files.push(secrets.join("db_password"));
    files.push(secrets.join("namespace_password"));
    files.push(secrets.join("admin_password"));

    // The server signs in as this namespace user, not as root. The file is
    // imported by the database at start, so the root password is used only to
    // bring the namespace up and never reaches the server container.
    let namespace = format!(
        "USE NS yerly;\nDEFINE USER OVERWRITE xlarge ON NAMESPACE PASSWORD '{namespace_password}' ROLES OWNER;\n"
    );
    write(&secrets.join("namespace.surql"), &namespace, true)?;
    files.push(secrets.join("namespace.surql"));

    let database_env = format!("SURREAL_USER=root\nSURREAL_PASS={db_password}\n");
    write(&secrets.join("database.env"), &database_env, true)?;
    files.push(secrets.join("database.env"));

    let manifest = serde_json::to_string_pretty(&plan.manifest)? + "\n";
    write(&dir.join("release.json"), &manifest, false)?;
    files.push(dir.join("release.json"));

    write(&dir.join("Caddyfile"), &caddyfile(plan), false)?;
    let compose = compose_yaml(plan);
    #[cfg(target_os = "linux")]
    let compose = grant_container_reads(dir, compose)?;
    write(&dir.join("compose.yml"), &compose, false)?;
    files.push(dir.join("compose.yml"));

    files.push(dir.join("Caddyfile"));

    docker.admin_only(dir).map_err(Error::Docker)?;
    docker
        .compose_exec(
            dir,
            "server",
            &[
                "xlarge-server".to_string(),
                "admin".to_string(),
                "tenant".to_string(),
                "create".to_string(),
                "--tenant".to_string(),
                crate::backup::TENANT.to_string(),
                "--owner".to_string(),
                plan.answers.email.clone(),
                "--owner-password-file".to_string(),
                "/run/secrets/admin_password".to_string(),
            ],
        )
        .map_err(Error::Docker)?;

    docker.compose_up(dir).map_err(Error::Docker)?;
    let firewall = firewall::plan(firewall, yes)?;
    Ok(Installed {
        files,
        admin_password,
        firewall,
    })
}

/// Local Compose secrets are bind mounts. The image users differ from
/// the installer. Grant each service the file groups of its own mounts,
/// keeping the parent 0700 and the database root credentials 0600.
#[cfg(target_os = "linux")]
pub(crate) fn grant_container_reads(dir: &Path, mut compose: String) -> Result<String, Error> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    private_folder(&dir.join("secrets"))?;
    for (service, names) in [
        ("database", &["secrets/namespace.surql"][..]),
        (
            "server",
            &["secrets/namespace_password", "secrets/admin_password"][..],
        ),
        ("caddy", &["Caddyfile"][..]),
    ] {
        let mut groups = std::collections::BTreeSet::new();
        for name in names {
            let path = dir.join(name);
            let io = |source| Error::Io {
                path: path.clone(),
                source,
            };
            let file = std::fs::File::open(&path).map_err(io)?;
            groups.insert(format!("\"{}\"", file.metadata().map_err(io)?.gid()));
            file.set_permissions(std::fs::Permissions::from_mode(0o640))
                .map_err(io)?;
        }
        let groups = groups.into_iter().collect::<Vec<_>>().join(", ");
        let header = format!("\n  {service}:\n");
        let grant = format!("{header}    group_add: [{groups}]\n");
        if !compose.contains(&grant) {
            let Some((_, section)) = compose.split_once(&header) else {
                return Err(Error::Plan(format!(
                    "check the {service} mounts in compose.yml"
                )));
            };
            if section
                .split("\n\n")
                .next()
                .unwrap_or_default()
                .contains("group_add:")
            {
                return Err(Error::Plan(format!(
                    "check {service} group_add in compose.yml against the file groups {groups}"
                )));
            }
            compose = compose.replacen(&header, &grant, 1);
        }
    }
    Ok(compose)
}

/// Make a folder private, including one an earlier install left readable.
/// On Windows a folder that belongs to another account is refused. A folder
/// whose content will be believed is taken with [`private::take`].
pub(crate) fn private_folder(path: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    crate::private::windows::folder(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path).map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(
            |source| Error::Io {
                path: path.to_path_buf(),
                source,
            },
        )?;
    }
    Ok(())
}

/// Make a file private, including one an earlier install left readable.
pub(crate) fn private_file(path: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(
            |source| Error::Io {
                path: path.to_path_buf(),
                source,
            },
        )?;
    }
    #[cfg(windows)]
    crate::private::windows::file(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(())
}

/// A secret that is read back when it is already there: an install run twice
/// must not change the database password the volume was made with.
pub(crate) fn secret(path: &Path, bytes: usize, system: &dyn System) -> Result<String, Error> {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let existing = existing.trim();
        if !existing.is_empty() {
            return Ok(existing.to_string());
        }
    }
    let value = hex::encode(system.random_bytes(bytes));
    write(path, &format!("{value}\n"), true)?;
    Ok(value)
}

/// A file for a secret or an export, made by this call and private from its
/// first byte. One that is there under that name is taken away, not opened and
/// emptied: a file that is there keeps its owner and its permissions, and a
/// link leads to another place.
pub(crate) fn new_private_file(path: &Path) -> Result<std::fs::File, Error> {
    take_away(path)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    private_file(path)?;
    Ok(file)
}

/// Write a secret, or a part of a backup, into a file of its own.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    new_private_file(path)?
        .write_all(bytes)
        .map_err(|source| Error::Io {
            path: path.to_path_buf(),
            source,
        })
}

/// Flush a file to its drive, as far as the drive can be asked.
pub(crate) fn flush(file: &std::fs::File) -> std::io::Result<()> {
    match file.sync_all() {
        #[cfg(target_os = "macos")]
        Err(refused) if refused.raw_os_error().is_some_and(is_no_full_flush) => plain_flush(file),
        flushed => flushed,
    }
}

/// macOS is asked to empty the drive's own cache too (`F_FULLFSYNC`), which a
/// network share may not know: ENODEV, ENOTTY, ENOTSUP or EOPNOTSUPP.
#[cfg(target_os = "macos")]
fn is_no_full_flush(errno: i32) -> bool {
    matches!(errno, 19 | 25 | 45 | 102)
}

// unsafe_code: the standard library offers the full flush alone on macOS.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn plain_flush(file: &std::fs::File) -> std::io::Result<()> {
    unsafe extern "C" {
        fn fsync(file: std::os::fd::RawFd) -> i32;
    }
    // SAFETY: the descriptor belongs to `file`, which is open for the call.
    if unsafe { fsync(std::os::fd::AsRawFd::as_raw_fd(file)) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Write a private file in one step: under a name beside it, flushed, then
/// renamed. Whoever is stopped half way leaves the file that was there.
pub(crate) fn replace_private(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    let beside = path.with_file_name(name);
    let mut file = new_private_file(&beside)?;
    let written = file.write_all(bytes).and_then(|()| flush(&file));
    drop(file);
    written
        .and_then(|()| std::fs::rename(&beside, path))
        .map_err(|source| {
            std::fs::remove_file(&beside).ok();
            Error::Io {
                path: path.to_path_buf(),
                source,
            }
        })
}

/// Take away what is under a name this tool is about to write. A folder is
/// not taken away, and nothing there is nothing to do.
pub(crate) fn take_away(path: &Path) -> Result<(), Error> {
    private::entry(path)?;
    match std::fs::remove_file(path) {
        Err(source) if source.kind() != std::io::ErrorKind::NotFound => Err(Error::Io {
            path: path.to_path_buf(),
            source,
        }),
        _ => Ok(()),
    }
}

pub(crate) fn write(path: &Path, text: &str, secret: bool) -> Result<(), Error> {
    if secret {
        return write_private(path, text.as_bytes());
    }
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    let mut file = options.open(path).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    file.write_all(text.as_bytes()).map_err(|source| Error::Io {
        path: path.to_path_buf(),
        source,
    })
}

/// The compose project install writes.
pub fn compose_yaml(plan: &InstallPlan) -> String {
    let images = &plan.manifest.images;
    let domain = &plan.answers.domain;
    format!(
        r#"# Written by xlarge for Yerly XL {version}. `docker compose up -d` in
# this folder starts the database, the server and Caddy; the secrets are in
# the private secrets/ folder beside this file.

name: yerly-xl

services:
  database:
    image: {database}
    entrypoint:
      - /surreal
      - start
      - --bind
      - 0.0.0.0:8000
      - --import-file
      - /run/secrets/namespace.surql
      - {store}
    env_file:
      - ./secrets/database.env
    environment:
      SURREAL_SURREALKV_BLOCK_CACHE_CAPACITY: "134217728"
      SURREAL_SURREALKV_MAX_MEMTABLE_SIZE: "134217728"
    secrets:
      - source: namespace_surql
        target: namespace.surql
    volumes:
      - database:/home
    healthcheck:
      test: ["CMD", "/surreal", "is-ready", "--endpoint", "http://localhost:8000"]
      interval: 10s
      timeout: 5s
      retries: 12
    restart: unless-stopped
    # Time to close before the SIGKILL that can lose a commit in surrealkv
    # 0.21 (its issue 428; the company's SurrealDB rule 16).
    stop_grace_period: 60s
    mem_limit: 1g
    cpu_shares: 1024
    pids_limit: 512
    security_opt: ["no-new-privileges:true"]
    cap_drop: [ALL]
    networks: [inside]

  server:
    image: {server}
    depends_on:
      database:
        condition: service_healthy
    environment:
      XLARGE_LISTEN: 0.0.0.0
      XLARGE_DB: ws://database:8000
      XLARGE_NS: yerly
      XLARGE_DB_USER: xlarge
      XLARGE_DB_PASS_FILE: /run/secrets/namespace_password
      XLARGE_DB_LEVEL: namespace
      XLARGE_FILES: /srv/xlarge/files
      XLARGE_TENANT: acme
      XLARGE_PUBLIC_URL: https://{domain}
      XLARGE_CLIENT_ADDRESS_HEADER: X-Forwarded-For
      XLARGE_TRUSTED_PROXY: caddy
      XLARGE_CLOUD_MODELS: closed
      RUST_LOG: info
    secrets: [namespace_password, admin_password]
    volumes:
      - files:/srv/xlarge/files
    healthcheck:
      test: ["CMD", "xlarge-server", "health"]
      interval: 30s
      timeout: 10s
      retries: 3
      start_period: 2m
    restart: unless-stopped
    # Time for the server's own stop, XLARGE_SHUTDOWN_SECONDS (20 when unset),
    # before Docker's SIGKILL: its default 10 seconds would cut it short (#32).
    stop_grace_period: 60s
    mem_limit: 1280m
    cpu_shares: 1024
    pids_limit: 512
    security_opt: ["no-new-privileges:true"]
    cap_drop: [ALL]
    networks: [inside]

  caddy:
    image: {caddy}
    depends_on:
      server:
        condition: service_started
    command: ["caddy", "run", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile"]
    ports:
      - "80:80"
      - "443:443"
    volumes:
      - ./Caddyfile:/etc/caddy/Caddyfile:ro
      - caddy_data:/data
      - caddy_config:/config
    healthcheck:
      test: ["CMD", "caddy", "validate", "--config", "/etc/caddy/Caddyfile", "--adapter", "caddyfile"]
      interval: 30s
      timeout: 10s
      retries: 3
    restart: unless-stopped
    mem_limit: 128m
    cpu_shares: 256
    pids_limit: 512
    security_opt: ["no-new-privileges:true"]
    cap_drop: [ALL]
    # Binding 80 and 443 is the one privilege Caddy needs, and the only one
    # it is given.
    cap_add: [NET_BIND_SERVICE]
    networks: [inside]

networks:
  inside: {{}}

secrets:
  namespace_password:
    file: ./secrets/namespace_password
  admin_password:
    file: ./secrets/admin_password
  namespace_surql:
    file: ./secrets/namespace.surql

volumes:
  database:
  files:
  caddy_data:
  caddy_config:
"#,
        version = plan.manifest.version,
        database = images.database.reference(),
        server = images.server.reference(),
        caddy = images.caddy.reference(),
        domain = domain,
        store = crate::manifest::compose_store(plan.manifest.database()),
    )
}

/// The Caddyfile install writes: one name, one certificate, one server.
pub fn caddyfile(plan: &InstallPlan) -> String {
    format!(
        r#"{{
    email {email}
}}

{domain} {{
    encode gzip zstd
    reverse_proxy server:3001
}}
"#,
        email = plan.answers.email,
        domain = plan.answers.domain,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DEFAULT_DOMAIN;
    use crate::fake::{FakeDocker, FakeSystem};
    use crate::firewall::{FirewallKind, Rule};
    use crate::manifest::{Images, PinnedImage};
    use crate::plan::Language;
    use std::cell::RefCell;

    /// A share that knows no full flush gets the plain one, and any other
    /// refusal is still told.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_is_flushed_as_far_as_its_drive_can_be_asked() {
        let (no_space, broken, denied) = (28, 5, 13);
        assert!(![no_space, broken, denied].into_iter().any(is_no_full_flush));
        let path = std::env::temp_dir().join(format!("harbor-flush-{}", std::process::id()));
        let file = std::fs::File::create(&path).expect("file");
        flush(&file).expect("the full flush");
        // This one refuses the full flush, and takes the plain one.
        let asked = std::fs::File::options().write(true).open("/dev/null");
        let asked = asked.expect("the null device");
        asked.sync_all().expect_err("the full flush alone");
        flush(&asked).expect("the plain flush");
        std::fs::remove_file(&path).ok();
    }

    fn manifest() -> ReleaseManifest {
        ReleaseManifest {
            database_version: Some(crate::manifest::BEFORE_4.into()),
            version: "0.1.0".into(),
            images: Images {
                database: PinnedImage {
                    image: "surrealdb/surrealdb".into(),
                    digest: format!("sha256:{}", "a".repeat(64)),
                },
                server: PinnedImage {
                    image: "ghcr.io/example/xlarge-server".into(),
                    digest: format!("sha256:{}", "b".repeat(64)),
                },
                caddy: PinnedImage {
                    image: "caddy".into(),
                    digest: format!("sha256:{}", "c".repeat(64)),
                },
            },
        }
    }

    fn answers(folder: &Path) -> Answers {
        Answers {
            domain: "xl.example.com".into(),
            email: "admin@example.com".into(),
            install_dir: folder.join("install"),
            backup_dir: folder.join("backups"),
            language: Language::En,
        }
    }

    struct FakeFirewall {
        kind: FirewallKind,
        applied: RefCell<Vec<Rule>>,
    }

    impl FakeFirewall {
        fn new(kind: FirewallKind) -> Self {
            Self {
                kind,
                applied: RefCell::new(Vec::new()),
            }
        }
    }

    impl Firewall for FakeFirewall {
        fn detect(&self) -> FirewallKind {
            self.kind
        }

        fn apply(&self, _kind: FirewallKind, rule: &Rule) -> Result<(), String> {
            self.applied.borrow_mut().push(rule.clone());
            Ok(())
        }
    }

    fn temp_folder(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("harbor-install-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&folder).ok();
        std::fs::create_dir_all(&folder).expect("temp folder");
        folder
    }

    /// Install reads a release the way update does: a good signature is
    /// accepted, a forged or missing one and a build without a key are not,
    /// and only the named flag reads a manifest without a signature.
    #[test]
    fn an_install_reads_a_manifest_only_when_its_signature_is_accepted() {
        use crate::fake::{SIGNED_MANIFEST, release_keys, write_signed_manifest};
        let folder = temp_folder("signed");
        let path = folder.join("release.json");
        let signature = folder.join("release.json.sig");
        let system = FakeSystem::default();
        let keys = release_keys();

        write_signed_manifest(&path).expect("signed");
        let read =
            read_manifest(&path, &keys, false, &system).expect("both signatures are accepted");
        assert_eq!(read, manifest());

        std::fs::write(&path, SIGNED_MANIFEST.replace("0.1.0", "0.1.1")).expect("forged");
        let forged = read_manifest(&path, &keys, false, &system).expect_err("forged");
        assert!(matches!(forged, Error::Signature(_)), "{forged}");

        std::fs::write(&path, SIGNED_MANIFEST).expect("manifest");
        std::fs::remove_file(&signature).expect("no signature");
        let missing = read_manifest(&path, &keys, false, &system).expect_err("missing");
        assert!(matches!(missing, Error::Signature(_)), "{missing}");

        write_signed_manifest(&path).expect("signed");
        std::fs::remove_file(folder.join("release.json.mldsa")).expect("no ML-DSA signature");
        let missing = read_manifest(&path, &keys, false, &system).expect_err("missing");
        assert!(
            missing.to_string().contains("ML-DSA-87 (.mldsa)"),
            "{missing}"
        );

        write_signed_manifest(&path).expect("signed");
        let keyless =
            read_manifest(&path, &ReleaseKeys::default(), false, &system).expect_err("no key");
        assert!(matches!(keyless, Error::Signature(_)), "{keyless}");
        assert!(
            keyless.to_string().contains(UNSIGNED_MANIFEST_FLAG),
            "the refusal names the way out: {keyless}"
        );

        std::fs::remove_file(&signature).expect("no signature");
        let unsigned = read_manifest(&path, &ReleaseKeys::default(), true, &system)
            .expect("the flag reads it");
        assert_eq!(unsigned, manifest());
        assert!(unsigned_notice(&path).contains("was not checked"));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn a_good_plan_is_made_from_the_defaults() {
        let plan = InstallPlan::new(Answers::default(), manifest()).expect("valid");
        assert_eq!(plan.answers.domain, DEFAULT_DOMAIN);
        assert!(plan.answers.install_dir.is_absolute());
    }

    #[test]
    fn install_writes_the_files_and_brings_the_stack_up() {
        let folder = temp_folder("files");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let docker = FakeDocker::default();
        let firewall = FakeFirewall::new(FirewallKind::Ufw);
        let installed =
            install(&plan, &docker, &FakeSystem::default(), &firewall, false).expect("install");

        assert!(docker.up.get());
        assert_eq!(installed.files.len(), 8);
        for file in &installed.files {
            assert!(file.exists(), "{} was written", file.display());
        }
        assert!(plan.answers.backup_dir.exists());
        assert_eq!(installed.firewall.rules().len(), 2);
        assert!(firewall.applied.borrow().is_empty(), "no --yes, no rule");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn new_compose_releases_must_declare_the_database_version() {
        let folder = temp_folder("unknown-db");
        let mut release = manifest();
        release.database_version = None;
        assert!(InstallPlan::new(answers(&folder), release).is_err());
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn fresh_compose_can_start_before_the_owner_exists() {
        let folder = temp_folder("first-start");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let compose = compose_yaml(&plan);
        assert!(compose.contains("database:\n        condition: service_healthy"));
        assert!(compose.contains("server:\n        condition: service_started"));
        std::fs::remove_dir_all(folder).ok();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fresh_compose_grants_secret_access_to_the_container_groups() {
        use std::os::unix::fs::MetadataExt;
        let folder = temp_folder("secret-access");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let firewall = FakeFirewall::new(FirewallKind::None);
        install(
            &plan,
            &FakeDocker::default(),
            &FakeSystem::default(),
            &firewall,
            false,
        )
        .expect("install");
        let dir = &plan.answers.install_dir;
        let compose = std::fs::read_to_string(dir.join("compose.yml")).expect("compose");
        for (service, name) in [
            ("database", "secrets/namespace.surql"),
            ("server", "secrets/namespace_password"),
            ("server", "secrets/admin_password"),
            ("caddy", "Caddyfile"),
        ] {
            let file = dir.join(name).metadata().expect("secret");
            assert_eq!(file.mode() & 0o777, 0o640, "{name}");
            let section = compose
                .split_once(&format!("\n  {service}:\n"))
                .unwrap()
                .1
                .split("\n\n")
                .next()
                .unwrap();
            assert!(
                section.contains(&format!("group_add: [\"{}\"]", file.gid())),
                "{section}"
            );
        }
        std::fs::remove_dir_all(folder).ok();
    }

    #[test]
    fn install_creates_the_workspace_owner_with_the_printed_password() {
        let folder = temp_folder("first-owner");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let docker = FakeDocker::default();
        let firewall = FakeFirewall::new(FirewallKind::None);
        let installed =
            install(&plan, &docker, &FakeSystem::default(), &firewall, false).expect("install");

        let execs = docker.execs.borrow();
        assert_eq!(execs.len(), 1, "the first workspace was not created");
        assert_eq!(execs[0].service, "server");
        let command = &execs[0].command;
        for expected in [
            "xlarge-server",
            "admin",
            "tenant",
            "create",
            "--tenant",
            "acme",
            "--owner",
            "admin@example.com",
            "--owner-password-file",
            "/run/secrets/admin_password",
        ] {
            assert!(command.iter().any(|word| word == expected), "{command:?}");
        }
        assert!(!command.contains(&installed.admin_password));
        let compose = compose_yaml(&plan);
        assert!(compose.contains("  admin_password:\n    file: ./secrets/admin_password"));
        assert!(compose.contains("secrets: [namespace_password, admin_password]"));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_backup_folder_is_made_private_during_install() {
        use std::os::unix::fs::PermissionsExt;

        let folder = temp_folder("private-backups");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        std::fs::create_dir_all(&plan.answers.backup_dir).expect("backup folder");
        std::fs::set_permissions(
            &plan.answers.backup_dir,
            std::fs::Permissions::from_mode(0o777),
        )
        .expect("world-readable backup folder");
        let docker = FakeDocker::default();
        let firewall = FakeFirewall::new(FirewallKind::None);
        install(&plan, &docker, &FakeSystem::default(), &firewall, false).expect("install");

        let mode = std::fs::metadata(&plan.answers.backup_dir)
            .expect("backup metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_harbor_stack_trusts_only_the_caddy_proxy_for_caller_addresses() {
        let folder = temp_folder("proxy");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let compose = compose_yaml(&plan);
        assert!(
            compose.contains("XLARGE_CLIENT_ADDRESS_HEADER: X-Forwarded-For"),
            "{compose}"
        );
        assert!(compose.contains("XLARGE_TRUSTED_PROXY: caddy"), "{compose}");
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn the_written_compose_matches_its_golden_file() {
        let folder = temp_folder("compose");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        assert_eq!(compose_yaml(&plan), include_str!("golden/compose.yml"));
        assert_eq!(caddyfile(&plan), include_str!("golden/Caddyfile"));
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn only_mounted_secrets_allow_group_reads_on_linux() {
        let folder = temp_folder("secrets");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let docker = FakeDocker::default();
        let firewall = FakeFirewall::new(FirewallKind::None);
        let installed =
            install(&plan, &docker, &FakeSystem::default(), &firewall, false).expect("install");
        assert_eq!(installed.admin_password, "ab".repeat(16));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for name in [
                "db_password",
                "namespace_password",
                "namespace.surql",
                "admin_password",
                "database.env",
            ] {
                let path = plan.answers.install_dir.join("secrets").join(name);
                let mode = std::fs::metadata(&path)
                    .expect("metadata")
                    .permissions()
                    .mode();
                let expected = if cfg!(target_os = "linux")
                    && matches!(
                        name,
                        "namespace.surql" | "namespace_password" | "admin_password"
                    ) {
                    0o640
                } else {
                    0o600
                };
                assert_eq!(mode & 0o777, expected, "{} is private", path.display());
            }
            let compose = plan.answers.install_dir.join("compose.yml");
            let mode = std::fs::metadata(&compose)
                .expect("metadata")
                .permissions()
                .mode();
            // The non-secret file is created with 0644, subject to the
            // process umask. Measure that mode without changing the mask.
            use std::os::unix::fs::OpenOptionsExt;
            let ordinary = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o644)
                .open(folder.join("ordinary"))
                .expect("create a non-secret file");
            let expected = ordinary.metadata().expect("metadata").permissions().mode();
            assert_eq!(mode & 0o777, expected & 0o777);
        }
        std::fs::remove_dir_all(&folder).ok();
    }

    /// Unix creates a secret at mode 0600. Windows replaces the DACL so only
    /// the current user has an ACE. The names are split so this test is not
    /// the text it searches for.
    #[test]
    fn cfg_gap_a_secret_is_private_on_unix_and_restricted_on_windows() {
        let source = include_str!("install.rs");
        assert!(source.contains(concat!("std::os::unix::fs::", "OpenOptionsExt")));
        assert!(source.contains(concat!("private::windows::", "file(path)")));
        assert!(source.contains(concat!("private::windows::", "folder(path)")));
        assert!(source.contains(concat!("#[cfg(", "unix)]")));
        assert!(source.contains(concat!("#[cfg(", "windows)]")));
    }

    #[test]
    fn a_second_install_keeps_the_secrets_the_volume_was_made_with() {
        let folder = temp_folder("again");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let docker = FakeDocker::default();
        let firewall = FakeFirewall::new(FirewallKind::None);
        let first =
            install(&plan, &docker, &FakeSystem::default(), &firewall, false).expect("first");
        let second =
            install(&plan, &docker, &FakeSystem::default(), &firewall, false).expect("second");
        assert_eq!(first.admin_password, second.admin_password);
        let password =
            std::fs::read_to_string(plan.answers.install_dir.join("secrets").join("db_password"))
                .expect("db password");
        assert_eq!(password.trim(), "ab".repeat(24));
        std::fs::remove_dir_all(&folder).ok();
    }

    /// Another name of the old file, or whoever has it open, keeps the old text.
    #[test]
    fn a_secret_is_written_into_a_new_file_and_not_into_the_one_there() {
        let folder = temp_folder("new-secret");
        let kept = folder.join("kept");
        let secret_file = folder.join("database.env");
        std::fs::write(&kept, "kept").expect("a file");
        std::fs::hard_link(&kept, &secret_file).expect("a second name");
        write(&secret_file, "new", true).expect("written");
        assert_eq!(std::fs::read(&kept).expect("kept"), b"kept");
        assert_eq!(std::fs::read(&secret_file).expect("secret"), b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = secret_file.metadata().expect("secret").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            std::fs::remove_file(&secret_file).expect("removed");
            std::os::unix::fs::symlink(&kept, &secret_file).expect("a link");
            write(&secret_file, "newer", true).expect("in place of the link");
            assert_eq!(std::fs::read(&kept).expect("kept"), b"kept");
        }
        std::fs::remove_file(&secret_file).expect("removed");
        std::fs::create_dir(&secret_file).expect("a folder in the way");
        let _ = write(&secret_file, "new", true).expect_err("a folder is not taken away");
        assert!(secret_file.is_dir());
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn with_the_word_the_rules_are_applied() {
        let folder = temp_folder("yes");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let docker = FakeDocker::default();
        let firewall = FakeFirewall::new(FirewallKind::Ufw);
        let installed =
            install(&plan, &docker, &FakeSystem::default(), &firewall, true).expect("install");
        assert!(matches!(
            installed.firewall,
            FirewallOutcome::Applied { .. }
        ));
        assert_eq!(firewall.applied.borrow().len(), 2);
        std::fs::remove_dir_all(&folder).ok();
    }

    #[test]
    fn docker_refusing_stops_the_install_and_says_so() {
        struct RefusingDocker;
        impl Docker for RefusingDocker {
            fn admin_only(&self, dir: &Path) -> Result<(), String> {
                self.compose_up(dir)
            }
            fn version(&self) -> Result<crate::DockerVersion, String> {
                Ok(crate::DockerVersion::default())
            }
            fn containers(&self, _dir: &Path) -> Result<Vec<crate::ContainerHealth>, String> {
                Ok(Vec::new())
            }
            fn compose_up(&self, _dir: &Path) -> Result<(), String> {
                Err("permission denied".into())
            }
            fn compose_stop(&self, _dir: &Path) -> Result<(), String> {
                Err("permission denied".into())
            }
            fn logs(&self, _dir: &Path, _service: &str, _lines: usize) -> Result<String, String> {
                Ok(String::new())
            }
            fn compose_exec(
                &self,
                _dir: &Path,
                _service: &str,
                _command: &[String],
            ) -> Result<String, String> {
                Err("permission denied".into())
            }
            fn compose_copy_from(
                &self,
                _dir: &Path,
                _from: &str,
                _to: &Path,
            ) -> Result<(), String> {
                Err("permission denied".into())
            }
            fn compose_copy_to(&self, _dir: &Path, _from: &Path, _to: &str) -> Result<(), String> {
                Err("permission denied".into())
            }
            fn compose_pull(&self, _dir: &Path) -> Result<(), String> {
                Err("permission denied".into())
            }
        }
        let folder = temp_folder("refused");
        let plan = InstallPlan::new(answers(&folder), manifest()).expect("plan");
        let error = install(
            &plan,
            &RefusingDocker,
            &FakeSystem::default(),
            &FakeFirewall::new(FirewallKind::None),
            false,
        )
        .expect_err("refused");
        assert!(matches!(error, Error::Docker(_)));
        std::fs::remove_dir_all(&folder).ok();
    }
}
