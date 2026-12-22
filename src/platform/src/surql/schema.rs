use super::scanner::code_only;

/// The same SurrealQL with every `DEFINE INDEX` moved after everything else.
///
/// A takeout defines each table's indexes before its rows, so a restore builds
/// every index row by row as the rows arrive. On 3.2.4 a straight import of
/// 415,165 records with 121 indexes did not finish in an hour, and the same
/// file with its indexes last took about thirteen minutes (surrealdb issue
/// #7189): building an index once over the rows that are there is cheaper than
/// keeping it up to date through every insert.
///
/// Statements are split on the `;` the engine would split on — a `;` inside a
/// string or a comment is data — and nothing is dropped or rewritten, only
/// moved. A unique index built last still refuses a duplicate; the restore just
/// fails at the end instead of part way through, and a restore that fails is
/// thrown away whole either way.
pub fn indexes_last(text: &str) -> String {
    let code: Vec<char> = code_only(text).chars().collect();
    let original: Vec<char> = text.chars().collect();
    let mut rest = String::with_capacity(text.len());
    let mut indexes = String::new();
    let mut start = 0;
    let mut take = |from: usize, to: usize| {
        let head: String = code[from..to].iter().collect();
        let first_two: Vec<String> = head
            .split_whitespace()
            .take(2)
            .map(str::to_uppercase)
            .collect();
        let piece: String = original[from..to].iter().collect();
        if first_two == ["DEFINE", "INDEX"] {
            indexes.push_str(piece.trim());
            indexes.push('\n');
        } else {
            rest.push_str(&piece);
        }
    };
    for (at, c) in code.iter().enumerate() {
        if *c == ';' {
            take(start, at + 1);
            start = at + 1;
        }
    }
    if start < original.len() {
        take(start, original.len());
    }
    if indexes.is_empty() {
        return rest;
    }
    format!("{rest}\n\n-- Indexes, after the rows they index (surql::indexes_last).\n{indexes}")
}

/// A `DEFINE INDEX OVERWRITE` taken out of a schema file (spec 139).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexStatement {
    /// The statement as written, without its `;`.
    pub text: String,
    pub table: String,
    pub name: String,
    pub unique: bool,
}

impl IndexStatement {
    /// The statement with its whitespace folded: what its fingerprint is
    /// taken over, so re-indenting a file rebuilds nothing.
    pub fn folded(&self) -> String {
        self.text.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// A schema file's definitions without its `DEFINE INDEX OVERWRITE`
/// statements, and those statements, in the order written.
///
/// On SurrealDB 3.3.4 an `OVERWRITE` over an index that is already there
/// rebuilds it from nothing, the same definition included, so the platform
/// sends these itself, one by one, and only the ones that need it (spec 139).
/// Everything else stays where it was, split on the `;` the engine would split
/// on, as `indexes_last` does. `IF NOT EXISTS` and bare `DEFINE INDEX` stay in
/// the rest: neither rebuilds an index that is there. A statement whose name or
/// table this cannot read (a quoted identifier) stays in the rest too, and is
/// sent as before.
pub fn overwritten_indexes(text: &str) -> (String, Vec<IndexStatement>) {
    let code: Vec<char> = code_only(text).chars().collect();
    let original: Vec<char> = text.chars().collect();
    let mut rest = String::with_capacity(text.len());
    let mut indexes = Vec::new();
    let mut take = |from: usize, to: usize, with_semicolon: bool| {
        let head: String = code[from..to].iter().collect();
        let words: Vec<&str> = head.split_whitespace().collect();
        let upper: Vec<String> = words.iter().take(8).map(|w| w.to_uppercase()).collect();
        let piece: String = original[from..to].iter().collect();
        let found = (upper.len() >= 6
            && upper[0] == "DEFINE"
            && upper[1] == "INDEX"
            && upper[2] == "OVERWRITE"
            && upper[4] == "ON")
            .then(|| {
                let table_at = if upper[5] == "TABLE" { 6 } else { 5 };
                (words[3], words.get(table_at).copied().unwrap_or(""))
            })
            .filter(|(name, table)| identifier(name) && identifier(table));
        match found {
            Some((name, table)) => {
                // A comment above the statement is the file's, not the index's:
                // it stays in the rest, and changing it rebuilds nothing.
                let lead = head.chars().take_while(|c| c.is_whitespace()).count();
                rest.extend(&original[from..from + lead]);
                indexes.push(IndexStatement {
                    text: original[from + lead..to]
                        .iter()
                        .collect::<String>()
                        .trim()
                        .to_string(),
                    table: table.to_string(),
                    name: name.to_string(),
                    unique: head
                        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .any(|w| w.eq_ignore_ascii_case("UNIQUE")),
                });
            }
            None => {
                rest.push_str(&piece);
                if with_semicolon {
                    rest.push(';');
                }
            }
        }
    };
    let mut start = 0;
    for (at, c) in code.iter().enumerate() {
        if *c == ';' {
            take(start, at, true);
            start = at + 1;
        }
    }
    if start < original.len() {
        take(start, original.len(), false);
    }
    (rest, indexes)
}

/// The bound every stored decimal keeps: below it, either way from nought.
///
/// A sum of decimals that leaves the type's range ends the database process on
/// 3.3.5 (GHSA-g422-fj9r-m92g), and a person types the numbers the product
/// sums. At this bound a sum needs more than 10^13 rows to get there.
const DECIMAL_BOUND: &str = "1000000000000000dec";

/// The stored decimal fields in a schema, as `(table, field path)`. Computed
/// fields are left out: reading one during an upgrade could run the very sum
/// whose old inputs are being looked for.
pub(crate) fn stored_decimals(text: &str) -> Vec<(String, String)> {
    let code: Vec<char> = code_only(text).chars().collect();
    let original: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut depth = 0_i32;
    let mut start = 0;
    for (at, c) in code.iter().enumerate() {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ';' if depth <= 0 => {
                depth = 0;
                if let Some(field) = stored_decimal(&code[start..at], &original[start..at]) {
                    found.push(field);
                }
                start = at + 1;
            }
            _ => {}
        }
    }
    if let Some(field) = stored_decimal(&code[start..], &original[start..]) {
        found.push(field);
    }
    found
}

fn stored_decimal(code: &[char], original: &[char]) -> Option<(String, String)> {
    let text = |from: usize, to: usize| original[from..to].iter().collect::<String>();
    let words = outer_words(code);
    let is = |at: usize, word: &str| words.get(at).is_some_and(|found| found.0 == word);
    if !is(0, "DEFINE") || !is(1, "FIELD") || words.iter().any(|word| word.0 == "COMPUTED") {
        return None;
    }
    let on = words.iter().position(|word| word.0 == "ON")?;
    let at = on + 2 + words[on + 2..].iter().position(|word| word.0 == "TYPE")?;
    let decimal = if is(at + 1, "OPTION") { at + 2 } else { at + 1 };
    if !is(decimal, "DECIMAL") {
        return None;
    }
    let field_start = if is(2, "OVERWRITE") {
        words.get(2)?.2
    } else {
        words.get(1)?.2
    };
    let field = text(field_start, words.get(on)?.1).trim().to_string();
    let table = text(words.get(on + 1)?.1, words.get(on + 1)?.2);
    (identifier(&table) && field.split('.').all(|part| part == "*" || identifier(part)))
        .then_some((table, field))
}

/// A schema file's text with [`DECIMAL_BOUND`] on every `DEFINE FIELD` of type
/// `decimal` or `option<decimal>`, beside the rule the field already has.
///
/// Done here and not written in each file, so that a module's next field has it
/// too. A computed field stores nothing and may have no rule.
pub fn decimals_bounded(text: &str) -> String {
    if !text.contains("decimal") {
        return text.to_string();
    }
    let code: Vec<char> = code_only(text).chars().collect();
    let original: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0_i32;
    let mut start = 0;
    for (at, c) in code.iter().enumerate() {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ';' if depth <= 0 => {
                depth = 0;
                bound_field(&code[start..at], &original[start..at], &mut out);
                out.push(';');
                start = at + 1;
            }
            _ => {}
        }
    }
    bound_field(&code[start..], &original[start..], &mut out);
    out
}

/// One statement of [`decimals_bounded`], written to `out`.
fn bound_field(code: &[char], original: &[char], out: &mut String) {
    let text = |from: usize, to: usize| original[from..to].iter().collect::<String>();
    let words = outer_words(code);
    let is = |at: usize, word: &str| words.get(at).is_some_and(|found| found.0 == word);
    // The type is after the name and the table, either of which may be `type`.
    let typed = (is(0, "DEFINE") && is(1, "FIELD"))
        .then(|| words.iter().position(|word| word.0 == "ON"))
        .flatten()
        .and_then(|on| {
            let at = on + 2 + words[on + 2..].iter().position(|word| word.0 == "TYPE")?;
            let decimal = if is(at + 1, "OPTION") { at + 2 } else { at + 1 };
            is(decimal, "DECIMAL").then_some((at, decimal))
        });
    let Some((at, decimal)) = typed.filter(|_| !words.iter().any(|word| word.0 == "COMPUTED"))
    else {
        out.push_str(&text(0, original.len()));
        return;
    };
    let bound =
        format!("($value = NONE OR ($value < {DECIMAL_BOUND} AND $value > -{DECIMAL_BOUND}))");
    match words[decimal..].iter().position(|word| word.0 == "ASSERT") {
        Some(assert) => {
            let assert = decimal + assert;
            let rule = words[assert].2;
            let end = words[assert + 1..]
                .iter()
                .find(|word| AFTER_A_RULE.contains(&word.0.as_str()))
                .map_or(original.len(), |word| word.1);
            out.push_str(&text(0, rule));
            out.push_str(&format!(" {bound} AND ({}\n)", text(rule, end)));
            out.push_str(&text(end, original.len()));
        }
        None => {
            // Past the `>` of `option<decimal>`.
            let mut end = words[decimal].2;
            if decimal == at + 2 {
                end += code[end..]
                    .iter()
                    .position(|c| *c == '>')
                    .map_or(0, |n| n + 1);
            }
            out.push_str(&text(0, end));
            out.push_str(&format!(" ASSERT {bound}"));
            out.push_str(&text(end, original.len()));
        }
    }
}

/// The clauses of a `DEFINE FIELD` that may follow its `ASSERT`.
const AFTER_A_RULE: [&str; 6] = [
    "READONLY",
    "DEFAULT",
    "VALUE",
    "PERMISSIONS",
    "COMMENT",
    "REFERENCE",
];

/// The words outside any bracket, upper-cased, with where each begins and ends.
/// A variable is not a word: `$value` is not the clause `VALUE`.
pub(crate) fn outer_words(code: &[char]) -> Vec<(String, usize, usize)> {
    let mut found = Vec::new();
    let mut depth = 0_i32;
    let mut i = 0;
    while i < code.len() {
        match code[i] {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            c if c.is_alphanumeric() || c == '_' => {
                let start = i;
                while i < code.len() && (code[i].is_alphanumeric() || code[i] == '_') {
                    i += 1;
                }
                if depth <= 0 && (start == 0 || code[start - 1] != '$') {
                    let word: String = code[start..i].iter().collect();
                    found.push((word.to_uppercase(), start, i));
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    found
}

/// Every index a file defines, `(name, table)`, whichever way it is written:
/// `DEFINE INDEX OVERWRITE`, `DEFINE INDEX IF NOT EXISTS` or plain
/// `DEFINE INDEX`, with or without `TABLE` before the table's name. Comments
/// and strings are not read as statements.
pub fn defined_indexes(text: &str) -> Vec<(String, String)> {
    use crate::scan::{Token, surql_tokens};
    let tokens = surql_tokens(text);
    let word = |at: usize, wanted: &str| matches!(tokens.get(at), Some(Token::Ident(found)) if found.eq_ignore_ascii_case(wanted));
    let name_at = |at: usize| match tokens.get(at) {
        Some(Token::Ident(found)) if identifier(found) => Some(found.clone()),
        _ => None,
    };
    let mut found = Vec::new();
    for at in 0..tokens.len() {
        if !word(at, "DEFINE") || !word(at + 1, "INDEX") {
            continue;
        }
        let mut name = at + 2;
        if word(name, "OVERWRITE") {
            name += 1;
        } else if word(name, "IF") && word(name + 1, "NOT") && word(name + 2, "EXISTS") {
            name += 3;
        }
        if !word(name + 1, "ON") {
            continue;
        }
        let table = if word(name + 2, "TABLE") {
            name + 3
        } else {
            name + 2
        };
        if let (Some(name), Some(table)) = (name_at(name), name_at(table)) {
            found.push((name, table));
        }
    }
    found
}

fn identifier(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}
