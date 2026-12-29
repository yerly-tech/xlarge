//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod acceptance;
mod billing;
mod combos;
mod company;
mod company_links;
mod extras;
mod levels;
mod margin;
mod matrix;
mod prices;
mod rules;
mod subscriptions;
mod teams;
mod templates;
mod variants;
