//! The answer a test scripts and the stop it arms, and the pause that lets two
//! callers hold one row. Production arms none of these.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use xlarge_platform::error::{AppError, Result};

/// One scripted Demo answer. `paid` false is a failure and keeps no fee.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub paid: bool,
    pub fee_kurus: i64,
}

static SCRIPT: Mutex<VecDeque<Step>> = Mutex::new(VecDeque::new());

fn with_script<T>(body: impl FnOnce(&mut VecDeque<Step>) -> T) -> T {
    let mut queue = SCRIPT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    body(&mut queue)
}

/// Queue the next Demo answer. Tests use this. An empty queue pays with no fee.
pub fn script(step: Step) {
    with_script(|queue| queue.push_back(step));
}

/// How many Demo answers are still queued.
pub fn scripted() -> usize {
    with_script(|queue| queue.len())
}

/// Drop queued Demo answers.
pub fn clear_script() {
    with_script(|queue| queue.clear());
}

/// Tests set this so `begin` and `refund` pause between the read and the
/// write. Two callers then hold the same row. Production leaves it off.
static OVERLAP: AtomicBool = AtomicBool::new(false);

/// Make the next `begin` or `refund` pause once between its read and its
/// write, so a test can overlap two of them. Off again when the test ends.
pub fn overlap_for_test(on: bool) {
    OVERLAP.store(on, Ordering::SeqCst);
}

/// Where `finish` stops in a test, as a crash would, before the rest of its
/// work: after the invoice payment, or after the fee entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    AfterPayment,
    AfterFee,
    /// The guarded refund transaction exhausted its conflict retries.
    RefundBusy,
}

/// Stops armed by tests, each for one transaction, so tests side by side
/// never stop each other's. Production never arms one.
static STOPS: Mutex<Vec<(String, Stop)>> = Mutex::new(Vec::new());

/// Make the next `finish` of transaction `id` stop once at `at`.
pub fn stop_once_for_test(id: &str, at: Stop) {
    STOPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push((id.to_string(), at));
}

pub(super) fn stopped(id: &str, at: Stop) -> Result<()> {
    let mut stops = STOPS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match stops
        .iter()
        .position(|(armed, stop)| armed == id && *stop == at)
    {
        Some(found) => {
            stops.remove(found);
            // A code the product already answers with, as bank's test stop does.
            if at == Stop::RefundBusy {
                return Err(AppError::busy("db.busy"));
            }
            Err(AppError::conflict("payment.stale"))
        }
        None => Ok(()),
    }
}

pub(super) async fn overlap() {
    if !OVERLAP.load(Ordering::SeqCst) {
        return;
    }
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

pub(super) fn next_step() -> Step {
    with_script(|queue| queue.pop_front()).unwrap_or(Step {
        paid: true,
        fee_kurus: 0,
    })
}
