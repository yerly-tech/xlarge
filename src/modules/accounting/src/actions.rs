//! What this module publishes (spec 027): the chart of accounts, the journal
//! and its periods. The registry turns each of these into an HTTP endpoint, an
//! entry in the API document, a tool an agent may call, and the action name a
//! button carries.

use rust_decimal::Decimal;
use serde::Deserialize;
use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::ledger;
use crate::model::{
    AccountChange, AccountFilter, ById, Closing, ExceptionGrant, LedgerKind, NewAccount,
    NewAdjustment, NewEntry, Reopening, Reversing, SealAsk, SimpleEntry,
};

/// A report that reads one ledger, VUK when the caller names none (spec 204).
#[derive(Deserialize, Default)]
struct LedgerAsk {
    #[serde(default)]
    ledger: LedgerKind,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that leads the client to a record's own screen next.
fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

mod defs_analytic;
mod defs_books;
mod defs_budget;
mod defs_reports;
mod subjects;

pub use subjects::SUBJECTS;

pub fn definitions() -> Vec<ActionDef> {
    let mut all = Vec::new();
    all.extend(defs_books::definitions());
    all.extend(defs_reports::definitions());
    all.extend(defs_analytic::definitions());
    all.extend(defs_budget::definitions());
    all
}
