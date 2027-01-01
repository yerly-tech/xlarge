//! Work centres, bills and manufacturing orders as they cross the wire
//! (spec 092).

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Centre {
    pub id: String,
    pub company: String,
    pub code: String,
    pub name: String,
    pub rate: Decimal,
    pub minutes_a_day: Option<i64>,
    pub active: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    /// The component's id. Empty on a line read before it was kept.
    #[serde(default)]
    pub product: String,
    pub sku: String,
    pub name: String,
    pub qty: Decimal,
    /// Extra material expected lost, as a percentage of the line. None on a
    /// line written before the field is nought.
    #[serde(default)]
    pub scrap_pct: Decimal,
}

/// A by-product of a run (spec 178). `share` is the percentage of the
/// order's cost it takes, from nought to 100.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Byproduct {
    pub sku: String,
    pub name: String,
    pub qty: Decimal,
    pub share: Decimal,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub name: String,
    pub centre: String,
    pub centre_name: String,
    pub minutes: Decimal,
    /// A PDF or a picture, as the attachment's id.
    #[serde(default)]
    pub instruction: Option<String>,
    /// The operation that must be done or skipped before this one starts.
    #[serde(default)]
    pub depends_on: Option<String>,
    /// Another work centre's code, used when this one is already full.
    #[serde(default)]
    pub alternative: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BillRow {
    pub id: String,
    pub company: String,
    pub product: String,
    pub sku: String,
    pub product_name: String,
    pub name: String,
    pub yields: Decimal,
    pub active: bool,
    /// `normal` or `phantom`. A bill written before kits is normal.
    #[serde(default = "normal_bill")]
    pub kind: String,
    pub parts: Vec<Part>,
    #[serde(default)]
    pub byproducts: Vec<Byproduct>,
    pub steps: Vec<Step>,
    pub version: i64,
}

/// A line of a list a screen draws, counted from one.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Numbered<T: Serialize> {
    pub position: usize,
    #[serde(flatten)]
    pub line: T,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bill {
    #[serde(flatten)]
    pub row: BillRow,
    #[serde(rename = "items")]
    pub numbered_parts: Vec<Numbered<Part>>,
    pub numbered_byproducts: Vec<Numbered<Byproduct>>,
    pub numbered_steps: Vec<Numbered<Step>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct CopiedStep {
    pub name: String,
    pub centre: String,
    pub centre_name: String,
    pub rate: Decimal,
    pub minutes: Decimal,
    /// A PDF or a picture, as the attachment's id, copied with the operation.
    #[serde(default)]
    pub instruction: Option<String>,
    /// The operation that must be done or skipped before this one starts.
    #[serde(default)]
    pub depends_on: Option<String>,
    /// The other work centre's code, as the bill named it.
    #[serde(default)]
    pub alternative: Option<String>,
    /// Planned, started, done or skipped (spec 093).
    #[serde(default = "planned")]
    pub state: String,
    /// The minutes it really took, where it is done.
    #[serde(default)]
    pub taken: Option<Decimal>,
    /// Who did it, by e-mail.
    #[serde(default)]
    pub by: Option<String>,
}

fn planned() -> String {
    "planned".into()
}

fn normal_bill() -> String {
    "normal".into()
}

/// One operation of an order, by its line, at the order's version.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OnStep {
    pub id: String,
    pub version: i64,
    /// Counted from one; the operation picker sends the position as text.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
    /// The minutes it took, where it is done.
    #[serde(default)]
    pub minutes: Option<Decimal>,
}

/// A work centre's planned minutes on one day, beside what it has.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Load {
    pub id: String,
    pub centre: String,
    pub centre_name: String,
    pub day: String,
    pub minutes: Decimal,
    pub capacity: Option<i64>,
    pub over: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct OrderRow {
    pub id: String,
    pub company: String,
    pub code: String,
    pub bill: String,
    pub bill_name: String,
    pub sku: String,
    pub product_name: String,
    pub qty: Decimal,
    pub planned_on: Option<String>,
    pub shelf: String,
    pub note: Option<String>,
    pub state: String,
    /// The order this one was opened under, when a component is made to order.
    #[serde(default)]
    pub parent: Option<String>,
    pub copied_parts: Vec<Part>,
    #[serde(default)]
    pub copied_byproducts: Vec<Byproduct>,
    pub copied_steps: Vec<CopiedStep>,
    pub scrap: Option<Decimal>,
    /// What the order's runs made and scrapped (spec 116).
    pub runs_good: Decimal,
    pub runs_scrap: Decimal,
    pub produced: Option<Decimal>,
    pub operator: Option<String>,
    pub team: Option<String>,
    pub lot: Option<String>,
    pub materials: Option<Decimal>,
    pub conversion: Option<Decimal>,
    /// Currency precision at completion. Older orders used two places.
    pub places: Option<u32>,
    pub done_at: Option<chrono::DateTime<chrono::Utc>>,
    pub version: i64,
}

/// A component as an order's screen shows it: the batches it may come from,
/// the earliest to expire first, where the product is kept by batch.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PartToUse {
    pub position: usize,
    #[serde(flatten)]
    pub part: Part,
    pub by_batch: bool,
    /// "B-1 (12, 2026-11-30); B-2 (5)", what a person picks from.
    pub batches: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said: Option<serde_json::Value>,
    #[serde(flatten)]
    pub row: OrderRow,
    #[serde(rename = "items")]
    pub parts: Vec<PartToUse>,
    pub steps: Vec<Numbered<CopiedStep>>,
    pub draft: bool,
    pub confirmed: bool,
    pub in_progress: bool,
    pub open: bool,
    /// Done, so it can be taken apart. The order itself never changes.
    pub done: bool,
    /// What the operations will add or added: Σ minutes × rate ÷ 60.
    pub operations_cost: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewCentre {
    pub code: String,
    pub name: String,
    pub rate: Decimal,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub minutes_a_day: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CentreChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub rate: Option<Decimal>,
    #[serde(default, deserialize_with = "xlarge_platform::wire::optional_whole")]
    pub minutes_a_day: Option<i64>,
    #[serde(default)]
    pub active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewBill {
    /// The product it makes, by SKU.
    pub product: String,
    pub name: String,
    /// One unless another is given (316).
    #[serde(default)]
    pub yields: Option<Decimal>,
    /// `normal` or `phantom`. Absent is normal.
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BillChange {
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub yields: Option<Decimal>,
    #[serde(default)]
    pub active: Option<bool>,
    /// `normal` or `phantom`.
    #[serde(default)]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewPart {
    pub id: String,
    pub version: i64,
    /// The component, by SKU.
    pub product: String,
    pub qty: Decimal,
    /// Extra material expected lost, as a percentage of the line. Nought
    /// when none is said.
    #[serde(default)]
    pub scrap_pct: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewByproduct {
    pub id: String,
    pub version: i64,
    /// The by-product, by SKU.
    pub product: String,
    pub qty: Decimal,
    /// The percentage of the order's cost this line takes.
    pub share: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewStep {
    pub id: String,
    pub version: i64,
    pub name: String,
    /// The work centre, by code.
    pub centre: String,
    pub minutes: Decimal,
    /// A PDF or a picture, as the attachment's id the upload answered with.
    #[serde(default)]
    pub instruction: Option<String>,
    /// Another operation of this bill, by its name.
    #[serde(default)]
    pub depends_on: Option<String>,
    /// A work centre to use when this one is full that day, by code.
    #[serde(default)]
    pub alternative: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LineGone {
    pub id: String,
    pub version: i64,
    /// Counted from one; a screen's number box sends it as text.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub position: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewOrder {
    /// The bill, by id; `id` on the bill's own screen, which sends the record
    /// it is about.
    #[serde(alias = "id")]
    pub bill: String,
    pub qty: Decimal,
    #[serde(default)]
    pub planned_on: Option<String>,
    /// An internal place of stock's, by code; the first one when none.
    #[serde(default)]
    pub shelf: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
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

/// Completing an order: the batches picked for the components kept by
/// batch, the scrap, who made it, and the new batch's days.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Completing {
    pub id: String,
    pub version: i64,
    /// "SKU=BATCH" pairs, one per component kept by batch, separated by
    /// commas or new lines, as a person types them from the batches shown.
    #[serde(default)]
    pub picks: Option<String>,
    #[serde(default)]
    pub scrap: Option<Decimal>,
    /// By e-mail; the person completing it when none.
    #[serde(default)]
    pub operator: Option<String>,
    #[serde(default)]
    pub team: Option<String>,
    /// The new batch's code where the product is kept by batch; the order's
    /// number when none.
    #[serde(default)]
    pub lot: Option<String>,
    #[serde(default)]
    pub expires_on: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderFilter {
    #[serde(default)]
    pub state: Option<String>,
}

/// The bills that make a product and the ones that use it, for its screen.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfProduct {
    pub any: bool,
    pub makes: Vec<BillRow>,
    pub uses: Vec<BillRow>,
}

/// One batch in a tree of what a batch was made from or went into: how deep
/// it is, which batch of which product, and the order between (spec 093).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeLine {
    pub id: String,
    pub level: usize,
    pub sku: String,
    pub lot: String,
    /// The order that made it (made from) or that it went into (went into).
    pub order: String,
    /// "  " per level and the batch, what a table draws.
    pub label: String,
}

/// One component put back by an unbuild, in the batch it was used from.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Returned {
    pub sku: String,
    pub name: String,
    pub qty: Decimal,
    pub lot: Option<String>,
}

/// A done order taken apart: the goods off the shelf, the components back,
/// with the batches. The operations' books entry is reversed once.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Unbuild {
    pub id: String,
    pub code: String,
    pub order: String,
    pub sku: String,
    pub lot: Option<String>,
    pub qty: Decimal,
    pub shelf: String,
    pub returned: Vec<Returned>,
}

/// A draft split in two. `qty` stays on this order; the rest is a new draft.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Split {
    pub id: String,
    pub code: String,
    pub qty: Decimal,
    pub opened: String,
    pub opened_code: String,
    pub opened_qty: Decimal,
}

/// What stays on a draft. The rest becomes another draft of the same bill.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SplitAt {
    pub id: String,
    pub version: i64,
    pub qty: Decimal,
}

/// Two drafts of one bill on one shelf, folded into the first.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeWith {
    pub id: String,
    pub version: i64,
    /// The other draft, by its id.
    pub other: String,
}

/// One component an order needs, against what the shelf holds.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ComponentStock {
    pub sku: String,
    pub name: String,
    pub required: Decimal,
    pub on_hand: Decimal,
    pub short: bool,
}

/// What an order will use, and whether the shelf has it.
///
/// `items`, not `rows`: a screen read whose answer has `rows` is stored as
/// that list alone, so a table bound to `/availability/rows` would be empty.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    pub items: Vec<ComponentStock>,
}

/// Both ways from one batch, and whether a branch was cut at the depth.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LotTree {
    pub any: bool,
    pub made_from: Vec<TreeLine>,
    pub went_into: Vec<TreeLine>,
    pub cut: bool,
}

// ───────────────────────────── the shop floor (spec 116) ─────────────────────────────

/// A reason the owner keeps: why a centre was down, or why units were
/// scrapped. A sown one's name is a dictionary code.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Reason {
    pub id: String,
    pub company: String,
    pub kind: String,
    pub name: String,
    pub archived: bool,
    pub position: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewReason {
    /// `downtime` or `scrap`.
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReasonFilter {
    #[serde(default)]
    pub kind: Option<String>,
}

/// One row of a centre's state log.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct StateRow {
    pub id: String,
    pub centre: String,
    pub state: String,
    pub reason: Option<String>,
    pub reason_name: Option<String>,
    pub at: DateTime<Utc>,
    pub by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct RunScrap {
    pub reason: String,
    pub reason_name: String,
    pub qty: Decimal,
}

/// A run of an order on a work centre.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub company: String,
    pub order: String,
    pub order_code: String,
    pub sku: String,
    pub centre: String,
    pub centre_code: String,
    pub started_at: DateTime<Utc>,
    pub stopped_at: Option<DateTime<Utc>>,
    pub good: Option<Decimal>,
    pub scrap: Vec<RunScrap>,
    pub by: String,
    pub version: i64,
}

/// Units scrapped for one reason, as a stop is told them.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scrapped {
    /// The reason, by its id or its name.
    pub reason: String,
    pub qty: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Starting {
    /// The centre, by its id.
    #[serde(alias = "id")]
    pub centre: String,
    /// The order in progress, by its id.
    pub order: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Stopping {
    /// The centre, by its id.
    #[serde(alias = "id")]
    pub centre: String,
    pub good: Decimal,
    /// Units scrapped by reason, as the API sends them.
    #[serde(default)]
    pub scrap: Vec<Scrapped>,
    /// One reason's scrap, as the screen's form sends it.
    #[serde(default)]
    pub scrap_qty: Option<Decimal>,
    #[serde(default)]
    pub scrap_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StateChange {
    /// The centre, by its id.
    #[serde(alias = "id")]
    pub centre: String,
    pub state: String,
    /// Why it is down, by the reason's id or name.
    #[serde(default)]
    pub reason: Option<String>,
}

/// A centre's floor: its state now, its open run, today's states, its runs.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Floor {
    pub id: String,
    pub code: String,
    pub name: String,
    pub state: String,
    pub reason_now: Option<String>,
    pub running: bool,
    pub open: bool,
    pub open_run: Option<Run>,
    /// The equipment kept here, where the workspace keeps equipment.
    pub equipment: Vec<KeptHere>,
    pub states: Vec<StateRow>,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FloorRow {
    pub id: String,
    pub code: String,
    pub name: String,
    pub state: String,
    pub reason_name: Option<String>,
    pub order_code: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Period {
    #[serde(default)]
    pub from: Option<String>,
    #[serde(default)]
    pub to: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OeeRow {
    pub centre: String,
    pub code: String,
    pub name: String,
    pub planned: i64,
    pub running: i64,
    pub good: Decimal,
    pub scrap: Decimal,
    pub availability: Decimal,
    pub performance: Decimal,
    pub quality: Decimal,
    /// The product of the three, as a percentage.
    pub oee: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Oee {
    pub from: String,
    pub to: String,
    /// Not `rows`: an answer with rows is read as a list.
    #[serde(rename = "items")]
    pub rows: Vec<OeeRow>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParetoRow {
    pub reason: String,
    pub name: String,
    /// Minutes down, or units scrapped.
    pub amount: Decimal,
    /// The running share, as a percentage.
    pub share: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pareto {
    pub from: String,
    pub to: String,
    pub downtime: Vec<ParetoRow>,
    pub scrap: Vec<ParetoRow>,
}

/// A piece of equipment kept at a work centre (767).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptHere {
    pub id: String,
    pub code: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Keeping {
    /// The centre.
    #[serde(alias = "centre")]
    pub id: String,
    /// The equipment, by its code or its id.
    pub equipment: String,
}

// ─────────────────────────────── planning (spec 117) ───────────────────────────────

/// A product's planning: stock's level and reorder point, and what planning
/// keeps of it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// The product, by id.
    pub id: String,
    pub sku: String,
    pub name: String,
    pub on_hand: Decimal,
    pub reorder_point: Option<Decimal>,
    pub safety: Decimal,
    pub multiple: Decimal,
    /// `make` or `buy`: made where it has an active bill, unless said.
    pub source: String,
    pub has_bill: bool,
    pub version: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanChange {
    /// The product, by its SKU or id.
    #[serde(alias = "product")]
    pub id: String,
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub safety: Option<Decimal>,
    #[serde(default)]
    pub multiple: Option<Decimal>,
    #[serde(default)]
    pub source: Option<String>,
}

/// What to make or buy of one product now, with its working.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    #[serde(flatten)]
    pub plan: Plan,
    pub point: Decimal,
    pub on_order: Decimal,
    /// Point plus safety, less on hand and on order.
    pub need: Decimal,
    /// The need rounded up to the lot multiple.
    pub suggested: Decimal,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Converted {
    /// `order` or `request`.
    pub kind: String,
    pub code: String,
    pub qty: Decimal,
}

// ─────────────────────────── batch record (spec 144) ───────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ProcedureRow {
    pub id: String,
    pub company: String,
    pub code: String,
    pub name: String,
    pub state: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ProcedureStep {
    pub number: i64,
    pub instruction: String,
    pub required: bool,
    pub min_value: Option<Decimal>,
    pub max_value: Option<Decimal>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Procedure {
    pub releasable: bool,
    #[serde(flatten)]
    pub row: ProcedureRow,
    pub draft: bool,
    pub steps: Vec<ProcedureStep>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewProcedure {
    pub code: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewProcedureStep {
    pub id: String,
    pub version: i64,
    pub instruction: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub min_value: Option<Decimal>,
    #[serde(default)]
    pub max_value: Option<Decimal>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenBatch {
    /// The order's code, or its id.
    pub order: String,
    /// The procedure's code.
    pub procedure: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BatchRow {
    pub id: String,
    pub company: String,
    pub order: String,
    pub order_code: String,
    pub procedure_code: String,
    pub procedure_version: i64,
    pub state: String,
    pub version: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BatchStep {
    pub number: i64,
    pub instruction: String,
    pub required: bool,
    pub min_value: Option<Decimal>,
    pub max_value: Option<Decimal>,
    pub value: Option<Decimal>,
    pub out_of_spec: Option<bool>,
    pub recorded_by: Option<String>,
    pub verified: bool,
    pub verified_by: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    pub finishable: bool,
    #[serde(flatten)]
    pub row: BatchRow,
    pub open: bool,
    pub steps: Vec<BatchStep>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordedStep {
    pub id: String,
    pub version: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub number: i64,
    pub value: Decimal,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifiedStep {
    pub id: String,
    pub version: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    pub number: i64,
}
