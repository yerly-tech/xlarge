//! Every integration test of this crate, in one binary: each file beside this
//! one is a module of it. Each binary links every dependency again, so one
//! per file cost the disk and the linker that much again. A new file is named
//! here, or the platform's `tests/source.rs` says it never runs.

/// The demo provider's scripted answers are one queue for the whole test
/// process: a test that pays through demo holds this, so another test's
/// script cannot answer its payment (or take its answer).
pub(crate) static DEMO: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

mod arrange;
mod base;
mod blog;
mod card;
mod cart;
mod cart_reminder;
mod catalogue;
mod collect;
mod compare;
mod coupon;
mod delivery;
mod domain;
mod editor;
mod event_tickets;
mod feed;
mod filters;
mod for_sale;
mod forum;
mod jobs;
mod mail;
mod newsletter;
mod optional;
mod parity;
mod profile;
mod recent;
mod resellers;
mod rules;
mod shop;
mod showroom;
mod stock_notice;
mod variants;
mod wish;
