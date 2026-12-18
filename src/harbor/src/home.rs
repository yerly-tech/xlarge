//! The home screen's eight lines, and the live numbers under them.
//!
//! The lines are built from the same [`StatusReport`] that `xlarge status
//! --json` prints, so the terminal, the command and MCP cannot disagree about
//! whether the server is up or how full the disk is. The health door and the
//! operating system fill the numbers a log does not have. A test stands in
//! for both.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::Error;
use crate::plan::Language;
use crate::status::{ServiceStatus, StatusReport};
use crate::strings;
use crate::system::DiskInfo;

/// The file a scheduled update is written to, beside the install. Cancelling
/// deletes it. It is not started until something sets `started`, and until
/// then one key removes it.
pub const TONIGHT_FILE: &str = "update-tonight.json";

/// When tonight's update runs, in the clock the screen shows. 03:00 is the
/// default (decided 2026-11-12).
pub const TONIGHT_AT: &str = "03:00";

const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// A scheduled install that has not started. Home and Update both read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tonight {
    /// The release that will be installed.
    pub version: String,
    /// The clock time, `03:00`.
    pub at: String,
    /// Set once the install has begun. Cancel is refused after that.
    pub started: bool,
}

impl Tonight {
    /// Tonight at 03:00, not started.
    pub fn at_three(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            at: TONIGHT_AT.to_string(),
            started: false,
        }
    }
}

/// Write the schedule. Nothing is installed.
pub fn save_tonight(dir: &Path, tonight: &Tonight) -> Result<(), Error> {
    let path = dir.join(TONIGHT_FILE);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|source| Error::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let text = serde_json::to_string_pretty(tonight)? + "\n";
    std::fs::write(&path, text).map_err(|source| Error::Io { path, source })
}

/// The schedule, when one was written and it still parses.
pub fn load_tonight(dir: &Path) -> Option<Tonight> {
    let text = std::fs::read_to_string(dir.join(TONIGHT_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Remove the schedule. A missing file is already cancelled.
pub fn clear_tonight(dir: &Path) -> Result<(), Error> {
    let path = dir.join(TONIGHT_FILE);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(Error::Io { path, source }),
    }
}

/// Symbol plus a word. Colour is drawn beside this, never instead of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mark {
    /// Fine.
    #[default]
    Ok,
    /// Worth a look.
    Warn,
    /// Broken.
    Bad,
    /// A release is waiting and nothing is scheduled.
    New,
    /// Something is scheduled.
    Plan,
    /// A fact, not a fault.
    Info,
}

impl Mark {
    /// The dictionary code, symbol included.
    pub fn code(self) -> &'static str {
        match self {
            Mark::Ok => "harbor.mark.ok",
            Mark::Warn => "harbor.mark.warn",
            Mark::Bad => "harbor.mark.bad",
            Mark::New => "harbor.mark.new",
            Mark::Plan => "harbor.mark.plan",
            Mark::Info => "harbor.mark.info",
        }
    }

    /// The symbol and the word, in the language the screen speaks.
    pub fn word(self, language: Language) -> String {
        strings::say(language, self.code(), &[])
    }
}

/// What the server's health door answered, beyond the word `ok`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DoorReading {
    /// The door answered.
    pub reachable: bool,
    /// The database's name, such as `SurrealDB`.
    pub database: String,
    /// The database's version. Empty when the door did not say.
    pub version: String,
    /// How long the door took, in milliseconds.
    pub response_ms: u32,
    /// How long the server has been up, in seconds.
    pub uptime_secs: u64,
    /// The name HTTPS is serving.
    pub https_host: String,
    /// What terminates TLS. `Caddy` on every path this slice ships.
    pub https_front: String,
    /// Days until the certificate expires.
    pub certificate_days: Option<u32>,
    /// When the next renewal is tried, `03:00`.
    pub renew_at: String,
    /// The last renewal did not succeed.
    pub renewal_failed: bool,
    /// Requests the server counted in the last minute.
    pub requests_per_min: u32,
    /// Requests slower than the server's own limit.
    pub slow_requests: u32,
    /// Sessions still open.
    pub open_sessions: u32,
}

impl Default for DoorReading {
    fn default() -> Self {
        Self {
            reachable: false,
            database: "SurrealDB".into(),
            version: String::new(),
            response_ms: 0,
            uptime_secs: 0,
            https_host: String::new(),
            https_front: "Caddy".into(),
            certificate_days: None,
            renew_at: TONIGHT_AT.into(),
            renewal_failed: false,
            requests_per_min: 0,
            slow_requests: 0,
            open_sessions: 0,
        }
    }
}

/// The health door. A test returns a fixed reading. The real door is a short
/// read of `/health` on this machine, and it does not scrape a log.
pub trait HealthDoor {
    /// Read the door once.
    fn read(&self) -> DoorReading;
}

/// A door that was not asked. The screen then shows what the status report
/// already knows.
#[derive(Debug, Default, Clone, Copy)]
pub struct SilentDoor;

impl HealthDoor for SilentDoor {
    fn read(&self) -> DoorReading {
        DoorReading::default()
    }
}

/// A door a test fills in.
#[derive(Debug, Clone)]
pub struct FixedDoor(pub DoorReading);

impl HealthDoor for FixedDoor {
    fn read(&self) -> DoorReading {
        self.0.clone()
    }
}

/// `GET /health` on the loopback, with a short timeout so a closed port does
/// not hold the screen.
#[derive(Debug, Clone)]
pub struct LoopbackDoor {
    /// `127.0.0.1:80`. Caddy routes `/health` to the server.
    pub address: String,
    /// How long to wait, in milliseconds.
    pub timeout_ms: u64,
}

impl Default for LoopbackDoor {
    fn default() -> Self {
        Self {
            address: "127.0.0.1:80".into(),
            timeout_ms: 400,
        }
    }
}

impl HealthDoor for LoopbackDoor {
    fn read(&self) -> DoorReading {
        let timeout = Duration::from_millis(self.timeout_ms);
        match http_get(&self.address, timeout) {
            Some((ms, body)) => parse_health(&body, ms),
            None => DoorReading::default(),
        }
    }
}

fn http_get(address: &str, timeout: Duration) -> Option<(u32, String)> {
    let sock: SocketAddr = address.parse().ok()?;
    let start = std::time::Instant::now();
    let mut stream = TcpStream::connect_timeout(&sock, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    stream
        .write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf);
    let ms = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
    Some((ms, String::from_utf8_lossy(&buf).into_owned()))
}

/// Read a `/health` body. Plain `ok` means the door is up and the counters
/// were not in the answer. A JSON object fills the counters the screen draws.
pub fn parse_health(body: &str, elapsed_ms: u32) -> DoorReading {
    let payload = body.split("\r\n\r\n").nth(1).unwrap_or(body).trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(payload)
        && value.is_object()
    {
        return reading_from_json(&value, elapsed_ms);
    }
    if payload.split_whitespace().any(|word| word == "ok") || payload.ends_with("ok") {
        return DoorReading {
            reachable: true,
            response_ms: elapsed_ms,
            ..DoorReading::default()
        };
    }
    DoorReading::default()
}

fn reading_from_json(value: &serde_json::Value, elapsed_ms: u32) -> DoorReading {
    let mut reading = DoorReading {
        reachable: true,
        response_ms: elapsed_ms,
        ..DoorReading::default()
    };
    if let Some(name) = value.get("database").and_then(|v| v.as_str()) {
        reading.database = name.to_string();
    }
    if let Some(version) = value.get("version").and_then(|v| v.as_str()) {
        reading.version = version.to_string();
    }
    if let Some(ms) = value.get("response_ms").and_then(|v| v.as_u64()) {
        reading.response_ms = u32::try_from(ms).unwrap_or(u32::MAX);
    }
    if let Some(uptime) = value.get("uptime_secs").and_then(|v| v.as_u64()) {
        reading.uptime_secs = uptime;
    }
    if let Some(host) = value.get("https_host").and_then(|v| v.as_str()) {
        reading.https_host = host.to_string();
    }
    if let Some(days) = value.get("certificate_days").and_then(|v| v.as_u64()) {
        reading.certificate_days = Some(u32::try_from(days).unwrap_or(u32::MAX));
    }
    if let Some(at) = value.get("renew_at").and_then(|v| v.as_str()) {
        reading.renew_at = at.to_string();
    }
    reading.renewal_failed = value
        .get("renewal_failed")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    reading.requests_per_min = value
        .get("requests_per_min")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    reading.slow_requests = value
        .get("slow_requests")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    reading.open_sessions = value
        .get("open_sessions")
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0);
    reading
}

/// One backup the home line names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupAt {
    /// When it was taken.
    pub at: DateTime<Utc>,
    /// How large it is.
    pub bytes: u64,
    /// Where it was written, as a person reads it.
    pub target: String,
}

/// The plan box. The same fields an MCP plan carries: steps, what changes,
/// how to undo it, and the risk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownPlan {
    /// The box's title, without the word Plan.
    pub title: String,
    /// What will happen, in order.
    pub steps: Vec<String>,
    /// How it can be undone.
    pub undo: String,
    /// Why it is worth doing.
    pub why: String,
    /// What changes.
    pub changes: String,
}

impl ShownPlan {
    /// The offer `apply` would be given. The steps are these steps.
    pub fn offer(&self, action: &str, fingerprint: &str) -> crate::approval::Offer {
        crate::approval::Offer {
            action: action.to_string(),
            steps: self.steps.clone(),
            changes: self.changes.clone(),
            undo: self.undo.clone(),
            risk: self.why.clone(),
            fingerprint: fingerprint.to_string(),
            token: None,
        }
    }
}

/// One of the eight lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeRow {
    /// Symbol and word.
    pub mark: Mark,
    /// The part, already translated.
    pub label: String,
    /// What was read.
    pub detail: String,
    /// A key hint, or empty.
    pub hint: String,
}

impl HomeRow {
    /// The line as the draft draws it. The detail starts at column 32.
    pub fn text(&self, language: Language) -> String {
        let mut line = format!(
            " {:<10}{:<21}{}",
            self.mark.word(language),
            self.label,
            self.detail
        );
        if !self.hint.is_empty() {
            // A short detail keeps the hint on one column. A long detail
            // keeps at least five spaces, which is where the draft puts it.
            let at_least = line.chars().count() + 5;
            let target = 56.max(at_least);
            while line.chars().count() < target {
                line.push(' ');
            }
            line.push_str(&self.hint);
        }
        line
    }
}

/// The eight lines and the two live lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Database, server, HTTPS, certificate, last backup, verified backup,
    /// update, disk. Eight, in that order.
    pub rows: Vec<HomeRow>,
    /// CPU, requests, sessions.
    pub cpu_line: String,
    /// Memory, slow requests, disk growth.
    pub memory_line: String,
}

/// What the picture is drawn from. The status report is the one `--json` prints.
pub struct Input<'a> {
    /// The screen's language.
    pub language: Language,
    /// The stack, as `status` read it.
    pub status: &'a StatusReport,
    /// The health door.
    pub door: &'a DoorReading,
    /// Now, so "today" is a date and not a guess.
    pub now: DateTime<Utc>,
    /// The newest backup, when there is one.
    pub backup: Option<&'a BackupAt>,
    /// Days since a backup was last opened and counted.
    pub verified_days: Option<u32>,
    /// A release that is ready and not installed.
    pub ready: Option<&'a str>,
    /// Tonight's update, when one is scheduled.
    pub scheduled: Option<&'a Tonight>,
    /// CPU percent from the operating system.
    pub cpu_percent: u8,
    /// Twelve bar heights, 0 to 7.
    pub cpu_levels: &'a [u8],
    /// Twelve bar heights for memory.
    pub memory_levels: &'a [u8],
    /// Bytes the disk gains in a day. Zero hides the "full in N days" clause.
    pub disk_per_day: u64,
}

/// Draw the eight lines from one status report and one door reading.
pub fn picture(input: &Input<'_>) -> Picture {
    let language = input.language;
    let rows = vec![
        database_row(input),
        server_row(input),
        https_row(input),
        certificate_row(input),
        backup_row(input),
        verified_row(input),
        update_row(input),
        disk_row(input),
    ];
    Picture {
        rows,
        cpu_line: cpu_line(language, input),
        memory_line: memory_line(language, input),
    }
}

/// Whether the named service is doing its job. Missing is not healthy.
pub fn service_healthy(report: &StatusReport, name: &str) -> bool {
    service(report, name).is_some_and(|service| service.healthy)
}

fn service<'a>(report: &'a StatusReport, name: &str) -> Option<&'a ServiceStatus> {
    report
        .services
        .iter()
        .find(|service| service.service == name)
}

fn database_row(input: &Input<'_>) -> HomeRow {
    // A database the status report names uses that report's bit, which is the
    // bit `--json` prints. The door is the fallback when status has no row.
    let healthy = if service(input.status, "database").is_some() {
        service_healthy(input.status, "database")
    } else {
        input.door.reachable
    };
    let detail = if !input.door.version.is_empty() {
        strings::say(
            input.language,
            "harbor.home.db_detail",
            &[
                ("name", input.door.database.as_str()),
                ("version", input.door.version.as_str()),
                ("ms", &input.door.response_ms.to_string()),
            ],
        )
    } else if healthy {
        strings::say(input.language, "harbor.home.server_up", &[("uptime", "")])
    } else {
        strings::say(input.language, "harbor.home.server_down", &[])
    };
    HomeRow {
        mark: if healthy { Mark::Ok } else { Mark::Bad },
        label: strings::say(input.language, "harbor.home.database", &[]),
        detail,
        hint: String::new(),
    }
}

fn server_row(input: &Input<'_>) -> HomeRow {
    let healthy = service_healthy(input.status, "server");
    let detail = if healthy {
        strings::say(
            input.language,
            "harbor.home.server_up",
            &[("uptime", &uptime(input.language, input.door.uptime_secs))],
        )
    } else {
        strings::say(input.language, "harbor.home.server_down", &[])
    };
    HomeRow {
        mark: if healthy { Mark::Ok } else { Mark::Bad },
        label: strings::say(input.language, "harbor.home.server", &[]),
        detail,
        hint: String::new(),
    }
}

fn https_row(input: &Input<'_>) -> HomeRow {
    let healthy = service_healthy(input.status, "caddy");
    let host = if input.door.https_host.is_empty() {
        "—"
    } else {
        input.door.https_host.as_str()
    };
    let detail = if healthy {
        strings::say(
            input.language,
            "harbor.home.https_detail",
            &[("host", host), ("front", input.door.https_front.as_str())],
        )
    } else {
        strings::say(input.language, "harbor.home.server_down", &[])
    };
    HomeRow {
        mark: if healthy { Mark::Ok } else { Mark::Bad },
        label: strings::say(input.language, "harbor.home.https", &[]),
        detail,
        hint: String::new(),
    }
}

fn certificate_row(input: &Input<'_>) -> HomeRow {
    let (mark, detail) = match input.door.certificate_days {
        Some(days) => {
            let mark = if days < 14 { Mark::Warn } else { Mark::Ok };
            let detail = strings::say(
                input.language,
                "harbor.home.cert_detail",
                &[
                    ("days", &days.to_string()),
                    ("at", input.door.renew_at.as_str()),
                ],
            );
            (mark, detail)
        }
        None => (
            Mark::Info,
            strings::say(input.language, "harbor.home.verified_none", &[]),
        ),
    };
    HomeRow {
        mark,
        label: strings::say(input.language, "harbor.home.certificate", &[]),
        detail,
        hint: String::new(),
    }
}

fn backup_row(input: &Input<'_>) -> HomeRow {
    let Some(backup) = input.backup else {
        return HomeRow {
            mark: Mark::Warn,
            label: strings::say(input.language, "harbor.home.last_backup", &[]),
            detail: strings::say(input.language, "harbor.home.backup_none", &[]),
            hint: String::new(),
        };
    };
    let time = backup.at.format("%H:%M").to_string();
    let size = format!("{} GB", gigabytes(input.language, backup.bytes));
    let detail = if same_day(input.now, backup.at) {
        strings::say(
            input.language,
            "harbor.home.backup_today",
            &[
                ("time", &time),
                ("size", &size),
                ("target", backup.target.as_str()),
            ],
        )
    } else {
        strings::say(
            input.language,
            "harbor.home.backup_on",
            &[
                ("date", &backup.at.format("%d.%m.%Y").to_string()),
                ("time", &time),
                ("size", &size),
                ("target", backup.target.as_str()),
            ],
        )
    };
    HomeRow {
        mark: Mark::Ok,
        label: strings::say(input.language, "harbor.home.last_backup", &[]),
        detail,
        hint: String::new(),
    }
}

fn verified_row(input: &Input<'_>) -> HomeRow {
    let (mark, detail, hint) = match input.verified_days {
        Some(days) if days > 7 => (
            Mark::Warn,
            strings::say(
                input.language,
                "harbor.home.verified_age",
                &[("days", &days.to_string())],
            ),
            strings::say(input.language, "harbor.home.verify_hint", &[]),
        ),
        Some(days) => (
            Mark::Ok,
            strings::say(
                input.language,
                "harbor.home.verified_age",
                &[("days", &days.to_string())],
            ),
            String::new(),
        ),
        None => (
            Mark::Warn,
            strings::say(input.language, "harbor.home.verified_none", &[]),
            strings::say(input.language, "harbor.home.verify_hint", &[]),
        ),
    };
    HomeRow {
        mark,
        label: strings::say(input.language, "harbor.home.verified", &[]),
        detail,
        hint,
    }
}

fn update_row(input: &Input<'_>) -> HomeRow {
    let label = strings::say(input.language, "harbor.home.update", &[]);
    if let Some(tonight) = input.scheduled {
        return HomeRow {
            mark: Mark::Plan,
            label,
            detail: strings::say(
                input.language,
                "harbor.home.update_tonight",
                &[("version", tonight.version.as_str())],
            ),
            hint: strings::say(input.language, "harbor.home.cancel_hint", &[]),
        };
    }
    if let Some(version) = input.ready {
        return HomeRow {
            mark: Mark::New,
            label,
            detail: strings::say(
                input.language,
                "harbor.home.update_ready",
                &[("version", version)],
            ),
            hint: String::new(),
        };
    }
    HomeRow {
        mark: Mark::Ok,
        label,
        detail: strings::say(input.language, "harbor.home.update_current", &[]),
        hint: String::new(),
    }
}

fn disk_row(input: &Input<'_>) -> HomeRow {
    let percent = disk_percent(&input.status.disk);
    let days = full_in_days(input.status.disk.available_bytes, input.disk_per_day);
    let detail = match days {
        Some(days) => strings::say(
            input.language,
            "harbor.home.disk_trend",
            &[
                ("percent", &percent.to_string()),
                ("days", &days.to_string()),
            ],
        ),
        None => strings::say(
            input.language,
            "harbor.home.disk_now",
            &[("percent", &percent.to_string())],
        ),
    };
    HomeRow {
        mark: if percent >= 85 { Mark::Warn } else { Mark::Ok },
        label: strings::say(input.language, "harbor.home.disk", &[]),
        detail,
        hint: String::new(),
    }
}

/// Used percent. An empty disk is 0, not a division by zero.
pub fn disk_percent(disk: &DiskInfo) -> u8 {
    if disk.total_bytes == 0 {
        return 0;
    }
    let used = disk.total_bytes.saturating_sub(disk.available_bytes);
    let percent = used.saturating_mul(100) / disk.total_bytes;
    u8::try_from(percent).unwrap_or(100).min(100)
}

/// Days until `available` is gone at `per_day` bytes. Zero growth is unknown.
pub fn full_in_days(available: u64, per_day: u64) -> Option<u64> {
    available.checked_div(per_day)
}

fn uptime(language: Language, secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3_600;
    strings::say(
        language,
        "harbor.home.uptime",
        &[("days", &days.to_string()), ("hours", &hours.to_string())],
    )
}

fn same_day(now: DateTime<Utc>, at: DateTime<Utc>) -> bool {
    now.date_naive() == at.date_naive()
}

/// One decimal of a decimal gigabyte. A whole number drops the fraction,
/// which is how 16 stays `16` and 5.1 stays `5,1`.
pub fn gigabytes(language: Language, bytes: u64) -> String {
    let tenths = (u128::from(bytes)
        .saturating_mul(10)
        .saturating_add(500_000_000))
        / 1_000_000_000;
    let whole = tenths / 10;
    let frac = tenths % 10;
    if frac == 0 {
        format!("{whole}")
    } else {
        let sep = if language == Language::Tr { ',' } else { '.' };
        format!("{whole}{sep}{frac}")
    }
}

/// Twelve block characters. A height past 7 is the tallest block.
pub fn bars(levels: &[u8]) -> String {
    levels
        .iter()
        .map(|level| BLOCKS[(*level as usize).min(BLOCKS.len() - 1)])
        .collect()
}

fn cpu_line(language: Language, input: &Input<'_>) -> String {
    let bar = bars(input.cpu_levels);
    let label = strings::say(language, "harbor.home.cpu", &[]);
    let rpm_label = strings::say(language, "harbor.home.rpm", &[]);
    let sessions = strings::say(language, "harbor.home.sessions", &[]);
    format!(
        " {label:<10}{bar}  {percent:>2} %        {rpm_label:<13}{rpm}     {sessions}  {open}",
        percent = input.cpu_percent,
        rpm = input.door.requests_per_min,
        open = input.door.open_sessions,
    )
}

fn memory_line(language: Language, input: &Input<'_>) -> String {
    let bar = bars(input.memory_levels);
    let label = strings::say(language, "harbor.home.memory", &[]);
    let slow_label = strings::say(language, "harbor.home.slow", &[]);
    let growth_label = strings::say(language, "harbor.home.growth", &[]);
    let used = input
        .status
        .memory
        .total_bytes
        .saturating_sub(input.status.memory.available_bytes);
    let used_text = format!(
        "{}/{} GB",
        gigabytes(language, used),
        gigabytes(language, input.status.memory.total_bytes)
    );
    let per_day = strings::say(language, "harbor.home.per_day", &[]);
    let growth = format!("+{} GB{per_day}", gigabytes(language, input.disk_per_day));
    format!(
        " {label:<10}{bar}  {used_text:<12}{slow_label:<15}{slow}     {growth_label}  {growth}",
        slow = input.door.slow_requests,
    )
}

/// The update plan the Update screen shows before a yes. A failed health
/// check puts the backup back; `xlarge rollback` is the same path by hand.
pub fn update_plan(language: Language, from: &str, to: &str) -> ShownPlan {
    ShownPlan {
        title: strings::say(language, "harbor.plan.plain", &[]),
        steps: vec![
            strings::say(language, "harbor.update.step1", &[]),
            strings::say(language, "harbor.update.step2", &[]),
            strings::say(language, "harbor.update.step3", &[("version", to)]),
            strings::say(language, "harbor.update.step4", &[("from", from)]),
        ],
        undo: strings::say(language, "harbor.update.step4", &[("from", from)]),
        why: strings::say(language, "harbor.update.downtime", &[]),
        changes: strings::say(language, "harbor.update.downtime", &[]),
    }
}

/// Where a tonight file would be written. Exposed so a test can point at a
/// folder it created.
pub fn tonight_path(dir: &Path) -> PathBuf {
    dir.join(TONIGHT_FILE)
}

/// Seconds since the epoch for a UTC wall time. Unknown dates are 0.
pub fn unix_utc(year: i32, month: u32, day: u32, hour: u32, min: u32, sec: u32) -> i64 {
    Utc.with_ymd_and_hms(year, month, day, hour, min, sec)
        .single()
        .map(|time| time.timestamp())
        .unwrap_or(0)
}

/// The UTC moment `secs` names. A value this crate cannot place is now.
pub fn time_from_unix(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).unwrap_or_else(Utc::now)
}

/// A machine clock as UTC.
pub fn time_from_system(clock: std::time::SystemTime) -> DateTime<Utc> {
    DateTime::<Utc>::from(clock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::ServiceStatus;
    use crate::system::{DiskInfo, LiveSource, MemoryInfo};
    use chrono::TimeZone;
    use std::path::Path;

    fn healthy(name: &str) -> ServiceStatus {
        ServiceStatus {
            service: name.into(),
            state: "running".into(),
            health: Some("healthy".into()),
            image: String::new(),
            healthy: true,
        }
    }

    fn draft_input() -> (StatusReport, DoorReading, BackupAt, Tonight) {
        let status = StatusReport {
            install_dir: PathBuf::from("/opt/yerly-xl"),
            services: vec![healthy("database"), healthy("server"), healthy("caddy")],
            disk: DiskInfo {
                // 61% full, and 56 GB free at 0.4 GB/day is 140 days.
                total_bytes: 143_589_743_590,
                available_bytes: 56_000_000_000,
            },
            memory: MemoryInfo {
                total_bytes: 16_000_000_000,
                available_bytes: 10_900_000_000,
            },
            cpu_percent: 0,
            error: None,
        };
        let door = DoorReading {
            reachable: true,
            database: "SurrealDB".into(),
            version: "4.1.2".into(),
            response_ms: 3,
            uptime_secs: 6 * 86_400 + 4 * 3_600,
            https_host: "xl.ornek-lab.com.tr".into(),
            https_front: "Caddy".into(),
            certificate_days: Some(11),
            renew_at: "03:00".into(),
            renewal_failed: true,
            requests_per_min: 412,
            slow_requests: 2,
            open_sessions: 37,
        };
        let backup = BackupAt {
            at: chrono::Utc.with_ymd_and_hms(2026, 11, 12, 2, 0, 0).unwrap(),
            bytes: 1_800_000_000,
            target: "\\\\nas01\\xlarge".into(),
        };
        let tonight = Tonight::at_three("26.11.5");
        (status, door, backup, tonight)
    }

    #[test]
    fn the_eight_lines_are_the_ones_the_owner_approved() {
        let (status, door, backup, tonight) = draft_input();
        let now = chrono::Utc
            .with_ymd_and_hms(2026, 11, 12, 8, 41, 0)
            .unwrap();
        let cpu = [0, 1, 1, 2, 1, 1, 4, 2, 1, 1, 1, 0];
        let memory = [2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 3, 3];
        let drawn = picture(&Input {
            language: Language::Tr,
            status: &status,
            door: &door,
            now,
            backup: Some(&backup),
            verified_days: Some(9),
            ready: Some("26.11.5"),
            scheduled: Some(&tonight),
            cpu_percent: 18,
            cpu_levels: &cpu,
            memory_levels: &memory,
            disk_per_day: 400_000_000,
        });
        let lines: Vec<String> = drawn
            .rows
            .iter()
            .map(|row| row.text(Language::Tr))
            .collect();
        // turkish-on-purpose: the home screen drawn in Turkish is what is checked.
        let expected = [
            " ✓ iyi     Veritabanı           SurrealDB 4.1.2 · yanıt 3 ms",
            " ✓ iyi     Sunucu               çalışıyor · 6 gün 4 saat",
            " ✓ iyi     HTTPS                xl.ornek-lab.com.tr · Caddy",
            " ! dikkat  Sertifika            11 gün sonra bitiyor · yenileme denenecek 03:00",
            " ✓ iyi     Son yedek            bugün 02:00 · 1,8 GB · \\\\nas01\\xlarge",
            " ! dikkat  Son doğrulanan yedek 9 gün önce              [d] şimdi doğrula",
            " ⏲ plan    Güncelleme           26.11.5 bu gece 03:00     [i] iptal et",
            " ✓ iyi     Disk                 %61 dolu · bu hızla ~140 günde dolar",
        ];
        assert_eq!(lines, expected);
        assert_eq!(
            drawn.cpu_line,
            " İşlemci   ▁▂▂▃▂▂▅▃▂▂▂▁  18 %        İstek/dk     412     Açık oturum  37"
        );
        assert_eq!(
            drawn.memory_line,
            " Bellek    ▃▃▃▃▄▄▄▄▄▄▄▄  5,1/16 GB   Yavaş istek    2     Disk artışı  +0,4 GB/gün"
        );
        assert!(lines.iter().all(|line| {
            line.contains("✓")
                || line.contains('!')
                || line.contains('✗')
                || line.contains('⏲')
                || line.contains("↑")
                || line.contains("i ")
        }));
    }

    /// One fake sample is the home line and the JSON `status --json` and the
    /// MCP `status` tool both print (`action_json`).
    #[test]
    fn a_fake_source_is_the_home_line_and_the_status_json() {
        let source = crate::system::FixedSource {
            live: crate::system::Live {
                cpu_percent: 18,
                memory: MemoryInfo {
                    total_bytes: 8_000_000_000,
                    available_bytes: 2_000_000_000,
                },
            },
        };
        let report = crate::status::run(
            &crate::fake::FakeDocker::default(),
            &source,
            Path::new("/opt/yerly-xl"),
        );
        assert_eq!(report.cpu_percent, source.read().cpu_percent);
        assert_eq!(report.memory, source.read().memory);
        let json = crate::transport::action_json(&report).expect("json");
        assert_eq!(json["cpu_percent"].as_u64(), Some(18));
        assert_eq!(json["memory"]["total_bytes"].as_u64(), Some(8_000_000_000));
        assert_eq!(
            json["memory"]["available_bytes"].as_u64(),
            Some(2_000_000_000)
        );
        let now = chrono::Utc
            .with_ymd_and_hms(2026, 11, 12, 8, 41, 0)
            .unwrap();
        let drawn = picture(&Input {
            language: Language::En,
            status: &report,
            door: &DoorReading::default(),
            now,
            backup: None,
            verified_days: None,
            ready: None,
            scheduled: None,
            cpu_percent: report.cpu_percent,
            cpu_levels: &[],
            memory_levels: &[],
            disk_per_day: 0,
        });
        assert!(drawn.cpu_line.contains("18"), "{}", drawn.cpu_line);
        assert!(
            drawn.memory_line.contains("6/8 GB"),
            "{}",
            drawn.memory_line
        );
    }

    #[test]
    fn an_unhealthy_server_is_a_word_and_the_same_bit_as_the_report() {
        let (mut status, door, backup, tonight) = draft_input();
        status.services[1].healthy = false;
        status.services[1].state = "exited".into();
        let now = chrono::Utc
            .with_ymd_and_hms(2026, 11, 12, 8, 41, 0)
            .unwrap();
        let drawn = picture(&Input {
            language: Language::En,
            status: &status,
            door: &door,
            now,
            backup: Some(&backup),
            verified_days: Some(1),
            ready: None,
            scheduled: Some(&tonight),
            cpu_percent: 0,
            cpu_levels: &[],
            memory_levels: &[],
            disk_per_day: 0,
        });
        assert_eq!(drawn.rows[1].mark, Mark::Bad);
        assert!(!service_healthy(&status, "server"));
        assert!(service_healthy(
            &StatusReport {
                services: vec![healthy("server")],
                ..status.clone()
            },
            "server"
        ));
        let text = drawn.rows[1].text(Language::En);
        assert!(text.contains("problem"), "{text}");
        assert!(text.contains("not running"), "{text}");
    }

    #[test]
    fn plain_ok_is_a_door_that_answered_and_json_fills_the_counters() {
        let plain = parse_health("HTTP/1.0 200 OK\r\n\r\nok", 4);
        assert!(plain.reachable);
        assert_eq!(plain.response_ms, 4);
        assert!(plain.version.is_empty());
        let rich = parse_health(
            r#"{"database":"SurrealDB","version":"4.1.2","requests_per_min":412,"slow_requests":2,"open_sessions":37,"uptime_secs":532800}"#,
            3,
        );
        assert_eq!(rich.version, "4.1.2");
        assert_eq!(rich.requests_per_min, 412);
        assert_eq!(rich.open_sessions, 37);
    }

    #[test]
    fn a_schedule_is_a_file_until_it_is_cancelled() {
        let dir = std::env::temp_dir().join(format!(
            "harbor-tonight-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        assert!(load_tonight(&dir).is_none());
        save_tonight(&dir, &Tonight::at_three("26.11.5")).expect("save");
        let loaded = load_tonight(&dir).expect("loaded");
        assert_eq!(loaded.version, "26.11.5");
        assert!(!loaded.started);
        assert_eq!(loaded.at, "03:00");
        clear_tonight(&dir).expect("clear");
        assert!(load_tonight(&dir).is_none());
        clear_tonight(&dir).expect("clear again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_update_plan_names_the_rollback_and_matches_its_offer() {
        let plan = update_plan(Language::Tr, "26.11.4", "26.11.5");
        let offer = plan.offer("update", "same");
        assert_eq!(offer.steps, plan.steps);
        assert!(plan.steps[3].contains("26.11.4"), "{}", plan.steps[3]);
        // turkish-on-purpose: the Turkish plan's health-check step is what is checked.
        assert!(plan.steps.iter().any(|step| step.contains("Sağlık")));
        let _ = Path::new(".");
    }
}
