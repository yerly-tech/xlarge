//! A machine and a Docker that answer what a test asks, and remember what was
//! asked of them (ADR 0044).

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::time::SystemTime;

use crate::backup::{DATA_DIR, EXPORT_IN_CONTAINER};
use crate::docker::{ContainerHealth, Docker, DockerVersion};
use crate::system::{DiskInfo, MemoryInfo, OsInfo, System};

/// A platform ledger independent of the tenant bytes in a takeout.
#[derive(Debug, Default)]
pub struct FakeLedger {
    pub rows: RefCell<Vec<serde_json::Value>>,
    pub discard: Cell<bool>,
}

impl FakeLedger {
    pub(crate) fn simulate_sql(&self, query: &str) -> Result<String, String> {
        use base64::Engine;
        if query.starts_with("SELECT") {
            return Ok(serde_json::json!([*self.rows.borrow()]).to_string());
        }
        let data = query
            .split_once("base64::decode('")
            .and_then(|(_, tail)| tail.split_once("'"))
            .map(|(data, _)| data)
            .ok_or("missing copies")?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| e.to_string())?;
        let copies: Vec<serde_json::Value> =
            serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if !self.discard.get() {
            let mut rows = self.rows.borrow_mut();
            for copy in copies {
                if !rows.contains(&copy) {
                    rows.push(copy);
                }
            }
        }
        Ok("[true]".into())
    }
}

/// A Debian 13 machine with room to spare, and a byte that is always the same
/// so a secret written by an install is a value a golden file can hold.
pub struct FakeSystem {
    /// What `/etc/os-release` would say.
    pub os: OsInfo,
    /// Processors.
    pub cpu: u32,
    /// Memory.
    pub memory: MemoryInfo,
    /// Room on the install folder's filesystem.
    pub disk: DiskInfo,
    /// The wall clock.
    pub clock: SystemTime,
    /// Ports something already listens on.
    pub busy_ports: Vec<u16>,
    /// The process on a port, when a test wants the port check to name it.
    pub listeners: Vec<(u16, String)>,
    /// What the name resolver answers.
    pub dns: Result<Vec<IpAddr>, String>,
    /// Every byte `random_bytes` returns.
    pub byte: u8,
    /// Whether systemd runs this machine's services.
    pub systemd: bool,
    /// What a program run on this machine succeeds with.
    pub program_answer: Result<String, String>,
    /// Every program run, in order, as it was asked.
    pub runs: RefCell<Vec<(String, Vec<String>)>>,
    /// The CPU percent the home screen draws. Zero until a test sets it.
    pub cpu_percent: u8,
    /// Bytes the data disk gains in a day. Zero means the trend is unknown.
    pub disk_per_day: u64,
}

impl Default for FakeSystem {
    fn default() -> Self {
        Self {
            os: OsInfo {
                id: "debian".into(),
                name: "Debian GNU/Linux".into(),
                version: "13".into(),
            },
            cpu: 4,
            memory: MemoryInfo {
                total_bytes: 8 * GIB,
                available_bytes: 6 * GIB,
            },
            disk: DiskInfo {
                total_bytes: 100 * GIB,
                available_bytes: 50 * GIB,
            },
            clock: at(2026),
            busy_ports: Vec::new(),
            listeners: Vec::new(),
            dns: Ok(vec![IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10))]),
            byte: 0xab,
            systemd: true,
            program_answer: Ok(String::new()),
            runs: RefCell::new(Vec::new()),
            cpu_percent: 0,
            disk_per_day: 0,
        }
    }
}

const GIB: u64 = 1024 * 1024 * 1024;

impl System for FakeSystem {
    fn os(&self) -> OsInfo {
        self.os.clone()
    }

    fn cpu_count(&self) -> u32 {
        self.cpu
    }

    fn memory(&self) -> MemoryInfo {
        self.memory
    }

    fn disk(&self, _path: &Path) -> DiskInfo {
        self.disk
    }

    fn clock(&self) -> SystemTime {
        self.clock
    }

    fn port_free(&self, port: u16) -> bool {
        !self.busy_ports.contains(&port)
    }

    fn listener(&self, port: u16) -> Option<String> {
        self.listeners
            .iter()
            .find(|(busy, _)| *busy == port)
            .map(|(_, process)| process.clone())
    }

    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>, String> {
        self.dns.clone()
    }

    fn random_bytes(&self, n: usize) -> Vec<u8> {
        vec![self.byte; n]
    }

    fn has_systemd(&self) -> bool {
        self.systemd
    }

    fn cpu_percent(&self) -> u8 {
        self.cpu_percent
    }

    fn disk_bytes_per_day(&self) -> u64 {
        self.disk_per_day
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        self.runs.borrow_mut().push((
            program.to_string(),
            args.iter().map(|arg| arg.to_string()).collect(),
        ));
        self.program_answer.clone()
    }
}

/// A clock at a fixed moment, for a test that must not depend on today.
pub fn at(year: i32) -> SystemTime {
    use chrono::TimeZone;
    chrono::Utc
        .with_ymd_and_hms(year, 6, 1, 12, 0, 0)
        .single()
        .expect("a real moment")
        .into()
}

/// A command run inside a service, as a test reads it back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exec {
    /// The service it ran in.
    pub service: String,
    /// The command, argument by argument.
    pub command: Vec<String>,
}

impl Exec {
    /// Whether this command ran `program` with these arguments at its front.
    pub fn starts_with(&self, program: &str, arguments: &[&str]) -> bool {
        let mut words = std::iter::once(program).chain(arguments.iter().copied());
        let mut command = self.command.iter().map(String::as_str);
        loop {
            match (words.next(), command.next()) {
                (None, _) => return true,
                (Some(_), None) => return false,
                (Some(word), Some(got)) if word == got => {}
                (Some(_), Some(_)) => return false,
            }
        }
    }
}

/// A Docker that starts nothing and remembers that it was asked.
pub struct FakeDocker {
    /// What `docker version` answers.
    pub version: Result<DockerVersion, String>,
    /// What `docker compose ps` answers.
    pub containers: Result<Vec<ContainerHealth>, String>,
    /// What a log read answers.
    pub logs: String,
    /// Whether the stack was brought up.
    pub up: Cell<bool>,
    /// Simulate a target acknowledging the ledger import but dropping it.
    pub lose_erasures: bool,
    pub ledger: FakeLedger,
    /// How many times the stack was brought up.
    pub ups: Cell<usize>,
    /// What `ps` answers after each of the first this-many ups: a release that
    /// comes up unhealthy, for the rollback test.
    pub unhealthy_ups: usize,
    /// The containers a bad release leaves behind.
    pub unhealthy: Vec<ContainerHealth>,
    /// What a command run inside a container answers.
    pub exec_answer: Result<String, String>,
    /// Every command run inside a container, in order.
    pub execs: RefCell<Vec<Exec>>,
    /// Every copy, `from` and `to` exactly as asked.
    pub copies: RefCell<Vec<(String, String)>>,
    /// How many pulls were asked for.
    pub pulls: Cell<usize>,
    /// How many times the stack was stopped.
    pub stops: Cell<usize>,
    /// Whether a copy or a pull refuses, for a test of an action that stops.
    pub refuse: Option<String>,
    /// The server's database and files, when a test cares what a rollback puts
    /// back. `None` keeps the placeholder copies the other tests read.
    pub workspace: RefCell<Option<WorkspaceBytes>>,
    /// The store the database opened at the last start, as compose.yml names
    /// it. `None` until a test says which store the stack runs on; then a
    /// start on another store sets `workspace`'s database aside under this
    /// name and opens the other one, empty the first time.
    pub store: RefCell<Option<String>>,
    /// The databases of the stores the stack is not running on, by name, and
    /// whether their workspace is deleted.
    pub stores: RefCell<BTreeMap<String, (Vec<u8>, bool)>>,
}

/// The bytes a fake server is holding: the export, and the data folder.
#[derive(Debug, Clone, Default)]
pub struct WorkspaceBytes {
    /// What `tenant export` writes.
    pub database: Vec<u8>,
    /// The data folder, by path under `/srv/xlarge/files`.
    pub files: BTreeMap<String, Vec<u8>>,
    /// The workspace was deleted: its key is kept, and only an import that says
    /// `--over-deleted` lands on it, as on the real server.
    pub deleted: bool,
    /// How many of the next imports stop half way.
    pub failing_imports: usize,
    /// Somebody who writes a row before every command, unless the server is in
    /// maintenance.
    pub busy: bool,
    /// How many of those rows the server took.
    pub written: usize,
    /// Files the container holds outside the data folder, such as an export.
    scratch: BTreeMap<String, Vec<u8>>,
}

impl WorkspaceBytes {
    /// A server holding this export and these files.
    pub fn new(database: Vec<u8>, files: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            database,
            files,
            ..Self::default()
        }
    }

    /// Whether the server refuses writes.
    pub fn maintenance(&self) -> bool {
        self.files.contains_key("maintenance")
    }
}

/// What a server answers a takeout it cannot replay. A whole one ends its last
/// line.
pub(crate) fn replayable(takeout: &[u8]) -> Result<(), String> {
    if takeout.ends_with(b"\n") {
        Ok(())
    } else {
        Err("tenant.export_not_whole".into())
    }
}

impl Default for FakeDocker {
    fn default() -> Self {
        Self {
            version: Ok(DockerVersion {
                docker: "28.0.1".into(),
                compose: "2.39.1".into(),
                engine: String::new(),
            }),
            containers: Ok(vec![
                ContainerHealth {
                    service: "database".into(),
                    state: "running".into(),
                    health: Some("healthy".into()),
                    image: "surrealdb/surrealdb@sha256:aa".into(),
                },
                ContainerHealth {
                    service: "server".into(),
                    state: "running".into(),
                    health: Some("healthy".into()),
                    image: "ghcr.io/example/xlarge-server@sha256:bb".into(),
                },
                ContainerHealth {
                    service: "caddy".into(),
                    state: "running".into(),
                    health: None,
                    image: "caddy@sha256:cc".into(),
                },
            ]),
            logs: "2026-10-24T00:00:00Z the server is ready\n".into(),
            up: Cell::new(false),
            lose_erasures: false,
            ledger: FakeLedger::default(),
            ups: Cell::new(0),
            unhealthy_ups: 0,
            unhealthy: vec![
                ContainerHealth {
                    service: "database".into(),
                    state: "running".into(),
                    health: Some("healthy".into()),
                    image: "surrealdb/surrealdb@sha256:aa".into(),
                },
                ContainerHealth {
                    service: "server".into(),
                    state: "exited".into(),
                    health: None,
                    image: "ghcr.io/example/xlarge-server@sha256:bb".into(),
                },
            ],
            exec_answer: Ok(String::new()),
            execs: RefCell::new(Vec::new()),
            copies: RefCell::new(Vec::new()),
            pulls: Cell::new(0),
            stops: Cell::new(0),
            refuse: None,
            workspace: RefCell::new(None),
            store: RefCell::new(None),
            stores: RefCell::new(BTreeMap::new()),
        }
    }
}

impl FakeDocker {
    /// Open the store compose.yml names, setting the one open before aside.
    fn open_store(&self, dir: &Path) {
        let Ok(compose) = std::fs::read_to_string(dir.join("compose.yml")) else {
            return;
        };
        let Some(named) = compose
            .split_whitespace()
            .find(|word| word.starts_with("surrealkv://"))
            .map(str::to_string)
        else {
            return;
        };
        let mut store = self.store.borrow_mut();
        let Some(open) = store.clone() else {
            return;
        };
        if open == named {
            return;
        }
        if let Some(workspace) = self.workspace.borrow_mut().as_mut() {
            let mut stores = self.stores.borrow_mut();
            stores.insert(
                open,
                (std::mem::take(&mut workspace.database), workspace.deleted),
            );
            // A store never opened has no workspace in it at all.
            let (database, deleted) = stores.remove(&named).unwrap_or((Vec::new(), true));
            workspace.database = database;
            workspace.deleted = deleted;
        }
        *store = Some(named);
    }

    /// A Docker that refuses whatever `refuse` says, for one step.
    fn refusing(&self) -> Result<(), String> {
        match &self.refuse {
            Some(reason) => Err(reason.clone()),
            None => Ok(()),
        }
    }
}

impl Docker for FakeDocker {
    fn admin_only(&self, dir: &Path) -> Result<(), String> {
        self.up.set(false);
        self.open_store(dir);
        Ok(())
    }
    fn platform_sql(&self, _: &Path, query: &str) -> Result<String, String> {
        if !self.lose_erasures {
            return self.ledger.simulate_sql(query);
        }
        if query.starts_with("RETURN") {
            return Ok("[true]".into());
        }
        if self.lose_erasures
            && self.store.borrow().as_deref() == Some(&crate::manifest::compose_store("3.3.5"))
        {
            return Ok(r#"[[{"entry":"one"}]]"#.into());
        }
        Ok("[[]]".into())
    }

    fn version(&self) -> Result<DockerVersion, String> {
        self.version.clone()
    }

    fn containers(&self, _dir: &Path) -> Result<Vec<ContainerHealth>, String> {
        // The listener stays closed until a fresh store has its tenant.
        if self.store.borrow().is_some()
            && self.workspace.borrow().as_ref().is_some_and(|w| w.deleted)
        {
            return Ok(self.unhealthy.clone());
        }
        if self.ups.get() >= 1 && self.ups.get() <= self.unhealthy_ups {
            return Ok(self.unhealthy.clone());
        }
        self.containers.clone()
    }

    fn compose_up(&self, dir: &Path) -> Result<(), String> {
        self.up.set(true);
        self.ups.set(self.ups.get() + 1);
        self.open_store(dir);
        // A release that does not come up healthy is one that rewrote the
        // data before it failed. The rollback has to put the old bytes back.
        if self.ups.get() <= self.unhealthy_ups
            && let Some(workspace) = self.workspace.borrow_mut().as_mut()
        {
            workspace.database = b"rewritten-by-the-new-release\n".to_vec();
            workspace
                .files
                .insert("note.txt".into(), b"rewritten\n".to_vec());
        }
        Ok(())
    }

    fn compose_stop(&self, _dir: &Path) -> Result<(), String> {
        self.stops.set(self.stops.get() + 1);
        Ok(())
    }

    fn logs(&self, _dir: &Path, _service: &str, _lines: usize) -> Result<String, String> {
        Ok(self.logs.clone())
    }

    fn compose_exec(
        &self,
        _dir: &Path,
        service: &str,
        command: &[String],
    ) -> Result<String, String> {
        self.refusing()?;
        if self.up.get() && command.iter().any(|word| word == "create") {
            return Err("the serving process raced owner creation".into());
        }
        self.execs.borrow_mut().push(Exec {
            service: service.to_string(),
            command: command.to_vec(),
        });
        if self.workspace.borrow().is_some() {
            return apply_exec(&mut self.workspace.borrow_mut(), command);
        }
        self.exec_answer.clone()
    }

    fn compose_copy_from(&self, _dir: &Path, from: &str, to: &Path) -> Result<(), String> {
        self.refusing()?;
        self.copies
            .borrow_mut()
            .push((from.to_string(), to.display().to_string()));
        if let Some(workspace) = self.workspace.borrow().as_ref() {
            return copy_out(workspace, from, to);
        }
        // A copy that says it happened leaves what it copied, so a test reads
        // the folder the way a restore or a `backup list` would.
        if from.ends_with("/files") {
            std::fs::create_dir_all(to).ok();
            std::fs::write(to.join("copied-from"), format!("{from}\n")).ok();
        } else {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            std::fs::write(to, format!("copied from {from}\n")).ok();
        }
        Ok(())
    }

    fn compose_copy_to(&self, _dir: &Path, from: &Path, to: &str) -> Result<(), String> {
        self.refusing()?;
        self.copies
            .borrow_mut()
            .push((from.display().to_string(), to.to_string()));
        if self.workspace.borrow().is_some() {
            return copy_in(&mut self.workspace.borrow_mut(), from, to);
        }
        Ok(())
    }

    fn compose_pull(&self, _dir: &Path) -> Result<(), String> {
        self.refusing()?;
        self.pulls.set(self.pulls.get() + 1);
        Ok(())
    }
}

fn container_path(spec: &str) -> &str {
    spec.split_once(':').map(|(_, path)| path).unwrap_or(spec)
}

fn host_root(path: &Path) -> &Path {
    if path.file_name().is_some_and(|name| name == ".") {
        path.parent().unwrap_or(path)
    } else {
        path
    }
}

fn apply_exec(slot: &mut Option<WorkspaceBytes>, command: &[String]) -> Result<String, String> {
    let Some(workspace) = slot.as_mut() else {
        return Ok(String::new());
    };
    if workspace.busy && !workspace.deleted && !workspace.maintenance() {
        workspace.database.extend_from_slice(b"a row\n");
        workspace.written += 1;
    }
    let in_files = |path: &String| {
        path.strip_prefix(&format!("{DATA_DIR}/"))
            .map(str::to_string)
    };
    if command.first().map(String::as_str) == Some("rm") {
        if let Some(path) = command.last() {
            workspace.scratch.remove(path);
            if let Some(name) = in_files(path) {
                workspace.files.remove(&name);
            }
        }
        return Ok(String::new());
    }
    if command.first().map(String::as_str) == Some("touch") {
        if let Some(name) = command.last().and_then(in_files) {
            workspace.files.insert(name, Vec::new());
        }
        return Ok(String::new());
    }
    match command
        .iter()
        .find(|word| {
            matches!(
                word.as_str(),
                "export" | "import" | "delete" | "list" | "restore-check"
            )
        })
        .map(String::as_str)
    {
        Some("list") => {
            let state = if workspace.deleted {
                "deleted"
            } else if workspace.database == b"half" {
                "suspended"
            } else {
                "active"
            };
            return Ok(format!("acme                 {state}    Europe/Istanbul\n"));
        }
        Some("restore-check") => {
            let file = flag(command, "--file").ok_or("restore-check needs --file")?;
            replayable(workspace.scratch.get(file).ok_or("no such file")?)?;
        }
        Some("export") if workspace.deleted || workspace.database == b"half" => {
            return Err("there is no whole workspace to export".into());
        }
        Some("export") => {
            let out = flag(command, "--out").ok_or("export needs --out")?;
            let bytes = workspace.database.clone();
            workspace.scratch.insert(out.to_string(), bytes);
        }
        Some("delete") => {
            workspace.database.clear();
            workspace.deleted = true;
        }
        Some("import") => {
            if !workspace.deleted || !command.iter().any(|word| word == "--over-deleted") {
                return Err("tenant.exists".into());
            }
            workspace.deleted = false;
            if workspace.failing_imports > 0 {
                workspace.failing_imports -= 1;
                workspace.database = b"half".to_vec();
                return Err("the database went away".into());
            }
            let file = flag(command, "--file").ok_or("import needs --file")?;
            let bytes = workspace
                .scratch
                .get(file)
                .cloned()
                .ok_or_else(|| format!("no {file} to import"))?;
            workspace.database = bytes;
        }
        _ => {}
    }
    Ok(String::new())
}

fn flag<'a>(command: &'a [String], name: &str) -> Option<&'a str> {
    command
        .windows(2)
        .find(|pair| pair[0] == name)
        .map(|pair| pair[1].as_str())
}

fn copy_out(workspace: &WorkspaceBytes, from: &str, to: &Path) -> Result<(), String> {
    let path = container_path(from);
    if path == DATA_DIR {
        std::fs::create_dir_all(to).map_err(|error| error.to_string())?;
        for (name, bytes) in &workspace.files {
            let dest = to.join(name);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            std::fs::write(dest, bytes).map_err(|error| error.to_string())?;
        }
        return Ok(());
    }
    let bytes = workspace
        .scratch
        .get(path)
        .cloned()
        .or_else(|| {
            if path == EXPORT_IN_CONTAINER {
                Some(workspace.database.clone())
            } else {
                None
            }
        })
        .ok_or_else(|| format!("nothing at {path}"))?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(to, bytes).map_err(|error| error.to_string())?;
    Ok(())
}

fn copy_in(slot: &mut Option<WorkspaceBytes>, from: &Path, to: &str) -> Result<(), String> {
    let Some(workspace) = slot.as_mut() else {
        return Ok(());
    };
    let host = host_root(from);
    let path = container_path(to);
    if host.is_dir() {
        read_tree(host.parent().unwrap_or(host), host, &mut workspace.files)?;
        return Ok(());
    }
    if path == DATA_DIR {
        let name = from.file_name().unwrap_or_default().to_string_lossy();
        let bytes = std::fs::read(from).map_err(|error| error.to_string())?;
        workspace.files.insert(name.into_owned(), bytes);
        return Ok(());
    }
    let bytes = std::fs::read(from).map_err(|error| error.to_string())?;
    workspace.scratch.insert(path.to_string(), bytes);
    Ok(())
}

fn read_tree(root: &Path, dir: &Path, into: &mut BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.is_dir() {
            read_tree(root, &path, into)?;
        } else {
            let name = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .into_owned();
            let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
            into.insert(name, bytes);
        }
    }
    Ok(())
}

/// A release manifest signed with the test key in `update/test_key.rs`, pinned
/// here so the command line's and the MCP face's tests check a real Minisign
/// signature without a signer of their own. `update`'s tests prove the test
/// key still writes exactly these bytes.
pub const SIGNED_MANIFEST: &str = r#"{
  "version": "0.1.0",
  "images": {
    "database": {
      "image": "surrealdb/surrealdb",
      "digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    },
    "server": {
      "image": "ghcr.io/example/xlarge-server",
      "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    },
    "caddy": {
      "image": "caddy",
      "digest": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
    }
  },
  "database_version": "3.3.5"
}
"#;

/// The detached signature of [`SIGNED_MANIFEST`], as `<manifest>.sig` holds it.
pub const SIGNED_MANIFEST_SIG: &str = "untrusted comment: signature from minisign secret key\n\
    RUQBAgMEBQYHCGUUz6b60hakZ+kAQXJKWKvbrEW201cE/a84TEPSru4FBGNpemz+d0/tCq/XS7SWUKIA8yzVrmhUnKW8BCrrMAg=\n\
    trusted comment: timestamp:1700000000\tfile:release.json\n\
    njkqnrx3tgwdRDX85fEo+H9KsZB9ZNbODMlVTgWYFeSDT96w2ggcMP+reWeLuGBm03Q4C8ZQGfiQTrQD05ezCA==\n";

/// The public half of the test key that signed [`SIGNED_MANIFEST`]. No product
/// key: a release signed with it is accepted only where a test passes it.
pub const SIGNED_MANIFEST_KEY: &str = "untrusted comment: minisign public key\n\
    RWQBAgMEBQYHCOpKbGPinFIKvvVQexMuxfmVR3auvr57kkIe6mkURtIs\n";

/// The seed of the test ML-DSA-87 key that signs [`SIGNED_MANIFEST`] beside
/// the Ed25519 one. No product key: it is made here, from these bytes, in the
/// test that asks (spec 234).
pub const MLDSA_TEST_SEED: [u8; 32] = [9u8; 32];

/// The test ML-DSA-87 key pair grown from `seed` (FIPS 204 keygen is
/// deterministic from its seed).
pub fn mldsa_test_pair(seed: &[u8; 32]) -> aws_lc_rs::signature::PqdsaKeyPair {
    aws_lc_rs::signature::PqdsaKeyPair::from_seed(&aws_lc_rs::signature::ML_DSA_87_SIGNING, seed)
        .expect("a test ML-DSA-87 key")
}

/// The base64 of the raw public key of the test key grown from `seed`, as a
/// binary carries it.
pub fn mldsa_test_public(seed: &[u8; 32]) -> String {
    use aws_lc_rs::signature::KeyPair;
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(mldsa_test_pair(seed).public_key().as_ref())
}

/// A `.mldsa` file's text: `content` signed by the test key grown from `seed`.
pub fn mldsa_test_sign(seed: &[u8; 32], content: &[u8]) -> String {
    use aws_lc_rs::signature::KeyPair;
    let pair = mldsa_test_pair(seed);
    let mut signature = vec![0u8; pair.algorithm().signature_len()];
    let length = pair.sign(content, &mut signature).expect("signed");
    signature.truncate(length);
    crate::signature::MldsaSignature {
        key_id: crate::signature::mldsa_key_id(pair.public_key().as_ref()),
        signature,
    }
    .render()
}

/// The keys a test checks a release against: the test Ed25519 key
/// ([`SIGNED_MANIFEST_KEY`]) and the test ML-DSA-87 key ([`MLDSA_TEST_SEED`]).
pub fn release_keys() -> crate::signature::ReleaseKeys {
    crate::signature::ReleaseKeys {
        ed25519: vec![SIGNED_MANIFEST_KEY.to_string()],
        mldsa: vec![mldsa_test_public(&MLDSA_TEST_SEED)],
    }
}

/// Write [`SIGNED_MANIFEST`] to `path` and both of its signatures beside it.
pub fn write_signed_manifest(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, SIGNED_MANIFEST)?;
    std::fs::write(format!("{}.sig", path.display()), SIGNED_MANIFEST_SIG)?;
    std::fs::write(
        format!("{}.mldsa", path.display()),
        mldsa_test_sign(&MLDSA_TEST_SEED, SIGNED_MANIFEST.as_bytes()),
    )
}
