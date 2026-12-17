use super::*;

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
}

fn condition_sql(condition: &Condition, binds: &mut Binds) -> String {
    let field = condition.field.sql();
    let cast = cast_of(&condition.field.kind);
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
            match &condition.field.kind {
                Kind::Ref(_) => format!("{field} {operator} type::record(${param})"),
                _ => format!("{field} {operator} {cast}${param}"),
            }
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
        _ => format!("{}{param}", cast_of(kind)),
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
