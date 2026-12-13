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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use chrono::{DateTime, Datelike, Duration, NaiveDate, Utc};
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

/// One field's allowances, as the legend in the tool's description reads them:
/// `f` filter, `g` group, `u` sum, `c` count, `s` sort, `w` show. Fields with
/// the same type and allowances share a line, so a catalog stays small.
fn allows_of(field: &Field) -> String {
    let mut allows = String::new();
    for (mark, on) in [
        ('f', field.filter),
        ('g', field.group),
        ('u', field.sum),
        ('c', field.count),
        ('s', field.sort),
        ('w', field.show),
    ] {
        if on {
            allows.push(mark);
        }
    }
    if allows.is_empty() {
        "-".into()
    } else {
        allows
    }
}

/// A field's type as the tool's description reads it: `ref:partner` rather
/// than the bare table name a `Kind` answers with elsewhere.
fn kind_name(kind: &Kind) -> String {
    match kind {
        Kind::Ref(table) => format!("ref:{table}"),
        other => other.as_str().to_string(),
    }
}

/// One source's fields, grouped by type and what they allow: `text fgsw: name
/// code city`.
fn source_fields(source: &Source, role: Role) -> String {
    let mut groups: Vec<(String, String, Vec<String>)> = Vec::new();
    for field in &source.fields {
        if !field.readable_by(role) {
            continue;
        }
        let allows = allows_of(field);
        let kind = kind_name(&field.kind);
        match groups
            .iter_mut()
            .find(|(same_kind, same, _)| *same_kind == kind && *same == allows)
        {
            Some((_, _, names)) => names.push(field.name.clone()),
            None => groups.push((kind, allows, vec![field.name.clone()])),
        }
    }
    groups
        .into_iter()
        .map(|(kind, allows, names)| format!("{kind} {allows}: {}", names.join(" ")))
        .collect::<Vec<_>>()
        .join("\n  ")
}

/// `report.run`'s definition for one person (spec 148, part D): the sources
/// their modules make reportable, each field's type and what a report may do
/// with it, the named periods and the views, as product text — and a JSON
/// schema whose enums say the same where a schema can.
///
/// The catalog is the build's, never a workspace's rows, so the guard exempts
/// every byte of it. It is built for the person's own modules: a source they
/// may not reach is not named, so the tool never offers a question whose
/// answer would be empty.
pub fn tool(role: Role, reaches: &dyn std::ops::Fn(&str) -> bool) -> Result<(String, Value)> {
    tool_of(catalog()?, role, reaches, None)
}

/// The same definition, with only the sources of modules loaded this turn
/// (spec 193). An empty set names no source: the instructions stay, and the
/// sources arrive with `tools.load`.
pub fn tool_loaded(
    role: Role,
    reaches: &dyn std::ops::Fn(&str) -> bool,
    modules: &BTreeSet<String>,
) -> Result<(String, Value)> {
    tool_of(catalog()?, role, reaches, Some(modules))
}

/// The same definition from a catalog a test holds, so the test does not need
/// the build's one global registration. `modules` is `None` for the whole
/// catalog, or the modules loaded so far.
fn tool_of(
    catalog: &Catalog,
    role: Role,
    reaches: &dyn std::ops::Fn(&str) -> bool,
    modules: Option<&BTreeSet<String>>,
) -> Result<(String, Value)> {
    let mut names = Vec::new();
    let mut sources = Vec::new();
    for source in catalog.sources() {
        if modules.is_some_and(|modules| !modules.contains(&source.module)) {
            continue;
        }
        if !reaches(&source.action) {
            continue;
        }
        let fields = source_fields(source, role);
        if fields.is_empty() {
            continue;
        }
        names.push(source.name.clone());
        sources.push(format!(
            "{} table={} date={}:\n  {}",
            source.name,
            source.table,
            source.date.as_deref().unwrap_or("none"),
            fields
        ));
    }
    let listed = if sources.is_empty() {
        "none yet. Call tools.load with a module to add its sources.".to_string()
    } else {
        sources.join("\n")
    };
    let summary = format!(
        "Ask a report over the records you may read; the screen draws the answer. \
         Give a source, filters, group_by, measures, a period, sort, limit, columns and view. \
         A question that names records wants the rows, not a count or a group, even when it does not say show or list: \
         give no measures and no group_by unless it asks how many, total, the most or by what. \
         Low stock is the stock source with qty below 5. \
         Each field line is `type marks: fields`; marks f=filter g=group u=sum c=count s=sort w=show.\n\
         Sources:\n{listed}\n\
         Filter ops: text {}; other kinds {}. \
         Periods: {} (or last_n_days:<1-3660>, only on a source with a date). \
         Measures: {} (sum, avg, min and max need u; count needs c). \
         A grouped report is ordered by its first measure, highest first; sort may name a field, a measure (`sum_amount`) or the field it sums. \
         Views: {}.",
        ops_for_kind(&Kind::Text).join(","),
        OPS.iter()
            .copied()
            .filter(|op| *op != "contains")
            .collect::<Vec<_>>()
            .join(","),
        PERIODS.join(", "),
        FUNCTIONS.join(", "),
        VIEWS.join(", ")
    );
    // No source is loaded yet: an empty enum would say no source is valid.
    // The instructions stay, and the sources arrive with `tools.load`.
    let source_schema = if names.is_empty() {
        serde_json::json!({
            "type": "string",
            "description": "none yet. Call tools.load with a module to add its sources."
        })
    } else {
        serde_json::json!({ "type": "string", "enum": names })
    };
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "source": source_schema,
            "filters": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["field", "op"],
                    "properties": {
                        "field": { "type": "string" },
                        "op": { "type": "string", "enum": OPS },
                        "value": {},
                        "ref": { "type": "string" }
                    }
                }
            },
            "group_by": {
                "anyOf": [
                    { "type": "string" },
                    { "type": "array", "items": { "type": "string" } }
                ]
            },
            "measures": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["fn"],
                    "properties": {
                        "fn": { "type": "string", "enum": FUNCTIONS },
                        "field": { "type": "string" }
                    }
                }
            },
            "period": {
                "description": "a named period, last_n_days:<1-3660>, or from/to days",
                "anyOf": [
                    { "type": "string", "enum": PERIODS },
                    {
                        "type": "object",
                        "required": ["from", "to"],
                        "properties": {
                            "from": { "type": "string" },
                            "to": { "type": "string" }
                        }
                    }
                ]
            },
            "sort": {
                "description": "a field name, or a measure name such as sum_amount, or the field a measure sums",
                "anyOf": [
                    { "type": "string" },
                    {
                        "type": "object",
                        "required": ["field"],
                        "properties": {
                            "field": { "type": "string" },
                            "desc": { "type": "boolean" }
                        }
                    }
                ]
            },
            "limit": { "type": "integer", "minimum": 1, "maximum": MOST },
            "columns": {
                "type": "array",
                "items": { "type": "string" }
            },
            "view": { "type": "string", "enum": VIEWS }
        },
        "required": ["source"]
    });
    Ok((summary, schema))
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

impl Catalog {
    /// Check one ask against the declarations and say what will run, or refuse
    /// it by naming the part that is wrong and never a value.
    ///
    /// `reaches` says whether the person may use the module's read action now;
    /// a person who may not still gets an answer, with no rows, as the row
    /// permissions would give them.
    pub fn plan(
        &self,
        role: Role,
        reaches: &dyn std::ops::Fn(&str) -> bool,
        today: &LocalDay,
        input: Value,
    ) -> Result<Plan> {
        let ask: Ask = crate::wire::read(input)?;
        let sources = self
            .sources()
            .map(|source| source.name.clone())
            .collect::<Vec<_>>()
            .join(",");
        let source = self.source(&ask.source).cloned().ok_or_else(|| {
            AppError::new("report.unknown_source")
                .on_field("source")
                .with("valid", &sources)
        })?;
        let visible = reaches(&source.action);

        let field_names = || {
            source
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect::<Vec<_>>()
                .join(",")
        };
        let naming = |wanted: fn(&Field) -> bool| {
            source
                .fields
                .iter()
                .filter(|field| wanted(field))
                .map(|field| field.name.clone())
                .collect::<Vec<_>>()
                .join(",")
        };
        let find = |asked: &str, under: &str| -> Result<&Field> {
            source.field(asked).ok_or_else(|| {
                AppError::new("report.unknown_field")
                    .on_field(under)
                    .with("valid", field_names())
            })
        };
        let readable = |field: &Field, under: &str| -> Result<()> {
            if field.personal && !field.readable_by(role) {
                return Err(AppError::new("report.personal_not_readable").on_field(under));
            }
            Ok(())
        };

        let mut filters = Vec::new();
        let mut normalized_filters = Vec::new();
        for (at, filter) in ask.filters.iter().enumerate() {
            let field = find(
                &filter.field,
                if filter.field.is_empty() {
                    "filters"
                } else {
                    &filter.field
                },
            )?;
            if !field.filter {
                return Err(AppError::new("report.field_not_filterable")
                    .on_field(&filter.field)
                    .with("valid", naming(|field| field.filter)));
            }
            readable(field, &filter.field)?;
            let op = Op::parse(&filter.op).ok_or_else(|| {
                AppError::new("report.unknown_operator")
                    .on_field("op")
                    .with("valid", ops_of(field).join(","))
            })?;
            if op == Op::Contains && field.kind != Kind::Text {
                return Err(AppError::new("report.contains_needs_text")
                    .on_field(&filter.field)
                    .with("valid", ops_of(field).join(",")));
            }
            let value = filter
                .reference
                .clone()
                .or_else(|| filter.value.clone())
                .unwrap_or(Value::Null);
            let value = match op {
                Op::IsEmpty => Value::Null,
                _ if value.is_null() => {
                    return Err(AppError::new("report.needs_value")
                        .on_field(&filter.field)
                        .with("valid", format!("value or ref for op {}", op.as_str())));
                }
                Op::Between | Op::In => {
                    let list = checked_list(&value, op, &filter.field)?;
                    let items = list
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|item| typed(item, &field.kind, &filter.field))
                        .collect::<Result<Vec<_>>>()?;
                    Value::Array(items)
                }
                _ => typed(&value, &field.kind, &filter.field)?,
            };
            filters.push(Condition {
                field: field.clone(),
                op,
                value: value.clone(),
            });
            normalized_filters.push(FilterAsk {
                field: field.name.clone(),
                op: op.as_str().into(),
                value: (!value.is_null()).then_some(value),
                reference: None,
            });
            let _ = at;
        }

        let mut group = Vec::new();
        let mut group_names = Vec::new();
        if let Some(names) = &ask.group_by {
            for asked in names.clone().into_vec() {
                let field = find(&asked, &asked)?;
                if !field.group {
                    return Err(AppError::new("report.field_not_groupable")
                        .on_field(&asked)
                        .with("valid", naming(|field| field.group)));
                }
                readable(field, &asked)?;
                group_names.push(field.name.clone());
                group.push(field.clone());
            }
        }

        let mut measures = Vec::new();
        let mut aliases: BTreeMap<String, usize> = BTreeMap::new();
        for measure in &ask.measures {
            let function = Fn::parse(&measure.function).ok_or_else(|| {
                AppError::new("report.unknown_function")
                    .on_field("measures")
                    .with("valid", FUNCTIONS.join(","))
            })?;
            let field = match &measure.field {
                Some(asked) if !asked.is_empty() && asked != "*" => {
                    let field = find(asked, asked)?;
                    readable(field, asked)?;
                    if function == Fn::Count {
                        if !field.count {
                            return Err(AppError::new("report.field_not_countable")
                                .on_field(asked)
                                .with("valid", naming(|field| field.count)));
                        }
                    } else if !field.numeric() {
                        return Err(AppError::new("report.measure_needs_number")
                            .on_field(asked)
                            .with("valid", naming(|field| field.numeric())));
                    } else if !field.sum {
                        return Err(AppError::new("report.field_not_summed")
                            .on_field(asked)
                            .with("valid", naming(|field| field.sum)));
                    }
                    Some(field.clone())
                }
                _ if function == Fn::Count => None,
                _ => {
                    return Err(AppError::new("report.measure_needs_field")
                        .on_field("measures")
                        .with("valid", "field, or count with no field"));
                }
            };
            let base = match &field {
                Some(field) => format!("{}_{}", function.as_str(), field.name),
                None => function.as_str().to_string(),
            };
            let seen = aliases.entry(base.clone()).or_insert(0);
            *seen += 1;
            let alias = if *seen == 1 {
                base
            } else {
                format!("{base}_{}", *seen)
            };
            measures.push(Measure {
                function,
                field,
                alias,
            });
        }

        let period = match &ask.period {
            Some(period) => Some(span(period, &source, today)?),
            None => None,
        };

        let sort = match &ask.sort {
            Some(sort) => {
                let (asked, desc) = match sort {
                    SortAsk::Field(field) => (field.clone(), false),
                    SortAsk::Detailed { field, desc } => (field.clone(), *desc),
                };
                let (asked, desc) = match asked.strip_prefix('-') {
                    Some(rest) => (rest.to_string(), !desc),
                    None => (asked, desc),
                };
                // A grouped report is a top-N most of the time, and the thing
                // it is ranked by is the measure. A sort may name that measure
                // (`sum_amount`) or the field it sums (`amount`); both are the
                // same column in the answer.
                let measure = measures
                    .iter()
                    .find(|measure| measure.alias == asked)
                    .or_else(|| {
                        measures.iter().find(|measure| {
                            measure
                                .field
                                .as_ref()
                                .is_some_and(|field| field.matches(&asked))
                        })
                    })
                    .map(|measure| measure.alias.clone());
                if let Some(alias) = measure {
                    Some((alias, desc))
                } else {
                    let field = find(&asked, &asked)?;
                    if !field.sort {
                        return Err(AppError::new("report.field_not_sortable")
                            .on_field(&asked)
                            .with("valid", naming(|field| field.sort)));
                    }
                    readable(field, &asked)?;
                    Some((field.sql().to_string(), desc))
                }
            }
            None => None,
        };

        let limit = match ask.limit.unwrap_or(i64::from(DEFAULT_LIMIT)) {
            limit if (1..=i64::from(MOST)).contains(&limit) => limit as u32,
            _ => {
                return Err(AppError::new("report.bad_limit")
                    .on_field("limit")
                    .with("valid", format!("1..{MOST}")));
            }
        };

        let mut columns = Vec::new();
        if ask.columns.is_empty() {
            columns.extend(source.shown(role).into_iter().cloned());
        } else {
            for asked in &ask.columns {
                let field = find(asked, asked)?;
                if !field.show {
                    return Err(AppError::new("report.field_not_shown")
                        .on_field(asked)
                        .with("valid", naming(|field| field.show)));
                }
                readable(field, asked)?;
                columns.push(field.clone());
            }
        }
        if columns.is_empty() && group.is_empty() && measures.is_empty() {
            return Err(AppError::new("report.no_columns")
                .on_field("columns")
                .with("valid", "columns, group_by or measures"));
        }

        let view = ask.view.unwrap_or(View::Table);
        let input = serde_json::json!({
            "source": source.name,
            "filters": normalized_filters,
            "group_by": group_names,
            "measures": measures.iter().map(|measure| serde_json::json!({
                "fn": measure.function.as_str(),
                "field": measure.field.as_ref().map(|field| field.name.clone()),
            })).collect::<Vec<_>>(),
            "period": ask.period,
            "sort": sort.as_ref().map(|(field, desc)| serde_json::json!({
                "field": field, "desc": desc,
            })),
            "limit": limit,
            "columns": columns.iter().map(|field| field.name.clone()).collect::<Vec<_>>(),
            "view": view,
        });
        Ok(Plan {
            source,
            filters,
            group,
            measures,
            period,
            sort,
            limit,
            columns,
            view,
            visible,
            input,
        })
    }
}

fn checked_list(value: &Value, op: Op, field: &str) -> Result<Value> {
    let Some(items) = value.as_array() else {
        return Err(AppError::new("report.needs_a_list")
            .on_field(field)
            .with("valid", "between: two values; in: a list"));
    };
    if items.is_empty() || (op == Op::Between && items.len() != 2) {
        return Err(AppError::new("report.needs_a_list")
            .on_field(field)
            .with("valid", "between: two values; in: a list"));
    }
    Ok(value.clone())
}

/// A single filter value, in the field's own type. Never used as a query body:
/// it is bound, and the cast lives in the query beside the parameter.
fn typed(value: &Value, kind: &Kind, field: &str) -> Result<Value> {
    let bad = || {
        AppError::new("report.bad_value")
            .on_field(field)
            .with("valid", kind.as_str())
    };
    Ok(match kind {
        Kind::Text | Kind::Enum | Kind::Date => {
            let text = value.as_str().ok_or_else(bad)?;
            Value::String(text.to_string())
        }
        Kind::DateTime => {
            let text = value.as_str().ok_or_else(bad)?;
            Value::String(text.to_string())
        }
        Kind::Number | Kind::Money => match value {
            Value::Number(_) => value.clone(),
            Value::String(text) if text.trim().parse::<rust_decimal::Decimal>().is_ok() => {
                Value::String(text.trim().to_string())
            }
            _ => return Err(bad()),
        },
        Kind::Bool => match value {
            Value::Bool(_) => value.clone(),
            Value::String(text) if text == "true" || text == "false" => Value::Bool(text == "true"),
            _ => return Err(bad()),
        },
        Kind::Ref(table) => {
            let id = value.as_str().ok_or_else(bad)?;
            // A reference may arrive as `partner:abc` (what a name reference
            // resolves to) or as the bare id a screen sends.
            let full = if id.contains(':') {
                id.to_string()
            } else {
                format!("{table}:{id}")
            };
            Value::String(full)
        }
    })
}

/// The days a period covers, and the instants they begin and end at where the
/// workspace is.
fn span(period: &PeriodAsk, source: &Source, today: &LocalDay) -> Result<Span> {
    let (from, to) = match period {
        PeriodAsk::Named(name) => named(name, today.date)?,
        PeriodAsk::Range { from, to } => {
            let bad = || {
                AppError::new("report.bad_period")
                    .on_field("period")
                    .with("valid", "from and to as YYYY-MM-DD, from not after to")
            };
            let from = day(from).ok_or_else(bad)?;
            let to = day(to).ok_or_else(bad)?;
            if to < from {
                return Err(bad());
            }
            (from, to)
        }
    };
    if source.date.is_none() {
        return Err(AppError::new("report.no_date_field")
            .on_field("period")
            .with("valid", "a source with a date field"));
    }
    let first = LocalDay {
        date: from,
        timezone: today.timezone.clone(),
    };
    let last = LocalDay {
        date: to,
        timezone: today.timezone.clone(),
    };
    Ok(Span {
        from,
        to,
        from_at: first.starts_at(),
        to_at: last.next().starts_at(),
    })
}

fn named(name: &str, today: NaiveDate) -> Result<(NaiveDate, NaiveDate)> {
    let bad = || {
        AppError::new("report.bad_period")
            .on_field("period")
            .with("valid", PERIODS.join(","))
    };
    let first = |year, month| NaiveDate::from_ymd_opt(year, month, 1).ok_or_else(bad);
    let last = |year, month| {
        let next = if month == 12 {
            NaiveDate::from_ymd_opt(year + 1, 1, 1)
        } else {
            NaiveDate::from_ymd_opt(year, month + 1, 1)
        };
        next.map(|day| day - Duration::days(1)).ok_or_else(bad)
    };
    Ok(match name {
        "today" => (today, today),
        "tomorrow" => {
            let day = today + Duration::days(1);
            (day, day)
        }
        "yesterday" => {
            let day = today - Duration::days(1);
            (day, day)
        }
        "this_week" => {
            let monday = today - Duration::days(i64::from(today.weekday().num_days_from_monday()));
            (monday, monday + Duration::days(6))
        }
        "last_week" => {
            let monday =
                today - Duration::days(i64::from(today.weekday().num_days_from_monday()) + 7);
            (monday, monday + Duration::days(6))
        }
        "this_month" => (
            first(today.year(), today.month())?,
            last(today.year(), today.month())?,
        ),
        "last_month" => {
            let (year, month) = if today.month() == 1 {
                (today.year() - 1, 12)
            } else {
                (today.year(), today.month() - 1)
            };
            (first(year, month)?, last(year, month)?)
        }
        "this_year" => (
            NaiveDate::from_ymd_opt(today.year(), 1, 1).ok_or_else(bad)?,
            NaiveDate::from_ymd_opt(today.year(), 12, 31).ok_or_else(bad)?,
        ),
        "last_year" => (
            NaiveDate::from_ymd_opt(today.year() - 1, 1, 1).ok_or_else(bad)?,
            NaiveDate::from_ymd_opt(today.year() - 1, 12, 31).ok_or_else(bad)?,
        ),
        other => match other.strip_prefix("last_n_days:") {
            Some(days) => {
                let days: i64 = days.parse().map_err(|_| bad())?;
                if !(1..=3660).contains(&days) {
                    return Err(bad());
                }
                (today - Duration::days(days - 1), today)
            }
            None => return Err(bad()),
        },
    })
}

fn day(text: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d").ok()
}

/// The query and its bound parameters. Nothing from the input is in the body:
/// the only names are the declared ones, and the only caller text travels as a
/// `$p` parameter.
#[derive(Debug, Clone)]
pub struct Query {
    pub body: String,
    pub binds: Vec<(String, Value)>,
}

impl Plan {
    pub fn statement(&self) -> Query {
        let mut binds = Binds::default();
        let table = &self.source.table;
        let mut select: Vec<String> = Vec::new();
        for field in &self.group {
            select.push(format!("{} AS {}", field.sql(), field.name));
        }
        for measure in &self.measures {
            let inner = match &measure.field {
                Some(field) => format!(
                    "{}({})",
                    match measure.function {
                        Fn::Count => "count",
                        Fn::Sum => "math::sum",
                        Fn::Avg => "math::avg",
                        Fn::Min => "math::min",
                        Fn::Max => "math::max",
                    },
                    field.name
                ),
                None => "count()".to_string(),
            };
            select.push(format!("{inner} AS {}", measure.alias));
        }
        if self.group.is_empty() && self.measures.is_empty() {
            // The record's own id travels with every row, even when no column
            // shows it: a result set may be handed to a next tool that takes
            // one (`.similar`, an export, a message to these people), and a
            // set of rows naming nothing cannot be acted on.
            select.push("record::id(id) AS id".to_string());
            for field in &self.columns {
                select.push(format!("{} AS {}", field.sql(), field.name));
            }
        }
        let mut where_parts: Vec<String> = Vec::new();
        for condition in &self.filters {
            where_parts.push(condition_sql(condition, &mut binds));
        }
        if let Some(period) = &self.period {
            let field = self
                .source
                .date
                .as_ref()
                .cloned()
                .unwrap_or_else(|| "id".into());
            match self.source.date_kind {
                Some(Kind::DateTime) => {
                    let from = binds.put("period_from", Value::String(period.from_at.to_rfc3339()));
                    let to = binds.put("period_to", Value::String(period.to_at.to_rfc3339()));
                    where_parts.push(format!(
                        "{field} >= <datetime> ${from} AND {field} < <datetime> ${to}"
                    ));
                }
                _ => {
                    let from = binds.put("period_from", Value::String(period.from.to_string()));
                    let to = binds.put("period_to", Value::String(period.to.to_string()));
                    where_parts.push(format!("{field} >= ${from} AND {field} <= ${to}"));
                }
            }
        }
        if !self.visible {
            where_parts.push("false".into());
        }
        // A source that belongs to a company, by its own field or its parent's,
        // is behind the wall (spec 189). The person's companies are bound when
        // the plan runs. An open request binds `$xl_open` true and the
        // predicate keeps every row.
        where_parts.extend(crate::company::wall(&self.source.table));
        let mut body = format!("SELECT {} FROM {table}", select.join(", "));
        if !where_parts.is_empty() {
            body.push_str(" WHERE ");
            body.push_str(&where_parts.join(" AND "));
        }
        if !self.group.is_empty() {
            body.push_str(" GROUP BY ");
            body.push_str(
                &self
                    .group
                    .iter()
                    .map(|field| field.sql().to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        } else if !self.measures.is_empty() {
            // A measure over the whole answer is one group. Without `GROUP
            // ALL`, `math::sum(amount)` is asked once per row and handed a
            // decimal where it expects the rows' values (measured on
            // surrealdb 3.3.4).
            body.push_str(" GROUP ALL");
        }
        if let Some((field, desc)) = &self.sort {
            body.push_str(&format!(
                " ORDER BY {field} {}",
                if *desc { "DESC" } else { "ASC" }
            ));
        } else if let Some(field) = self.default_order() {
            body.push_str(&format!(" ORDER BY {field} DESC"));
        }
        let limit = binds.put("limit", Value::Number(self.limit.into()));
        body.push_str(&format!(" LIMIT ${limit};"));
        Query {
            body,
            binds: binds.0,
        }
    }

    fn default_order(&self) -> Option<String> {
        // A grouped report is usually a top-N: its first measure, highest
        // first. Without a measure it is the group's own order, then the
        // source's day, then its first column.
        if let Some(measure) = self.measures.first() {
            return Some(measure.alias.clone());
        }
        if let Some(field) = &self.group.first() {
            return Some(field.name.clone());
        }
        if let Some(field) = &self.source.date
            && self.source.date_kind.is_some()
        {
            return Some(field.clone());
        }
        self.columns.first().map(|field| field.name.clone())
    }

    /// The answer, from the rows the database gave. The person's screen draws
    /// it; the model is told only its reference and its count.
    pub fn answer(&self, rows: Vec<Value>) -> Answer {
        let count = rows.len();
        let columns = self.shown_columns();
        let value = match self.view {
            View::Number => self.number(&rows, &columns),
            _ => None,
        };
        Answer {
            surface: "report",
            source: self.source.name.clone(),
            title: format!("report.title.{}", self.source.name),
            view: self.view,
            columns,
            rows,
            count,
            value,
            chips: self.chips(),
            input: self.input.clone(),
        }
    }

    fn shown_columns(&self) -> Vec<ShownColumn> {
        let mut columns = Vec::new();
        for field in &self.group {
            if columns
                .iter()
                .any(|column: &ShownColumn| column.field == field.name)
            {
                continue;
            }
            columns.push(ShownColumn {
                field: field.name.clone(),
                label: field_label(&self.source, field),
                numeric: false,
                kind: field.kind.as_str().to_string(),
                of: None,
            });
        }
        if !self.measures.is_empty() {
            for measure in &self.measures {
                let field = measure
                    .field
                    .as_ref()
                    .map(|field| field_label(&self.source, field));
                columns.push(ShownColumn {
                    field: measure.alias.clone(),
                    label: format!("report.measure.{}", measure.function.as_str()),
                    numeric: true,
                    kind: match (&measure.field, measure.function) {
                        (None, _) | (_, Fn::Count) => "number".into(),
                        (Some(field), _) => field.kind.as_str().to_string(),
                    },
                    of: field,
                });
            }
            return columns;
        }
        for field in &self.columns {
            if columns
                .iter()
                .any(|column: &ShownColumn| column.field == field.name)
            {
                continue;
            }
            columns.push(ShownColumn {
                field: field.name.clone(),
                label: field_label(&self.source, field),
                numeric: field.numeric(),
                kind: field.kind.as_str().to_string(),
                of: None,
            });
        }
        columns
    }

    fn number(&self, rows: &[Value], columns: &[ShownColumn]) -> Option<Value> {
        let row = rows.first()?;
        if let Some(measure) = self.measures.first() {
            return row.get(&measure.alias).cloned();
        }
        let field = self
            .columns
            .iter()
            .find(|field| field.numeric())
            .or_else(|| self.columns.first())?;
        let _ = columns;
        row.get(&field.name).cloned()
    }

    fn chips(&self) -> Vec<Chip> {
        let mut chips = Vec::new();
        for condition in &self.filters {
            chips.push(Chip {
                kind: "filter",
                field: Some(condition.field.name.clone()),
                label: field_label(&self.source, &condition.field),
                op: Some(condition.op.as_str().into()),
                value: (!condition.value.is_null()).then(|| condition.value.clone()),
                from: None,
                to: None,
                function: None,
                desc: None,
            });
        }
        if let Some(period) = &self.period {
            chips.push(Chip {
                kind: "period",
                field: self.source.date.clone(),
                label: "report.period".into(),
                op: None,
                value: None,
                from: Some(period.from.to_string()),
                to: Some(period.to.to_string()),
                function: None,
                desc: None,
            });
        }
        for field in &self.group {
            chips.push(Chip {
                kind: "group",
                field: Some(field.name.clone()),
                label: field_label(&self.source, field),
                op: None,
                value: None,
                from: None,
                to: None,
                function: None,
                desc: None,
            });
        }
        for measure in &self.measures {
            chips.push(Chip {
                kind: "measure",
                field: measure.field.as_ref().map(|field| field.name.clone()),
                label: measure
                    .field
                    .as_ref()
                    .map(|field| field_label(&self.source, field))
                    .unwrap_or_else(|| "report.measure.count".into()),
                op: None,
                value: None,
                from: None,
                to: None,
                function: Some(measure.function.as_str().into()),
                desc: None,
            });
        }
        if let Some((field, desc)) = &self.sort {
            let label = self
                .source
                .field(field)
                .map(|field| field_label(&self.source, field))
                .unwrap_or_else(|| field.clone());
            chips.push(Chip {
                kind: "sort",
                field: Some(field.clone()),
                label,
                op: None,
                value: None,
                from: None,
                to: None,
                function: None,
                desc: Some(*desc),
            });
        }
        chips
    }
}

fn field_label(source: &Source, field: &Field) -> String {
    format!("{}.field.{}", source.module, field.name)
}

fn condition_sql(condition: &Condition, binds: &mut Binds) -> String {
    let field = condition.field.sql();
    match condition.op {
        Op::IsEmpty => {
            if condition.field.kind == Kind::Text || condition.field.kind == Kind::Enum {
                format!("({field} = NONE OR {field} = '')")
            } else {
                format!("{field} = NONE")
            }
        }
        Op::Contains => {
            let param = binds.put("p", condition.value.clone());
            format!("string::contains({field}, ${param})")
        }
        Op::In => {
            let mut items = Vec::new();
            for item in condition.value.as_array().into_iter().flatten() {
                let param = binds.put("p", item.clone());
                items.push(value_sql(&condition.field.kind, &param));
            }
            format!("{field} IN [{}]", items.join(", "))
        }
        Op::Between => {
            let items: Vec<&Value> = condition.value.as_array().into_iter().flatten().collect();
            let first = binds.put("p", items.first().cloned().cloned().unwrap_or(Value::Null));
            let second = binds.put("p", items.get(1).cloned().cloned().unwrap_or(Value::Null));
            let left = value_sql(&condition.field.kind, &first);
            let right = value_sql(&condition.field.kind, &second);
            format!("{field} >= {left} AND {field} <= {right}")
        }
        op => {
            let param = binds.put("p", condition.value.clone());
            let operator = match op {
                Op::Eq => "=",
                Op::Ne => "!=",
                Op::Lt => "<",
                Op::Le => "<=",
                Op::Gt => ">",
                Op::Ge => ">=",
                _ => "=",
            };
            let value = value_sql(&condition.field.kind, &param);
            format!("{field} {operator} {value}")
        }
    }
}

fn cast_of(kind: &Kind) -> &'static str {
    match kind {
        Kind::Number => "<int> ",
        Kind::Money => "<decimal> ",
        Kind::DateTime => "<datetime> ",
        Kind::Bool => "<bool> ",
        _ => "",
    }
}

/// One bound value as the comparison needs it. A reference is a record, and a
/// number or an amount is cast from the text a screen may send.
fn value_sql(kind: &Kind, param: &str) -> String {
    match kind {
        Kind::Ref(_) => format!("type::record(${param})"),
        _ => format!("{}${param}", cast_of(kind)),
    }
}

#[derive(Default)]
struct Binds(Vec<(String, Value)>);

impl Binds {
    fn put(&mut self, prefix: &str, value: Value) -> String {
        let name = format!("{prefix}{}", self.0.len());
        self.0.push((name.clone(), value));
        name
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Answer {
    /// The surface the person's screen draws.
    pub surface: &'static str,
    pub source: String,
    /// A dictionary code for the title.
    pub title: String,
    pub view: View,
    pub columns: Vec<ShownColumn>,
    pub rows: Vec<Value>,
    pub count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    pub chips: Vec<Chip>,
    /// What a chip sends again: the report as it ran, with declared names.
    pub input: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownColumn {
    pub field: String,
    /// A dictionary code.
    pub label: String,
    pub numeric: bool,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Chip {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(rename = "fn", skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desc: Option<bool>,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use crate::manifest::ModuleManifest;
    use crate::reportable::SourceSchema;

    fn manifest() -> ModuleManifest {
        ModuleManifest::parse(
            r#"
key = "partners"
name = "Partners"
group = "master_data"
edition = "community"
schema_version = 1

[[personal]]
table = "partner"
fields = ["name", "tax_number"]

[[read_policies]]
name = "partners.tax_number"
actions = ["partners.list"]
fields = ["taxNumber"]
hidden_from = ["staff"]

[[reportable]]
name = "partners"
table = "partner"
date = "created_at"

[[reportable.fields]]
name = "name"
kind = "text"
filter = true
group = true
sort = true
show = true

[[reportable.fields]]
name = "tax_number"
kind = "text"
filter = true
sort = true
show = true

[[reportable.fields]]
name = "city"
kind = "text"
filter = true
group = true
sort = true
show = true

[[reportable.fields]]
name = "kind"
kind = "enum"
filter = true
group = true
sort = true
show = true

[[reportable.fields]]
name = "created_at"
kind = "datetime"
filter = true
sort = true
show = true
"#,
        )
        .expect("a manifest")
    }

    fn catalog() -> Catalog {
        let one = manifest();
        Catalog::read(&[SourceSchema {
            manifest: &one,
            schema: vec![
                r#"
DEFINE TABLE OVERWRITE partner SCHEMAFULL;
DEFINE FIELD OVERWRITE name ON partner TYPE string;
DEFINE FIELD OVERWRITE tax_number ON partner TYPE option<string>;
DEFINE FIELD OVERWRITE city ON partner TYPE string;
DEFINE FIELD OVERWRITE kind ON partner TYPE string DEFAULT 'customer';
DEFINE FIELD OVERWRITE created_at ON partner TYPE datetime DEFAULT time::now();
"#,
            ],
        }])
        .expect("the declarations hold")
    }

    fn today() -> LocalDay {
        LocalDay {
            date: NaiveDate::from_ymd_opt(2026, 10, 24).expect("a day"),
            timezone: "UTC".into(),
        }
    }

    fn plan(role: Role, input: Value) -> Result<Plan> {
        catalog().plan(role, &|_| true, &today(), input)
    }

    #[test]
    fn every_operator_a_report_may_use_is_built_from_declared_names() {
        for (op, value) in [
            ("eq", serde_json::json!("Acme")),
            ("ne", serde_json::json!("Acme")),
            ("lt", serde_json::json!("B")),
            ("le", serde_json::json!("B")),
            ("gt", serde_json::json!("A")),
            ("ge", serde_json::json!("A")),
            ("between", serde_json::json!(["A", "B"])),
            ("in", serde_json::json!(["A", "B"])),
            ("contains", serde_json::json!("cm")),
        ] {
            let plan = plan(
                Role::Owner,
                serde_json::json!({
                    "source": "partners",
                    "filters": [{ "field": "name", "op": op, "value": value }],
                    "columns": ["name"],
                }),
            )
            .unwrap_or_else(|err| panic!("{op}: {err:?}"));
            let query = plan.statement();
            assert!(query.body.contains("FROM partner"), "{op}: {}", query.body);
            assert!(!query.body.contains("Acme"), "{op}: {}", query.body);
        }
        let empty = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "filters": [{ "field": "name", "op": "is_empty" }],
                "columns": ["name"],
            }),
        )
        .expect("is_empty");
        assert!(empty.statement().body.contains("name = NONE"));
    }

    #[test]
    fn a_period_becomes_two_bound_days_on_the_declared_field() {
        let plan = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "period": "last_month",
                "columns": ["name"],
            }),
        )
        .expect("a period");
        let query = plan.statement();
        assert!(
            query.body.contains("created_at >= <datetime> $period_from"),
            "{}",
            query.body
        );
        assert!(
            query
                .binds
                .iter()
                .any(|(name, value)| name.starts_with("period_from")
                    && value == &serde_json::json!("2026-09-01T00:00:00+00:00")),
            "{:?}",
            query.binds
        );
    }

    #[test]
    fn a_grouped_report_can_be_ranked_by_its_measure() {
        let top = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "group_by": "kind",
                "measures": [{ "fn": "count" }],
                "limit": 5,
            }),
        )
        .expect("a top-N");
        // No sort named: a grouped measure is highest first.
        assert!(
            top.statement().body.contains("ORDER BY count DESC"),
            "{}",
            top.statement().body
        );

        for (sort, order) in [
            (serde_json::json!("count"), "ORDER BY count ASC"),
            (
                serde_json::json!({ "field": "count", "desc": true }),
                "ORDER BY count DESC",
            ),
        ] {
            let ranked = plan(
                Role::Owner,
                serde_json::json!({
                    "source": "partners",
                    "group_by": "kind",
                    "measures": [{ "fn": "count" }],
                    "sort": sort,
                    "limit": 5,
                }),
            )
            .expect("a named measure");
            assert!(
                ranked.statement().body.contains(order),
                "{sort}: {}",
                ranked.statement().body
            );
        }

        let err = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "group_by": "kind",
                "measures": [{ "fn": "count" }],
                "sort": "nobody",
            }),
        )
        .expect_err("an unknown sort");
        assert_eq!(err.field.as_deref(), Some("nobody"), "{err:?}");
    }

    #[test]
    fn every_undeclared_source_field_operator_and_function_is_refused_by_name() {
        for (input, field) in [
            (serde_json::json!({ "source": "nobody" }), "source"),
            (
                serde_json::json!({ "source": "partners", "columns": ["colour"] }),
                "colour",
            ),
            (
                serde_json::json!({
                    "source": "partners",
                    "filters": [{ "field": "name", "op": "like", "value": "A" }],
                    "columns": ["name"],
                }),
                "op",
            ),
            (
                serde_json::json!({
                    "source": "partners",
                    "measures": [{ "fn": "median", "field": "name" }],
                }),
                "measures",
            ),
        ] {
            let err = plan(Role::Owner, input.clone()).expect_err(&input.to_string());
            assert_eq!(err.field.as_deref(), Some(field), "{input}: {err:?}");
        }
    }

    /// Every refusal names the bad part and the valid choices beside it: an
    /// unknown field, that source's fields; an unknown operator, the ops that
    /// field allows (spec 148, test 3). Never a value from a record.
    #[test]
    fn a_refusal_names_the_bad_part_and_the_valid_choices() {
        let err = plan(
            Role::Owner,
            serde_json::json!({ "source": "partners", "columns": ["colour"] }),
        )
        .expect_err("an unknown field");
        let valid = err.params.get("valid").expect("valid choices");
        assert!(valid.contains("name"), "{valid}");
        assert!(valid.contains("created_at"), "{valid}");

        let err = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "filters": [{ "field": "name", "op": "like", "value": "A" }],
                "columns": ["name"],
            }),
        )
        .expect_err("an unknown operator");
        let valid = err.params.get("valid").expect("valid choices");
        assert!(valid.contains("eq"), "{valid}");
        assert!(valid.contains("contains"), "{valid}");
        assert!(!valid.contains("like"), "{valid}");

        let err = plan(Role::Owner, serde_json::json!({ "source": "nobody" }))
            .expect_err("an unknown source");
        assert!(err.params["valid"].contains("partners"), "{err:?}");
    }

    /// The tool's definition is the build's catalog: a source per module the
    /// person reaches, each field's type and what it allows, the periods and
    /// views — and the schema says the same in its enums.
    #[test]
    fn the_tool_definition_carries_the_catalog_and_its_enums() {
        let (summary, schema) =
            tool_of(&catalog(), Role::Owner, &|_| true, None).expect("a definition");
        assert!(summary.contains("partners table=partner"), "{summary}");
        assert!(summary.contains("text fgsw:"), "{summary}");
        assert!(summary.contains("name"), "{summary}");
        assert!(summary.contains("Periods: today"), "{summary}");
        assert_eq!(
            schema["properties"]["source"]["enum"],
            serde_json::json!(["partners"])
        );
        assert!(
            schema["properties"]["filters"]["items"]["properties"]["op"]["enum"]
                .as_array()
                .is_some_and(|ops| ops.iter().any(|op| op == "contains"))
        );
        assert!(
            schema["properties"]["view"]["enum"]
                .as_array()
                .is_some_and(|views| views.iter().any(|view| view == "table"))
        );
    }

    /// Sources follow the modules loaded this turn (spec 193). None loaded
    /// names no source. Loading `partners` names that source and no other.
    #[test]
    fn sources_follow_the_modules_loaded_this_turn() {
        let empty = BTreeSet::new();
        let (summary, schema) =
            tool_of(&catalog(), Role::Owner, &|_| true, Some(&empty)).expect("a definition");
        assert!(!summary.contains("partners table=partner"), "{summary}");
        assert!(summary.contains("none yet"), "{summary}");
        assert!(schema["properties"]["source"].get("enum").is_none());

        let mut partners = BTreeSet::new();
        partners.insert("partners".to_string());
        let (summary, schema) =
            tool_of(&catalog(), Role::Owner, &|_| true, Some(&partners)).expect("a definition");
        assert!(summary.contains("partners table=partner"), "{summary}");
        assert_eq!(
            schema["properties"]["source"]["enum"],
            serde_json::json!(["partners"])
        );
    }

    #[test]
    fn a_personal_field_a_person_may_not_read_is_refused_and_a_sum_of_words_too() {
        let err = plan(
            Role::Staff,
            serde_json::json!({ "source": "partners", "columns": ["taxNumber"] }),
        )
        .expect_err("staff may not read a tax number here");
        assert_eq!(err.code, "report.personal_not_readable");

        let err = plan(
            Role::Owner,
            serde_json::json!({
                "source": "partners",
                "measures": [{ "fn": "sum", "field": "name" }],
            }),
        )
        .expect_err("a sum of words");
        assert_eq!(err.code, "report.measure_needs_number");
    }

    #[test]
    fn the_limit_is_one_to_two_hundred() {
        for limit in [0, 201] {
            let err = plan(
                Role::Owner,
                serde_json::json!({ "source": "partners", "limit": limit }),
            )
            .expect_err("out of range");
            assert_eq!(err.code, "report.bad_limit");
        }
        let plan = plan(
            Role::Owner,
            serde_json::json!({ "source": "partners", "limit": "200" }),
        )
        .expect("the top of the range");
        assert_eq!(plan.limit, 200);
    }

    #[test]
    fn a_person_who_does_not_reach_the_module_gets_no_rows() {
        let plan = catalog()
            .plan(
                Role::Staff,
                &|_| false,
                &today(),
                serde_json::json!({ "source": "partners", "columns": ["name"] }),
            )
            .expect("still a report");
        assert!(!plan.visible);
        assert!(
            plan.statement().body.contains("false"),
            "{}",
            plan.statement().body
        );
    }
}
