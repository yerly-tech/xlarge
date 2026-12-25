//! The machine, behind a trait so a check can be tested without one.

use std::net::{IpAddr, TcpListener, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

/// What `/etc/os-release` says, or the little this build knows without it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OsInfo {
    /// The short name, such as `debian`.
    pub id: String,
    /// The name a person reads, such as `Debian GNU/Linux`.
    pub name: String,
    /// The release, such as `13`.
    pub version: String,
}

/// The machine's memory, now.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryInfo {
    /// Everything the machine has.
    pub total_bytes: u64,
    /// What is free enough to be given to something new.
    pub available_bytes: u64,
}

/// One filesystem's room.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiskInfo {
    /// The filesystem's size.
    pub total_bytes: u64,
    /// What is left to write.
    pub available_bytes: u64,
}

/// The machine as a check reads it. One method per fact, because a fake only
/// has to answer the facts its test asks about.
pub trait System {
    /// The operating system and its release.
    fn os(&self) -> OsInfo;
    /// How many processors are available.
    fn cpu_count(&self) -> u32;
    /// Memory now.
    fn memory(&self) -> MemoryInfo;
    /// Room on the filesystem holding `path`.
    fn disk(&self, path: &Path) -> DiskInfo;
    /// The wall clock.
    fn clock(&self) -> SystemTime;
    /// Whether a listening socket can be made on this port.
    fn port_free(&self, port: u16) -> bool;
    /// The process listening on `port`, when this machine can name it.
    /// A check that only cares whether the port is free leaves this empty.
    fn listener(&self, port: u16) -> Option<String> {
        let _ = port;
        None
    }
    /// The addresses a name answers with.
    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String>;
    /// `n` bytes from the operating system's random source.
    fn random_bytes(&self, n: usize) -> Vec<u8>;
    /// Whether this machine's services are run by systemd, which decides
    /// whether the nightly backup is a timer or a cron line (spec 147).
    fn has_systemd(&self) -> bool;
    /// Run a program and return its standard output, as `systemctl` is run.
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String>;
    /// How busy the processors are, 0 to 100. A fake answers the number its
    /// test drew. Linux reads the load average. macOS and Windows read
    /// `sysinfo`, and that sample is the one the status report carries into
    /// `status --json` and the MCP `status` tool.
    fn cpu_percent(&self) -> u8 {
        0
    }
    /// How many more bytes a day the data disk is gaining. Zero means the
    /// trend is not known yet, so the screen does not invent a "full in N
    /// days" line.
    fn disk_bytes_per_day(&self) -> u64 {
        0
    }
}

/// CPU percent from a load-average line (`0.18 0.10 0.05 1/200 1`).
/// One processor at 0.18 is 18. The number is capped at 100.
pub fn percent_from_loadavg(text: &str, cpus: u32) -> u8 {
    let Some(word) = text.split_whitespace().next() else {
        return 0;
    };
    let (whole, frac) = word.split_once('.').unwrap_or((word, "0"));
    let w: u32 = whole.parse().unwrap_or(0);
    let digits: String = frac.chars().take(2).collect();
    let padded = format!("{digits:0<2}");
    let frac_two: u32 = padded.parse().unwrap_or(0);
    let hundredths = w.saturating_mul(100).saturating_add(frac_two);
    let cpus = cpus.max(1);
    u8::try_from(hundredths / cpus).unwrap_or(100).min(100)
}

/// One sample of the processors and the memory. The home screen, `status
/// --json` and the MCP `status` tool all draw from this pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Live {
    /// Processors, 0 to 100.
    pub cpu_percent: u8,
    /// The machine's memory at the same moment.
    pub memory: MemoryInfo,
}

/// Where a [`Live`] sample comes from. A test uses [`FixedSource`].
pub trait LiveSource {
    /// Read one sample.
    fn read(&self) -> Live;
}

/// A sample a test chooses. `status` and the home screen then show that
/// sample and nothing from this machine.
#[derive(Debug, Clone, Copy)]
pub struct FixedSource {
    /// The sample `read` returns.
    pub live: Live,
}

impl LiveSource for FixedSource {
    fn read(&self) -> Live {
        self.live
    }
}

impl System for FixedSource {
    fn os(&self) -> OsInfo {
        OsInfo::default()
    }

    fn cpu_count(&self) -> u32 {
        1
    }

    fn memory(&self) -> MemoryInfo {
        self.live.memory
    }

    fn disk(&self, _path: &Path) -> DiskInfo {
        DiskInfo::default()
    }

    fn clock(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }

    fn port_free(&self, _port: u16) -> bool {
        true
    }

    fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>, String> {
        Ok(Vec::new())
    }

    fn random_bytes(&self, n: usize) -> Vec<u8> {
        vec![0; n]
    }

    fn has_systemd(&self) -> bool {
        false
    }

    fn run(&self, _program: &str, _args: &[&str]) -> Result<String, String> {
        Err("fixed source".to_string())
    }

    fn cpu_percent(&self) -> u8 {
        self.live.cpu_percent
    }
}

/// The machine `xlarge` is running on.
#[derive(Debug, Clone, Copy, Default)]
pub struct RealSystem;

impl System for RealSystem {
    fn os(&self) -> OsInfo {
        let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let field = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key))
                .map(|value| value.trim_matches('"').to_string())
                .unwrap_or_default()
        };
        if text.is_empty() {
            return OsInfo {
                id: std::env::consts::OS.to_string(),
                name: std::env::consts::OS.to_string(),
                version: std::env::consts::ARCH.to_string(),
            };
        }
        OsInfo {
            id: field("ID="),
            name: field("NAME="),
            version: field("VERSION_ID="),
        }
    }

    fn cpu_count(&self) -> u32 {
        std::thread::available_parallelism()
            .map(|count| count.get() as u32)
            .unwrap_or(1)
    }

    fn cpu_percent(&self) -> u8 {
        live_sample().cpu_percent
    }

    fn memory(&self) -> MemoryInfo {
        live_sample().memory
    }

    fn disk(&self, path: &Path) -> DiskInfo {
        // `df` reads the filesystem the way the kernel reports it, including a
        // filesystem mounted over the folder. An install folder that does not
        // exist yet is read from its nearest parent, which is what the person
        // is about to fill.
        let path = existing_ancestor(path);
        let output = std::process::Command::new("df")
            .arg("-Pk")
            .arg(&path)
            .output();
        let Ok(output) = output else {
            return DiskInfo::default();
        };
        if !output.status.success() {
            return DiskInfo::default();
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let line = text.lines().nth(1).unwrap_or_default();
        let mut fields = line.split_whitespace();
        let _filesystem = fields.next();
        let total = fields.next().and_then(|value| value.parse::<u64>().ok());
        let _used = fields.next();
        let available = fields.next().and_then(|value| value.parse::<u64>().ok());
        DiskInfo {
            total_bytes: total.unwrap_or(0) * 1024,
            available_bytes: available.unwrap_or(0) * 1024,
        }
    }

    fn clock(&self) -> SystemTime {
        SystemTime::now()
    }

    fn port_free(&self, port: u16) -> bool {
        TcpListener::bind(("0.0.0.0", port)).is_ok()
    }

    fn listener(&self, port: u16) -> Option<String> {
        named_listener(port)
    }

    fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, String> {
        let addresses = (host, 0)
            .to_socket_addrs()
            .map_err(|error| error.to_string())?;
        let mut ips: Vec<IpAddr> = addresses.map(|address| address.ip()).collect();
        ips.sort_unstable();
        ips.dedup();
        Ok(ips)
    }

    fn random_bytes(&self, n: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; n];
        getrandom::fill(&mut bytes).expect("the operating system's random source");
        bytes
    }

    fn has_systemd(&self) -> bool {
        // systemd's own documented sign: a machine booted by it has this
        // folder, and one that is not has not.
        Path::new("/run/systemd/system").is_dir()
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        crate::docker::run_program(program, args)
    }
}

/// Linux reads `/proc`. macOS and Windows share one `sysinfo` sample, so a
/// memory read and a CPU read inside the crate's update interval are the
/// same numbers.
fn live_sample() -> Live {
    #[cfg(target_os = "linux")]
    {
        Live {
            cpu_percent: linux_cpu_percent(),
            memory: linux_memory(),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        SysinfoSource.read()
    }
}

/// Load average, one sample, no second wait.
#[cfg(target_os = "linux")]
fn linux_cpu_percent() -> u8 {
    let text = std::fs::read_to_string("/proc/loadavg").unwrap_or_default();
    percent_from_loadavg(&text, RealSystem.cpu_count())
}

/// `MemTotal` and `MemAvailable`, in bytes.
#[cfg(target_os = "linux")]
fn linux_memory() -> MemoryInfo {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let kb = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key))
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|value| value.parse::<u64>().ok())
            .map(|value| value * 1024)
            .unwrap_or(0)
    };
    MemoryInfo {
        total_bytes: kb("MemTotal:"),
        available_bytes: kb("MemAvailable:"),
    }
}

/// macOS and Windows. The first read waits `MINIMUM_CPU_UPDATE_INTERVAL`
/// so the processor percent is a difference. Later reads inside that
/// interval return the same sample.
#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone, Copy, Default)]
struct SysinfoSource;

#[cfg(not(target_os = "linux"))]
impl LiveSource for SysinfoSource {
    fn read(&self) -> Live {
        cached_sysinfo()
    }
}

/// The last `sysinfo` sample. The lock is held across the first wait so two
/// callers do not each sleep and each keep a half-initialized system.
#[cfg(not(target_os = "linux"))]
struct SysinfoCache {
    machine: sysinfo::System,
    at: std::time::Instant,
    live: Live,
}

#[cfg(not(target_os = "linux"))]
fn cached_sysinfo() -> Live {
    use std::sync::Mutex;
    static CACHE: Mutex<Option<SysinfoCache>> = Mutex::new(None);
    let mut slot = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = std::time::Instant::now();
    if let Some(cached) = slot.as_mut() {
        if now.duration_since(cached.at) < sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            return cached.live;
        }
        cached
            .machine
            .refresh_memory_specifics(sysinfo::MemoryRefreshKind::nothing().with_ram());
        cached.machine.refresh_cpu_usage();
        cached.at = now;
        cached.live = live_of(&cached.machine);
        return cached.live;
    }
    let Ok(mut machine) = sysinfo::System::new_with_specifics(sysinfo_kind()) else {
        return Live {
            cpu_percent: 0,
            memory: MemoryInfo::default(),
        };
    };
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    machine.refresh_cpu_usage();
    let live = live_of(&machine);
    *slot = Some(SysinfoCache {
        machine,
        at: std::time::Instant::now(),
        live,
    });
    live
}

#[cfg(not(target_os = "linux"))]
fn sysinfo_kind() -> sysinfo::RefreshKind {
    sysinfo::RefreshKind::nothing()
        .with_cpu(sysinfo::CpuRefreshKind::nothing().with_usage())
        .with_memory(sysinfo::MemoryRefreshKind::nothing().with_ram())
}

#[cfg(not(target_os = "linux"))]
fn live_of(machine: &sysinfo::System) -> Live {
    Live {
        cpu_percent: percent_from_usage(machine.global_cpu_usage()),
        memory: MemoryInfo {
            total_bytes: machine.total_memory(),
            available_bytes: machine.available_memory(),
        },
    }
}

/// `sysinfo` reports a fraction. Non-finite and anything outside 0 to 100
/// become the ends. The rest is truncated, with no cast. Linux reads
/// /proc instead, so there only the test calls it.
#[cfg(any(not(target_os = "linux"), test))]
fn percent_from_usage(usage: f32) -> u8 {
    if !usage.is_finite() || usage <= 0.0 {
        return 0;
    }
    if usage >= 100.0 {
        return 100;
    }
    let mut percent = 0u8;
    let mut reached = 0.0f32;
    while percent < 100 && reached + 1.0 <= usage {
        percent += 1;
        reached += 1.0;
    }
    percent
}

/// Who is listening on `port`. Windows can say. Other systems leave it to a
/// test, which names the process itself.
fn named_listener(port: u16) -> Option<String> {
    #[cfg(windows)]
    {
        windows_listener(port)
    }
    #[cfg(not(windows))]
    {
        let _ = port;
        None
    }
}

/// `netstat` plus `tasklist`. IIS shows up as `w3wp.exe`.
#[cfg(windows)]
fn windows_listener(port: u16) -> Option<String> {
    let output = std::process::Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let needle = format!(":{port}");
    let mut pid = None;
    for line in text.lines() {
        let line = line.trim();
        if !line.contains(&needle) || !line.contains("LISTENING") {
            continue;
        }
        pid = line.split_whitespace().last().map(str::to_string);
        break;
    }
    let pid = pid?;
    let filter = format!("PID eq {pid}");
    let task = std::process::Command::new("tasklist")
        .args(["/FI", &filter, "/FO", "CSV", "/NH"])
        .output()
        .ok()?;
    if !task.status.success() {
        return Some(format!("pid {pid}"));
    }
    let csv = String::from_utf8_lossy(&task.stdout);
    let name = csv.split(',').next()?.trim().trim_matches('"').to_string();
    if name.is_empty() || name.starts_with("INFO:") {
        Some(format!("pid {pid}"))
    } else {
        Some(name)
    }
}

/// The first folder of `path` and its parents that exists, so `df` has
/// something to read before the install folder is made.
fn existing_ancestor(path: &Path) -> PathBuf {
    let mut candidate = path.to_path_buf();
    while !candidate.exists() {
        match candidate.parent() {
            Some(parent) if parent != candidate => candidate = parent.to_path_buf(),
            _ => return PathBuf::from("."),
        }
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_real_machine_answers() {
        let system = RealSystem;
        assert!(system.cpu_count() >= 1);
        assert!(!system.os().id.is_empty());
        assert_eq!(system.random_bytes(8).len(), 8);
        let memory = system.memory();
        #[cfg(not(target_os = "linux"))]
        assert!(
            memory.total_bytes > 0,
            "sysinfo reported no memory on this machine"
        );
        let _ = memory;
        let _ = system.cpu_percent();
        let _ = system.disk(Path::new("."));
    }

    #[test]
    fn a_usage_fraction_becomes_a_percent_without_a_cast() {
        assert_eq!(percent_from_usage(0.0), 0);
        assert_eq!(percent_from_usage(18.9), 18);
        assert_eq!(percent_from_usage(100.0), 100);
        assert_eq!(percent_from_usage(140.0), 100);
        assert_eq!(percent_from_usage(f32::NAN), 0);
    }

    #[test]
    fn a_load_of_a_fifth_of_one_processor_is_eighteen_percent() {
        assert_eq!(percent_from_loadavg("0.18 0.10 0.05 1/200 1", 1), 18);
        assert_eq!(percent_from_loadavg("1.50 0.80 0.40 2/200 9", 4), 37);
        assert_eq!(percent_from_loadavg("", 4), 0);
        assert_eq!(percent_from_loadavg("10.00", 1), 100);
    }

    #[test]
    fn an_unknown_folder_is_read_from_its_parent() {
        let parent = existing_ancestor(Path::new("/definitely/not/here"));
        assert!(parent.exists());
        assert_eq!(existing_ancestor(Path::new(".")), PathBuf::from("."));
    }
}
