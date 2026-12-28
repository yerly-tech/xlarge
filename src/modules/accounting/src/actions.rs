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

/// The shares are put on a document of any kind, by its id alone.
const WRITE_COMPANIES: &[xlarge_platform::registry::WriteCompany] =
    &[xlarge_platform::registry::WriteCompany {
        action: "accounting.set_distribution",
        fields: &["document", "id"],
        resolve: |ctx, input| {
            Box::pin(async move {
                match input["document"].as_str().or(input["id"].as_str()) {
                    Some(id) => xlarge_platform::company::of_bare_id(ctx.handle(), id.trim()).await,
                    None => Ok(None),
                }
            })
        },
    }];

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[],
        current: &[
            "accounting.add_account",
            "accounting.add_analytic_account",
            "accounting.add_analytic_model",
            "accounting.add_analytic_plan",
            "accounting.add_budget",
            "accounting.add_budget_line",
            "accounting.add_deferral",
            "accounting.add_entry",
            "accounting.add_kpi",
            "accounting.add_simple_entry",
            "accounting.archive_budget",
            "accounting.autopost",
            "accounting.check",
            "accounting.grant_exception",
            "accounting.hold_entry",
            "accounting.load_chart",
            "accounting.post",
            "accounting.recognize_deferrals",
            "accounting.restore_budget",
            "accounting.set_kpi",
            "accounting.update_profile",
        ],
    };
