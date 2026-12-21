//! The dry run, and the commit that follows it.
//!
//! The dry run reads the files the owner already attached, says what a
//! commit would do, and writes no partner, product, account, invoice,
//! journal line or PDF. It remembers the digest of each file it could read,
//! and the day typed with an opening file. The commit writes only when
//! those same bytes and that same day are offered again, and only the rows
//! the dry run would create. A second commit of the same file leaves them.
//!
//! Accounts, partners and products are planned before invoices, whatever
//! order the files were offered in, so a row can name something this same
//! load would create. PDFs are planned after the invoices they belong to.
//! The opening entry is planned last, against those invoices.
//!
//! The screen sends one attachment id per role. An empty call is the last
//! dry run the screen kept, so a commit does not read the file a second way.

mod apply;
mod flows;
mod planning;
mod request;
mod screen;

pub use flows::{commit, preview};
pub use screen::screen_report;

use serde::{Deserialize, Serialize};

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;

use crate::plan::{self, Row, Unmapped};
use crate::sheet::Table;

const ORDER: [&str; 6] = [
    "accounts", "partners", "products", "invoices", "pdfs", "opening",
];

/// What the caller sent. The action's own shape is `files`. The screen sends
/// one attachment id per role, and a day, because a form has no list of files.
/// An empty call is the last dry run the screen kept.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Form {
    #[serde(default)]
    files: Vec<AskedFile>,
    #[serde(default)]
    day: Option<String>,
    #[serde(default)]
    partners: Option<String>,
    #[serde(default)]
    products: Option<String>,
    #[serde(default)]
    accounts: Option<String>,
    #[serde(default)]
    invoices: Option<String>,
    #[serde(default)]
    pdfs: Option<String>,
    #[serde(default)]
    opening: Option<String>,
}

struct Asked {
    files: Vec<AskedFile>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AskedFile {
    role: String,
    file: String,
    /// The day of an opening entry. The trial balance has no day column.
    #[serde(default)]
    day: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    rows: Vec<Row>,
    unmapped: Vec<Unmapped>,
}

struct Held {
    role: String,
    /// The attachment id, so a later commit of the same dry run can read it.
    id: String,
    name: String,
    checksum: String,
    bytes: Vec<u8>,
    table: Option<Table>,
    day: Option<String>,
}

struct Planned {
    role: String,
    name: String,
    checksum: String,
    part: std::result::Result<plan::Part, AppError>,
}

/// Only the owner, and not while a delegation is in their hand.
fn only_the_owner(ctx: &Ctx) -> Result<()> {
    if ctx.principal().delegation.is_some() {
        return Err(AppError::new("erp_import.not_while_delegated"));
    }
    if ctx.role() != Role::Owner {
        return Err(AppError::new("erp_import.owner_only"));
    }
    Ok(())
}

fn filled(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// The dry run remembers the file's checksum. An opening file also remembers
/// the day, so a different day needs a new dry run.
fn offered_digest(checksum: &str, day: Option<&str>) -> String {
    match day.map(str::trim).filter(|day| !day.is_empty()) {
        Some(day) => format!("{checksum}|{day}"),
        None => checksum.to_string(),
    }
}
