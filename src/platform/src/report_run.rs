//! `report.run` (spec 148, part D): a structured question the server turns
//! into a query, and the product draws.
//!
//! A model chooses a source, conditions, a grouping, measures and a period. It
//! never writes a query: every table and field in the body comes from the
//! build's [`crate::reportable::Catalog`], and every value is a bound
//! parameter. The query runs on the person's own handle, so the workspace's
//! permissions apply and the server never reaches for root.
//!
//! The answer is a surface — a table, bars, a line or one number — with the
//! conditions as chips. A person may change a chip and the report runs again
//! as them, with no model in between. What the model is told is only that it
//! was done, a result-set reference (`@r1`) and how many rows it holds. A
//! company-tagged source adds the company wall, so a person narrowed to one
//! company does not sum another's rows.

use std::sync::OnceLock;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::LocalDay;
use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::identity::Role;
use crate::reportable::{Catalog, Field, Kind, Source};

/// The action's name, as the tool list, the chain and a screen use it.
pub const NAME: &str = "report.run";
/// Every signed-in person may ask for a report; the source's own module and
/// its row permissions decide what comes back.
pub const PERMISSION: &str = "report.read";
/// The most rows one report answers.
pub const MOST: u32 = 200;
/// The rows a report answers when nobody says.
pub const DEFAULT_LIMIT: u32 = 50;

/// The named periods a report understands (spec 148, part D), as `named`
/// reads them. `last_n_days:<1-3660>` is the one with a number, and is in the
/// schema's description rather than its enum.
pub const PERIODS: [&str; 9] = [
    "today",
    "tomorrow",
    "yesterday",
    "this_week",
    "last_week",
    "this_month",
    "last_month",
    "this_year",
    "last_year",
];

/// Every operator a filter may use, and the ones a field of each kind allows.
/// `contains` is text alone; the rest compare a value the field's type can hold.
pub const OPS: [&str; 10] = [
    "eq", "ne", "lt", "le", "gt", "ge", "between", "in", "contains", "is_empty",
];

/// Every measure a report may take.
pub const FUNCTIONS: [&str; 5] = ["count", "sum", "avg", "min", "max"];

/// Every view the product can draw.
pub const VIEWS: [&str; 4] = ["table", "bar", "line", "number"];

/// The operators a field of this kind may be filtered by.
pub fn ops_for_kind(kind: &Kind) -> Vec<&'static str> {
    OPS.iter()
        .copied()
        .filter(|op| *op != "contains" || *kind == Kind::Text)
        .collect()
}

/// The operators this field allows.
pub fn ops_of(field: &Field) -> Vec<&'static str> {
    ops_for_kind(&field.kind)
}

/// What the build hands this module: its reportable sources.
#[derive(Clone, Copy)]
pub struct Build {
    pub catalog: fn() -> Result<&'static Catalog>,
}

static BUILD: OnceLock<Build> = OnceLock::new();

fn catalog() -> Result<&'static Catalog> {
    let build = BUILD
        .get()
        .ok_or_else(|| AppError::internal("report.not_built"))?;
    (build.catalog)()
}

/// What a caller asked for, as the model writes it.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Ask {
    pub source: String,
    #[serde(default)]
    pub filters: Vec<FilterAsk>,
    #[serde(default)]
    pub group_by: Option<Names>,
    #[serde(default)]
    pub measures: Vec<MeasureAsk>,
    #[serde(default)]
    pub period: Option<PeriodAsk>,
    #[serde(default)]
    pub sort: Option<SortAsk>,
    #[serde(default, deserialize_with = "crate::wire::optional_whole")]
    pub limit: Option<i64>,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub view: Option<View>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FilterAsk {
    pub field: String,
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    /// A reference resolved by `turn.rs` before the action was called. It
    /// arrives as the id or the value itself; the key is kept apart from
    /// `value` so a tool can say which one it sent.
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub reference: Option<Value>,
}

/// One field name, or several.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Names {
    One(String),
    Many(Vec<String>),
}

impl Names {
    fn into_vec(self) -> Vec<String> {
        match self {
            Names::One(one) => vec![one],
            Names::Many(many) => many,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MeasureAsk {
    #[serde(rename = "fn")]
    pub function: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
}

/// A named period or a from/to range, both days.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum PeriodAsk {
    Named(String),
    Range { from: String, to: String },
}

/// A field name, or a field and a direction.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SortAsk {
    Field(String),
    Detailed {
        field: String,
        #[serde(default)]
        desc: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum View {
    Table,
    Bar,
    Line,
    Number,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Between,
    In,
    Contains,
    IsEmpty,
}

impl Op {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "eq" => Op::Eq,
            "ne" => Op::Ne,
            "lt" => Op::Lt,
            "le" => Op::Le,
            "gt" => Op::Gt,
            "ge" => Op::Ge,
            "between" => Op::Between,
            "in" => Op::In,
            "contains" => Op::Contains,
            "is_empty" => Op::IsEmpty,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Op::Eq => "eq",
            Op::Ne => "ne",
            Op::Lt => "lt",
            Op::Le => "le",
            Op::Gt => "gt",
            Op::Ge => "ge",
            Op::Between => "between",
            Op::In => "in",
            Op::Contains => "contains",
            Op::IsEmpty => "is_empty",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fn {
    Count,
    Sum,
    Avg,
    Min,
    Max,
}

impl Fn {
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "count" => Fn::Count,
            "sum" => Fn::Sum,
            "avg" => Fn::Avg,
            "min" => Fn::Min,
            "max" => Fn::Max,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Fn::Count => "count",
            Fn::Sum => "sum",
            Fn::Avg => "avg",
            Fn::Min => "min",
            Fn::Max => "max",
        }
    }
}

/// A validated report, ready to run.
#[derive(Debug, Clone)]
pub struct Plan {
    pub source: Source,
    pub filters: Vec<Condition>,
    pub group: Vec<Field>,
    pub measures: Vec<Measure>,
    pub period: Option<Span>,
    pub sort: Option<(String, bool)>,
    pub limit: u32,
    pub columns: Vec<Field>,
    pub view: View,
    /// Whether this person reaches the module the source belongs to. A false
    /// value still answers, with no rows: the source is there, the person's
    /// row permissions are not.
    pub visible: bool,
    /// What the person's screen may send again when a chip changes.
    pub input: Value,
}

#[derive(Debug, Clone)]
pub struct Condition {
    pub field: Field,
    pub op: Op,
    pub value: Value,
}

#[derive(Debug, Clone)]
pub struct Measure {
    pub function: Fn,
    pub field: Option<Field>,
    pub alias: String,
}

#[derive(Debug, Clone)]
pub struct Span {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub from_at: DateTime<Utc>,
    pub to_at: DateTime<Utc>,
}

/// The `report.run` action.
pub fn definitions(build: Build) -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    let _ = BUILD.set(build);
    vec![ActionDef {
        name: NAME,
        permission: PERMISSION,
        kind: ActionKind::Read,
        confirm: false,
        script_safe: false,
        summary: "Ask a report over the records you may read: a source, its conditions, grouping, measures and period; the screen draws the answer",
        personal: &[],
        handler: |ctx, input| {
            Box::pin(async move {
                let build = catalog()?;
                let today = ctx.today();
                let plan = build.plan(ctx.role(), &|action| ctx.may_use(action), &today, input)?;
                let rows = plan.run(&ctx).await?;
                serde_json::to_value(plan.answer(rows))
                    .map_err(|_| AppError::internal("action.bad_output"))
            })
        },
    }]
}

impl Plan {
    /// Run the plan on the person's own handle, never the server's.
    ///
    /// A company-tagged source is read on the company session, and the
    /// statement already names [`crate::company::wall`]. The editor connection
    /// bypasses the table rule, so the predicate is what keeps another
    /// company's rows out when no session is attached, and out of a source
    /// that has its company through a parent.
    pub async fn run(&self, ctx: &Ctx) -> Result<Vec<Value>> {
        let query = self.statement();
        let handle = crate::company::reading(ctx.handle(), &self.source.table);
        let mut request = handle.conn().query(query.body);
        for (name, value) in query.binds {
            request = request.bind((name, value));
        }
        let (open, companies) = crate::company::bound(ctx.handle());
        request = request
            .bind(("xl_open", open))
            .bind(("xl_companies", companies));
        let mut response = request.await?.check()?;
        response.take(0).map_err(AppError::from)
    }
}

mod answer;
mod plan;
mod query;
mod tool;

pub use answer::*;
pub use query::*;
pub use tool::*;

#[cfg(test)]
use tool::tool_of;

#[cfg(test)]
mod tests;
