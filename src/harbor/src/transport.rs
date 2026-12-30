//! How an action is asked of a Harbor: on this machine, or over SSH.
//!
//! Spec 172. The actions stay the ones in [`crate::actions`]. `Local` runs
//! them in this process, which is what `xlarge` does today. `Ssh` runs the
//! system `ssh` binary and, on the server, only `xlarge <action> --json`.
//! ssh joins that remote command into a shell string, so every argument is
//! checked before it is placed in the argument vector. The vector is never
//! joined into a shell string here.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use serde::Serialize;
use serde_json::Value;

use crate::Error;
use crate::actions;
use crate::backup::{self, BackupPlan, BackupRequest, RestorePlan};
use crate::check::{self, CheckRequest};
use crate::docker::{ComposeEngine, Docker, detect};
use crate::firewall::{Firewall, SystemFirewall};
use crate::install::{self, InstallPlan};
use crate::plan::{Answers, Language};
use crate::signature::ReleaseKeys;
use crate::status;
use crate::system::{RealSystem, System};
use crate::update::{self, HealthCheck, ReleaseSource, UpdatePlan, UpdateRequest};

/// Harbor's calendar version, `YYYY.MM.PATCH` (ADR 0044, spec 145, spec 172).
/// Two Harbors can carry an action when they share the year and the month.
pub const VERSION: &str = "2026.11.0";

/// The golden JSON of each action, pinned so a field cannot move unnoticed.
const GOLDEN: &[(&str, &str)] = &[
    ("check", include_str!("golden/check.json")),
    ("status", include_str!("golden/status.json")),
    ("install", include_str!("golden/install.json")),
    ("logs", include_str!("golden/logs.json")),
    ("backup", include_str!("golden/backup.json")),
    ("backup_list", include_str!("golden/backup_list.json")),
    ("restore", include_str!("golden/restore.json")),
    ("update", include_str!("golden/update.json")),
    ("rollback", include_str!("golden/rollback.json")),
];

/// Flags that take the next word as their value. A positional argument is any
/// other word that does not start a flag.
const VALUED_FLAGS: &[&str] = &[
    "--domain",
    "--manifest",
    "--email",
    "--backup-dir",
    "--language",
    "--keep",
    "--tenant",
    "--lines",
    "--operator",
    "--server",
];

/// Run one action and return the JSON it prints.
pub trait Transport {
    /// `action` is a name from [`actions::ACTIONS`]. `args` are the words that
    /// follow `--json`.
    fn run(&self, action: &str, args: &[&str]) -> Result<Value, Error>;

    /// Follow one service's log.
    ///
    /// The default reads `logs` once and returns that text. [`Ssh`] starts
    /// `ssh` and leaves it running, so the stream stays open until the caller
    /// drops the [`LogFollow`]. A test's [`Fake`] uses the default: it has no
    /// ssh to keep open.
    fn open_logs(&self, service: &str) -> Result<LogFollow, Error> {
        let value = self.run("logs", &[service])?;
        let text = value
            .get("logs")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        Ok(LogFollow::from_text(text))
    }
}

/// How many lines a followed log keeps. A screen that stays open all day must
/// not grow without a bound; older lines fall off the top.
const LOG_KEEP: usize = 400;

/// The same bound in bytes, so one line with no newline cannot grow either.
const LOG_BYTES: usize = 256 * 1024;

/// A service's log as it arrives.
///
/// The text sits behind a mutex: the reader thread appends a line, and the
/// screen takes a copy. Dropping this kills the child, which is what closes
/// the stream when the person leaves the log.
pub struct LogFollow {
    /// The log text so far, trimmed to [`LOG_KEEP`] lines.
    text: Arc<Mutex<String>>,
    stop: Arc<AtomicBool>,
    child: Option<Child>,
    reader: Option<JoinHandle<()>>,
}

impl LogFollow {
    /// A log that is already complete. A fake transport answers this way.
    pub fn from_text(text: String) -> Self {
        let followed = Self {
            text: Arc::new(Mutex::new(String::new())),
            stop: Arc::new(AtomicBool::new(false)),
            child: None,
            reader: None,
        };
        followed.push(&text);
        followed
    }

    /// `child`'s stdout is the stream. stderr is left to the program that
    /// started it. The host is named when the stream could not be taken.
    pub fn from_child(host: &str, mut child: Child) -> Result<Self, Error> {
        let Some(stdout) = child.stdout.take() else {
            // The process has nothing for us to read. Reap it so it does not
            // stay behind as a zombie.
            drop(child.kill());
            drop(child.wait());
            return Err(Error::Ssh(format!("{host}: the log stream did not open")));
        };
        let text = Arc::new(Mutex::new(String::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let text_bg = Arc::clone(&text);
        let stop_bg = Arc::clone(&stop);
        let reader = thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                line.clear();
                // No read timeout: the person is watching, and dropping the
                // follow kills the child, which is what ends this read.
                match reader.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => push_log(&text_bg, &line),
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            text,
            stop,
            child: Some(child),
            reader: Some(reader),
        })
    }

    /// The text so far.
    pub fn snapshot(&self) -> String {
        self.text
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Append one piece of the log. The reader thread does this; a test does
    /// it to show that a paused screen does not follow.
    pub fn push(&self, line: &str) {
        push_log(&self.text, line);
    }
}

impl Drop for LogFollow {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child.take() {
            // kill fails when the process has already ended. wait reaps it
            // either way, so the error is not the outcome.
            drop(child.kill());
            drop(child.wait());
        }
        if let Some(reader) = self.reader.take() {
            drop(reader.join());
        }
    }
}

fn push_log(text: &Mutex<String>, line: &str) {
    let mut guard = text.lock().unwrap_or_else(|error| error.into_inner());
    guard.push_str(line);
    let extra = guard.lines().count().saturating_sub(LOG_KEEP);
    if extra > 0 {
        let mut dropped = 0;
        let mut drop_bytes = 0;
        for (index, _) in guard.match_indices('\n') {
            dropped += 1;
            if dropped == extra {
                drop_bytes = index + 1;
                break;
            }
        }
        if drop_bytes > 0 && drop_bytes <= guard.len() {
            guard.drain(..drop_bytes);
        }
    }
    if guard.len() > LOG_BYTES {
        let start = guard.len() - LOG_BYTES;
        let start = guard.floor_char_boundary(start);
        guard.drain(..start);
    }
}

/// Whether two calendar versions can carry an action between them.
///
/// The year and the month must be the same. The patch may differ: a fix does
/// not change the JSON. Anything that is not `YYYY.MM` or `YYYY.MM.PATCH`
/// does not match, so a garbled version is refused rather than trusted.
pub fn shares_release(local: &str, remote: &str) -> bool {
    match (year_month(local), year_month(remote)) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn year_month(version: &str) -> Option<(u16, u8)> {
    let mut parts = version.split('.');
    let year: u16 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    match parts.next() {
        None => Some((year, month)),
        Some(patch) => {
            let _: u16 = patch.parse().ok()?;
            if parts.next().is_some() {
                None
            } else {
                Some((year, month))
            }
        }
    }
}

/// The JSON an action prints, with the `harbor` calendar version on it.
pub fn action_json<T: Serialize>(value: &T) -> Result<Value, serde_json::Error> {
    Ok(stamp(serde_json::to_value(value)?))
}

/// [`action_json`] as the `Result` an action returns.
pub(crate) fn stamped<T: Serialize>(value: &T) -> Result<Value, crate::Error> {
    Ok(action_json(value)?)
}

/// [`action_json`] as the pretty text the command line prints.
pub fn action_json_pretty<T: Serialize>(value: &T) -> Result<String, serde_json::Error> {
    serde_json::to_string_pretty(&action_json(value)?)
}

fn stamp(value: Value) -> Value {
    match value {
        Value::Object(mut map) => {
            map.insert("harbor".to_string(), Value::String(VERSION.to_string()));
            Value::Object(map)
        }
        other => serde_json::json!({ "harbor": VERSION, "value": other }),
    }
}

/// An argument that may be sent to a remote shell.
///
/// ssh joins the remote command's words with spaces and the remote user's
/// shell reads the result. The word must be one to 128 of `A-Za-z0-9._:-`
/// and nothing else, the whole of it: a semicolon, a space or `$(` never
/// leaves this process.
pub fn check_argument(argument: &str) -> Result<(), Error> {
    let mut count = 0usize;
    for character in argument.chars() {
        if !matches!(
            character,
            'A'..='Z' | 'a'..='z' | '0'..='9' | '.' | '_' | ':' | '-'
        ) {
            return Err(Error::UnsafeArgument);
        }
        count += 1;
        if count > 128 {
            return Err(Error::UnsafeArgument);
        }
    }
    if count == 0 {
        Err(Error::UnsafeArgument)
    } else {
        Ok(())
    }
}

/// The `ssh` argument vector for one action. A `Vec` of words, never one
/// shell string: [`SystemProgram`] starts `argv[0]` and passes the rest as
/// arguments.
pub fn ssh_argv(host: &str, action: &str, args: &[&str]) -> Result<Vec<String>, Error> {
    if host.is_empty() || host.starts_with('-') {
        return Err(Error::Ssh(
            "the host is missing, or it looks like an option".into(),
        ));
    }
    let action = actions::find(action).ok_or_else(|| Error::UnknownAction(action.to_string()))?;
    for arg in args {
        check_argument(arg)?;
    }
    let mut argv = Vec::with_capacity(10 + args.len());
    argv.push("ssh".to_string());
    // The connection cannot wait forever (spec 172). The remote command's own
    // wait is the caller's: a fleet read gives each server ten seconds.
    push_option(&mut argv, "BatchMode=yes");
    push_option(&mut argv, "StrictHostKeyChecking=yes");
    push_option(&mut argv, "ConnectTimeout=10");
    // The host is the destination. `--` stops ssh reading it as another option.
    argv.push("--".to_string());
    argv.push(host.to_string());
    argv.push("xlarge".to_string());
    argv.push(action.name.to_string());
    argv.push("--json".to_string());
    argv.extend(args.iter().map(|arg| (*arg).to_string()));
    Ok(argv)
}

fn push_option(argv: &mut Vec<String>, setting: &str) {
    argv.push("-o".to_string());
    argv.push(setting.to_string());
}

/// A program started from an argument vector. Nothing in here joins the
/// vector into a shell string.
pub trait Program {
    /// Run `argv[0]` with the remaining words as its arguments.
    fn output(&self, argv: &[String]) -> Result<Output, std::io::Error>;

    /// Start `argv[0]` and leave it running. stdout is a pipe the caller
    /// reads; stdin and stderr are closed, so neither can fill and stall the
    /// child. The default refuses: a test double that only answers `output`
    /// does not pretend to stream.
    fn spawn(&self, argv: &[String]) -> Result<Child, std::io::Error> {
        let _ = argv;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this program does not keep a stream open",
        ))
    }
}

/// The `ssh` binary on `PATH`, started without a shell.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProgram;

impl Program for SystemProgram {
    fn output(&self, argv: &[String]) -> Result<Output, std::io::Error> {
        let Some((program, args)) = argv.split_first() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the command has no program",
            ));
        };
        // stdin is closed so the remote command cannot wait on this process.
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .output()
    }

    fn spawn(&self, argv: &[String]) -> Result<Child, std::io::Error> {
        let Some((program, args)) = argv.split_first() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the command has no program",
            ));
        };
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    }
}

/// Harbor on the machine this process is running on. The same functions the
/// command line calls.
pub struct Local<S, D, F> {
    /// The machine the action reads.
    pub system: S,
    /// Docker, or a fake of it.
    pub docker: D,
    /// The firewall install offers rules to.
    pub firewall: F,
    /// The folder the stack lives in.
    pub install_dir: PathBuf,
    /// Where backups go when the call does not name another folder.
    pub backup_dir: PathBuf,
    /// The public keys a release manifest's two signatures are checked
    /// against, for install and update alike: the ones this binary carries, or
    /// a test's own.
    pub release_keys: ReleaseKeys,
}

impl Local<RealSystem, ComposeEngine, SystemFirewall> {
    /// The machine `xlarge` is running on, with its real programs.
    pub fn this_machine(install_dir: impl Into<PathBuf>, backup_dir: impl Into<PathBuf>) -> Self {
        Self {
            system: RealSystem,
            docker: detect(),
            firewall: SystemFirewall,
            install_dir: install_dir.into(),
            backup_dir: backup_dir.into(),
            release_keys: ReleaseKeys::built_in(),
        }
    }
}

impl<S: System, D: Docker, F: Firewall> Local<S, D, F> {
    fn manifest_path(&self, value: &str) -> PathBuf {
        let path = PathBuf::from(value);
        if path.is_absolute() {
            path
        } else {
            // A slash cannot be sent over ssh. A bare name is a file in the
            // install folder, which is the one folder this transport knows.
            self.install_dir.join(path)
        }
    }

    fn release_source(&self, value: &str) -> ReleaseSource {
        if value.starts_with("http://") || value.starts_with("https://") {
            ReleaseSource::parse(value)
        } else {
            ReleaseSource::File(self.manifest_path(value))
        }
    }

    fn backup_dir_of(&self, args: &[&str]) -> Result<PathBuf, Error> {
        Ok(match flag(args, "--backup-dir")? {
            Some(dir) => PathBuf::from(dir),
            None => self.backup_dir.clone(),
        })
    }

    fn backup_request(&self, args: &[&str]) -> Result<BackupRequest, Error> {
        let mut request = BackupRequest::new(self.install_dir.clone(), self.backup_dir_of(args)?);
        if let Some(keep) = flag(args, "--keep")? {
            request.keep = keep
                .parse::<usize>()
                .map_err(|_| Error::Usage("--keep is not a whole number".into()))?;
        }
        if let Some(tenant) = flag(args, "--tenant")? {
            request.tenant = tenant.to_string();
        }
        Ok(request)
    }

    fn run_check(&self, args: &[&str]) -> Result<Value, Error> {
        let mut request = CheckRequest::new(self.install_dir.clone());
        if let Some(domain) = flag(args, "--domain")? {
            request = request.with_domain(domain);
        }
        Ok(action_json(&check::run(
            &self.system,
            &self.docker,
            &request,
        ))?)
    }

    fn run_status(&self) -> Result<Value, Error> {
        Ok(action_json(&status::run(
            &self.docker,
            &self.system,
            &self.install_dir,
        ))?)
    }

    fn run_logs(&self, args: &[&str]) -> Result<Value, Error> {
        let service = positional(args)
            .into_iter()
            .next()
            .ok_or_else(|| Error::Usage("the service's name is needed".into()))?;
        let lines = match flag(args, "--lines")? {
            None => 200,
            Some(text) => text
                .parse::<usize>()
                .map_err(|_| Error::Usage("--lines is not a whole number".into()))?,
        };
        let logs = self
            .docker
            .logs(&self.install_dir, service, lines)
            .map_err(Error::Docker)?;
        Ok(action_json(&serde_json::json!({
            "service": service,
            "logs": logs,
        }))?)
    }

    fn run_install(&self, args: &[&str]) -> Result<Value, Error> {
        let manifest = flag(args, "--manifest")?
            .ok_or_else(|| Error::Usage("the release manifest is needed".into()))?;
        let manifest = install::read_manifest(
            &self.manifest_path(manifest),
            &self.release_keys,
            flag_present(args, install::UNSIGNED_MANIFEST_FLAG),
            &self.system,
        )?;
        let defaults = Answers::default();
        let domain = match flag(args, "--domain")? {
            Some(domain) => domain.to_string(),
            None => defaults.domain,
        };
        let email = match flag(args, "--email")? {
            Some(email) => email.to_string(),
            None => defaults.email,
        };
        let language = match flag(args, "--language")? {
            Some(code) => Language::parse(code).ok_or_else(|| {
                Error::Usage(format!("the language is `en` or `tr`, not `{code}`"))
            })?,
            None => defaults.language,
        };
        let plan = InstallPlan::new(
            Answers {
                domain,
                email,
                install_dir: self.install_dir.clone(),
                backup_dir: self.backup_dir_of(args)?,
                language,
            },
            manifest,
        )?;
        let installed = install::install(
            &plan,
            &self.docker,
            &self.system,
            &self.firewall,
            flag_present(args, "--yes"),
        )?;
        Ok(action_json(&installed)?)
    }

    fn run_backup(&self, args: &[&str]) -> Result<Value, Error> {
        let request = self.backup_request(args)?;
        let plan = BackupPlan::new(&request, &self.system)?;
        Ok(action_json(&backup::backup(&plan, &self.docker)?)?)
    }

    fn run_backup_list(&self, args: &[&str]) -> Result<Value, Error> {
        Ok(action_json(&backup::list(&self.backup_dir_of(args)?)?)?)
    }

    fn run_restore(&self, args: &[&str]) -> Result<Value, Error> {
        let id = positional(args)
            .into_iter()
            .next()
            .ok_or_else(|| Error::Usage("the backup's name is needed".into()))?;
        let request = self.backup_request(args)?;
        let plan = RestorePlan::new(&request, id, &self.system)?;
        if !flag_present(args, "--yes") {
            return Ok(action_json(&plan)?);
        }
        Ok(action_json(&backup::restore(
            &plan,
            &self.docker,
            &self.system,
        )?)?)
    }

    fn run_update(&self, args: &[&str]) -> Result<Value, Error> {
        let manifest = flag(args, "--manifest")?
            .ok_or_else(|| Error::Usage("the release manifest is needed".into()))?;
        let mut request = UpdateRequest::new(
            self.install_dir.clone(),
            self.backup_dir_of(args)?,
            self.release_source(manifest),
        );
        request.keys = self.release_keys.clone();
        let plan = UpdatePlan::new(&request, &self.system)?;
        // The first healthy reading returns at once. A stack that is not up
        // yet is asked again, which is the command line's own wait.
        let updated = update::update(&plan, &self.docker, &self.system, HealthCheck::default())?;
        Ok(action_json(&updated)?)
    }

    fn run_rollback(&self, args: &[&str]) -> Result<Value, Error> {
        let id = positional(args).into_iter().next().map(str::to_string);
        if !flag_present(args, "--yes") {
            let plan = update::plan_rollback(&self.install_dir, id.as_deref())?;
            return Ok(action_json(&plan)?);
        }
        let request = update::RollbackRequest {
            install_dir: self.install_dir.clone(),
            backup_dir: self.backup_dir_of(args)?,
            id,
        };
        let updated =
            update::rollback(&request, &self.docker, &self.system, HealthCheck::default())?;
        Ok(action_json(&updated)?)
    }
}

impl<S: System, D: Docker, F: Firewall> Transport for Local<S, D, F> {
    fn run(&self, action: &str, args: &[&str]) -> Result<Value, Error> {
        let action =
            actions::find(action).ok_or_else(|| Error::UnknownAction(action.to_string()))?;
        match action.name {
            "check" => self.run_check(args),
            "status" => self.run_status(),
            "install" => self.run_install(args),
            "logs" => self.run_logs(args),
            "backup" => self.run_backup(args),
            "backup_list" => self.run_backup_list(args),
            "restore" => self.run_restore(args),
            "update" => self.run_update(args),
            "rollback" => self.run_rollback(args),
            other => Err(Error::UnknownAction(other.to_string())),
        }
    }
}

/// One Harbor reached with the system `ssh` binary.
pub struct Ssh<P = SystemProgram> {
    host: String,
    program: P,
}

impl Ssh<SystemProgram> {
    /// `host` is an OpenSSH destination: a name, or an alias from the
    /// operator's own SSH config. Harbor does not read `~/.ssh`.
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            program: SystemProgram,
        }
    }
}

impl<P> Ssh<P> {
    /// The same SSH command, started by `program` instead of the system binary.
    pub fn with_program(host: impl Into<String>, program: P) -> Self {
        Self {
            host: host.into(),
            program,
        }
    }
}

impl<P: Program> Transport for Ssh<P> {
    fn run(&self, action: &str, args: &[&str]) -> Result<Value, Error> {
        let argv = ssh_argv(&self.host, action, args)?;
        let output = self
            .program
            .output(&argv)
            .map_err(|error| Error::Ssh(format!("could not run ssh to {}: {error}", self.host)))?;
        // A check that failed still prints its report and exits non-zero.
        // The JSON is the answer; a connection that produced none is the error.
        if let Ok(value) = serde_json::from_slice::<Value>(&output.stdout)
            && (value.is_object() || output.status.success())
        {
            return Ok(value);
        }
        Err(ssh_failure(&self.host, action, &output))
    }

    fn open_logs(&self, service: &str) -> Result<LogFollow, Error> {
        // `--follow` asks the remote Harbor to keep writing lines. ssh stays
        // up for as long as that command does. ConnectTimeout still bounds
        // the handshake; the stream itself ends when this follow is dropped.
        let argv = ssh_argv(&self.host, "logs", &[service, "--follow"])?;
        let child = self
            .program
            .spawn(&argv)
            .map_err(|error| Error::Ssh(format!("could not run ssh to {}: {error}", self.host)))?;
        LogFollow::from_child(&self.host, child)
    }
}

fn ssh_failure(host: &str, action: &str, output: &Output) -> Error {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let detail = if stderr.is_empty() {
        format!("{host}: {action} ended with {}", output.status)
    } else {
        format!("{host}: {action}: {stderr}")
    };
    Error::Ssh(detail)
}

/// A transport that answers with JSON it was given. Tests use the golden
/// files, so they need neither SSH nor Docker.
pub struct Fake {
    answers: BTreeMap<String, Value>,
    /// What was asked. A mutex, not a cell: the fleet reads servers at once,
    /// and a transport shared across those reads has to be `Sync`.
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl Fake {
    /// Answer each action with the JSON it was given.
    pub fn replaying(answers: BTreeMap<String, Value>) -> Self {
        Self {
            answers,
            calls: Mutex::new(Vec::new()),
        }
    }

    /// The golden JSON of every action.
    pub fn golden() -> Result<Self, Error> {
        let mut answers = BTreeMap::new();
        for (name, text) in GOLDEN {
            answers.insert((*name).to_string(), serde_json::from_str(text)?);
        }
        Ok(Self::replaying(answers))
    }

    /// What was asked, in order.
    pub fn calls(&self) -> Vec<(String, Vec<String>)> {
        self.calls
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }
}

impl Transport for Fake {
    fn run(&self, action: &str, args: &[&str]) -> Result<Value, Error> {
        let action =
            actions::find(action).ok_or_else(|| Error::UnknownAction(action.to_string()))?;
        self.calls
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((
                action.name.to_string(),
                args.iter().map(|arg| (*arg).to_string()).collect(),
            ));
        self.answers
            .get(action.name)
            .cloned()
            .ok_or_else(|| Error::Usage(format!("no answer was recorded for {}", action.name)))
    }
}

fn flag<'a>(args: &'a [&str], name: &str) -> Result<Option<&'a str>, Error> {
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        if arg == name {
            let Some(value) = args.next() else {
                return Err(Error::Usage(format!("{name} needs a value")));
            };
            if value.starts_with("--") {
                return Err(Error::Usage(format!("{name} needs a value")));
            }
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn flag_present(args: &[&str], name: &str) -> bool {
    args.contains(&name)
}

fn positional<'a>(args: &'a [&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        if VALUED_FLAGS.contains(arg) {
            skip = true;
            continue;
        }
        if arg.starts_with("--") {
            continue;
        }
        out.push(*arg);
    }
    out
}

/// An `ExitStatus` a test can build without starting a process. Unix keeps a
/// normal exit in the high byte. Windows stores the code as itself.
#[cfg(test)]
pub(crate) fn test_status(code: i32) -> std::process::ExitStatus {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code << 8)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(code as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::ACTIONS;
    use crate::fake::{FakeDocker, FakeSystem};
    use crate::firewall::NoFirewall;
    use crate::manifest::{Images, PinnedImage, ReleaseManifest};
    use std::cell::RefCell;
    use std::path::Path;
    use std::time::Duration;

    /// The compiled `ExitStatusExt` keeps a normal exit. Unix stores it in
    /// the high byte; Windows stores the code as itself.
    #[test]
    fn cfg_gap_an_exit_code_round_trips_without_a_process() {
        assert!(test_status(0).success());
        assert_eq!(test_status(7).code(), Some(7));
    }

    /// Both operating systems can build that status. The names are split so
    /// this test is not the text it searches for.
    #[test]
    fn cfg_gap_unix_and_windows_each_build_an_exit_status() {
        let source = include_str!("transport.rs");
        assert!(source.contains(concat!("std::os::unix::process::", "ExitStatusExt")));
        assert!(source.contains(concat!("std::os::windows::process::", "ExitStatusExt")));
        assert!(source.contains(concat!("from_raw(code << ", "8)")));
        assert!(source.contains(concat!("from_raw(code ", "as u32)")));
    }

    #[test]
    fn a_fake_log_opens_as_the_recorded_text_and_can_grow() {
        let fake = Fake::golden().expect("golden");
        let follow = fake.open_logs("server").expect("logs");
        assert!(follow.snapshot().contains("the server is ready"));
        let calls = fake.calls();
        assert_eq!(
            calls.last().map(|(action, _)| action.as_str()),
            Some("logs")
        );
        follow.push("later\n");
        assert!(follow.snapshot().contains("later"));
    }

    #[test]
    fn following_a_log_over_ssh_is_still_an_argument_vector() {
        let argv = ssh_argv("lab", "logs", &["server", "--follow"]).expect("argv");
        assert_eq!(argv[0], "ssh");
        assert!(argv.iter().any(|word| word == "--follow"));
        assert!(argv.iter().any(|word| word == "--json"));
        assert!(
            argv.iter()
                .all(|word| !word.contains(' ') && !word.contains(';') && !word.contains("$(")),
            "{argv:?}"
        );
    }

    #[test]
    fn the_version_is_a_calendar_version_and_a_fix_stays_compatible() {
        assert!(shares_release(VERSION, VERSION));
        assert!(shares_release("2026.11.0", "2026.11.1"));
        assert!(shares_release("2026.11", "2026.11.0"));
        assert!(!shares_release("2026.11.0", "2026.12.0"));
        assert!(!shares_release("2026.11.0", "2027.11.0"));
        assert!(!shares_release("2026.11.0", "not-a-version"));
        assert!(!shares_release("", VERSION));
        let mut parts = VERSION.split('.');
        assert_eq!(parts.next(), Some("2026"));
        assert_eq!(parts.next(), Some("11"));
        assert_eq!(parts.next(), Some("0"));
        assert_eq!(parts.next(), None);
    }

    #[test]
    fn an_argument_with_a_semicolon_a_space_or_a_command_substitution_is_refused() {
        for argument in [";", " ", "$(", "a;b", "a b", "a$(b)", "", "ok\n"] {
            assert!(
                check_argument(argument).is_err(),
                "{argument:?} was allowed"
            );
            assert!(
                ssh_argv("lab", "status", &[argument]).is_err(),
                "{argument:?} was put on the command"
            );
        }
        let ssh = Ssh::with_program("lab", NotStarted);
        assert!(matches!(
            ssh.run("status", &[";"]),
            Err(Error::UnsafeArgument)
        ));
        assert!(matches!(
            ssh.run("status", &[" "]),
            Err(Error::UnsafeArgument)
        ));
        assert!(matches!(
            ssh.run("status", &["$("]),
            Err(Error::UnsafeArgument)
        ));
        assert!(check_argument("server").is_ok());
        assert!(check_argument("xl.example.com").is_ok());
        assert!(check_argument("release.json").is_ok());
        assert!(check_argument("20260601T120000Z").is_ok());
        assert!(check_argument("--domain").is_ok());
        assert!(check_argument(&"a".repeat(128)).is_ok());
        assert!(check_argument(&"a".repeat(129)).is_err());
    }

    #[test]
    fn the_ssh_command_is_an_argument_vector_never_a_shell_string() {
        let argv = ssh_argv("lab", "status", &["--domain", "xl.example.com"]).expect("argv");
        assert_eq!(
            argv,
            vec![
                "ssh",
                "-o",
                "BatchMode=yes",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ConnectTimeout=10",
                "--",
                "lab",
                "xlarge",
                "status",
                "--json",
                "--domain",
                "xl.example.com",
            ]
        );
        let joined = argv.join(" ");
        assert!(argv.iter().all(|word| word != &joined));
        assert!(argv.iter().all(|word| !word.contains(' ')));
        assert!(ssh_argv("user@lab", "logs", &["server"]).is_ok());
        assert!(ssh_argv("", "status", &[]).is_err());
        assert!(ssh_argv("-oProxyCommand=x", "status", &[]).is_err());
        assert!(matches!(
            ssh_argv("lab", "fleet", &[]),
            Err(Error::UnknownAction(_))
        ));
    }

    #[test]
    fn ssh_is_started_from_that_vector_and_a_failed_check_still_returns_its_json() {
        let stdout = "{\"harbor\":\"2026.11.0\",\"ok\":true}\n";
        let recorded = Recorded {
            argv: RefCell::new(Vec::new()),
            stdout: stdout.into(),
            code: 1,
        };
        let ssh = Ssh::with_program("lab", &recorded);
        let value = ssh.run("check", &[]).expect("json");
        assert_eq!(value["harbor"], VERSION);
        assert_eq!(
            recorded.argv.borrow().as_slice(),
            ssh_argv("lab", "check", &[]).expect("argv").as_slice()
        );
    }

    #[test]
    fn the_program_is_started_without_a_shell() {
        // Run the test harness in list mode. Both shell separators must
        // reach it as ordinary filters along with the actual test name.
        let exe = std::env::current_exe().expect("test executable");
        let name = "transport::tests::the_program_is_started_without_a_shell";
        let output = SystemProgram
            .output(&[
                exe.to_str().expect("test path").into(),
                "--list".into(),
                "--exact".into(),
                ";".into(),
                "&".into(),
                name.into(),
            ])
            .expect("list tests");
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(name));
    }

    #[test]
    fn the_local_transport_is_this_machine() {
        let local = Local::this_machine("/opt/yerly-xl", "/var/backups/yerly-xl");
        assert_eq!(local.install_dir, PathBuf::from("/opt/yerly-xl"));
        assert_eq!(local.backup_dir, PathBuf::from("/var/backups/yerly-xl"));
    }

    #[test]
    fn every_action_runs_through_local_and_ssh() {
        let held = world("both");
        let local = &held.local;
        for action in ACTIONS {
            let args = sample_args(action.name);
            let argv = ssh_argv("lab", action.name, args)
                .unwrap_or_else(|error| panic!("{} is not on ssh: {error}", action.name));
            let at = argv
                .iter()
                .position(|word| word == "xlarge")
                .expect("xlarge");
            assert_eq!(argv[at + 1], action.name);
            assert_eq!(argv[at + 2], "--json");
            assert!(argv.iter().all(|word| !word.contains(' ')));

            let recorded = Recorded {
                argv: RefCell::new(Vec::new()),
                stdout: format!(
                    "{{\"harbor\":\"{VERSION}\",\"action\":\"{}\"}}",
                    action.name
                ),
                code: 0,
            };
            let ssh = Ssh::with_program("lab", &recorded);
            let remote = ssh
                .run(action.name, args)
                .unwrap_or_else(|error| panic!("{} over ssh: {error}", action.name));
            assert_eq!(remote["harbor"], VERSION);
            assert_eq!(recorded.argv.borrow().as_slice(), argv.as_slice());

            let ran = local.run(action.name, args);
            assert!(
                !matches!(ran, Err(Error::UnknownAction(_))),
                "{} is not on the local transport: {ran:?}",
                action.name
            );
        }
    }

    #[test]
    fn golden_paths_use_the_same_separators_on_both_hosts() {
        let value = serde_json::json!([
            r"C:\test\install\secrets\db_password",
            r"D:\test\backups\20260601T120000Z",
            r"other\text",
        ]);
        assert_eq!(
            walk(&value, r"C:\test\install", r"D:\test\backups"),
            serde_json::json!([
                "/opt/yerly-xl/secrets/db_password",
                "/var/backups/yerly-xl/20260601T120000Z",
                r"other\text",
            ])
        );
    }

    #[test]
    fn every_action_json_matches_its_golden_file() {
        golden_misses().lock().expect("misses").clear();
        let check = reading("/opt/yerly-xl");
        let report = check
            .local
            .run("check", &["--domain", "xl.example.com"])
            .expect("check");
        assert_golden("check", &report);

        let status = reading("/opt/yerly-xl");
        assert_golden("status", &status.local.run("status", &[]).expect("status"));

        let logs = reading("/opt/yerly-xl");
        assert_golden("logs", &logs.local.run("logs", &["server"]).expect("logs"));

        let listed = world("list");
        assert_golden(
            "backup_list",
            &normalize(
                &listed.local.run("backup_list", &[]).expect("list"),
                &listed.local.install_dir,
                &listed.local.backup_dir,
            ),
        );

        let installed = world("install");
        write_manifest(
            &installed.local.install_dir.join("release.json"),
            "0.1.0",
            ['a', 'b', 'c'],
        );
        let install = installed
            .local
            .run("install", &["--manifest", "release.json"])
            .expect("install");
        assert_golden(
            "install",
            &normalize(
                &install,
                &installed.local.install_dir,
                &installed.local.backup_dir,
            ),
        );

        let backed = world("backup");
        write_manifest(
            &backed.local.install_dir.join("release.json"),
            "0.1.0",
            ['a', 'b', 'c'],
        );
        let backup = backed.local.run("backup", &[]).expect("backup");
        assert_golden(
            "backup",
            &normalize(&backup, &backed.local.install_dir, &backed.local.backup_dir),
        );

        let mut restored = world("restore");
        write_manifest(
            &restored.local.install_dir.join("release.json"),
            "0.1.0",
            ['a', 'b', 'c'],
        );
        restored.local.run("backup", &[]).expect("seed");
        restored.local.system.clock = crate::fake::at(2026) + Duration::from_secs(86_400);
        let restore = restored
            .local
            .run("restore", &["20260601T120000Z", "--yes"])
            .expect("restore");
        assert_golden(
            "restore",
            &normalize(
                &restore,
                &restored.local.install_dir,
                &restored.local.backup_dir,
            ),
        );

        let updated = world("update");
        write_manifest(
            &updated.local.install_dir.join("release.json"),
            "0.1.0",
            ['a', 'b', 'c'],
        );
        updated
            .local
            .run("install", &["--manifest", "release.json"])
            .expect("installed");
        let release = updated.root.join("next.json");
        let new = manifest("0.2.0", ['d', 'e', 'f']);
        let text = serde_json::to_string_pretty(&new).expect("json") + "\n";
        std::fs::write(&release, &text).expect("manifest");
        let keys = crate::update::sign_beside(&release, text.as_bytes());
        let request = UpdateRequest {
            install_dir: updated.local.install_dir.clone(),
            backup_dir: updated.local.backup_dir.clone(),
            source: ReleaseSource::File(release),
            keys,
        };
        let plan = UpdatePlan::new(&request, &updated.local.system).expect("plan");
        let done = update::update(
            &plan,
            &updated.local.docker,
            &updated.local.system,
            HealthCheck::at_once(),
        )
        .expect("update");
        assert_golden(
            "update",
            &normalize(
                &action_json(&done).expect("json"),
                &updated.local.install_dir,
                &updated.local.backup_dir,
            ),
        );
        let missed = golden_misses().lock().expect("misses").clone();
        assert!(
            missed.is_empty(),
            "golden files differ: {missed:?} (wrote target/harbor-golden)"
        );
    }

    /// The local transport installs only a manifest whose signature is
    /// accepted, unless the call names `--unsigned-manifest`.
    #[test]
    fn the_local_install_refuses_a_forged_manifest_unless_asked_unsigned() {
        let held = world("forged");
        let path = held.local.install_dir.join("release.json");
        write_manifest(&path, "0.1.0", ['a', 'b', 'c']);
        let forged = std::fs::read_to_string(&path)
            .expect("manifest")
            .replace("0.1.0", "0.1.1");
        std::fs::write(&path, forged).expect("forged");
        let refused = held
            .local
            .run("install", &["--manifest", "release.json"])
            .expect_err("forged");
        assert!(matches!(refused, Error::Signature(_)), "{refused}");
        assert!(!held.local.install_dir.join("compose.yml").exists());
        held.local
            .run(
                "install",
                &[
                    "--manifest",
                    "release.json",
                    install::UNSIGNED_MANIFEST_FLAG,
                ],
            )
            .expect("the named flag installs it unchecked");
        assert!(held.local.install_dir.join("compose.yml").is_file());
    }

    #[test]
    fn the_fake_transport_replays_the_golden_json() {
        let fake = Fake::golden().expect("golden");
        for action in ACTIONS {
            let value = fake.run(action.name, &[]).expect(action.name);
            assert_eq!(value["harbor"], VERSION, "{}", action.name);
            let text = serde_json::to_string_pretty(&value).expect("pretty") + "\n";
            assert_eq!(text, golden_text(action.name), "{}", action.name);
        }
        assert_eq!(fake.calls().len(), ACTIONS.len());
        assert!(matches!(
            fake.run("fleet", &[]),
            Err(Error::UnknownAction(_))
        ));
    }

    struct Held {
        root: PathBuf,
        local: Local<FakeSystem, FakeDocker, NoFirewall>,
    }

    impl Drop for Held {
        fn drop(&mut self) {
            // `reading` keeps no folder. An empty path is this process's
            // directory, and removing it would delete the tree under test.
            if self.root.as_os_str().is_empty() {
                return;
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn world(name: &str) -> Held {
        let root = std::env::temp_dir().join(format!(
            "harbor-transport-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("install")).expect("install folder");
        let local = Local {
            system: FakeSystem::default(),
            docker: FakeDocker::default(),
            firewall: NoFirewall,
            install_dir: root.join("install"),
            backup_dir: root.join("backups"),
            release_keys: crate::fake::release_keys(),
        };
        Held { root, local }
    }

    fn reading(install: &str) -> Held {
        Held {
            root: PathBuf::new(),
            local: Local {
                system: FakeSystem::default(),
                docker: FakeDocker::default(),
                firewall: NoFirewall,
                install_dir: PathBuf::from(install),
                backup_dir: PathBuf::from("/var/backups/yerly-xl"),
                release_keys: crate::fake::release_keys(),
            },
        }
    }

    fn sample_args(name: &str) -> &'static [&'static str] {
        match name {
            "logs" => &["server"],
            "install" | "update" => &["--manifest", "release.json"],
            "restore" => &["20260601T120000Z"],
            _ => &[],
        }
    }

    fn manifest(version: &str, digests: [char; 3]) -> ReleaseManifest {
        let image = |name: &str, digest: char| PinnedImage {
            image: name.to_string(),
            digest: format!("sha256:{}", digest.to_string().repeat(64)),
        };
        ReleaseManifest {
            database_version: Some(crate::manifest::BEFORE_4.into()),
            version: version.to_string(),
            images: Images {
                database: image("surrealdb/surrealdb", digests[0]),
                server: image("ghcr.io/example/xlarge-server", digests[1]),
                caddy: image("caddy", digests[2]),
            },
        }
    }

    fn write_manifest(path: &Path, version: &str, digests: [char; 3]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("folder");
        }
        let text = serde_json::to_string_pretty(&manifest(version, digests)).expect("json") + "\n";
        std::fs::write(path, &text).expect("manifest");
        crate::update::sign_beside(path, text.as_bytes());
    }

    fn normalize(value: &Value, install: &Path, backup: &Path) -> Value {
        let install = install.display().to_string();
        let backup = backup.display().to_string();
        walk(value, &install, &backup)
    }

    fn walk(value: &Value, install: &str, backup: &str) -> Value {
        match value {
            Value::String(text) => {
                for (root, golden) in [
                    (install, "/opt/yerly-xl"),
                    (backup, "/var/backups/yerly-xl"),
                ] {
                    if let Some(rest) = text.strip_prefix(root) {
                        return Value::String(format!("{golden}{}", rest.replace('\\', "/")));
                    }
                }
                value.clone()
            }
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|item| walk(item, install, backup))
                    .collect(),
            ),
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), walk(item, install, backup)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    fn golden_text(name: &str) -> &'static str {
        GOLDEN
            .iter()
            .find(|(action, _)| *action == name)
            .unwrap_or_else(|| panic!("no golden file for {name}"))
            .1
    }

    fn assert_golden(name: &str, value: &Value) {
        let text = serde_json::to_string_pretty(value).expect("pretty") + "\n";
        assert!(
            !text.contains("harbor-transport-"),
            "{name} still names a temporary folder"
        );
        assert_eq!(value["harbor"], VERSION, "{name}");
        if text == golden_text(name) {
            return;
        }
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/harbor-golden");
        std::fs::create_dir_all(&dir).expect("folder");
        let path = dir.join(format!("{name}.json"));
        std::fs::write(&path, &text).expect("write");
        golden_misses()
            .lock()
            .expect("misses")
            .push(name.to_string());
    }

    fn golden_misses() -> &'static std::sync::Mutex<Vec<String>> {
        static MISSES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        &MISSES
    }

    struct NotStarted;

    impl Program for NotStarted {
        fn output(&self, _argv: &[String]) -> Result<Output, std::io::Error> {
            panic!("ssh was started");
        }
    }

    struct Recorded {
        argv: RefCell<Vec<String>>,
        stdout: String,
        code: i32,
    }

    impl Program for &Recorded {
        fn output(&self, argv: &[String]) -> Result<Output, std::io::Error> {
            *self.argv.borrow_mut() = argv.to_vec();
            Ok(exited(self.code, &self.stdout))
        }
    }

    fn exited(code: i32, stdout: &str) -> Output {
        Output {
            status: super::test_status(code),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }
}
