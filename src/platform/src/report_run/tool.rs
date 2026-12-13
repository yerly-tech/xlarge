use std::collections::BTreeSet;

use super::*;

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
pub(super) fn tool_of(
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
