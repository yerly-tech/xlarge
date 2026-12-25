//! Whether this process can do its work.
//!
//! `/health` is what a monitor asks. Caddy routes that path to the server and
//! does not probe on its own. The container healthcheck runs `xlarge-server health`,
//! a GET of `/health` on the loopback. The watchdog counts a container
//! unhealthy when that check fails, and `server-alarms` e-mails on that
//! count. The watchdog does not restart a container for being unhealthy
//! (`restart: unless-stopped` restarts only a process that has exited), so a
//! cheap liveness path would hide a server that cannot serve. There is none.
//!
//! A read that does not finish, a scratch write that fails, or a data volume
//! with less free space than the configured floor each answer 503. Answering
//! `ok` while a write cannot land is the failure this exists to stop.

use std::future::Future;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use xlarge_platform::db::Db;

/// How long a read or a scratch write may take.
///
/// Short enough that `xlarge-server health`, which reads for eight seconds, receives
/// the 503 rather than giving up on a silent database. The two steps run one
/// after the other and stay inside the container healthcheck's ten seconds.
/// A check is not tried again here: the watchdog asks on its own interval,
/// and a second try would hide the failure it is there to see.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Free space the data volume must still have when the setting is unset.
///
/// 256 MiB, the same unit as the upload limits (`1024 * 1024`). Under that, a
/// large file cannot land and a database that shares the disk is close to
/// refusing writes. `XLARGE_MIN_FREE_MB=0` lifts the floor. The setting is
/// the override, so raising it is a line in the stack, not a code change.
pub const DEFAULT_MIN_FREE_BYTES: u64 = 256 * 1024 * 1024;

pub const READ_FAILED: &str = "the database does not answer";
pub const WRITE_FAILED: &str = "the database refuses a write";
pub const DISK_LOW: &str = "the data volume is nearly full";
pub const DISK_UNREADABLE: &str = "the data volume cannot be read";

static MIN_FREE: OnceLock<u64> = OnceLock::new();

/// The floor read at boot. A second call keeps the first, as the other
/// settings of the process do.
pub fn set_min_free(bytes: u64) {
    MIN_FREE.set(bytes).ok();
}

/// The floor, or 256 MiB when nothing set one.
pub fn min_free() -> u64 {
    MIN_FREE.get().copied().unwrap_or(DEFAULT_MIN_FREE_BYTES)
}

/// `XLARGE_MIN_FREE_MB`: a whole number of megabytes, empty for the default.
pub fn min_free_bytes(setting: Option<&str>) -> Result<u64, MinFreeError> {
    let Some(raw) = setting.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(DEFAULT_MIN_FREE_BYTES);
    };
    let mb: u64 = raw.parse().map_err(|_| MinFreeError::NotANumber)?;
    mb.checked_mul(1024)
        .and_then(|n| n.checked_mul(1024))
        .ok_or(MinFreeError::TooLarge)
}

/// Why a free-space setting cannot be used.
#[derive(Debug, PartialEq, Eq)]
pub enum MinFreeError {
    NotANumber,
    TooLarge,
}

/// What `/health` answers, besides an index still in `error`.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Ready,
    Down(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Ok,
    Silent,
    Refused,
}

/// Free space on the data volume, or the fact that there is no local one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    /// Files are in memory or in a bucket. Nothing on this machine to measure.
    Absent,
    Free(u64),
    Unreadable,
}

/// The database half of the check. A test stands in with a store that hangs
/// or refuses; the server stands in with [`Database`].
pub trait ProbeStore {
    fn read(&self) -> impl Future<Output = Result<(), ()>> + Send;
    fn write_scratch(&self) -> impl Future<Output = Result<(), ()>> + Send;
}

/// The disk half. A test stands in with a fixed reading.
pub trait Volume {
    fn space(&self) -> impl Future<Output = Space> + Send;
}

/// The real database. Errors are already logged as their kind where the
/// driver turns them into the contract; this only says whether the step
/// finished.
pub struct Database<'a>(pub &'a Db);

impl ProbeStore for Database<'_> {
    async fn read(&self) -> Result<(), ()> {
        self.0.read_probe().await.map_err(|_| ())
    }

    async fn write_scratch(&self) -> Result<(), ()> {
        self.0.write_scratch().await.map_err(|_| ())
    }
}

/// The files folder, when there is one.
pub struct Folder<'a>(pub Option<&'a Path>);

impl Volume for Folder<'_> {
    async fn space(&self) -> Space {
        let Some(path) = self.0 else {
            return Space::Absent;
        };
        let path = path.to_path_buf();
        match tokio::task::spawn_blocking(move || free_bytes(&path)).await {
            Ok(Ok(free)) => Space::Free(free),
            Ok(Err(err)) => {
                tracing::warn!(
                    error = %err,
                    "health: the data volume could not be read"
                );
                Space::Unreadable
            }
            Err(_) => Space::Unreadable,
        }
    }
}

/// Bytes still free for a process that is not root.
///
/// On Unix, `f_bavail` is what this server can use; `f_bfree` includes the
/// blocks reserved for root, and the server does not run as root. On Windows
/// the same number is `lpFreeBytesAvailableToCaller`.
pub fn free_bytes(path: &Path) -> std::io::Result<u64> {
    #[cfg(unix)]
    {
        unix_free_bytes(path)
    }
    #[cfg(windows)]
    {
        windows_free_bytes(path)
    }
}

// unsafe_code: statvfs is a C call; std does not report a volume's free space.
#[allow(unsafe_code)]
#[cfg(unix)]
fn unix_free_bytes(path: &Path) -> std::io::Result<u64> {
    let bytes = std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str());
    let c_path = std::ffi::CString::new(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path"))?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `c_path` is a NUL-terminated path, and `stat` is an out
    // parameter of the size `statvfs` writes. A zero return means the kernel
    // filled it in.
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: `statvfs` returned 0, so `stat` holds a written `statvfs`.
    let stat = unsafe { stat.assume_init() };
    // Both counts are unsigned and no wider than `u64` on the machines this
    // server runs. A wider count would not compile, which is the refusal.
    free_count(stat.f_bavail)
        .checked_mul(free_count(stat.f_frsize))
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "overflow"))
}

/// A block count or a fragment size, widened without a cast.
#[cfg(unix)]
fn free_count(count: impl Into<u64>) -> u64 {
    count.into()
}

/// `lpFreeBytesAvailableToCaller`: the bytes this user can still write,
/// which is what `f_bavail` is on Unix.
// unsafe_code: GetDiskFreeSpaceExW is a Win32 call; std does not report a volume's free space.
#[allow(unsafe_code)]
#[cfg(windows)]
fn windows_free_bytes(path: &Path) -> std::io::Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            free_available: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }
    let mut available = 0u64;
    // SAFETY: `wide` is NUL-terminated UTF-16. `available` is the out
    // parameter. A nonzero return means Windows wrote the free bytes.
    let rc = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if rc == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(available)
}

/// Read, then a scratch write, then the volume. The write is skipped when the
/// read did not finish: the database that did not answer will not take it,
/// and the second wait would only delay the 503.
pub async fn prove<S, V>(store: &S, volume: &V, minimum: u64, timeout: Duration) -> Outcome
where
    S: ProbeStore,
    V: Volume,
{
    let read = bounded(timeout, store.read()).await;
    if matches!(read, Step::Silent) {
        tracing::warn!("health: the database did not answer a read within the timeout");
    }
    let write = if matches!(read, Step::Ok) {
        let write = bounded(timeout, store.write_scratch()).await;
        if matches!(write, Step::Silent) {
            tracing::warn!("health: the scratch write did not finish within the timeout");
        }
        write
    } else {
        Step::Refused
    };
    verdict(read, write, volume.space().await, minimum)
}

fn verdict(read: Step, write: Step, space: Space, minimum: u64) -> Outcome {
    if !matches!(read, Step::Ok) {
        return Outcome::Down(READ_FAILED);
    }
    if !matches!(write, Step::Ok) {
        return Outcome::Down(WRITE_FAILED);
    }
    match space {
        Space::Absent => Outcome::Ready,
        Space::Unreadable => Outcome::Down(DISK_UNREADABLE),
        Space::Free(free) if free < minimum => Outcome::Down(DISK_LOW),
        Space::Free(_) => Outcome::Ready,
    }
}

async fn bounded(timeout: Duration, step: impl Future<Output = Result<(), ()>>) -> Step {
    match tokio::time::timeout(timeout, step).await {
        Ok(Ok(())) => Step::Ok,
        Ok(Err(())) => Step::Refused,
        Err(_) => Step::Silent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_millis(40);

    /// This machine can read the volume the process is on. The number is
    /// `f_bavail` here and `lpFreeBytesAvailableToCaller` on Windows.
    #[test]
    fn free_bytes_on_this_machine_is_a_number() {
        let free = free_bytes(Path::new(".")).expect("volume");
        assert!(free > 0, "free bytes were {free}");
    }

    /// Unix reads `statvfs`. Windows reads `GetDiskFreeSpaceExW`. The branch
    /// this machine does not compile is still in the file. The names are split
    /// so this test is not the text it searches for.
    #[test]
    fn windows_and_unix_each_have_a_free_bytes_branch() {
        let source = include_str!("health.rs");
        assert!(source.contains(concat!("#[cfg(unix)]\nfn unix_", "free_bytes")));
        assert!(source.contains(concat!("#[cfg(windows)]\nfn windows_", "free_bytes")));
        assert!(source.contains(concat!("GetDisk", "FreeSpaceExW")));
        assert!(source.contains(concat!("stat", "vfs")));
        assert!(source.contains(concat!("f_b", "avail")));
    }

    #[derive(Clone, Copy)]
    enum Answer {
        Ok,
        Refuse,
        Hang,
    }

    struct FakeStore {
        read: Answer,
        write: Answer,
    }

    impl ProbeStore for FakeStore {
        async fn read(&self) -> Result<(), ()> {
            answer(self.read).await
        }

        async fn write_scratch(&self) -> Result<(), ()> {
            answer(self.write).await
        }
    }

    async fn answer(which: Answer) -> Result<(), ()> {
        match which {
            Answer::Ok => Ok(()),
            Answer::Refuse => Err(()),
            Answer::Hang => std::future::pending().await,
        }
    }

    struct FakeDisk(Space);

    impl Volume for FakeDisk {
        async fn space(&self) -> Space {
            self.0
        }
    }

    fn serving() -> FakeStore {
        FakeStore {
            read: Answer::Ok,
            write: Answer::Ok,
        }
    }

    #[tokio::test]
    async fn a_database_that_does_not_answer_a_read_is_down() {
        let store = FakeStore {
            read: Answer::Hang,
            write: Answer::Ok,
        };
        let outcome = prove(&store, &FakeDisk(Space::Free(u64::MAX)), 1, SHORT).await;
        assert_eq!(outcome, Outcome::Down(READ_FAILED));
    }

    #[tokio::test]
    async fn a_database_that_refuses_a_scratch_write_is_down() {
        let store = FakeStore {
            read: Answer::Ok,
            write: Answer::Refuse,
        };
        let outcome = prove(&store, &FakeDisk(Space::Free(u64::MAX)), 1, SHORT).await;
        assert_eq!(outcome, Outcome::Down(WRITE_FAILED));

        let slow = FakeStore {
            read: Answer::Ok,
            write: Answer::Hang,
        };
        let outcome = prove(&slow, &FakeDisk(Space::Free(u64::MAX)), 1, SHORT).await;
        assert_eq!(outcome, Outcome::Down(WRITE_FAILED));
    }

    #[tokio::test]
    async fn a_data_volume_under_the_threshold_is_down() {
        let under = prove(&serving(), &FakeDisk(Space::Free(9)), 10, SHORT).await;
        assert_eq!(under, Outcome::Down(DISK_LOW));
        // At the floor is still enough. Under it is not.
        let at = prove(&serving(), &FakeDisk(Space::Free(10)), 10, SHORT).await;
        assert_eq!(at, Outcome::Ready);
        let unreadable = prove(&serving(), &FakeDisk(Space::Unreadable), 10, SHORT).await;
        assert_eq!(unreadable, Outcome::Down(DISK_UNREADABLE));
        // No local volume (a bucket, or the in-memory store) skips the floor.
        // Zero lifts it: nothing is under zero.
        let absent = prove(&serving(), &FakeDisk(Space::Absent), 10, SHORT).await;
        assert_eq!(absent, Outcome::Ready);
        let lifted = prove(&serving(), &FakeDisk(Space::Free(0)), 0, SHORT).await;
        assert_eq!(lifted, Outcome::Ready);
    }

    #[test]
    fn the_floor_is_256_mebibytes_unless_the_setting_says() {
        assert_eq!(min_free_bytes(None).expect("unset"), DEFAULT_MIN_FREE_BYTES);
        assert_eq!(
            min_free_bytes(Some("  ")).expect("blank"),
            DEFAULT_MIN_FREE_BYTES
        );
        assert_eq!(min_free_bytes(Some("0")).expect("lifted"), 0);
        assert_eq!(
            min_free_bytes(Some("256")).expect("named"),
            DEFAULT_MIN_FREE_BYTES
        );
        assert_eq!(min_free_bytes(Some("no")), Err(MinFreeError::NotANumber));
        assert_eq!(
            min_free_bytes(Some("20000000000000")),
            Err(MinFreeError::TooLarge)
        );
    }

    #[test]
    fn the_temp_folder_has_a_free_space_reading() {
        let free = free_bytes(&std::env::temp_dir()).expect("a reading");
        assert!(free > 0, "{free}");
    }
}
