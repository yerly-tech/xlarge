//! Text that will be run as SurrealQL, looked at before it is.
//!
//! Two places in the product run SurrealQL that nobody in this repository wrote:
//! an alert rule, which a workspace's manager writes, and a takeout file, which
//! came from somewhere else. Isolation between workspaces is structural, a
//! database each, and the one statement that can walk out of a database is
//! `USE`. So neither is sent to the driver until this module has looked at it.
//!
//! This is a scanner, not a parser. It is deliberately conservative: it refuses
//! things a real parser would accept, because the cost of refusing an unusual
//! rule is a person rewording it, and the cost of accepting a hostile one is
//! another customer's data. The audit that found the hole reproduced it against
//! a real server: a rule beginning with SELECT, a semicolon, and then `USE DB`.

mod rules;
mod scanner;
mod schema;
mod takeout;
mod written;

pub use rules::{PRIVATE, reaches_no_secret, single_read};
pub use scanner::{code_only, statements};
pub use schema::{
    IndexStatement, decimals_bounded, defined_indexes, indexes_last, overwritten_indexes,
};
pub(crate) use schema::{outer_words, stored_decimals};
pub use takeout::{safe_to_replay, without_events, without_rows_of, without_users};
pub use written::written_tables;

#[cfg(test)]
mod tests;
