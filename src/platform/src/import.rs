//! Loading a spreadsheet: one job per file, each row through its owner's own
//! action, as the person who asked.
//!
//! **The check writes nothing to any target.** `imports.start` reads the file,
//! matches its columns to the fields of the owner's form, and writes the job
//! and one status row per spreadsheet row — waiting, or failed with the reason
//! on the field it concerns. Nothing is created until somebody carries it on.
//!
//! **The load is the owner's own action, row by row.** `imports.commit` sends a
//! bounded batch of waiting rows through `Registry::call` under the importing
//! person's context, so every row passes the same permission, entitlement,
//! hooks, input type, schema rules, unique indexes and audit entry as a row
//! typed into the form. A row that is refused is that row's status, with the
//! refusal's own code and field; the rest go on (decided 2026-09-19:
//! the other 997 go in, the three are listed by row).
//! The previous system also committed row by row, but wrote its job last, kept
//! the rows only in the request and could not resume; here the job and every
//! row's state are written before anything is sent.
//!
//! **It resumes.** A row is claimed — waiting to sent, in one guarded write on
//! the row's own key — before its action is called, and settled after. A row
//! still sent five minutes later, by the context's clock, is `unknown`: it may
//! or may not have been made, and it is never sent again, so a crash costs at
//! most one row a person checks by hand. A server error from a row's action is
//! `unknown` too, and stops the step: a 5xx does not prove nothing was written.
//!
//! **It keeps no row's content.** The file stays an attachment, re-read and
//! checked against its checksum on every step, and is removed the moment the
//! job has nothing left to send, or when the job is cancelled — an employee
//! file carries phone numbers, and a copy nobody needs is a copy that leaks.
//! A refused row keeps the code and the field, never the cell: the person has
//! the file the row number points into. A file kept by law is refused at the
//! door rather than taken and then not removed. The same file for the same
//! action loads once per workspace for shared records and once per company
//! for company records. Starts check overlapping claims in the transaction
//! that creates the job, even when two people start together. A job keeps the
//! companies its start loads into, and is seen and handled only by somebody
//! who may read every one of them: to anybody else it is not there. A job given up
//! before it made anything, and with no row nobody can account for, releases
//! its file to be loaded again.
//!
//! **What a file may be.** CSV, in UTF-8 (a byte-order mark is fine) or in
//! Windows-1254 — what Turkish Excel's plain CSV save writes — separated by
//! commas, semicolons or tabs, or a binary Excel workbook (`.xlsx`), read from
//! its first sheet or a named one, with a header row, at most 10,000 rows. A
//! day written `15.01.2026` is read as `2026-01-15`, and in a semicolon file a
//! decimal comma is read as a point, because that is how the same Excel writes
//! both. In a workbook a day is a serial number under a date format, and is
//! read as the day it names.

use std::sync::OnceLock;

use serde::Serialize;

use crate::error::{AppError, Result};
use crate::registry::Registry;

#[cfg(test)]
use std::collections::BTreeMap;
#[cfg(test)]
use std::io::Cursor as IoCursor;
#[cfg(test)]
use value::{day_of, number_of, undefused};
#[cfg(test)]
use xlsx::{date_styles_of, day_of_serial, worksheet_rows};

/// The most rows one file may hold.
pub const MOST_ROWS: usize = 10_000;
/// The most bytes a file may be at all: a workbook is read whole, and a
/// spreadsheet that size is not a form somebody fills in.
pub const MOST_BYTES: usize = 32 * 1_048_576;
/// The last column Excel has, `XFD`: 16,384 of them. A cell address past it
/// is not a form somebody fills in, and asking the row for that room is how a
/// tiny file asks for gigabytes.
pub const MOST_COLUMNS: usize = 16_384;

/// How many rows one step sends when the caller does not say, and the most it
/// may ask for. A step is one request, and one request is one person waiting.
pub const STEP: u32 = 100;
pub const MOST_PER_STEP: u32 = 500;
/// How long a sent row may stay unanswered before it is taken for lost.
pub const LOST_AFTER_MINUTES: i64 = 5;

// ─────────────────────────────── the build ────────────────────────────────

/// What the build hands the import, which the platform cannot see for itself:
/// the whole registry, to call an owner's action, and the forms that offer
/// themselves for a file.
#[derive(Clone, Copy)]
pub struct Build {
    pub registry: fn() -> Result<Registry>,
    pub targets: fn() -> Result<Vec<Target>>,
    /// Every word of the build in a language, the modules' included: what a
    /// row's refusal says in the file of rows that did not go in (spec 133).
    pub words: fn(&str) -> Result<serde_json::Value>,
}

/// A form that takes a file: the action it saves through and its columns.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub action: String,
    /// The form's title, as a dictionary code.
    pub title: String,
    pub columns: Vec<Column>,
}

/// One field of that form, as a spreadsheet column.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Column {
    /// The name the action reads: `taxNumber`.
    pub field: String,
    /// The field's label, as a dictionary code.
    pub label: String,
    /// What the field asks for: `text`, `email`, `note`, `date`, `choice`,
    /// `record`, `decimal`, `money` or `flag` (yes or no).
    pub kind: String,
    pub required: bool,
    /// Its checks, as the catalog names them.
    pub checks: Vec<String>,
    pub options: Vec<Choice>,
    /// Every way a header may name this column, folded: the field in both
    /// spellings and its label in every language.
    #[serde(skip)]
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub value: String,
    /// The value and its label in every language, folded.
    #[serde(skip)]
    pub names: Vec<String>,
}

static BUILD: OnceLock<Build> = OnceLock::new();
static REGISTRY: OnceLock<Registry> = OnceLock::new();

fn build() -> Result<Build> {
    BUILD
        .get()
        .copied()
        .ok_or_else(|| AppError::internal("imports.not_built"))
}

/// The whole registry, built once per process on first use. Not at
/// definition time: the registry holds these very definitions.
fn registry() -> Result<&'static Registry> {
    if let Some(built) = REGISTRY.get() {
        return Ok(built);
    }
    let built = (build()?.registry)()?;
    Ok(REGISTRY.get_or_init(|| built))
}

fn target(action: &str) -> Result<Target> {
    (build()?.targets)()?
        .into_iter()
        .find(|t| t.action == action)
        .ok_or_else(|| {
            AppError::new("imports.not_a_target")
                .on_field("action")
                .with("action", action)
        })
}

mod doors;
mod job;
mod load;
mod reading;
mod value;
mod xlsx;

#[cfg(test)]
mod tests;

pub(crate) async fn prepare_load(
    ctx: &crate::context::Ctx,
    id: &str,
) -> Result<crate::context::Ctx> {
    let job = job::stored(ctx.handle(), id).await?;
    Ok(ctx
        .continuing(job.asked_by, job.participants)
        .with_missing_history(job.unknown_origin == Some(true)))
}

pub use doors::definitions;
pub(crate) use job::job_company;
pub use job::{Asking, ById, Continuing, Job, JobRow, Problem, Starting, job, start};
pub use load::{cancel, list, problems, step};
pub use reading::{Sheet, parse, parse_with};
pub use value::{fold, resolve, row_input};
