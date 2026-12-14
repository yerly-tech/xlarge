//! Erasure (spec 030): one way to erase a person's data, for every module that
//! holds any, decided by two people and logged so that a restore re-applies it.
//!
//! A module says which of its tables hold a person and which of their fields
//! are that person's (`[[personal]]` in its `module.toml`). This reads those
//! declarations against the schema the build carries, once, into a [`Catalog`]:
//! what each field becomes, whether the row keeps a version, what links it to
//! another table's person, and what a retention period counts from. Everything
//! erasure does is built from the catalog, so a field nobody declared is a
//! field nothing here touches, and a declaration the schema does not bear out
//! stops the build rather than an erasure half way.

mod actions;
mod catalog;
mod schema;
mod sweep;
mod work;

pub use actions::*;
pub use catalog::*;
pub use sweep::*;
pub use work::*;

pub(crate) use schema::{defined, plain};
