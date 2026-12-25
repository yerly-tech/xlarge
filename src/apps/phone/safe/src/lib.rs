//! The phone app's native part: a few secrets, each under a name, in the
//! phone's own safe. nsh 0.10.1 and nsh-extra 0.10.1 have no module for one.
//!
//! - iOS (`ios.rs`): a Keychain item of this app, on this device only, readable
//!   after the first unlock.
//! - Android (`android.rs`): a file outside every backup, encrypted with a key
//!   that was made in the Keystore and never leaves it.
//! - Anywhere else, which is where the tests run: there is no safe, and it
//!   refuses.
//!
//! A refusal says which step failed and the system's number for it, never a
//! name or a secret.

use nsh_core::prelude::*;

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
}

/// What the app imports from `phone-safe`.
#[native_module("phone-safe")]
fn native(registry: &mut Registry) {
    registry.module::<Safe>();
}

/// The phone's safe. Each call rejects when the system refuses it.
#[module]
pub struct Safe;

#[module]
impl Safe {
    /// The secret under `name`, `null` when there is none.
    pub async fn read(name: String) -> Result<Option<String>, String> {
        platform::read(&name)
    }

    /// Puts `secret` under `name`, in the place of what was there.
    pub async fn keep(name: String, secret: String) -> Result<(), String> {
        platform::keep(&name, &secret)
    }

    /// Removes what is under `name`; nothing there is no error.
    pub async fn remove(name: String) -> Result<(), String> {
        platform::remove(&name)
    }

    /// Removes everything this app ever put in.
    pub async fn clear() -> Result<(), String> {
        platform::clear()
    }

    /// Leaves the app's own folder, where nsh's `Storage` keeps its file, and
    /// what iOS keeps beside it out of the phone's backups. Android does so by
    /// the app's manifest.
    pub fn leave_out_of_backup() -> Result<(), String> {
        platform::leave_out_of_backup()
    }
}
