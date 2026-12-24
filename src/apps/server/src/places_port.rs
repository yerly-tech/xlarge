//! Wires the currency list's answer into the lookups asked by name (ADR 0050).
//!
//! The door tells the browser how many places each currency has and names no
//! module's crate. The call lives in this file so `modules.rs` still names
//! each module once.

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_currency::lookups::wire();
}
