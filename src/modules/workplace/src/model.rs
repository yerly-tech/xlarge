//! The cafeteria, catering and cleaning as they cross the wire (spec 129).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

pub const MEALS: &[&str] = &["breakfast", "lunch", "dinner"];
pub const EVERY: &[&str] = &["once", "daily", "weekly", "monthly"];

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

// ───────────────────────────── the cafeteria ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct MenuRow {
    pub id: String,
    pub day: String,
    pub meal: String,
    pub soup: Option<String>,
    pub main_course: Option<String>,
    pub side: Option<String>,
    pub dessert: Option<String>,
    pub note: Option<String>,
    pub eaters: i64,
    pub version: i64,
}

/// One who will eat, for whoever plans the kitchen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Eater {
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Menu {
    #[serde(flatten)]
    pub row: MenuRow,
    /// The dishes in a line, for the list.
    pub dishes: String,
    /// Whether this person said they will eat.
    pub mine: bool,
    /// Whether marks are still taken: before the day's cut-off.
    pub may_mark: bool,
    /// When marks close, where the workspace is: `2026-10-15 10:00`.
    pub marks_close: String,
    /// Who will eat, by name, for whoever may change menus.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub who: Option<Vec<Eater>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuFilter {
    /// The first day shown; today unless said.
    #[serde(default)]
    pub from: Option<String>,
    /// How many days from it, 1 to 62; fourteen unless said.
    #[serde(default)]
    pub days: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewMenu {
    pub day: String,
    #[serde(default)]
    pub meal: Option<String>,
    #[serde(default)]
    pub soup: Option<String>,
    #[serde(default)]
    pub main_course: Option<String>,
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub dessert: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MenuChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub soup: Option<String>,
    #[serde(default)]
    pub main_course: Option<String>,
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub dessert: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub id: String,
    pub cutoff_hour: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsChange {
    pub cutoff_hour: i64,
    pub version: i64,
}

// ───────────────────────────── catering ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CateringRow {
    pub id: String,
    pub day: String,
    pub what: String,
    pub supplier: Option<String>,
    pub headcount: i64,
    pub unit_cost: Decimal,
    pub note: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Catered {
    #[serde(flatten)]
    pub row: CateringRow,
    pub supplier_name: Option<String>,
    /// Heads times the cost of one, worked out when read.
    pub cost: Decimal,
}

/// One month of catering: each, how many heads and what it cost.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Month {
    pub month: String,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub served: Vec<Catered>,
    pub heads: i64,
    pub cost: Decimal,
    pub currency: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthFilter {
    /// `2026-10`; this month unless said.
    #[serde(default)]
    pub month: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCatering {
    pub day: String,
    pub what: String,
    #[serde(default)]
    pub supplier: Option<String>,
    pub headcount: i64,
    #[serde(default)]
    pub unit_cost: Option<Decimal>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CateringChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub what: Option<String>,
    #[serde(default)]
    pub headcount: Option<i64>,
    #[serde(default)]
    pub unit_cost: Option<Decimal>,
    #[serde(default)]
    pub note: Option<String>,
}

// ───────────────────────────── cleaning ─────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Area {
    pub id: String,
    pub name: String,
    pub archived: bool,
    pub version: i64,
}

/// What a picker typed.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Searching {
    #[serde(default)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewArea {
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    pub id: String,
    pub area: String,
    pub area_name: String,
    pub title: String,
    pub every: String,
    pub assignee: Option<String>,
    pub created_on: String,
    pub last_done: Option<String>,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Done {
    pub day: String,
    pub done_by: Option<String>,
    pub note: Option<String>,
    pub at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    #[serde(flatten)]
    pub row: TaskRow,
    pub assignee_name: Option<String>,
    /// The day it is due next; none once a task done once is done.
    pub due: Option<String>,
    /// `overdue`, `today`, `later` or `done`, read.
    pub standing: String,
    pub done_today: bool,
    pub can_finish: bool,
    /// Each time it was done, the latest first: on the task's own screen,
    /// empty on the board.
    pub done: Vec<Done>,
}

/// The cleaning board: the tasks, the overdue ones first.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    #[serde(rename = "items")]
    pub tasks: Vec<Task>,
    pub overdue: i64,
    pub due_today: i64,
    /// True when more live tasks exist than this board read.
    pub more: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardFilter {
    /// `due` (the default: overdue and today), `all`.
    #[serde(default)]
    pub show: Option<String>,
    #[serde(default)]
    pub area: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTask {
    pub area: String,
    pub title: String,
    #[serde(default)]
    pub every: Option<String>,
    #[serde(default)]
    pub assignee: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub area: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub every: Option<String>,
    /// An employee's card id; an empty one is nobody.
    #[serde(default)]
    pub assignee: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Doing {
    pub id: String,
    #[serde(default)]
    pub note: Option<String>,
}
