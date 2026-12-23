//! Posting profiles and the posting run (spec 027).
//!
//! Which accounts a document moves is a profile the owner sees and changes —
//! never an account code in code. The run asks the invoice module for every
//! issued invoice, payment and return, and posts each once; a document undone
//! since is reversed; a document whose amount moved (a return that took
//! another line) is reversed and posted again. Running it twice posts nothing
//! new. A document never posted whose day falls into a closed month is not
//! posted: it belongs to that month's VAT return, so it waits, and the
//! consistency check says so (2026-10-03). A change to something posted (undone,
//! moved, or reversed by an earlier build and never replaced) is written on
//! the run's day, the reversal and its replacement in one transaction in both
//! ledgers; while the run's own month is closed it waits and writes nothing.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;

mod defaults;
mod journal;
mod profiles;
mod run;
mod standing;

#[cfg(test)]
mod tests;

#[cfg(test)]
use defaults::defaults;

pub use defaults::{OWN_ACCOUNT, OWN_CONTRA};
pub(crate) use journal::journal_of;
pub use profiles::{Profile, ProfileChange, ProfileLine, profile, profiles, seed, update_profile};
pub(crate) use run::{Drafter, documents};
pub use run::{Ran, Refused, run};
pub(crate) use standing::{standing, times_posted, wanted};

#[derive(Deserialize, SurrealValue)]
pub(crate) struct Posted {
    pub id: String,
    pub gross: Decimal,
    /// Its lines: the account's id, the debit and the credit.
    pub lines: Vec<PostedLine>,
}

#[derive(Deserialize, SurrealValue)]
pub(crate) struct PostedLine {
    pub account: String,
    pub debit: Decimal,
    pub credit: Decimal,
}

/// Connect invoice to the standing entries for receipts without stored amounts.
pub fn wire_receipts() {
    xlarge_module_invoice::published::wire_receipts(standing::receipt);
}
