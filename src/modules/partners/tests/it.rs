//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod addin;
mod autopost;
mod company;
mod credits;
mod depth;
mod endpoint;
mod merge_178;
mod named;
mod places;
mod rules;
mod tax;
