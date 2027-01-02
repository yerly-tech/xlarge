//! The ledger as it crosses the wire (spec 027).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::{Error, Kind, OutOfRangeError, SurrealValue, Value};

/// An account of the chart.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    /// `120`, or a sub-account `120.01`.
    pub code: String,
    pub name: String,
    /// `asset`, `liability`, `equity`, `income` or `expense`.
    pub kind: String,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAccount {
    pub code: String,
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub archived: Option<bool>,
}

/// One line of an entry, as it is read back: the account by its code, the
/// partner by their name.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub account: String,
    pub account_name: String,
    pub partner: Option<String>,
    pub partner_name: Option<String>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub note: Option<String>,
}

/// The two complete books a company keeps (spec 204).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LedgerKind {
    #[default]
    VUK,
    #[serde(rename = "TFRS_IFRS")]
    TfrsIfrs,
}

impl LedgerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VUK => "VUK",
            Self::TfrsIfrs => "TFRS_IFRS",
        }
    }

    /// The name a report prints for the ledger it read (spec 204).
    pub fn label(self) -> &'static str {
        match self {
            Self::VUK => "VUK",
            Self::TfrsIfrs => "TFRS/IFRS",
        }
    }
}

impl SurrealValue for LedgerKind {
    fn kind_of() -> Kind {
        Kind::String
    }

    fn into_value(self) -> Value {
        self.as_str().to_string().into_value()
    }

    fn from_value(value: Value) -> std::result::Result<Self, Error> {
        let text = String::from_value(value)?;
        match text.as_str() {
            "VUK" => Ok(Self::VUK),
            "TFRS_IFRS" => Ok(Self::TfrsIfrs),
            _ => Err(OutOfRangeError::new(text, "LedgerKind").into()),
        }
    }
}

/// An entry of the journal.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(skip)]
    pub(crate) company: String,
    pub year_end: Option<String>,
    pub id: String,
    /// `YEV-2026-000001`.
    pub number: String,
    pub day: String,
    pub period: String,
    pub description: String,
    /// `manual`, `posting`, `adjustment` or `reversal`.
    pub source: String,
    /// `sales`, `purchase`, `bank`, `cash` or `general`.
    pub journal: String,
    pub ledger: LedgerKind,
    /// The VUK entry this TFRS/IFRS base mirrors.
    pub base: Option<String>,
    /// The base entry this ledger-specific adjustment changes.
    pub adjusts: Option<String>,
    pub posting: Option<String>,
    pub reverses: Option<String>,
    /// The entry that reversed this one, when one has.
    pub reversed_by: Option<String>,
    pub reason: Option<String>,
    pub lines: Vec<Line>,
    pub debit: Decimal,
    pub credit: Decimal,
    pub created_by: String,
}

pub(crate) fn counts_in_balance(mark: Option<&str>) -> bool {
    matches!(mark, None | Some("initial"))
}

impl Entry {
    /// Closing and carry entries repeat movements already in the books.
    pub(crate) fn counts_in_balance(&self) -> bool {
        counts_in_balance(self.year_end.as_deref())
    }
}

/// A line to write: the account by its code, the partner by id.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewLine {
    pub account: String,
    #[serde(default)]
    pub partner: Option<String>,
    #[serde(default)]
    pub debit: Option<Decimal>,
    #[serde(default)]
    pub credit: Option<Decimal>,
    #[serde(default)]
    pub note: Option<String>,
}

/// One adjustment line, typed in the workspace currency's whole minor units.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdjustmentLine {
    pub account: String,
    #[serde(default)]
    pub partner: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub debit_minor: Option<i64>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub credit_minor: Option<i64>,
    #[serde(default)]
    pub note: Option<String>,
}

/// A balanced correction to one ledger of one base entry.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewAdjustment {
    /// The VUK base entry both ledger views are linked to.
    pub id: String,
    pub ledger: LedgerKind,
    /// A caller-stable key: a retry returns the first adjustment.
    pub key: String,
    #[serde(default)]
    pub day: Option<String>,
    pub reason: String,
    pub lines: Vec<AdjustmentLine>,
}

/// An entry written by hand.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewEntry {
    pub year_end: Option<String>,
    #[serde(default)]
    pub day: Option<String>,
    pub description: String,
    pub lines: Vec<NewLine>,
}

/// One entry's reversal, on a day of an open period.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reversing {
    pub id: String,
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// A month of the calendar and whether it is open.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Period {
    /// `2026-10`.
    pub id: String,
    pub state: String,
    pub closed_at: Option<String>,
    pub closed_by: Option<String>,
    pub reopened_at: Option<String>,
    pub reopened_by: Option<String>,
    pub reopen_reason: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Closing {
    /// `2026-10`.
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reopening {
    pub id: String,
    pub reopen_reason: String,
}

/// One lock exception, as the months screen lists it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Exception {
    pub id: String,
    pub period: String,
    pub ledger: LedgerKind,
    /// The person's address, read from their account.
    pub person: String,
    /// The date the owner chose, under the name the form sent.
    pub until: String,
    /// The same date, for the months table.
    pub until_on: String,
    pub reason: String,
    pub granted_by: String,
}

/// The owner grants one person one closed month, until a date.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExceptionGrant {
    pub period: String,
    #[serde(default)]
    pub ledger: LedgerKind,
    pub person: String,
    pub until: String,
    pub reason: String,
}

/// Which journal's seal to walk.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealAsk {
    pub journal: String,
}

/// The chain check: how many sealed entries matched, and the number where it broke.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SealReport {
    pub journal: String,
    pub checked: i64,
    pub ok: bool,
    pub broken: Option<String>,
}

/// An entry of two lines, as a screen writes one: one account debited, one
/// credited, by the same amount.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleEntry {
    pub year_end: Option<String>,
    #[serde(default)]
    pub day: Option<String>,
    pub description: String,
    pub debit_account: String,
    pub credit_account: String,
    pub amount: rust_decimal::Decimal,
    #[serde(default)]
    pub partner: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountFilter {
    /// `all` shows archived accounts too.
    #[serde(default)]
    pub show: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::LedgerKind;
    use surrealdb::types::SurrealValue;

    #[test]
    fn the_ledger_kind_has_only_the_two_fixed_wire_names() {
        assert_eq!(LedgerKind::default(), LedgerKind::VUK);
        assert_eq!(
            serde_json::to_string(&LedgerKind::VUK).expect("VUK"),
            "\"VUK\""
        );
        assert_eq!(
            serde_json::to_string(&LedgerKind::TfrsIfrs).expect("TFRS_IFRS"),
            "\"TFRS_IFRS\""
        );
        assert!(serde_json::from_str::<LedgerKind>("\"OTHER\"").is_err());
        let stored = LedgerKind::TfrsIfrs.into_value();
        assert_eq!(
            LedgerKind::from_value(stored).expect("stored TFRS"),
            LedgerKind::TfrsIfrs
        );
    }
}
