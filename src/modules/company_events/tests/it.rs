//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod badges;
mod booths;
mod door;
mod exhibit;
mod exhibitors;
mod listing;
mod mails;
mod paid;
mod questions;
mod quiz;
mod rules;
mod sessions;
mod tickets;
mod types;

// Demo has one process-wide queue of scripted payment answers.
static DEMO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
