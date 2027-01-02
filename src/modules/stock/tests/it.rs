//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

mod carriers;
mod company;
mod counts;
mod delivery;
mod four_eyes;
mod kits;
mod landed;
mod packages;
mod picking_batch;
mod putaway;
mod reorder;
mod routes;
mod rules;
mod scale;
mod serials;
mod short_shelf;
mod unit_cost;
mod variants;
mod warehouses;
