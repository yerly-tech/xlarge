//! Fixed assets as they cross the wire (spec 114).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: String,
    /// A name the owner typed, or a dictionary code for one of the five sown.
    pub name: String,
    pub asset_account: String,
    pub depreciation_account: String,
    pub expense_account: String,
    pub position: i64,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCategory {
    pub name: String,
    #[serde(default)]
    pub asset_account: Option<String>,
    #[serde(default)]
    pub depreciation_account: Option<String>,
    #[serde(default)]
    pub expense_account: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CategoryChange {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub asset_account: Option<String>,
    #[serde(default)]
    pub depreciation_account: Option<String>,
    #[serde(default)]
    pub expense_account: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct AssetRow {
    pub id: String,
    pub code: String,
    pub name: String,
    pub category: String,
    pub category_name: String,
    pub expense_account: String,
    pub depreciation_account: String,
    pub acquired_on: String,
    pub first_month: Option<String>,
    #[serde(skip_serializing)]
    pub(crate) first_month_chosen: Option<bool>,
    pub cost: Decimal,
    pub salvage: Decimal,
    pub life_months: i64,
    pub state: String,
    pub retired_on: Option<String>,
    pub holder: Option<String>,
    pub note: Option<String>,
    pub created_at: DateTime<Utc>,
    pub version: i64,
}

/// An asset as a list shows it: its row, whom it is with, and what it is
/// worth today by its plan.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub pending: usize,
    #[serde(flatten)]
    pub row: AssetRow,
    pub holder_name: Option<String>,
    pub book_value: Decimal,
}

/// One month of an asset's straight-line plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanMonth {
    pub review: bool,
    pub carried: bool,
    /// `2026-11`.
    pub month: String,
    pub amount: Decimal,
    /// What its depreciation has taken off it to the end of this month.
    pub accumulated: Decimal,
    pub book_value: Decimal,
    /// Told to the books.
    pub posted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Custody {
    pub id: String,
    pub employee: String,
    pub from_day: String,
    pub until_day: Option<String>,
    pub note: Option<String>,
    pub by: String,
}

/// Custody as a screen shows it: with the person's name.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CustodyShown {
    #[serde(flatten)]
    pub row: Custody,
    pub employee_name: String,
}

/// One asset open: its row, its plan, who held it, and what may be done with
/// it now.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Asset {
    pub needs_review: bool,
    #[serde(flatten)]
    pub listed: Listed,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub plan: Vec<PlanMonth>,
    pub custody: Vec<CustodyShown>,
    pub active: bool,
    pub in_repair: bool,
    pub live: bool,
    pub held: bool,
    /// No month of it is in the books yet: its cost, salvage, life, day and
    /// category may still change.
    pub unposted: bool,
    pub edit_basis: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewAsset {
    pub code: String,
    pub name: String,
    /// The category, by its id or its name.
    pub category: String,
    pub acquired_on: String,
    pub first_month: Option<String>,
    pub cost: Decimal,
    #[serde(default)]
    pub salvage: Option<Decimal>,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub life_months: i64,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AssetChange {
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub acquired_on: Option<String>,
    pub first_month: Option<String>,
    #[serde(default)]
    pub cost: Option<Decimal>,
    #[serde(default)]
    pub salvage: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub life_months: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Retiring {
    pub id: String,
    pub version: i64,
    /// The workspace's day; today where none.
    #[serde(default)]
    pub day: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HandingOver {
    pub id: String,
    pub version: i64,
    /// The staff card it goes to.
    pub employee: String,
    /// The workspace's day; today where none.
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Depreciating {
    /// `2026-10`; the month just ended where none.
    #[serde(default)]
    pub month: Option<String>,
}

/// A month left for a later run.
#[derive(Debug, Clone, Serialize)]
pub struct Waiting {
    pub id: String,
    pub code: String,
    pub month: String,
    pub reason: String,
}

/// What a run of depreciation did through the requested month.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Depreciated {
    pub waiting: Vec<Waiting>,
    pub month: String,
    pub posted: usize,
    pub already: usize,
    pub amount: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}
