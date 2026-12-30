//! Leads, their pipeline and activities, as they cross the wire (spec 091).
//! People who sign in are named by their e-mail address.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Stage {
    /// Evaluated only on the individual stage screen.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removable: Option<bool>,
    pub id: String,
    /// A name the owner typed, or a dictionary code for one of the four sown.
    pub name: String,
    pub position: i64,
    pub archived: bool,
    pub version: i64,
    /// The pipeline this stage belongs to. None only on a row the carry has
    /// not attached yet.
    pub pipeline: Option<String>,
    pub pipeline_name: Option<String>,
    /// Whole days a deal may sit here before the robot acts. None: no robot.
    pub days: Option<i64>,
    /// `remind`, `todo` or `quote`. None: the robot does nothing. The screen's
    /// choice for that is the word `none`, so that is what the wire says.
    #[serde(serialize_with = "robot_choice")]
    pub robot: Option<String>,
}

/// The column is NONE when the robot is off. A form's first choice is the
/// word `none`, and the screen reads that word back.
fn robot_choice<S: serde::Serializer>(
    robot: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(robot.as_deref().unwrap_or("none"))
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Reason {
    pub id: String,
    pub name: String,
    pub archived: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LeadRow {
    pub id: String,
    pub title: String,
    pub company: Option<String>,
    pub contact: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub message: Option<String>,
    pub source: String,
    pub salesperson: Option<String>,
    pub worth: Decimal,
    pub likelihood: i64,
    /// `low`, `medium`, `high` or `very_high`. A new lead is low.
    pub priority: String,
    /// Who sent this lead. Personal, erased with the contact.
    pub referred_by: Option<String>,
    pub closes_on: Option<String>,
    pub note: Option<String>,
    pub partner: Option<String>,
    pub partner_name: Option<String>,
    pub stage: String,
    pub stage_name: String,
    pub state: String,
    pub lost_reason: Option<String>,
    pub lost_reason_name: Option<String>,
    pub lost_note: Option<String>,
    pub decided_on: Option<String>,
    /// The lead this one was merged into. None while it still stands alone.
    #[serde(default)]
    pub merged_into: Option<String>,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    pub id: String,
    /// The lead, or none when this is a deal's to-do.
    pub lead: Option<String>,
    /// The deal, or none when this is a lead's activity.
    pub deal: Option<String>,
    pub kind: String,
    pub text: String,
    /// The stage robot wrote this to-do. `text` is then a dictionary code,
    /// said in the reader's language when the activity is read. False for
    /// words a person typed, even when those words are the same letters as
    /// a code. Not sent on the wire: the reader already has the words.
    #[serde(default, skip_serializing)]
    pub by_robot: bool,
    pub due_on: Option<String>,
    pub person: Option<String>,
    pub done: bool,
    pub version: i64,
}

/// A lead's screen: its card, its activities, and what may be done with it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lead {
    #[serde(flatten)]
    pub row: LeadRow,
    #[serde(rename = "items")]
    pub activities: Vec<Activity>,
    /// The tags on this lead, joined when two leads are merged.
    pub tags: Vec<String>,
    pub active: bool,
    pub won: bool,
    pub decided: bool,
    /// Won with no partner: one may be made from it.
    pub needs_partner: bool,
    /// Won with a partner: a quote may be made for it.
    pub quotable: bool,
    /// Predicted close chance, 0–100, from how often leads of this source
    /// were already won. None when the workspace has nothing won or lost yet.
    /// Counted as the card is read; the likelihood a person typed is separate.
    pub score: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewLead {
    pub title: String,
    #[serde(default)]
    pub company: Option<String>,
    #[serde(default)]
    pub contact: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// By e-mail; the person writing it when none.
    #[serde(default)]
    pub salesperson: Option<String>,
    #[serde(default)]
    pub worth: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub likelihood: Option<i64>,
    /// `low` when nobody said.
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub referred_by: Option<String>,
    #[serde(default)]
    pub closes_on: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub partner: Option<String>,
    /// The first stage when none (370).
    #[serde(default)]
    pub stage: Option<String>,
}

/// What a lead's card changes: only the fields named.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LeadChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub company: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub contact: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub email: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub phone: Option<Option<String>>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub salesperson: Option<Option<String>>,
    #[serde(default)]
    pub worth: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub likelihood: Option<i64>,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub referred_by: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub closes_on: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub note: Option<Option<String>>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub partner: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Moving {
    pub id: String,
    pub version: i64,
    pub stage: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Losing {
    pub id: String,
    pub version: i64,
    /// One of the reasons, by id; words of one's own in `note` instead.
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct At {
    pub id: String,
    pub version: i64,
}

/// Winning a lead. The button sends the id and the version; the pipeline is
/// Sales when the salesperson does not pick one (spec 174).
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Winning {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub pipeline: Option<String>,
}

/// Two leads to join. The older one is kept, whichever id was named first.
/// `version` is the version of `id` the caller read. `other_version` is the
/// version of `other` when the caller read that too. A screen that only
/// shows `id` leaves it out.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergePair {
    pub id: String,
    pub version: i64,
    pub other: String,
    #[serde(default)]
    pub other_version: Option<i64>,
}

/// A tag to put on a lead. The same name again is the same tag.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewTag {
    pub id: String,
    pub name: String,
}

/// The tag row that was written. The lead screen reads the same name back
/// on the lead, as `tags`.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: String,
    pub lead: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ById {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewActivity {
    /// The lead, by id.
    pub id: String,
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub due_on: Option<String>,
    /// By e-mail; the lead's salesperson when none.
    #[serde(default)]
    pub person: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewStage {
    pub name: String,
    /// The stage it goes after, by id; last when none.
    #[serde(default)]
    pub after: Option<String>,
    /// The pipeline it belongs to. Sales when none, unless `after` names a
    /// stage, which keeps that stage's pipeline.
    #[serde(default)]
    pub pipeline: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Naming {
    pub id: String,
    pub version: i64,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReason {
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeadFilter {
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    /// `low`, `medium`, `high` or `very_high`. Absent: every priority.
    #[serde(default)]
    pub priority: Option<String>,
}

/// One stage's active leads: how many, what they may be worth, and that
/// weighted by how likely each is (342, 347).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageFigure {
    pub id: String,
    pub name: String,
    pub leads: i64,
    pub worth: Decimal,
    pub weighted: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthFigure {
    pub id: String,
    pub month: String,
    pub won: i64,
    pub lost: i64,
    pub won_worth: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasonFigure {
    pub id: String,
    pub reason: String,
    pub lost: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pipeline {
    pub stages: Vec<StageFigure>,
    pub months: Vec<MonthFigure>,
    pub reasons: Vec<ReasonFigure>,
    pub worth: Decimal,
    pub weighted: Decimal,
    pub currency: String,
}

/// The website's form as its owner sets it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Form {
    pub id: String,
    pub open: bool,
    pub sentence: Option<String>,
    pub ask_phone: bool,
    pub ask_company: bool,
    pub ask_message: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FormChange {
    /// The form's own record, which a corrected value names; there is one.
    #[serde(default)]
    pub id: Option<String>,
    pub version: i64,
    #[serde(default)]
    pub open: Option<bool>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
    pub sentence: Option<Option<String>>,
    #[serde(default)]
    pub ask_phone: Option<bool>,
    #[serde(default)]
    pub ask_company: Option<bool>,
    #[serde(default)]
    pub ask_message: Option<bool>,
}

/// What a visitor sent through the website's form.
#[derive(Debug, Clone, Default)]
pub struct Inquiry {
    pub name: String,
    pub email: String,
    pub phone: Option<String>,
    pub company: Option<String>,
    pub message: Option<String>,
    pub source: Option<String>,
    pub medium: Option<String>,
    pub campaign: Option<String>,
}

/// Somebody who may sign in, for a picker.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub email: String,
    pub name: String,
}

/// One pipeline. `name` is a dictionary code for Sales, or words the owner typed.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PipelineRow {
    pub id: String,
    pub name: String,
    pub position: i64,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPipeline {
    pub name: String,
}

/// A deal as a list row and as its own screen.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DealRow {
    pub id: String,
    pub title: String,
    pub partner: String,
    pub partner_name: String,
    pub amount: Decimal,
    /// Monthly recurring revenue, whole minor units at `monthly_places`. None:
    /// not recurring.
    pub monthly_kurus: Option<i64>,
    /// The places it is counted at. None was written at two.
    #[serde(default)]
    pub monthly_places: Option<i64>,
    pub recurring_plan: Option<String>,
    pub recurring_plan_name: Option<String>,
    /// What one period of the plan comes to, whole minor units at
    /// `recurring_places`.
    pub recurring_kurus: Option<i64>,
    #[serde(default)]
    pub recurring_places: Option<i64>,
    pub salesperson: Option<String>,
    pub stage: String,
    pub stage_name: String,
    pub pipeline: Option<String>,
    pub pipeline_name: Option<String>,
    pub lead: Option<String>,
    pub contact: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub message: Option<String>,
    pub note: Option<String>,
    /// Active, won or lost, apart from the stage.
    pub state: String,
    pub lost_reason: Option<String>,
    pub lost_reason_name: Option<String>,
    pub lost_note: Option<String>,
    /// The workspace's day it was won or lost.
    pub decided_on: Option<String>,
    pub entered_on: String,
    pub robot_on: Option<String>,
    pub quote: Option<String>,
    /// The next meeting still to come, written for the row; none when the
    /// workspace has no meetings or none is planned (spec 196).
    #[serde(default)]
    #[surreal(default)]
    pub next_meeting: Option<String>,
    pub version: i64,
}

/// A deal's screen: its card, the to-dos written on it and its meetings.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Deal {
    #[serde(flatten)]
    pub row: DealRow,
    #[serde(rename = "items")]
    pub activities: Vec<Activity>,
    /// Every meeting planned from this deal, the soonest first (spec 196).
    pub meetings: Vec<crate::meetings::DealMeeting>,
    pub can_schedule: bool,
    /// Active: it may be won, lost or moved.
    pub active: bool,
    /// Won or lost: it may be reopened, and it is not moved.
    pub decided: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewDeal {
    pub title: String,
    pub partner: String,
    #[serde(default)]
    pub amount: Option<Decimal>,
    /// Sales when none.
    #[serde(default)]
    pub pipeline: Option<String>,
    /// By e-mail; the person writing it when none.
    #[serde(default)]
    pub salesperson: Option<String>,
    #[serde(default)]
    pub contact: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DealFilter {
    #[serde(default)]
    pub pipeline: Option<String>,
    /// Active when nobody asked. Won and lost are asked by name.
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MovingDeal {
    pub id: String,
    pub version: i64,
    pub stage: String,
}

/// What the stage robot is, on the stage's own screen.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StageRobot {
    pub id: String,
    pub version: i64,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub days: Option<i64>,
    #[serde(default)]
    pub robot: Option<String>,
}

/// The script's only argument: which deal.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DealRef {
    pub deal: String,
}

/// Deals by pipeline and stage, read, never stored (342, 347). The stages
/// count active deals. Won and lost are apart, with their own sums.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DealFigures {
    pub stages: Vec<DealFigure>,
    pub outcomes: Vec<DealOutcome>,
}

/// Active deals in one stage.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DealFigure {
    pub id: String,
    pub pipeline: String,
    pub pipeline_name: String,
    pub stage: String,
    pub stage_name: String,
    pub deals: i64,
    pub amount: Decimal,
}

/// Won, or lost, across every pipeline: how many, and the sum of their amounts.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DealOutcome {
    pub id: String,
    pub state: String,
    pub deals: i64,
    pub amount: Decimal,
}
