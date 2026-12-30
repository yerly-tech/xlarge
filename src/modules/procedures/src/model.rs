//! A procedure and an execution, as they cross the wire (spec 107).

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Filter {
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub limit: Option<i64>,
    #[serde(default)]
    pub query: Option<String>,
}

/// Opening a draft. Steps are lines of `instruction | check`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewProcedure {
    pub code: String,
    pub name: String,
    pub steps: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewStep {
    pub id: String,
    pub instruction: String,
    pub check: String,
}

/// The check an operator records against one step.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Recording {
    pub id: String,
    /// A step's number. A form's number box arrives as text (spec 107).
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub number: i64,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ProcedureRow {
    pub id: String,
    pub code: String,
    pub version: i64,
    pub name: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StepRow {
    pub number: i64,
    pub instruction: String,
    pub check_label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Procedure {
    #[serde(flatten)]
    pub row: ProcedureRow,
    pub steps: Vec<StepRow>,
    /// True while the template is a draft, so the screen offers the draft's
    /// actions and hides them once it is active.
    pub draft: bool,
    /// True once the template is active, so an execution can be started.
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionRow {
    pub id: String,
    pub code: String,
    pub procedure: String,
    pub procedure_code: String,
    pub procedure_version: i64,
    pub state: String,
    pub operator: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionStepRow {
    pub number: i64,
    pub instruction: String,
    pub check_label: String,
    pub text: Option<String>,
    pub recorded_by: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Execution {
    #[serde(flatten)]
    pub row: ExecutionRow,
    pub steps: Vec<ExecutionStepRow>,
    /// The operator may still record a check and complete.
    pub open: bool,
    /// Waiting for somebody else to review.
    pub completed: bool,
    /// Waiting for somebody else to approve.
    pub reviewed: bool,
    pub can_review: bool,
    pub can_approve: bool,
}
