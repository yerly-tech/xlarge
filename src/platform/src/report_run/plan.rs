use std::collections::BTreeMap;

use chrono::{Datelike, Duration};

use super::*;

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
