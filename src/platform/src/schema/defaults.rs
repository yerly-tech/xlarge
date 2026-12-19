//! A field a schema file adds to a table that already has rows, with a
//! `DEFAULT`: the rows written before it get the default, once.
//!
//! SurrealDB writes a `DEFAULT` when a row is created and never after. A row
//! that was there before the field stays without it, and on SurrealDB 3.3.5
//! that is worse than a blank: an `UPDATE` of the row checks every field, finds
//! `NONE` where the type says `string`, and refuses the write — measured. A
//! workspace made by bce99de (2026-11-10) and started on v0.1.0-core.4 lost
//! every customer from `partners.list`, which filters `relation = 'company'`,
//! and could not have saved one of them either. About ninety fields across the
//! modules had the same shape and no backfill.
//!
//! So the schema step fills them, here, rather than each file remembering to.
//! For each field with a default, before the file's definitions are sent:
//!
//! - a table that does not exist yet, or is empty, has nothing to fill;
//! - a field the table does not define yet, or one whose type refuses `NONE`,
//!   is filled where a row lacks it: no person can have written `NONE` there;
//! - a field already defined as `option<…>` is left alone, because there a
//!   `NONE` may be somebody's choice.
//!
//! Each decision is written down in [`FILLED_TABLE`] before anything moves, so
//! a field is looked at once in a workspace's life — a large table is read once,
//! not at every boot — and a fill that stopped half way is still `pending` at
//! the next boot, which applies the file again because it was never recorded.
//!
//! The fill is one `UPDATE … WHERE <a default field> IS NONE` per table, with
//! the table's own rules on: it moves `version` by one where the table has the
//! event that demands it, and a `READONLY` field is defined without the word
//! for the length of the fill and with it again after (a crash between the two
//! leaves the file unrecorded, so the next boot defines it whole). The table's
//! other typed fields that nothing here writes are defined as `option<…>` for
//! that length too, and until the file's recompute has run (`loosen`): an old
//! row lacking one of them — a field the file backfills itself, above or below
//! its `-- recompute` line, or one a module's code converts after its schema —
//! would refuse the fill otherwise. When a guard
//! refuses the statement — a paid claim is final, a stock move is never
//! changed — the rows are filled one at a time and a row its guard keeps is left
//! as it is, counted in the log by the code it was refused with. Those tables
//! keep their rows unchanged by design, and their readers fold `NONE`
//! (`company ?? company:the`). `main_walks::old_rows` in the server names each.
//!
//! A field the file writes itself, in an `UPDATE … SET` of its own, is left to
//! the file: its value for old rows is the file's decision, often taken from
//! another field (`hold_from = registered_at`), and a default written first
//! would hide the rows it looks for. The file's own statements on rows run
//! after the fill, so a backfill of one field is not refused on an old row for
//! the next new field it does not name (`rows_apart`).
//!
//! A field the module's own code assigns after the schema is left to that
//! code, for the same reason: the caller names it (`schema::apply_leaving`).
//! A row's company taken from what it is about is found by `company = NONE`,
//! and `company:the` written first sent every old row of every company there.
//!
//! Nothing a person wrote changes: only a missing field is written, plus what
//! the table computes on every write (`version`, `updated_at`).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::db::Handle;
use crate::error::{AppError, Result};

/// One row per table and field that has been looked at: `pending` until its
/// old rows are filled, `filled` after, with how many rows a guard kept and
/// the code the first was refused with.
pub const FILLED_TABLE: &str = "_default_filled";

/// Rows filled one at a time are read this many ids at a time.
const PAGE: usize = 200;

/// Where a defaulted field sits in a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldPath {
    /// `name`: a field of the row.
    Field(String),
    /// `list.*.name`: a field of every object in an array of the row.
    EachOf { list: String, field: String },
    /// Any other shape (`a.b`, `a.*.b.*.c`, a quoted name): not filled here.
    Other(String),
}

/// A `DEFINE FIELD … DEFAULT …` of a schema file, as the fill reads it.
#[derive(Debug, Clone)]
pub struct Defaulted {
    pub table: String,
    pub path: FieldPath,
    /// The expression after `DEFAULT` (and `ALWAYS`), as written.
    pub default: String,
    /// The type admits `NONE` (`option<…>`, `… | none`) or is not given.
    pub optional: bool,
    pub readonly: bool,
    /// The type as written, when one is given.
    pub kind: Option<String>,
    /// The whole statement, as written in the file.
    pub statement: String,
}

impl Defaulted {
    /// The field's name as the file writes it: `relation`, `parts.*.scrap_pct`.
    pub fn name(&self) -> String {
        match &self.path {
            FieldPath::Field(name) => name.clone(),
            FieldPath::EachOf { list, field } => format!("{list}.*.{field}"),
            FieldPath::Other(raw) => raw.clone(),
        }
    }

    /// Whether the platform fills this field on old rows. A default of `NONE`
    /// is nothing to write, and a shape it does not know is left to the module.
    pub fn fillable(&self) -> bool {
        !matches!(self.path, FieldPath::Other(_))
            && !self.default.trim().eq_ignore_ascii_case("NONE")
    }

    /// The condition that finds a row lacking the field.
    pub fn missing(&self) -> String {
        match &self.path {
            FieldPath::Field(name) => format!("{name} IS NONE"),
            FieldPath::EachOf { list, field } => {
                format!("array::len(({list} ?? [])[WHERE {field} IS NONE]) > 0")
            }
            FieldPath::Other(_) => "false".into(),
        }
    }

    /// The assignment that gives a row the default where it lacks it, and
    /// leaves every value it has.
    fn assignment(&self) -> String {
        let default = self.default.trim();
        match &self.path {
            FieldPath::Field(name) => format!("{name} = {name} ?? ({default})"),
            FieldPath::EachOf { list, field } => format!(
                "{list} = IF {list} IS NONE THEN {list} ELSE {list}.map(|$each| \
                 IF $each.{field} IS NONE THEN object::extend($each, {{ {field}: ({default}) }}) \
                 ELSE $each END) END"
            ),
            FieldPath::Other(_) => String::new(),
        }
    }

    /// The field as `option<…>` with its `DEFAULT` and nothing more, for the
    /// length of the fill, the file's own statements on rows and its recompute:
    /// a field nothing here writes (one the file backfills itself, one a
    /// module's code converts after its schema) is still `NONE` on an old row
    /// while the others are written. The default stays because a statement
    /// there may create a row (`crm`'s recompute sows the sales pipeline); it
    /// is written on create only, so an old row keeps the `NONE` a backfill
    /// looks for. A field the table computes on every write is left as it is.
    fn loosened(&self) -> Option<String> {
        let kind = self.kind.as_deref()?;
        if self.optional || matches!(self.path, FieldPath::Other(_)) {
            return None;
        }
        let code: Vec<char> = crate::surql::code_only(&self.statement).chars().collect();
        let words = clause_words(&code);
        if words
            .iter()
            .any(|(word, ..)| word == "VALUE" || word == "COMPUTED")
        {
            return None;
        }
        let flexible = words.iter().any(|(word, ..)| word == "FLEXIBLE");
        // `DEFAULT`, with `ALWAYS` when written, to the next clause: cut from
        // the statement as written, since `code_only` blanks its strings.
        let original: Vec<char> = self.statement.chars().collect();
        let default: String = words
            .iter()
            .position(|(word, ..)| word == "DEFAULT")
            .map(|at| {
                let from = words[at].1;
                let to = words[at + 1..]
                    .iter()
                    .find(|(word, ..)| CLAUSES.contains(&word.as_str()))
                    .map_or(code.len(), |(_, from, _)| *from);
                original[from..to].iter().collect()
            })
            .unwrap_or_default();
        Some(format!(
            "DEFINE FIELD OVERWRITE {} ON {} TYPE option<{}>{}{};",
            self.name(),
            self.table,
            kind.trim(),
            if flexible { " FLEXIBLE" } else { "" },
            if default.trim().is_empty() {
                String::new()
            } else {
                format!(" {}", default.trim())
            }
        ))
    }

    /// The statement without `READONLY`, for the length of the fill.
    fn writable(&self) -> String {
        let code: Vec<char> = crate::surql::code_only(&self.statement).chars().collect();
        let original: Vec<char> = self.statement.chars().collect();
        let mut out: String = original.iter().collect();
        if let Some((_, from, to)) = clause_words(&code)
            .into_iter()
            .find(|(word, _, _)| word == "READONLY")
        {
            out = original[..from]
                .iter()
                .chain(original[to..].iter())
                .collect();
        }
        out
    }
}

/// Every `DEFINE FIELD … DEFAULT …` in a schema file's definitions.
pub fn defaulted(definitions: &str) -> Vec<Defaulted> {
    fields_of(definitions)
        .into_iter()
        .filter(|field| !field.default.is_empty())
        .collect()
}

/// Every `DEFINE FIELD` in a schema file's definitions, with a default or not.
pub(super) fn fields_of(definitions: &str) -> Vec<Defaulted> {
    crate::surql::statements(definitions)
        .into_iter()
        .filter_map(|statement| read_field(&statement))
        .collect()
}

/// The clause keywords of a `DEFINE FIELD`, which end the expression before
/// them.
const CLAUSES: [&str; 10] = [
    "TYPE",
    "DEFAULT",
    "VALUE",
    "ASSERT",
    "READONLY",
    "PERMISSIONS",
    "COMMENT",
    "REFERENCE",
    "COMPUTED",
    "FLEXIBLE",
];

/// The words outside brackets that are not part of a path (`type::record`),
/// with where each begins and ends.
fn clause_words(code: &[char]) -> Vec<(String, usize, usize)> {
    crate::surql::outer_words(code)
        .into_iter()
        .filter(|(_, from, to)| {
            let before = from.checked_sub(1).and_then(|at| code.get(at));
            !matches!(before, Some(':') | Some('.')) && code.get(*to) != Some(&':')
        })
        .collect()
}

fn read_field(statement: &str) -> Option<Defaulted> {
    let code: Vec<char> = crate::surql::code_only(statement).chars().collect();
    let original: Vec<char> = statement.chars().collect();
    let text = |from: usize, to: usize| original[from..to].iter().collect::<String>();
    let words = clause_words(&code);
    let is = |at: usize, word: &str| words.get(at).is_some_and(|found| found.0 == word);
    if !(is(0, "DEFINE") && is(1, "FIELD")) {
        return None;
    }
    let mut at = 2;
    if is(at, "OVERWRITE") {
        at += 1;
    } else if is(at, "IF") && is(at + 1, "NOT") && is(at + 2, "EXISTS") {
        at += 3;
    }
    // The name runs to the next space: `parts.*.scrap_pct` is one name.
    let start = words.get(at)?.1;
    let end = start + original[start..].iter().position(|c| c.is_whitespace())?;
    let raw = text(start, end);
    let after = words.iter().position(|word| word.1 >= end)?;
    let mut on = after;
    if !is(on, "ON") {
        return None;
    }
    on += 1;
    if is(on, "TABLE") {
        on += 1;
    }
    let table = words.get(on)?;
    let table_name = text(table.1, table.2);
    if !plain(&table_name) {
        return None;
    }
    let rest = &words[on + 1..];
    let clause_end = |from: usize| {
        rest.iter()
            .find(|word| word.1 >= from && CLAUSES.contains(&word.0.as_str()))
            .map_or(original.len(), |word| word.1)
    };
    // No default is an empty one: `defaulted` leaves such a field out.
    let default = match rest.iter().find(|word| word.0 == "DEFAULT") {
        None => String::new(),
        Some(default_word) => {
            let mut from = default_word.2;
            if let Some(always) = rest
                .iter()
                .find(|word| word.1 >= from && word.0 == "ALWAYS")
                .filter(|word| text(from, word.1).trim().is_empty())
            {
                from = always.2;
            }
            text(from, clause_end(from)).trim().to_string()
        }
    };
    let kind = rest
        .iter()
        .find(|word| word.0 == "TYPE")
        .map(|word| text(word.2, clause_end(word.2)).trim().to_string());
    let optional = kind.as_deref().is_none_or(|kind| {
        let kind = kind.to_lowercase();
        kind.starts_with("option") || kind.split('|').any(|part| part.trim() == "none")
    });
    Some(Defaulted {
        table: table_name,
        path: path_of(&raw),
        default,
        optional,
        readonly: rest.iter().any(|word| word.0 == "READONLY"),
        kind,
        statement: statement.to_string(),
    })
}

fn path_of(raw: &str) -> FieldPath {
    let parts: Vec<&str> = raw.split('.').collect();
    match parts.as_slice() {
        [name] if plain(name) => FieldPath::Field((*name).to_string()),
        [list, "*", field] if plain(list) && plain(field) => FieldPath::EachOf {
            list: (*list).to_string(),
            field: (*field).to_string(),
        },
        _ => FieldPath::Other(raw.to_string()),
    }
}

/// A name that may be written into a statement: ASCII letters, digits and
/// underscore. Every name here comes from a schema file compiled into the
/// program; this keeps an odd one out rather than quoting it.
fn plain(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The `(table, field)` pairs a file's own top-level `UPDATE … SET` writes.
pub(crate) fn set_by_hand(file: &str) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for statement in crate::surql::statements(file) {
        let code: Vec<char> = crate::surql::code_only(&statement).chars().collect();
        let words = crate::surql::outer_words(&code);
        let [(first, ..), (_, table_from, table_to), ..] = words.as_slice() else {
            continue;
        };
        if first != "UPDATE" {
            continue;
        }
        let table: String = code[*table_from..*table_to].iter().collect();
        let Some(set) = words.iter().position(|word| word.0 == "SET") else {
            continue;
        };
        let from = words[set].2;
        let to = words[set + 1..]
            .iter()
            .find(|word| {
                ["WHERE", "RETURN", "TIMEOUT", "PARALLEL", "EXPLAIN"].contains(&word.0.as_str())
            })
            .map_or(code.len(), |word| word.1);
        let mut depth = 0_i32;
        let mut piece = String::new();
        let mut pieces = Vec::new();
        for &c in &code[from..to] {
            match c {
                '{' | '(' | '[' => depth += 1,
                '}' | ')' | ']' => depth -= 1,
                ',' if depth == 0 => {
                    pieces.push(std::mem::take(&mut piece));
                    continue;
                }
                _ => {}
            }
            piece.push(c);
        }
        pieces.push(piece);
        for piece in pieces {
            let field: String = piece
                .split(['=', '+', '-'])
                .next()
                .unwrap_or_default()
                .split_whitespace()
                .collect();
            if !field.is_empty() {
                found.insert((table.clone(), field));
            }
        }
    }
    found
}

/// A file's definitions apart from its statements on rows, each in the order
/// the file gives them.
pub(super) fn rows_apart(text: &str, mut shown: HashMap<String, Before>) -> (String, String) {
    let mut defines = String::new();
    let mut rows = String::new();
    for statement in crate::surql::statements(text) {
        let code: Vec<char> = crate::surql::code_only(&statement).chars().collect();
        let Some((first, ..)) = crate::surql::outer_words(&code).into_iter().next() else {
            continue;
        };
        // A previous mutation can invalidate the snapshot, including
        // implicit element fields created by a parent array definition.
        if matches!(first.as_str(), "ALTER" | "REMOVE" | "USE") {
            shown.clear();
        }
        if !shown.is_empty()
            && let Some(field) = read_field(&statement)
            && let Some(table) = shown.get_mut(&field.table)
        {
            let name = field.name();
            if table
                .defined
                .get(&name)
                .is_some_and(|held| unchanged(&statement, held))
            {
                continue;
            }
            let child = format!("{name}.");
            table
                .defined
                .retain(|key, _| key != &name && !key.starts_with(&child));
        }
        let into = if ["DEFINE", "REMOVE", "ALTER", "OPTION", "USE"].contains(&first.as_str()) {
            &mut defines
        } else {
            &mut rows
        };
        // On a line of its own: the statement may end in a comment.
        into.push_str(&statement);
        into.push_str("\n;\n");
    }
    (defines, rows)
}

/// An overwrite in 4.1.2 calls ddl::materialize::filler, which reads
/// every field of every table to find a possible MATERIALIZE INTO. Compare
/// the entire parsed definition, including permissions and literal contents.
/// A migration has work to do even when its resulting field already matches.
/// Anything we cannot prove equal still goes through normal DDL validation.
fn unchanged(wanted: &str, held: &str) -> bool {
    use surrealdb_expr::expr::Expr;
    use surrealdb_expr::expr::statements::{
        DefineFieldStatement, DefineStatement, define::DefineKind,
    };
    use surrealdb_expr::parser::{self, TopLevelExpr};

    fn parsed(sql: &str) -> Option<Box<DefineFieldStatement>> {
        let mut query = parser::parse(sql).ok()?;
        if query.expressions.len() != 1 {
            return None;
        }
        let TopLevelExpr::Expr(Expr::Define(definition)) = query.expressions.pop()? else {
            return None;
        };
        let DefineStatement::Field(field) = *definition else {
            return None;
        };
        Some(field)
    }
    let Some(mut field) = parsed(wanted) else {
        return false;
    };
    if field.kind != DefineKind::Overwrite || field.migrate.is_some() {
        return false;
    }
    field.kind = DefineKind::Default;
    let Some(mut stored) = parsed(held) else {
        return false;
    };
    // INFO FOR TABLE renders A AND (B AND C) as A AND B AND C.
    // Compare the top-level checks of ASSERT in short-circuit order.
    // Never flatten through OR or across another expression.
    fn checks<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
        if let Expr::Binary {
            left,
            op: surrealdb_expr::expr::BinaryOperator::And,
            right,
        } = expr
        {
            checks(left, out);
            checks(right, out);
        } else {
            out.push(expr);
        }
    }
    if field.assert != stored.assert {
        let (Some(want), Some(have)) = (field.assert.take(), stored.assert.take()) else {
            return false;
        };
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        checks(&want, &mut expected);
        checks(&have, &mut actual);
        if expected != actual {
            return false;
        }
    }
    stored == field
}

/// What one table looks like before the file is sent.
#[derive(Default)]
pub(super) struct Before {
    /// The fields SurrealDB shows for it, written `list.*.name` for a nested one.
    defined: HashMap<String, String>,
    has_rows: bool,
}

/// What `before` found: the fields to fill, and the other typed fields of
/// their tables, which stay loose while they are filled.
#[derive(Default)]
pub(crate) struct Plan {
    pub(crate) pending: Vec<Defaulted>,
    pub(crate) loose: Vec<Defaulted>,
    pub(super) shown: HashMap<String, Before>,
}

/// Decide, before `definitions` are sent, which of its defaulted fields old
/// rows lack, and write the decision down. Answers the fields to fill once the
/// definitions are in, and the ones `file` writes itself. A field in
/// `by_code`, as `(table, field)`, is the module's code's to give old rows.
pub(crate) async fn before(
    handle: &Handle,
    definitions: &str,
    file: &str,
    by_code: &[(&str, &str)],
) -> Result<Plan> {
    let written = set_by_hand(file);
    // A field the file writes itself is the file's to fill (`set_by_hand`),
    // and one the module's code assigns is the code's.
    let all = fields_of(definitions);
    let fields: Vec<Defaulted> = all
        .iter()
        .filter(|field| !field.default.is_empty())
        .filter(|field| field.fillable())
        .filter(|field| !written.contains(&(field.table.clone(), field.name())))
        .filter(|field| {
            !by_code
                .iter()
                .any(|(table, name)| field.table == *table && field.name() == *name)
        })
        .cloned()
        .collect();
    if all.is_empty() && written.is_empty() {
        return Ok(Plan::default());
    }
    define_table(handle).await?;
    let keys: Vec<serde_json::Value> = fields
        .iter()
        .map(|field| serde_json::json!([field.table, field.name()]))
        .collect();
    // A restore runs this for every module. INFO FOR DB serializes the
    // entire catalog each time, including unrelated functions and tables.
    let tables: BTreeSet<_> = all
        .iter()
        .map(|field| field.table.clone())
        .chain(written.iter().map(|(table, _)| table.clone()))
        .collect();
    let mut response = handle
        .conn()
        .query(format!(
            "RETURN $tables.filter(|$name| schema::table::exists($name));
             RETURN $keys.map(|$key| [$key, type::record('{FILLED_TABLE}', $key).state]);"
        ))
        .bind(("tables", tables.into_iter().collect::<Vec<_>>()))
        .bind(("keys", keys))
        .await
        .map_err(AppError::from)?;
    let existing: Vec<String> = response.take(0).map_err(AppError::from)?;
    let kept: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
    let kept: HashMap<String, String> = kept
        .iter()
        .filter_map(|pair| Some((pair.get(0)?.to_string(), pair.get(1)?.as_str()?.to_string())))
        .collect();
    let tables = existing.iter().map(String::as_str).collect();
    let shown = tables_before(handle, &tables).await?;

    let mut marks = Vec::new();
    let mut pending = Vec::new();
    for field in fields {
        let key = serde_json::json!([field.table, field.name()]).to_string();
        match kept.get(&key).map(String::as_str) {
            Some("filled") => continue,
            // A fill that stopped half way: its file was not recorded, and is
            // applied again now.
            Some(_) => {
                pending.push(field);
                continue;
            }
            None => {}
        }
        let empty = Before::default();
        let table = shown.get(&field.table).unwrap_or(&empty);
        let fill =
            table.has_rows && (!table.defined.contains_key(&field.name()) || !field.optional);
        marks.push(serde_json::json!({
            "table": field.table,
            "field": field.name(),
            "state": if fill { "pending" } else { "filled" },
        }));
        if fill {
            pending.push(field);
        }
    }
    mark(handle, marks).await?;
    // The tables something is written to on old rows: by the fill, or by the
    // file's own statements.
    let touched: BTreeSet<&str> = pending
        .iter()
        .map(|field| field.table.as_str())
        .chain(written.iter().map(|(table, _)| table.as_str()))
        .filter(|table| shown.get(*table).is_some_and(|table| table.has_rows))
        .collect();
    let filled: BTreeSet<(String, String)> = pending
        .iter()
        .map(|field| (field.table.clone(), field.name()))
        .collect();
    let loose = all
        .into_iter()
        .filter(|field| touched.contains(field.table.as_str()))
        .filter(|field| !filled.contains(&(field.table.clone(), field.name())))
        .filter(|field| field.loosened().is_some())
        .collect();
    Ok(Plan {
        pending,
        loose,
        shown,
    })
}

/// Restores forget fill markers even for complete tables. Before changing
/// field rules twice (two database-wide materialization checks per field),
/// look for a row that actually needs a fill or a relaxed type. Check after
/// DDL so a migration cannot invalidate the result. Keep the original plan
/// for any table with gaps, including fields backfilled by the file itself.
pub(super) async fn prepare_fill(handle: &Handle, plan: &mut Plan) -> Result<()> {
    let tables: BTreeSet<_> = plan
        .pending
        .iter()
        .filter(|field| field.readonly || plan.loose.iter().any(|other| other.table == field.table))
        .map(|field| field.table.clone())
        .collect();
    let mut complete = BTreeSet::new();
    for table in tables {
        let missing = plan
            .pending
            .iter()
            .chain(&plan.loose)
            .filter(|field| field.table == table)
            .map(Defaulted::missing)
            .collect::<Vec<_>>()
            .join(" OR ");
        let probe = format!("SELECT VALUE id FROM type::table($table) WHERE {missing} LIMIT 1;");
        let ids: Vec<serde_json::Value> = handle
            .conn()
            .query(probe)
            .bind(("table", table.clone()))
            .await?
            .take(0)?;
        if ids.is_empty() {
            complete.insert(table);
        }
    }
    let marks = plan
        .pending
        .iter()
        .filter(|field| complete.contains(&field.table))
        .map(|field| {
            serde_json::json!({
                "table": field.table, "field": field.name(), "state": "filled", "kept": 0,
            })
        })
        .collect();
    mark(handle, marks).await?;
    plan.pending
        .retain(|field| !complete.contains(&field.table));
    plan.loose.retain(|field| !complete.contains(&field.table));
    Ok(())
}

/// Let the typed fields nothing here writes be `NONE` while the others are
/// filled, the file's statements on rows run and its recompute after them: a
/// field it backfills below its `-- recompute` line is `NONE` on old rows
/// until then. A stop before `tighten` leaves the file unrecorded, and the
/// next boot defines them whole.
pub(crate) async fn loosen(handle: &Handle, fields: &[Defaulted]) -> Result<()> {
    let loose: String = fields.iter().filter_map(Defaulted::loosened).collect();
    if loose.is_empty() {
        return Ok(());
    }
    crate::db::define_again_on_conflict_for(handle.conn(), &loose, crate::db::SCHEMA_RETRY_FOR)
        .await
}

/// The fields `loosen` let go, as the file defines them.
pub(crate) async fn tighten(handle: &Handle, fields: &[Defaulted]) -> Result<()> {
    let whole: String = fields
        .iter()
        .filter(|field| field.loosened().is_some())
        .map(|field| format!("{};", field.statement))
        .collect();
    if whole.is_empty() {
        return Ok(());
    }
    crate::db::define_again_on_conflict_for(handle.conn(), &whole, crate::db::SCHEMA_RETRY_FOR)
        .await
}

/// Each table's fields and whether it has a row, in one round trip.
///
/// `INFO FOR TABLE` takes no parameter for what it is about, so the name is
/// written into the text; every name here is a table a schema file compiled
/// into the program defines, and `plain` (`read_field`).
async fn tables_before(
    handle: &Handle,
    tables: &BTreeSet<&str>,
) -> Result<HashMap<String, Before>> {
    if tables.is_empty() {
        return Ok(HashMap::new());
    }
    let questions: String = tables
        .iter()
        .enumerate()
        .map(|(at, table)| {
            format!("INFO FOR TABLE {table}; SELECT VALUE id FROM type::table($table{at}) LIMIT 1;")
        })
        .collect();
    let mut query = handle.conn().query(questions);
    for (at, table) in tables.iter().enumerate() {
        query = query.bind((format!("table{at}"), (*table).to_string()));
    }
    let mut response = query.await.map_err(AppError::from)?;
    let mut out = HashMap::new();
    for (at, table) in tables.iter().enumerate() {
        let info: Vec<serde_json::Value> = response.take(at * 2).map_err(AppError::from)?;
        let ids: Vec<serde_json::Value> = response.take(at * 2 + 1).map_err(AppError::from)?;
        let defined = info
            .first()
            .and_then(|info| info.get("fields"))
            .and_then(|fields| fields.as_object())
            .map(|fields| {
                fields
                    .iter()
                    .map(|(key, sql)| {
                        (
                            key.replace("[*]", ".*"),
                            sql.as_str().unwrap_or_default().to_owned(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.insert(
            (*table).to_string(),
            Before {
                defined,
                has_rows: !ids.is_empty(),
            },
        );
    }
    Ok(out)
}

/// Give old rows the defaults `before` found missing, table by table, once the
/// file's definitions are in.
pub(crate) async fn fill(handle: &Handle, module: &str, pending: Vec<Defaulted>) -> Result<()> {
    let mut by_table: BTreeMap<String, Vec<Defaulted>> = BTreeMap::new();
    for field in pending {
        by_table.entry(field.table.clone()).or_default().push(field);
    }
    for (table, fields) in by_table {
        let kept = fill_table(handle, &table, &fields).await?;
        let names: Vec<String> = fields.iter().map(Defaulted::name).collect();
        if kept.rows > 0 {
            tracing::warn!(
                module,
                table = table.as_str(),
                fields = names.join(", "),
                rows = kept.rows,
                code = kept.code.as_deref().unwrap_or(""),
                database = handle.database(),
                "rows a guard keeps were left without a new field's default"
            );
        } else {
            tracing::info!(
                module,
                table = table.as_str(),
                fields = names.join(", "),
                database = handle.database(),
                "old rows given a new field's default"
            );
        }
        let marks = fields
            .iter()
            .map(|field| {
                serde_json::json!({
                    "table": table,
                    "field": field.name(),
                    "state": "filled",
                    "kept": kept.rows,
                    "code": kept.code,
                })
            })
            .collect();
        mark(handle, marks).await?;
    }
    Ok(())
}

/// The rows a table's guards kept as they were, and the first code given.
#[derive(Default)]
struct Kept {
    rows: usize,
    code: Option<String>,
}

async fn fill_table(handle: &Handle, table: &str, fields: &[Defaulted]) -> Result<Kept> {
    let mut set: Vec<String> = fields
        .iter()
        .filter(|field| field.name() != "version")
        .map(Defaulted::assignment)
        .collect();
    let version = fields.iter().find(|field| field.name() == "version");
    if version_must_move(handle, table).await? {
        // The guard wants the update to move the version by one. A row with no
        // version yet takes the default; the guard refuses it, and it is kept.
        set.push(match version {
            Some(field) => format!(
                "version = IF version IS NONE THEN ({}) ELSE version + 1 END",
                field.default
            ),
            None => "version = version + 1".into(),
        });
    } else if let Some(field) = version {
        set.push(field.assignment());
    }
    let set = set.join(", ");
    let missing = fields
        .iter()
        .map(Defaulted::missing)
        .collect::<Vec<_>>()
        .join(" OR ");
    let readonly: Vec<&Defaulted> = fields.iter().filter(|field| field.readonly).collect();
    if !readonly.is_empty() {
        let writable: String = readonly
            .iter()
            .map(|field| format!("{};", field.writable()))
            .collect();
        crate::db::define_again_on_conflict_for(
            handle.conn(),
            &writable,
            crate::db::SCHEMA_RETRY_FOR,
        )
        .await?;
    }
    let filled = fill_rows(handle, table, &set, &missing).await;
    if !readonly.is_empty() {
        let whole: String = readonly
            .iter()
            .map(|field| format!("{};", field.statement))
            .collect();
        crate::db::define_again_on_conflict_for(handle.conn(), &whole, crate::db::SCHEMA_RETRY_FOR)
            .await?;
    }
    filled
}

/// Whether the table has the event that refuses an update which does not move
/// `version` by exactly one (`partner_version_moves` and its kind).
async fn version_must_move(handle: &Handle, table: &str) -> Result<bool> {
    let info: Vec<serde_json::Value> = handle
        .conn()
        .query(format!("INFO FOR TABLE {table};"))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(info
        .first()
        .and_then(|info| info.get("events"))
        .and_then(|events| events.as_object())
        .is_some_and(|events| {
            events.values().any(|event| {
                event.as_str().is_some_and(|text| {
                    text.split_whitespace()
                        .collect::<String>()
                        .contains("$before.version+1")
                })
            })
        }))
}

/// The whole table in one statement; when a guard refuses that, one row at a
/// time, so a row it keeps stays as it is and the others are still filled.
async fn fill_rows(handle: &Handle, table: &str, set: &str, missing: &str) -> Result<Kept> {
    let whole = format!("UPDATE type::table($table) SET {set} WHERE {missing} RETURN NONE;");
    let tried = crate::db::again_on_conflict_for(crate::db::SCHEMA_RETRY_FOR, || async {
        handle
            .conn()
            .query(whole.clone())
            .bind(("table", table.to_string()))
            .await
            .and_then(|response| response.check())
            .map(|_| ())
            .map_err(AppError::from)
    })
    .await;
    match tried {
        Ok(()) => return Ok(Kept::default()),
        Err(err) if err.code == "db.busy" || err.code == "db.conflict" => return Err(err),
        Err(_) => {}
    }
    let page = format!(
        "SELECT VALUE record::id(id) FROM type::table($table)
         WHERE ({missing}) AND ($last = NONE OR id > type::record($table, $last))
         ORDER BY id LIMIT {PAGE};"
    );
    let one = format!("UPDATE type::record($table, $key) SET {set} WHERE {missing} RETURN NONE;");
    let mut kept = Kept::default();
    let mut last: Option<serde_json::Value> = None;
    // bounded: each turn reads ids past the last one it read, so it ends after
    // the table's last row lacking a default.
    loop {
        let keys: Vec<serde_json::Value> = handle
            .conn()
            .query(page.clone())
            .bind(("table", table.to_string()))
            .bind(("last", last.clone()))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        for key in &keys {
            // One statement each, so a refusal ends only its own row.
            let response = handle
                .conn()
                .query(one.clone())
                .bind(("table", table.to_string()))
                .bind(("key", key.clone()))
                .await
                .and_then(|response| response.check());
            if let Err(err) = response {
                let err = AppError::from(err);
                if err.code == "db.busy" || err.code == "db.conflict" {
                    return Err(err);
                }
                kept.rows += 1;
                kept.code.get_or_insert(err.code);
            }
        }
        if keys.len() < PAGE {
            return Ok(kept);
        }
        last = keys.last().cloned();
    }
}

async fn define_table(handle: &Handle) -> Result<()> {
    crate::db::define_again_on_conflict_for(
        handle.conn(),
        &format!(
            "DEFINE TABLE IF NOT EXISTS {FILLED_TABLE} SCHEMAFULL PERMISSIONS FOR select FULL;
             DEFINE FIELD IF NOT EXISTS state ON {FILLED_TABLE} TYPE string;
             DEFINE FIELD IF NOT EXISTS kept ON {FILLED_TABLE} TYPE option<int>;
             DEFINE FIELD IF NOT EXISTS code ON {FILLED_TABLE} TYPE option<string>;
             DEFINE FIELD IF NOT EXISTS at ON {FILLED_TABLE} TYPE datetime;"
        ),
        crate::db::SCHEMA_RETRY_FOR,
    )
    .await
}

async fn mark(handle: &Handle, marks: Vec<serde_json::Value>) -> Result<()> {
    if marks.is_empty() {
        return Ok(());
    }
    crate::db::again_on_conflict_for(crate::db::SCHEMA_RETRY_FOR, || async {
        handle
            .conn()
            .query(format!(
                "FOR $one IN $marks {{
                   UPSERT type::record('{FILLED_TABLE}', [$one.table, $one.field])
                     SET state = $one.state, kept = $one.kept ?? NONE, code = $one.code ?? NONE,
                         at = time::now()
                     RETURN NONE;
                 }};"
            ))
            .bind(("marks", marks.clone()))
            .await
            .and_then(|response| response.check())
            .map(|_| ())
            .map_err(AppError::from)
    })
    .await
}

/// Forget every decision, after a restore: the rows are the takeout's, and
/// what it says about them is its word, like its version table.
pub(crate) async fn forget(handle: &Handle) -> Result<()> {
    crate::db::define_again_on_conflict_for(
        handle.conn(),
        &format!("REMOVE TABLE IF EXISTS {FILLED_TABLE};"),
        crate::db::SCHEMA_RETRY_FOR,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_tables_keep_the_decimal_assertion_shown_by_surrealdb() {
        // INFO FOR TABLE drops the parentheses around the original bounds
        // after decimals_bounded adds the platform guard.
        let wanted = "DEFINE FIELD OVERWRITE from_amount ON approval_policy TYPE decimal DEFAULT 0dec ASSERT ($value = NONE OR ($value < 1000000000000000dec AND $value > -1000000000000000dec)) AND ($value >= 0dec AND $value <= 10000dec)";
        let held = "DEFINE FIELD from_amount ON approval_policy TYPE decimal DEFAULT 0dec ASSERT ($value = NONE OR $value < 1000000000000000dec AND $value > -1000000000000000dec) AND $value >= 0dec AND $value <= 10000dec PERMISSIONS FULL";
        assert!(unchanged(wanted, held));
        assert!(!unchanged(wanted, &held.replace("10000dec", "10001dec")));
        assert!(!unchanged(
            wanted,
            &held.replace("AND $value <=", "OR $value <=")
        ));
    }

    #[test]
    fn matching_a_field_preserves_permissions_literals_and_statement_order() {
        let wanted =
            "DEFINE FIELD OVERWRITE tag ON item TYPE string DEFAULT 'a  b' PERMISSIONS NONE";
        let held = "DEFINE FIELD tag ON item TYPE string DEFAULT 'a  b' PERMISSIONS NONE";
        assert!(unchanged(wanted, held));
        assert!(!unchanged(wanted, &held.replace("NONE", "FULL")));
        assert!(!unchanged(wanted, &held.replace("a  b", "a b")));
        assert!(!unchanged(wanted, "not a definition"));
        let shown = HashMap::from([(
            "item".to_owned(),
            Before {
                defined: HashMap::from([("tag".to_owned(), held.to_owned())]),
                has_rows: false,
            },
        )]);
        let changed = wanted.replace("NONE", "FULL");
        let (sent, _) = rows_apart(&format!("{wanted}; {changed}; {wanted};"), shown);
        assert_eq!(sent.matches("DEFINE FIELD").count(), 2);
        assert!(sent.starts_with(&changed));
        assert!(sent.contains(wanted));
    }

    #[test]
    fn a_field_a_file_backfills_itself_is_left_to_it() {
        let found = set_by_hand(
            "UPDATE event_registration SET hold_from = registered_at WHERE hold_from = NONE;
             UPDATE crm_lead SET company_ref = type::record('company', 'the'), version = version + 1
                 WHERE company_ref = NONE;
             UPDATE job WHERE next_ns = NONE;
             DEFINE FIELD OVERWRITE a ON t TYPE string DEFAULT 'x';",
        );
        let pairs: Vec<(&str, &str)> = found
            .iter()
            .map(|(t, f)| (t.as_str(), f.as_str()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("crm_lead", "company_ref"),
                ("crm_lead", "version"),
                ("event_registration", "hold_from"),
            ]
        );
    }

    #[test]
    fn statements_on_rows_are_set_apart_in_order() {
        let (defines, rows) = rows_apart(
            "DEFINE FIELD OVERWRITE a ON t TYPE string DEFAULT 'x';
             UPDATE t SET a = 1 WHERE a = NONE; -- the first
             DEFINE FIELD OVERWRITE b ON t TYPE string DEFAULT 'x';
             UPDATE t SET b = 2 WHERE b = NONE;",
            Default::default(),
        );
        assert_eq!(defines.matches("DEFINE FIELD").count(), 2);
        assert!(!defines.contains("UPDATE"));
        assert!(rows.find("SET a").unwrap() < rows.find("SET b").unwrap());
        assert!(!rows.contains("DEFINE"));
    }

    #[test]
    fn a_field_with_a_default_is_read_whole() {
        let found = defaulted(
            "DEFINE FIELD OVERWRITE relation ON partner TYPE string
                 ASSERT $value IN ['company', 'contact']
                 DEFAULT 'company';
             DEFINE FIELD OVERWRITE company ON journal_entry TYPE record<company>
                 DEFAULT type::record('company', 'the') READONLY;
             DEFINE FIELD OVERWRITE parts.*.scrap_pct ON mfg_bill
                 TYPE decimal DEFAULT 0dec ASSERT $value >= 0dec;
             DEFINE FIELD OVERWRITE read_permission ON TABLE attachment TYPE option<string> DEFAULT ALWAYS 'x';
             DEFINE FIELD OVERWRITE note ON partner TYPE option<string>;
             DEFINE FIELD OVERWRITE lines.*.analytic ON journal_entry TYPE option<array<object>> DEFAULT NONE READONLY;",
        );
        assert_eq!(found.len(), 5, "{found:?}");
        assert_eq!(found[0].table, "partner");
        assert_eq!(found[0].path, FieldPath::Field("relation".into()));
        assert_eq!(found[0].default, "'company'");
        assert!(!found[0].optional && !found[0].readonly);
        assert_eq!(found[1].default, "type::record('company', 'the')");
        assert!(found[1].readonly);
        assert_eq!(
            found[2].path,
            FieldPath::EachOf {
                list: "parts".into(),
                field: "scrap_pct".into()
            }
        );
        assert_eq!(found[2].default, "0dec");
        assert_eq!(found[3].table, "attachment");
        assert_eq!(found[3].default, "'x'");
        assert!(found[3].optional);
        assert!(!found[4].fillable(), "a default of NONE writes nothing");
        assert!(
            !found[1].writable().contains("READONLY"),
            "{}",
            found[1].writable()
        );
    }
}
