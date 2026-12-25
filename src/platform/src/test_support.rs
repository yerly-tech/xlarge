//! Wall-clock budgets for tests that measure how fast work finishes, and the
//! one way a test reads the log.

pub mod log;

use std::ffi::OsStr;
use std::num::NonZeroU64;
use std::time::Duration;

pub fn deadline(ms: u64) -> Duration {
    scaled(ms, std::env::var_os("XLARGE_DEADLINE_FACTOR").as_deref())
}

fn scaled(ms: u64, value: Option<&OsStr>) -> Duration {
    let factor = match value {
        None => 1,
        Some(value) => value
            .to_str()
            .and_then(|s| s.parse::<NonZeroU64>().ok())
            .expect("XLARGE_DEADLINE_FACTOR must be a positive integer")
            .get(),
    };
    Duration::from_millis(
        ms.checked_mul(factor)
            .expect("XLARGE_DEADLINE_FACTOR is too large"),
    )
}

#[test]
fn deadline_honours_the_factor() {
    // Pass the environment value directly so parallel tests keep their own budgets.
    assert_eq!(scaled(25, None), Duration::from_millis(25));
    assert_eq!(
        scaled(25, Some(OsStr::new("4"))),
        Duration::from_millis(100)
    );
    for bad in ["0", "-1", "bad", ""] {
        let panic = std::panic::catch_unwind(|| scaled(25, Some(OsStr::new(bad))))
            .expect_err("invalid factor accepted");
        assert!(
            panic
                .downcast_ref::<String>()
                .unwrap()
                .contains("XLARGE_DEADLINE_FACTOR")
        );
    }
}
