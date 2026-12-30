//! Projects, their tasks and the hours logged on them, as they cross the wire
//! (spec 089). People are named by their e-mail address, as a
//! nonconformity's owner is (spec 022).

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

/// A project's row.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRow {
    pub id: String,
    pub company: String,
    pub name: String,
    pub partner: Option<String>,
    pub partner_name: Option<String>,
    pub manager: Option<String>,
    pub state: String,
    pub starts_on: Option<String>,
    pub deadline: Option<String>,
    pub note: Option<String>,
    pub rate: Option<Decimal>,
    pub service: Option<String>,
    pub service_name: Option<String>,
    /// The sales order line that opened this, when a confirmed service line did.
    pub sale_line: Option<String>,
    pub version: i64,
}

/// A project as its list shows it: where it stands, worked out when read
/// (docs/invariants.md 1070).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    #[serde(flatten)]
    pub row: ProjectRow,
    pub tasks: i64,
    pub done: i64,
    /// "3 / 5", what a list shows.
    pub progress: String,
}

/// A task's row.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    pub id: String,
    pub company: String,
    pub project: String,
    pub name: String,
    pub assignee: Option<String>,
    /// The stage it stands in, when the project has one.
    pub stage: Option<String>,
    /// The task it sits under, one level only.
    pub parent: Option<String>,
    pub state: String,
    pub priority: i64,
    pub planned_hours: Decimal,
    pub deadline: Option<String>,
    pub note: Option<String>,
    /// The sales order line that opened this task, when a confirmed service line did.
    pub sale_line: Option<String>,
    pub version: i64,
}

/// A task as a screen shows it: its hours logged, and whether it is late.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    #[serde(flatten)]
    pub row: TaskRow,
    pub logged_hours: Decimal,
    /// Planned hours minus what is logged. Negative when the task is over.
    pub remaining_hours: Decimal,
    /// The hours logged past the plan, or zero when the plan still covers them.
    pub over_hours: Decimal,
    /// What the hours spent on it cost, from each person's hourly rate, in
    /// minor currency units (spec 178, C53). Nought while no line has a rate.
    pub cost_kurus: i64,
    pub late: bool,
}

/// A line of hours.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct HoursRow {
    pub id: String,
    pub company: String,
    pub task: String,
    pub task_name: String,
    pub project: String,
    pub project_name: String,
    pub person: String,
    /// The account's own id, for the hourly rate its card keeps.
    pub person_id: String,
    pub day: String,
    pub hours: Decimal,
    pub text: Option<String>,
    pub written_by: String,
    /// The account that wrote it, which is who may correct it that day.
    pub writer: String,
    pub written_on: String,
    pub billed_by: Option<String>,
    pub version: i64,
}

/// One person's hours on a project, planned against logged.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ByPerson {
    pub person: String,
    pub planned: Decimal,
    pub logged: Decimal,
    /// What their hours cost, in minor currency units.
    pub cost_kurus: i64,
}

/// A project's screen: its card, its tasks by state, its hours and where it
/// stands.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub can_bill: bool,
    #[serde(flatten)]
    pub row: ProjectRow,
    pub active: bool,
    pub todo: Vec<Task>,
    pub doing: Vec<Task>,
    #[serde(rename = "doneTasks")]
    pub done_tasks: Vec<Task>,
    /// Every task, for the list a phone shows.
    #[serde(rename = "items")]
    pub all: Vec<Task>,
    pub hours: Vec<HoursRow>,
    pub tasks: i64,
    pub done: i64,
    pub progress: String,
    pub planned: Decimal,
    pub logged: Decimal,
    pub unbilled: Decimal,
    /// What the logged hours cost, in minor currency units (spec 178, C53).
    pub cost_kurus: i64,
    /// What the billed hours were invoiced at, in minor currency units, at the sales
    /// line's price (spec 178, A38). Nought when this project has no sales line.
    pub invoiced_kurus: i64,
    /// Invoiced minus the hours' cost, in minor currency units. Negative when the
    /// hours cost more than was invoiced.
    pub profit_kurus: i64,
    pub by_person: Vec<ByPerson>,
    pub late: Vec<Task>,
    /// The latest status update, read when the card is. None until one is written.
    pub latest_status: Option<String>,
    pub latest_title: Option<String>,
    pub latest_day: Option<String>,
    pub latest_note: Option<String>,
}

/// One kept status update (spec 197). The card shows the latest of these.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StatusUpdate {
    pub id: String,
    pub status: String,
    pub title: String,
    pub day: String,
    pub note: Option<String>,
}

/// A status update written on a project.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewStatus {
    /// The project, by id. The project's screen sends the record it is about.
    pub id: String,
    pub status: String,
    pub title: String,
    pub day: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewProject {
    pub name: String,
    #[serde(default)]
    pub partner: Option<String>,
    /// An e-mail address; the person writing it when none.
    #[serde(default)]
    pub manager: Option<String>,
    #[serde(default)]
    pub starts_on: Option<String>,
    #[serde(default)]
    pub deadline: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub rate: Option<Decimal>,
    /// A product of kind service, by id.
    #[serde(default)]
    pub service: Option<String>,
}

/// A sales order line marked so that confirming its order opens a project.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct SaleLineArm {
    pub id: String,
    pub company: String,
    pub line: String,
    /// The order, by id.
    pub order: String,
    /// The project opened from it, once the order is confirmed.
    pub project: Option<String>,
    /// The task opened with that project.
    pub task: Option<String>,
    pub version: i64,
}

/// Which sales order line should open a project.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArmLine {
    /// The line, by id.
    pub line: String,
}

/// What a project's card changes: only the fields named (contract rule 17).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub partner: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub manager: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub starts_on: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub deadline: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub rate: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub service: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTask {
    /// The project, by id.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub assignee: Option<String>,
    /// Another task of the same project, itself at the root.
    #[serde(default)]
    pub parent: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub priority: Option<i64>,
    #[serde(default)]
    pub planned_hours: Option<Decimal>,
    #[serde(default)]
    pub deadline: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

/// What a task changes where it is read: only the fields named.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub assignee: Option<Option<String>>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub priority: Option<i64>,
    #[serde(default)]
    pub planned_hours: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub deadline: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
}

/// A line of hours written.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewHours {
    /// The task, by id; `id` on the task's own screen, which sends the record
    /// it is about.
    #[serde(alias = "id")]
    pub task: String,
    pub hours: Decimal,
    /// A day, `YYYY-MM-DD`; today where the workspace is when none.
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    /// Whose hours, by e-mail: a manager's or the owner's to name; one's
    /// own when none.
    #[serde(default)]
    pub person: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HoursChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub hours: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub text: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

/// Billing a project's hours up to a day.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Billing {
    pub id: String,
    pub version: i64,
    /// The last day billed, `YYYY-MM-DD`; today when none.
    #[serde(default)]
    pub until: Option<String>,
}

/// What a bill made.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Billed {
    /// The draft sales order, when the hours were billed at the project's rate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<String>,
    /// The draft invoice, when a service line's project billed each hour entry
    /// at that line's price (spec 178, A38).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invoice: Option<String>,
    pub lines: usize,
    pub hours: Decimal,
}

/// Which projects a list shows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFilter {
    #[serde(default)]
    pub state: Option<String>,
}

/// Which week My timesheet shows.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Week {
    /// Any day of it, `YYYY-MM-DD`; this week when none.
    #[serde(default)]
    pub day: Option<String>,
}

/// A week of one's own hours.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timesheet {
    pub from: String,
    pub to: String,
    #[serde(rename = "items")]
    pub lines: Vec<HoursRow>,
    pub total: Decimal,
    pub days: Vec<DayTotal>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DayTotal {
    pub day: String,
    pub hours: Decimal,
    /// Minor currency units per hour of this person's time, in force on this day.
    /// Absent when the workspace keeps no such rate. Not the price the
    /// project bills at.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hour_cost_kurus: Option<i64>,
}

/// Somebody who may sign in, for a picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub email: String,
    pub name: String,
}

/// What removing a line did: once, then nothing (docs/invariants.md 1077).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Removed {
    pub removed: bool,
}

/// A task of an open project, as a picker shows it: "Project: task".
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OpenTask {
    pub id: String,
    pub name: String,
    pub label: String,
}
