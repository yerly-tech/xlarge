//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod blankets;
mod company;
mod company_links;
mod intercompany;
mod intercompany_figures;
mod intercompany_issued;
mod mailing;
mod matrix;
mod returns_under_a_policy;
mod rules;
mod taken_back;
mod variants;
