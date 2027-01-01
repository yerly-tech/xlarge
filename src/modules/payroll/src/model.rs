//! The rates, pay cards, runs and payslips as they cross the wire (spec 130).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

// ───────────────────────────── the rates ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ParameterRow {
    pub id: String,
    pub key: String,
    pub value: Decimal,
    pub first_day: String,
    pub last_day: Option<String>,
    pub kind: String,
    pub source: Option<String>,
    pub secondary: bool,
    pub file: Option<String>,
    pub note: Option<String>,
    pub accepted_by_email: Option<String>,
    pub accepted_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// A rate as a list shows it: accepted or not.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Parameter {
    #[serde(flatten)]
    pub row: ParameterRow,
    pub accepted: bool,
    /// What the product's file says for some of its days, where that is
    /// another value: a row accepted before the file was corrected.
    pub file_differs: bool,
    pub file_value: Option<Decimal>,
    pub file_source: Option<String>,
    pub file_note: Option<String>,
    /// Whether this person may take the file's value for the days no closed
    /// run used, if any is left.
    pub may_take: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParameterFilter {
    /// The rows in force on some day of this year; this year unless said.
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    /// `all` (the default), `waiting` (not accepted), `accepted`, or
    /// `differs` (the product's file says another value).
    #[serde(default)]
    pub show: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewParameter {
    pub key: String,
    pub value: Decimal,
    pub first_day: String,
    #[serde(default)]
    pub last_day: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// The owner accepts every row in force on some day between two days.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Accepting {
    pub from: String,
    pub until: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Loading {
    /// One of the files the product offers: `tr-2026`, `tr-2027`.
    pub file: String,
}

/// What a file gave: the rows written, and those left because a row of the
/// same rate is in force on some of their days already.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Loaded {
    pub file: String,
    pub written: usize,
    pub left: Vec<String>,
    /// The rows there already whose value is not the file's.
    pub differs: Vec<Differs>,
}

/// A figure a file of the product still awaits: the rate, its days, and who
/// publishes it when.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Awaited {
    pub key: String,
    pub first_day: String,
    pub last_day: String,
    pub note: String,
    pub file: String,
}

/// A row that is there and what the file says instead.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Differs {
    pub id: String,
    pub key: String,
    pub first_day: String,
    pub value: Decimal,
    pub file_value: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub id: String,
    pub treasury_discount: bool,
    pub manufacturing: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChange {
    #[serde(default)]
    pub treasury_discount: Option<bool>,
    #[serde(default)]
    pub manufacturing: Option<bool>,
    pub version: i64,
}

// ───────────────────────────── pay cards ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CardRow {
    pub id: String,
    pub employee: String,
    pub employee_name: Option<String>,
    pub from_on: String,
    pub gross: Decimal,
    pub meal_daily: Decimal,
    pub travel_daily: Decimal,
    pub disability: i64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCard {
    /// An employee's card id.
    pub employee: String,
    pub from_on: String,
    pub gross: Decimal,
    #[serde(default)]
    pub meal_daily: Option<Decimal>,
    #[serde(default)]
    pub travel_daily: Option<Decimal>,
    /// 0 to 3, as a choice sends it, as text.
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub disability: Option<i64>,
    #[serde(default)]
    pub note: Option<String>,
}

// ───────────────────────────── runs ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RunRow {
    pub id: String,
    /// The company this run belongs to (spec 189). Closing posts into its books.
    pub company: String,
    pub month: String,
    pub state: String,
    pub worked_at: Option<chrono::DateTime<chrono::Utc>>,
    pub left_before_month: Option<String>,
    pub unavailable: Option<String>,
    pub no_pay_card: Option<String>,
    pub missing_holiday_year: Option<String>,

    pub closed_on: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LineRow {
    pub id: String,
    pub run: String,
    pub month: String,
    pub run_state: String,
    /// Whether what is typed beside the wage may still change: a draft's.
    pub may_change: bool,
    pub employee: String,
    pub employee_name: String,
    pub paid_on: String,
    pub days: i64,
    pub meal_days: i64,
    #[serde(default, skip_serializing)]
    pub automatic_days: Option<bool>,
    pub check_meal_days: bool,
    pub extra: Decimal,
    /// The hours attendance counted beyond the day and the week, and what
    /// they came to (spec 178, C41).
    pub overtime_hours: Decimal,
    pub overtime_pay: Decimal,
    /// How the hours above fall across a month's end: the next month's working
    /// reads it, an answer says only `has_split_week`.
    #[serde(default, skip_serializing)]
    pub overtime_week: Option<OvertimeWeek>,
    pub has_split_week: bool,
    pub gross: Decimal,
    pub meal_cash: Decimal,
    pub travel_cash: Decimal,
    pub total_pay: Decimal,
    pub sgk_base: Decimal,
    pub employee_sgk: Decimal,
    pub employee_unemployment: Decimal,
    pub employer_sgk: Decimal,
    pub employer_unemployment: Decimal,
    pub treasury_discount: Decimal,
    pub tax_exempt_allowances: Decimal,
    pub disability_deduction: Decimal,
    pub tax_base: Decimal,
    pub cumulative_before: Decimal,
    pub income_tax_worked: Decimal,
    pub min_wage_tax_exemption: Decimal,
    pub income_tax: Decimal,
    pub stamp_tax_worked: Decimal,
    pub stamp_tax_exemption: Decimal,
    pub stamp_tax: Decimal,
    pub net: Decimal,
    pub employer_cost: Decimal,
    /// What the year's closed months withheld too little, because the minimum
    /// wage's exemption was counted from before the person started; each of
    /// those months and its amount. Said, never put right by itself.
    pub tax_short: Decimal,
    pub has_tax_short: bool,
    pub tax_short_months: Vec<ShortMonth>,
}

/// Weekly overtime paid across month boundaries. The next payslip
/// subtracts only the minutes paid for this month's final week.
#[derive(Debug, Default, Clone, Serialize, Deserialize, SurrealValue)]
pub struct OvertimeWeek {
    pub paid_minutes: i64,
    pub carried_minutes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_from: Option<Vec<String>>,
}

/// A closed month whose income tax was too low, and by how much.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ShortMonth {
    pub month: String,
    pub amount: Decimal,
}

/// The same on a run: whose month it was. `id` is the person's line.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortLine {
    pub id: String,
    pub employee_name: String,
    pub month: String,
    pub amount: Decimal,
}

/// A run, its lines and its totals.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    #[serde(flatten)]
    pub row: RunRow,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub lines: Vec<LineRow>,
    pub people: i64,
    pub total_pay: Decimal,
    pub net: Decimal,
    pub income_tax: Decimal,
    pub stamp_tax: Decimal,
    pub social_security: Decimal,
    pub employer_cost: Decimal,
    /// The closed months that withheld too little income tax, of everybody
    /// in the run, and what they come to.
    pub tax_short: Decimal,
    pub has_tax_short: bool,
    pub short: Vec<ShortLine>,
    pub weeks_to_check: Option<String>,
    pub may_work_out: bool,
    pub may_review: bool,
    pub may_reopen: bool,
    pub may_close: bool,
    pub may_cancel: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewRun {
    /// `2026-04`.
    pub month: String,
}

/// What is typed beside a person's wage in a draft run.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineChange {
    pub id: String,
    /// As a box sends it, `"1.250,50"` too; emptied, nought.
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_decimal")]
    pub extra: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned_whole")]
    pub meal_days: Option<i64>,
}
