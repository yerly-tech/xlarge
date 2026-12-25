//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod autopost;
mod backfill;
mod billing;
mod collections;
mod company;
mod company_partner;
mod emv;
mod files;
mod filing;
mod formula_tax;
mod frozen;
mod grids;
mod issuing;
mod mailing;
mod margins;
mod notes;
mod one_arithmetic;
mod prepay;
mod property;
mod rounding;
mod rules;
mod tax_engine;
mod terms;
