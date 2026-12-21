//! A pause a test arms on one customer return, so two callers adding lines
//! to it meet after their reads: the first writes once the second has read
//! the return too, and the second goes on only after the first has written.
//! Production arms none; a caller on any other return never waits.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

static AT: Mutex<Option<String>> = Mutex::new(None);
static STAGE: AtomicU8 = AtomicU8::new(ARMED);

const ARMED: u8 = 0;
const FIRST_READ: u8 = 1;
const BOTH_READ: u8 = 2;
const FIRST_WROTE: u8 = 3;

/// Arm the pause on the return `at`, or take it away with none.
pub fn meet_for_test(at: Option<&str>) {
    let mut armed = AT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *armed = at.map(str::to_string);
    STAGE.store(ARMED, Ordering::SeqCst);
}

/// Which of the two meeting callers this one is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    Alone,
    First,
    Second,
}

/// Called after the return `id` was read.
pub(crate) async fn read(id: &str) -> Turn {
    let armed = AT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_deref()
        == Some(id);
    if !armed {
        return Turn::Alone;
    }
    if STAGE
        .compare_exchange(ARMED, FIRST_READ, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        until(BOTH_READ).await;
        return Turn::First;
    }
    if STAGE
        .compare_exchange(FIRST_READ, BOTH_READ, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        until(FIRST_WROTE).await;
        return Turn::Second;
    }
    Turn::Alone
}

/// Called once the write was tried, whatever it answered.
pub(crate) fn wrote(turn: Turn) {
    if turn == Turn::First {
        STAGE.store(FIRST_WROTE, Ordering::SeqCst);
    }
}

/// Hand the turn to the other caller until the stage is reached, a bounded
/// number of times, so a caller left alone goes on.
async fn until(stage: u8) {
    for _ in 0..100_000 {
        if STAGE.load(Ordering::SeqCst) >= stage {
            return;
        }
        yield_once().await;
    }
}

/// Pending once, waking itself, so the executor polls the other caller.
async fn yield_once() {
    let mut pending = true;
    std::future::poll_fn(move |cx| {
        if pending {
            pending = false;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        } else {
            std::task::Poll::Ready(())
        }
    })
    .await;
}
