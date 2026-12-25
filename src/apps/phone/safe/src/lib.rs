//! The phone app's native part: a few secrets, each under a name, in the
//! phone's own safe. nsh 0.10.1 and nsh-extra 0.10.1 have no module for one.
//!
//! - iOS (`ios.rs`): a Keychain item of this app, on this device only, readable
//!   after the first unlock.
//! - Android (`android.rs`): a file outside every backup, encrypted with a key
//!   of its own that was made in the Keystore and never leaves it.
//! - Anywhere else, which is where the tests run: there is no safe, and it
//!   refuses.
//!
//! A refusal says which step failed and the system's number for it, never a
//! name or a secret. A read that is refused leaves what is there: a locked
//! phone gives it when it is unlocked.

use std::sync::{Mutex, PoisonError};

use nsh_core::prelude::*;

#[cfg(any(target_os = "android", test))]
mod files;

#[cfg(target_os = "android")]
#[path = "android.rs"]
mod platform;
#[cfg(target_os = "ios")]
#[path = "ios.rs"]
mod platform;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod platform {
    const NONE: &str = "this system has no safe the app can use";

    pub(crate) fn read(_name: &str) -> Result<Option<String>, String> {
        Err(NONE.into())
    }
    pub(crate) fn keep(_name: &str, _secret: &str) -> Result<(), String> {
        Err(NONE.into())
    }
    pub(crate) fn remove(_name: &str) -> Result<(), String> {
        Err(NONE.into())
    }
    pub(crate) fn clear() -> Result<(), String> {
        Err(NONE.into())
    }
    pub(crate) fn leave_out_of_backup() -> Result<(), String> {
        Ok(())
    }
    pub(crate) fn leave_out_of_recents() -> Result<(), String> {
        Ok(())
    }
}

/// What the app imports from `phone-safe`.
#[native_module("phone-safe")]
fn native(registry: &mut Registry) {
    registry.module::<Safe>();
}

/// One call at a time: a step of one never comes between two of another.
fn in_turn<T>(work: impl FnOnce() -> T) -> T {
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    work()
}

/// The phone's safe. Each call rejects when the system refuses it.
#[module]
pub struct Safe;

#[module]
impl Safe {
    /// The secret under `name`, `null` when there is none.
    pub async fn read(name: String) -> Result<Option<String>, String> {
        in_turn(|| platform::read(&name))
    }

    /// Puts `secret` under `name`, in the place of what was there.
    pub async fn keep(name: String, secret: String) -> Result<(), String> {
        in_turn(|| platform::keep(&name, &secret))
    }

    /// Removes what is under `name`; nothing there is no error.
    pub async fn remove(name: String) -> Result<(), String> {
        in_turn(|| platform::remove(&name))
    }

    /// Removes everything this app ever put in.
    pub async fn clear() -> Result<(), String> {
        in_turn(platform::clear)
    }

    /// Leaves the app's own folder, where nsh's `Storage` keeps its file, and
    /// what iOS keeps beside it out of the phone's backups. Android does so by
    /// the app's manifest.
    pub fn leave_out_of_backup() -> Result<(), String> {
        platform::leave_out_of_backup()
    }

    /// On Android: keeps what the app's window shows out of the list of open
    /// apps, and out of screenshots with it. Again after each return to the
    /// app does no harm. On iOS the app draws a cover over itself instead.
    pub async fn leave_out_of_recents() -> Result<(), String> {
        run_on_main_thread(platform::leave_out_of_recents)
            .await
            .unwrap_or_else(|_| Err("the app has no window".into()))
    }
}
