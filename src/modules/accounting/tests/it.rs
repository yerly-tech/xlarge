//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod accrual;
mod adjustments;
mod analytic;
mod autopost;
mod budget;
mod chart;
mod company;
mod company_links;
mod deferral;
mod fx_receivables;
mod journals;
mod ledgers;
mod posting;
mod reports;
mod rules;
mod scale;
