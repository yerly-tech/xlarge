//! Text that will be run as SurrealQL, looked at before it is.
//!
//! Two places in the product run SurrealQL that nobody in this repository wrote:
//! an alert rule, which a workspace's manager writes, and a takeout file, which
//! came from somewhere else. Isolation between workspaces is structural, a
//! database each, and the one statement that can walk out of a database is
//! `USE`. So neither is sent to the driver until this module has looked at it.
//!
//! This is a scanner, not a parser. It is deliberately conservative: it refuses
//! things a real parser would accept, because the cost of refusing an unusual
//! rule is a person rewording it, and the cost of accepting a hostile one is
//! another customer's data. The audit that found the hole reproduced it against
//! a real server: a rule beginning with SELECT, a semicolon, and then `USE DB`.

use crate::error::{AppError, Result};

/// The text with every string literal, quoted identifier and comment blanked
/// out, keeping its length, so that what is left is only what the engine would
/// read as code. A word inside `'quotes'` is data and must not trip a check.
pub fn code_only(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            '\'' | '"' | '`' => {
                let quote = c;
                out.push(' ');
                i += 1;
                while i < chars.len() {
                    if chars[i] == '\\' {
                        out.push(' ');
                        i += 1;
                        if i < chars.len() {
                            out.push(' ');
                            i += 1;
                        }
                        continue;
                    }
                    if chars[i] == quote {
                        out.push(' ');
                        i += 1;
                        break;
                    }
                    out.push(' ');
                    i += 1;
                }
            }
            '⟨' => {
                while i < chars.len() && chars[i] != '⟩' {
                    out.push(' ');
                    i += 1;
                }
                if i < chars.len() {
                    out.push(' ');
                    i += 1;
                }
            }
            '-' if next == Some('-') => skip_line(&chars, &mut i, &mut out),
            '/' if next == Some('/') => skip_line(&chars, &mut i, &mut out),
            '#' => skip_line(&chars, &mut i, &mut out),
            '/' if next == Some('*') => {
                while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                    out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
                // The closing `*/`, when there is one.
                for _ in 0..2 {
                    if i < chars.len() {
                        out.push(' ');
                        i += 1;
                    }
                }
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    out
}

fn skip_line(chars: &[char], i: &mut usize, out: &mut String) {
    while *i < chars.len() && chars[*i] != '\n' {
        out.push(' ');
        *i += 1;
    }
}

/// The statements at the top level: split at semicolons that are outside any
/// literal and outside any `{ … }` block, so an event's body stays one piece.
pub fn statements(text: &str) -> Vec<String> {
    let code = code_only(text);
    let original: Vec<char> = text.chars().collect();
    let mut result = Vec::new();
    let mut depth: i64 = 0;
    let mut start = 0;
    for (index, c) in code.chars().enumerate() {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ';' if depth <= 0 => {
                let piece: String = original[start..index].iter().collect();
                if !piece.trim().is_empty() {
                    result.push(piece.trim().to_string());
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    let tail: String = original[start.min(original.len())..].iter().collect();
    if !tail.trim().is_empty() {
        result.push(tail.trim().to_string());
    }
    result
}

/// A takeout's rows without the events it defines: what an import replays.
///
/// An event is code, not data. The replay runs under `OPTION IMPORT`, which
/// fires none, and a restore removes every event the takeout carried right
/// after it and defines this build's own. Replayed, an event an older
/// SurrealDB wrote can be refused by this one, and the whole restore with it:
/// a takeout of the last build on SurrealDB 3.3.5 sets `$before` in an event,
/// a protected variable in 4.1. Every other statement, comment and line is
/// kept as it was.
pub fn without_events(text: &str) -> String {
    let code: Vec<char> = code_only(text).chars().collect();
    let original: Vec<char> = text.chars().collect();
    let mut kept = String::with_capacity(text.len());
    let mut take = |from: usize, to: usize| {
        let head: String = code[from..to].iter().collect();
        let first_two = words(&head).into_iter().take(2).collect::<Vec<_>>();
        // The comments and line breaks before the statement stay, an export's
        // banners among them; the statement itself goes.
        let to = if first_two == ["DEFINE", "EVENT"] {
            code[from..to]
                .iter()
                .position(|c| !c.is_whitespace())
                .map_or(to, |at| from + at)
        } else {
            to
        };
        kept.extend(original[from..to].iter());
    };
    let mut depth: i64 = 0;
    let mut start = 0;
    for (at, c) in code.iter().enumerate() {
        match c {
            '{' | '(' | '[' => depth += 1,
            '}' | ')' | ']' => depth -= 1,
            ';' if depth <= 0 => {
                take(start, at + 1);
                start = at + 1;
            }
            _ => {}
        }
    }
    if start < original.len() {
        take(start, original.len());
    }
    kept
}

/// The words of a piece of code, upper-cased, with everything that is not a
/// letter, a digit or an underscore as a separator.
fn words(code: &str) -> Vec<String> {
    code.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|word| !word.is_empty())
        .map(|word| word.to_uppercase())
        .collect()
}

/// Whether the code switches namespace or database anywhere, at any depth.
/// `USE NS`, `USE NAMESPACE`, `USE DB`, `USE DATABASE`: the only way out of a
/// workspace's own database, and so the thing every check here is about.
fn switches_database(code: &str) -> bool {
    let words = words(code);
    words.windows(2).any(|pair| {
        pair[0] == "USE" && matches!(pair[1].as_str(), "NS" | "NAMESPACE" | "DB" | "DATABASE")
    })
}

/// Whether the code reaches above a database: a user, an access method or a
/// definition on the namespace or on the root.
fn reaches_above_a_database(code: &str) -> bool {
    let words = words(code);
    words
        .windows(2)
        .any(|pair| pair[0] == "ON" && matches!(pair[1].as_str(), "ROOT" | "NAMESPACE" | "NS"))
        || words.windows(2).any(|pair| {
            matches!(pair[0].as_str(), "DEFINE" | "REMOVE" | "ALTER")
                && matches!(pair[1].as_str(), "NAMESPACE" | "NS" | "DATABASE" | "DB")
        })
}

/// Words that change something, or reach outside the database, and so have no
/// place in a question. A rule that needs one of these is not a rule.
const NOT_A_QUESTION: [&str; 23] = [
    "CREATE", "UPDATE", "UPSERT", "DELETE", "RELATE", "INSERT", "DEFINE", "REMOVE", "ALTER", "USE",
    "LET", "BEGIN", "COMMIT", "CANCEL", "KILL", "LIVE", "OPTION", "REBUILD", "THROW", "SLEEP",
    "ACCESS", "INFO", "FOR",
];

/// The variables a rule may name: `$today`, which every run binds, and the two
/// SurrealQL defines for a sub-query.
const RULE_VARIABLES: [&str; 3] = ["today", "this", "parent"];

/// Whether every `$` in the text begins one of [`RULE_VARIABLES`], written
/// plainly and in lower case.
///
/// A loop variable or a closure's argument may be named like the value the
/// table permissions read, and then stands in for it (GHSA-ffvm-mqh3-7986,
/// measured on 3.3.5). The text is read as written, strings and comments
/// included, as the semicolon is: a quoted name is blank in `code_only`, and a
/// quote inside a regex would hide whatever follows it.
fn names_only_rule_variables(query: &str) -> bool {
    query.split('$').skip(1).all(|after| {
        let end = after
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        RULE_VARIABLES.contains(&&after[..end])
    })
}

/// Function families a rule may not call. A sum, product, mean, spread or
/// vector over numbers that leave a decimal's range does not answer an error on
/// 3.3.5: it ends the database process, for every workspace on it
/// (GHSA-g422-fj9r-m92g, and the rest measured on 3.3.5).
const ENDS_THE_DATABASE: [&str; 2] = ["MATH", "VECTOR"];

/// An alert rule's query: exactly one `SELECT`, and nothing that writes, waits,
/// or leaves the database.
///
/// A semicolon is refused anywhere, even inside a string, because a rule is one
/// question and the schema says the same with one simple check. A word that
/// writes is refused even inside a sub-query, because SurrealQL lets a `SELECT`
/// contain `(DELETE …)` and a rule that changes data would do it without an
/// entry in the audit chain. Network calls are refused for the same reason.
///
/// A rule names no variable but the ones it is given, and holds no loop and no
/// closure. No `|` at all, so "or" is written `OR`.
///
/// It calls nothing in [`ENDS_THE_DATABASE`]. The words are looked for in the
/// text as written, because a quoted name or a comment can hide a function's
/// name from `code_only`.
pub fn single_read(query: &str) -> Result<()> {
    let refused = || AppError::new("notify.rule_not_a_single_read").on_field("query");
    if query.contains(';') || !names_only_rule_variables(query) {
        return Err(refused());
    }
    if words(query)
        .iter()
        .any(|word| ENDS_THE_DATABASE.contains(&word.as_str()))
    {
        return Err(refused());
    }
    let code = code_only(query);
    if code.contains('|') {
        return Err(refused());
    }
    let found = words(&code);
    if found.first().map(String::as_str) != Some("SELECT") {
        return Err(refused());
    }
    if found
        .iter()
        .any(|word| NOT_A_QUESTION.contains(&word.as_str()))
    {
        return Err(refused());
    }
    // `http::get(...)` and friends: the words are HTTP and GET, and a rule has
    // no business calling out of the building.
    if colons_tight(&code).to_lowercase().contains("http::") {
        return Err(refused());
    }
    Ok(())
}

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

/// The query with its string literals blanked and its quoted names kept.
///
/// `code_only` blanks both, which is right for "what does this statement do"
/// and wrong for "what does it name": a backtick or ⟨⟩ in SurrealQL quotes an
/// identifier, so blanking it hides a table name rather than a value.
fn strings_blanked(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            let quote = c;
            out.push(' ');
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    out.push(' ');
                    i += 1;
                    if i < chars.len() {
                        out.push(' ');
                        i += 1;
                    }
                    continue;
                }
                if chars[i] == quote {
                    out.push(' ');
                    i += 1;
                    break;
                }
                out.push(' ');
                i += 1;
            }
            continue;
        }
        // A quoted name is a name: the quotes go, the letters stay.
        out.push(if c == '`' || c == '⟨' || c == '⟩' {
            ' '
        } else {
            c
        });
        i += 1;
    }
    out
}

/// One piece of a query as the wall reads it, with comments and whitespace
/// gone and a quoted string kept apart from a quoted name.
enum Token {
    Word(String),
    QuotedName,
    String,
    Open,
    Close,
    Comma,
    Other,
}

fn tokens(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if (c == '-' && next == Some('-')) || (c == '/' && next == Some('/')) || c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            if i < chars.len() {
                i += 2;
            }
            continue;
        }
        if c == '\'' || c == '"' {
            let quote = c;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            tokens.push(Token::String);
            continue;
        }
        if c == '`' || c == '⟨' {
            let close = if c == '`' { '`' } else { '⟩' };
            i += 1;
            while i < chars.len() && chars[i] != close {
                i += 1;
            }
            if i < chars.len() {
                i += 1;
            }
            tokens.push(Token::QuotedName);
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            let start = i;
            i += 1;
            while i < chars.len()
                && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$')
            {
                i += 1;
            }
            tokens.push(Token::Word(
                chars[start..i].iter().collect::<String>().to_uppercase(),
            ));
            continue;
        }
        tokens.push(match c {
            '(' | '[' | '{' => Token::Open,
            ')' | ']' | '}' => Token::Close,
            ',' => Token::Comma,
            _ => Token::Other,
        });
        i += 1;
    }
    tokens
}

/// Whether any quoted **string** sits where a table name goes, at any depth:
/// `FROM 'login_code'`, `FROM ONLY "app_user"`, `FROM note, 'login_code'`, or
/// the same inside a sub-query. A string there is a name the word scan cannot
/// see, because a string elsewhere is data and has to stay invisible.
fn a_string_names_a_table(text: &str) -> bool {
    const ENDS_FROM: [&str; 15] = [
        "WHERE",
        "SPLIT",
        "GROUP",
        "ORDER",
        "LIMIT",
        "START",
        "FETCH",
        "TIMEOUT",
        "PARALLEL",
        "EXPLAIN",
        "OMIT",
        "WITH",
        "TEMPFILES",
        "RETURN",
        "VERSION",
    ];
    let mut depth = 0_i32;
    let mut in_from = std::collections::HashSet::new();
    let mut expecting_table = std::collections::HashSet::new();
    for token in tokens(text) {
        match token {
            Token::Close => {
                depth = (depth - 1).max(0);
                in_from.retain(|at| *at <= depth);
                expecting_table.retain(|at| *at <= depth);
            }
            Token::Open => {
                // A parenthesised table expression is not itself a name; a
                // sub-query inside it is read at its own depth.
                expecting_table.remove(&depth);
                depth += 1;
            }
            Token::Word(word) => {
                if word == "FROM" {
                    in_from.insert(depth);
                    expecting_table.insert(depth);
                    continue;
                }
                if !in_from.contains(&depth) {
                    continue;
                }
                if ENDS_FROM.contains(&word.as_str()) {
                    in_from.remove(&depth);
                    expecting_table.remove(&depth);
                    continue;
                }
                if expecting_table.contains(&depth) {
                    if word == "ONLY" {
                        continue;
                    }
                    expecting_table.remove(&depth);
                }
            }
            Token::QuotedName => {
                expecting_table.remove(&depth);
            }
            Token::String => {
                if expecting_table.contains(&depth) {
                    return true;
                }
            }
            Token::Comma => {
                if in_from.contains(&depth) {
                    expecting_table.insert(depth);
                }
            }
            Token::Other => {}
        }
    }
    false
}

/// The same text with the whitespace around `::` folded away, because the
/// lexer accepts `type :: table` and a raw substring does not.
fn colons_tight(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ':' && chars.get(i + 1) == Some(&':') {
            while out.chars().next_back().is_some_and(char::is_whitespace) {
                out.pop();
            }
            out.push_str("::");
            i += 2;
            while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                i += 1;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Workspace tables the alert reader may not read (spec 177). Each is
/// `PERMISSIONS NONE`. Every other workspace table is `PERMISSIONS FOR
/// select FULL`, which leaves create, update and delete at none.
///
/// The later entries are not named in the spec's list. A secret-shaped field
/// on each one is why they are here.
pub const PRIVATE: [&str; 66] = [
    "app_user",
    "session",
    "login_code",
    // Public credentials and one-time ceremony state (spec 206).
    "passkey",
    "passkey_ceremony",
    "join_code",
    // A forgotten-password token, stored only as a hash (spec 178).
    "password_reset",
    "door_key",
    "api_key",
    "authenticator",
    "authenticator_setup",
    "oauth_code",
    "oauth_refresh",
    "agent_key",
    "sso_secret",
    "mail_secret",
    // A workspace mailbox password, sealed the same way (spec 178).
    "mail_box_secret",
    // A Gmail or Outlook refresh token and client secret, sealed (spec 178, B45).
    "mail_oauth",
    // One person's refresh token and client secret, sealed the same way (spec 178).
    "person_oauth",
    // A signing certificate's private key, sealed (spec 178). A restore
    // elsewhere asks the owner to store the certificate again.
    "signing_certificate_secret",
    // A directory's service password, sealed (spec 178, B53).
    "ldap_secret",
    // A Web Push signing key and a browser's auth secret, sealed (spec 178, B47).
    "push_secret",
    "push_auth",
    // A webhook secret a rule signs with, sealed (spec 178).
    "automation_secret",
    "webhook_endpoint",
    "audit",
    // A write the chain has not yet recorded (ADR 0011): who, and which action.
    "audit_open",
    "notification",
    "alert_rule",
    "job",
    "alert_reader",
    "einvoice_credential",
    "crm_whatsapp_secret",
    // An SMS provider key, sealed (spec 192). The communication module owns it.
    "sms_secret",
    // An iyzico key and secret, sealed (spec 185). The payment module owns
    // the table.
    "payment_secret",
    // A card provider's token, the only thing that can charge the kept card
    // (spec 192, group F). The payment module owns the table.
    "stored_card",
    "portal_link",
    "portal_code",
    // One row per spent decision code. Two presses at once both wrote
    // `used_at`; the unique key here lets one through (invariant 859).
    "portal_code_use",
    // The hourly cap's claims link to the secret link and code (invariant 872).
    "portal_code_claim",
    // A stranger's portal sign-up waiting for its mail: their name, their
    // address and the mailed link's digest; and one row per answered link.
    "portal_sign_up",
    "portal_sign_up_use",
    // When an address was last mailed a sign-up link: the digest of
    // the lowercased address, which a reader could match against a guess.
    "portal_sign_up_mailed",
    "campaign_recipient",
    // Campaign personal data is exposed only by its narrow actions (spec 201).
    "contact_consent",
    "mailing_list_member",
    "campaign_bounce",
    "address_bounce",
    "sms_campaign_recipient",
    "iys_evidence",
    // A site visitor's conversation token and the address they gave (spec 178,
    // B42). The words are the channel's; only the digest of the token is here.
    "livechat_conversation",
    // When an address was last mailed a link to prove it: the
    // digest of the address, which a reader could match against a guess.
    "livechat_proof_mailed",
    // The public site's cookie and the digest that ties a visitor to the pages
    // they opened (spec 197). The cookie itself is never stored.
    "cookie_choice",
    "site_visitor",
    "recall_pack",
    "signing_key",
    "rating_invite",
    "kiosk_badge",
    // The outside course cookie's digest. The secret itself is never stored.
    // The trainings module owns the table, and no alert rule reads it.
    "course_learner_session",
    // The code mailed to an outside learner's address, stored only as a digest.
    "course_learner_code",
    // How many codes an address was mailed lately, under its pseudonym, which
    // a reader could match against a guess.
    "course_learner_mailed",
    // A cashier's PIN hash (spec 178, A50). The till module owns it, and no
    // alert rule reads it.
    "pos_cashier",
    // A table's QR menu code (spec 178, A52). Knowing it orders for that table.
    "pos_menu_code",
    // A counter kiosk's code (spec 178, pos_self_order). Knowing it orders at
    // that till, and there is no table behind it.
    "pos_kiosk_code",
    // A ticket's QR code (spec 188, spec 177). Knowing it is the ticket.
    // The registration itself stays readable; only the code is here.
    "event_pass",
    // An agent's proposal keeps what the action will be called with, a key
    // or a secret included (spec 211 §3). Only the server reads it.
    "proposal",
];

/// Words that name a secret, wherever they appear in a word:
/// `password_hash`, `token_hash`, `api_secret`.
const SECRET_WORDS: [&str; 6] = [
    "PASSWORD", "PASSHASH", "TOKEN", "SECRET", "APIKEY", "TICKET",
];

/// Whether `word` is a table the alert reader may not read. `words` has
/// already upper-cased it; `PRIVATE` is the same list the database wall uses.
fn names_a_private_table(word: &str) -> bool {
    PRIVATE.iter().any(|table| word.eq_ignore_ascii_case(table))
}

/// An alert rule's query reaches no secret.
///
/// A rule's rows are copied into a notification and sent to a role, so a rule
/// is a way to show somebody what the rule's author could read. Writing one is
/// the owner's alone for that reason; this is the second wall, for the owner
/// too, because what a rule can show should never include how people sign in.
///
/// Not a sandbox: SurrealQL is too large a language to prove a query harmless
/// by reading it. What it refuses is every way this scan knows to reach a
/// credential without naming one — a whole row (`*`), a link opened whole
/// (`FETCH`), the row as a value (`$this`, `$parent`), the session itself
/// (`$auth`, which on the reader is the record that holds the password
/// hash), a field named by a string (`type::field`) — and every name that
/// says what it holds.
pub fn reaches_no_secret(query: &str) -> Result<()> {
    let refused = || AppError::new("notify.rule_reads_a_secret").on_field("query");
    let code = code_only(query);
    // The names are looked for in a second text, one that keeps quoted
    // **identifiers**. `code_only` blanks anything in backticks or ⟨⟩ along
    // with the strings — and in SurrealQL those quote a name, not a value, so
    // the blanking removed exactly what this wall is looking for: measured on
    // 3.2.4, ``SELECT code_hash FROM `login_code` `` and
    // `SELECT code_hash FROM ⟨login_code⟩` both answered the row, past a wall
    // built to refuse that table, and `evaluate` then copies the row into a
    // notification. A string a rule compares against is still data — a rule may
    // look for a note that says the word "password" — so strings are still
    // blanked here.
    let named = words(&strings_blanked(query));
    if named.iter().any(|word| {
        names_a_private_table(word) || SECRET_WORDS.iter().any(|secret| word.contains(secret))
    }) {
        return Err(refused());
    }
    let found = words(&code);
    if found.iter().any(|word| {
        names_a_private_table(word)
            || SECRET_WORDS.iter().any(|secret| word.contains(secret))
            || word == "FETCH"
    }) {
        return Err(refused());
    }
    // The pinned driver exposes `surrealdb::parse::value` and not the query
    // parser (`surrealdb_core::syn` is not reachable from the dependency this
    // crate is given), so this is the fallback, not a parse. A table name
    // written as a string is refused, and the lexer's whitespace around `::`
    // is folded before the dynamic names are looked for.
    if a_string_names_a_table(query) {
        return Err(refused());
    }
    // `type::table` names a table from text the way `type::field` names a
    // field, so it is the same door: measured on 3.2.4,
    // `SELECT code_hash FROM type::table('login_code')` answered the row, and
    // `type :: table('login_code')` answered it too until the colons were
    // read with the whitespace the lexer allows.
    let lower = colons_tight(query).to_lowercase();
    if [
        "$this",
        "$parent",
        "$auth",
        "type::field",
        "type::table",
        "object::",
    ]
    .iter()
    .any(|reach| lower.contains(reach))
    {
        return Err(refused());
    }
    // `*` as a projection or at the end of a path. A `*` after a value is a
    // multiplication, which a rule may do.
    for (at, _) in code.match_indices('*') {
        let before = code[..at].trim_end();
        let multiplies = before
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == ')' || c == ']')
            && !before.to_uppercase().ends_with("SELECT")
            && !before.to_uppercase().ends_with("VALUE");
        if !multiplies {
            return Err(refused());
        }
    }
    Ok(())
}

/// The statements a takeout may contain: what an export writes, and nothing
/// that could land anywhere but the workspace it is being restored into.
// No `DEFINE USER` and no `DEFINE ACCESS`. A workspace's database does have
// one user this product made — the one a request signs in as (ADR 0023) —
// and two record access methods: the alert reader (spec 177) and the company
// session (spec 189).
// `without_users` takes both out of the takeout, because the password is
// worked out from the server's own and a takeout is a file somebody carries.
// So anything of either kind found in a file being restored was put there by
// whoever wrote the file, and is a way in somebody else chose. Refused whole,
// like every other statement an export of this product never writes.
const REPLAYABLE: [&[&str]; 12] = [
    &["OPTION", "IMPORT"],
    &["BEGIN"],
    &["COMMIT"],
    &["DEFINE", "TABLE"],
    &["DEFINE", "FIELD"],
    &["DEFINE", "INDEX"],
    &["DEFINE", "EVENT"],
    &["DEFINE", "ANALYZER"],
    &["DEFINE", "FUNCTION"],
    &["DEFINE", "PARAM"],
    &["DEFINE", "SEQUENCE"],
    &["INSERT"],
];

/// A takeout without the users and access methods the workspace's database holds.
///
/// Two are the server's own doing: a request signs in as a user defined inside
/// the workspace (ADR 0023), and a rule signs in as the alert reader through
/// a record access method (spec 177). Both passwords are worked out from the
/// server's. Neither is the workspace's to carry, and a hash of a password
/// belongs in nobody's downloads. The workspace it is restored into gets its
/// own. A 4.1 export can also name the database's compatibility level.
/// Only the destination server may define that database.
pub fn without_users(text: &str) -> String {
    let code: Vec<char> = code_only(text).chars().collect();
    let original: Vec<char> = text.chars().collect();
    let mut kept = String::with_capacity(text.len());
    let mut start = 0;
    let mut take = |from: usize, to: usize| {
        let head: String = code[from..to].iter().collect();
        let first_two: Vec<String> = head
            .split_whitespace()
            .take(2)
            .map(str::to_uppercase)
            .collect();
        let drops = first_two.first().map(String::as_str) == Some("DEFINE")
            && matches!(
                first_two.get(1).map(String::as_str),
                Some("USER" | "ACCESS" | "DATABASE")
            );
        if !drops {
            kept.extend(original[from..to].iter());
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
    kept
}

/// A takeout without the rows of some tables, their definitions kept: the
/// door's counts of callers and the keys writes were sent with
/// (`door::KEPT_OUT`), which hold a digest of somebody's address or of a
/// caller and mean nothing in a restored workspace (yerly, 2026-10-05).
///
/// An export writes each table's rows under a `-- TABLE DATA: <table>` banner,
/// between two rule lines, up to the next banner; a value never holds a bare
/// line break, so a line that begins `-- ` is always the export's own.
pub fn without_rows_of(text: &str, tables: &[&str]) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut lines = text.split_inclusive('\n').peekable();
    while let Some(line) = lines.next() {
        kept.push_str(line);
        let Some(table) = line.trim_end().strip_prefix("-- TABLE DATA: ") else {
            continue;
        };
        if !tables.contains(&table.trim()) {
            continue;
        }
        // The rule that closes the banner, then nothing until the next one.
        if let Some(rule) = lines.next_if(|next| next.starts_with("-- ")) {
            kept.push_str(rule);
        }
        while lines.next_if(|next| !next.starts_with("-- ")).is_some() {}
    }
    kept
}

/// A takeout's rows, checked before any of them is replayed.
///
/// Every top-level statement must be one an export writes, a user or an access
/// method may only be defined on the database itself, and nothing anywhere may
/// switch database or reach above one. A file that fails is refused whole:
/// half a restored workspace is worse than none, because somebody signs in to it.
pub fn safe_to_replay(dump: &str) -> Result<()> {
    let refused = |why: &str| AppError::new("tenant.export_not_safe").with("because", why);
    let code = code_only(dump);
    if switches_database(&code) {
        return Err(refused("it changes database"));
    }
    if reaches_above_a_database(&code) {
        return Err(refused("it reaches above the workspace's own database"));
    }
    for statement in statements(dump) {
        let head = words(&code_only(&statement));
        // A stretch of nothing but comments, which is how an export ends: the
        // heading for a table with no rows, after the last semicolon.
        if head.is_empty() {
            continue;
        }
        let allowed = REPLAYABLE.iter().any(|prefix| {
            head.len() >= prefix.len() && head.iter().zip(prefix.iter()).all(|(a, b)| a == b)
        });
        if !allowed {
            let first: String = head.iter().take(2).cloned().collect::<Vec<_>>().join(" ");
            tracing::warn!(
                statement = first,
                "a takeout statement that an export never writes"
            );
            return Err(refused("it contains a statement an export never writes"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_move_after_the_rows_and_nothing_else_moves_or_is_lost() {
        let dump = "OPTION IMPORT;\n\
            DEFINE TABLE note SCHEMAFULL;\n\
            DEFINE FIELD text ON note TYPE string;\n\
            DEFINE INDEX note_text ON note FIELDS text UNIQUE;\n\
            -- TABLE DATA: note; with a semicolon in a comment\n\
            INSERT [{ id: note:a, text: 'a; DEFINE INDEX not_a_statement ON x' }];\n\
            DEFINE INDEX note_other ON note FIELDS text;\n\
            INSERT [{ id: note:b, text: 'b' }];";
        let moved = indexes_last(dump);
        let first_index = moved.find("DEFINE INDEX note_text").expect("kept");
        let last_row = moved.rfind("INSERT").expect("kept");
        assert!(first_index > last_row, "{moved}");
        assert!(moved.contains("DEFINE INDEX note_other ON note FIELDS text;"));
        assert!(moved.starts_with("OPTION IMPORT;"));
        assert!(
            moved.contains("text: 'a; DEFINE INDEX not_a_statement ON x'"),
            "a string was split"
        );
        // Nothing lost: the same statements, only in a different order.
        let words = |s: &str| {
            let mut w: Vec<String> = s.split_whitespace().map(str::to_string).collect();
            w.sort();
            w
        };
        let without_note = moved.replace(
            "-- Indexes, after the rows they index (surql::indexes_last).",
            "",
        );
        assert_eq!(words(&without_note), words(dump));
        assert_eq!(indexes_last("SELECT 1;"), "SELECT 1;");
    }

    #[test]
    fn overwritten_indexes_come_out_and_everything_else_stays() {
        let file = "DEFINE TABLE OVERWRITE note SCHEMAFULL;\n\
            DEFINE FIELD OVERWRITE text ON note TYPE string;\n\
            DEFINE INDEX OVERWRITE note_text ON note FIELDS text UNIQUE;\n\
            -- a comment; with a semicolon\n\
            DEFINE INDEX OVERWRITE note_when ON TABLE note\n    FIELDS text, at;\n\
            DEFINE INDEX IF NOT EXISTS note_kept ON note FIELDS text;\n\
            DEFINE EVENT OVERWRITE e ON note WHEN true THEN { LET $a = 'x; DEFINE INDEX OVERWRITE no ON y'; };\n\
            DEFINE INDEX OVERWRITE `quoted` ON note FIELDS text;\n";
        let (rest, indexes) = overwritten_indexes(file);
        assert_eq!(
            indexes
                .iter()
                .map(|i| (i.table.as_str(), i.name.as_str(), i.unique))
                .collect::<Vec<_>>(),
            [("note", "note_text", true), ("note", "note_when", false)]
        );
        assert_eq!(
            indexes[1].folded(),
            "DEFINE INDEX OVERWRITE note_when ON TABLE note FIELDS text, at"
        );
        assert!(
            !rest.contains("note_text") && !rest.contains("note_when"),
            "{rest}"
        );
        for kept in [
            "DEFINE TABLE OVERWRITE note SCHEMAFULL;",
            "DEFINE INDEX IF NOT EXISTS note_kept ON note FIELDS text;",
            "LET $a = 'x; DEFINE INDEX OVERWRITE no ON y'; };",
            "DEFINE INDEX OVERWRITE `quoted` ON note FIELDS text;",
            "-- a comment; with a semicolon",
        ] {
            assert!(rest.contains(kept), "{kept} is not in {rest}");
        }
        let (same, none) = overwritten_indexes("SELECT 1;\nSELECT 2");
        assert_eq!((same.as_str(), none.len()), ("SELECT 1;\nSELECT 2", 0));
    }

    #[test]
    fn an_alert_rule_cannot_reach_how_people_sign_in() {
        for query in [
            "SELECT * FROM sample",
            "SELECT email, password_hash FROM app_user",
            "SELECT record::id(id) AS id FROM app_user",
            "SELECT created_by.* AS who FROM sample",
            "SELECT created_by FROM sample FETCH created_by",
            "SELECT VALUE $this FROM sample",
            "SELECT created_by.passhash AS h FROM sample",
            "SELECT token_hash FROM session",
            "SELECT code FROM login_code",
            // `CREDENTIALS` named three tables. `authenticator` is on the
            // database wall (`PRIVATE`) and was let through at save.
            "SELECT sealed FROM authenticator",
            "SELECT type::field('pass' + 'word_hash') AS h FROM sample",
            "SELECT object::values(created_by) AS h FROM sample",
            "SELECT VALUE * FROM sample",
            "SELECT id, * FROM sample",
            // Quoted names. Each of these answered the row on 3.2.4 while this
            // wall let it past, because the blanking that hides a string also
            // hid the table's name (the phase-2 audit measured all three).
            "SELECT code_hash FROM `login_code`",
            "SELECT code_hash FROM ⟨login_code⟩",
            "SELECT code_hash FROM type::table('login_code')",
            "SELECT email, role, state FROM `app_user`",
            "SELECT `token_hash` AS t FROM ⟨session⟩",
            // The phase-2 injection audit measured all three: a table named
            // in a string was data to both scans, and a space on either side
            // of `::` made `type :: table` a different substring.
            "SELECT 'the-managers-user-id' AS to, code_hash FROM 'login_code'",
            "SELECT id, email FROM \"app_user\"",
            "SELECT id FROM type :: table('app_user')",
            // `$auth` is the reader's own record. A rule must not ask it,
            // hashed password included (spec 177).
            "SELECT $auth.pass FROM sample",
            "RETURN $auth",
            "SELECT * FROM $auth",
            // The same shape with a comment, ONLY, a list and a sub-query.
            "SELECT code_hash FROM /* x */ 'login_code'",
            "SELECT code_hash FROM ONLY 'login_code'",
            "SELECT code_hash FROM note, 'login_code'",
            "SELECT code_hash FROM (SELECT code_hash FROM 'login_code')",
        ] {
            assert!(reaches_no_secret(query).is_err(), "let through: {query}");
        }
        for query in [
            "SELECT record::id(id) AS id, code FROM sample WHERE overdue = true",
            "SELECT count() AS overdue FROM sample WHERE overdue = true GROUP ALL",
            "SELECT id, qty * 2 AS twice, (qty) * 3 AS thrice FROM stock_move",
            "SELECT id FROM sample WHERE note = 'the password is in the drawer'",
        ] {
            assert!(reaches_no_secret(query).is_ok(), "refused: {query}");
        }
    }

    #[test]
    fn a_word_inside_a_string_is_data_rather_than_code() {
        let code = code_only("SELECT * FROM note WHERE text = 'USE DB elsewhere; DELETE all'");
        assert!(!code.contains("USE"), "{code}");
        assert!(!code.contains("DELETE"), "{code}");
        assert!(code.starts_with("SELECT * FROM note"));
    }

    #[test]
    fn comments_are_not_code_either() {
        let code = code_only("SELECT id FROM note -- USE DB elsewhere\n/* DELETE */ WHERE x = 1");
        assert!(!code.contains("USE") && !code.contains("DELETE"), "{code}");
        assert!(code.contains("WHERE"));
    }

    #[test]
    fn a_rule_is_one_question() {
        assert!(
            single_read("SELECT record::id(id) AS id FROM sample WHERE overdue = true").is_ok()
        );
        assert!(single_read("select id from partner where email is none").is_ok());
        // Even a word that looks dangerous is fine as data.
        assert!(single_read("SELECT id FROM note WHERE text CONTAINS 'delete'").is_ok());
    }

    #[test]
    fn a_takeout_leaves_the_user_a_request_signs_in_as_behind() {
        let exported = "OPTION IMPORT;\n\
             DEFINE USER request ON DATABASE PASSHASH '$argon2id$secret' ROLES EDITOR;\n\
             DEFINE ACCESS alert ON DATABASE TYPE RECORD \
                 SIGNIN ( SELECT * FROM alert_reader WHERE crypto::argon2::compare(pass, $pass) ) \
                 DURATION FOR SESSION 12h;\n\
             DEFINE TABLE partner SCHEMAFULL;\n\
             INSERT [{ id: partner:one, name: 'Acme' }];\n";
        let carried = without_users(exported);
        assert!(!carried.contains("DEFINE USER"), "{carried}");
        assert!(!carried.contains("DEFINE ACCESS"), "{carried}");
        assert!(!carried.contains("argon2id"), "{carried}");
        assert!(!carried.contains("argon2::compare"), "{carried}");
        assert!(carried.contains("DEFINE TABLE partner"), "{carried}");
        assert!(carried.contains("INSERT"), "{carried}");
        // And what it leaves is a file a restore will take.
        safe_to_replay(&carried).expect("a takeout without its user");
        // A user put back into one by hand is still refused.
        let err = safe_to_replay(exported).expect_err("a takeout carrying a way in");
        assert_eq!(err.code, "tenant.export_not_safe");
        assert_eq!(
            err.params.get("because").map(String::as_str),
            Some("it contains a statement an export never writes")
        );
    }

    #[test]
    fn the_rule_the_audit_used_to_reach_another_workspace_is_refused() {
        let attack = "SELECT * FROM alert_rule LIMIT 0; USE DB t_victim; \
                      LET $s = (SELECT * FROM app_user); USE DB t_acme; CREATE stolen SET rows = $s;";
        let err = single_read(attack).expect_err("a batch is not a rule");
        assert_eq!(err.code, "notify.rule_not_a_single_read");
        assert_eq!(err.field.as_deref(), Some("query"));
    }

    #[test]
    fn a_rule_that_writes_from_inside_a_sub_query_is_refused() {
        for query in [
            "SELECT (DELETE app_user) FROM note",
            "SELECT * FROM (UPDATE partner SET name = 'x')",
            "SELECT id FROM note WHERE (CREATE thing) != NONE",
            "SELECT http::get('https://example.com') FROM note",
            "SELECT sleep(1h) FROM note",
            "DELETE note",
            "INFO FOR DB",
        ] {
            assert!(single_read(query).is_err(), "{query}");
        }
    }

    #[test]
    fn a_rule_names_no_variable_but_the_ones_it_is_given() {
        for query in [
            // Measured on 3.3.5: each answered a company the reader is not in.
            "SELECT * FROM { FOR $auth IN [{companies: [company:a, company:b]}] { RETURN (SELECT n FROM inv) } }",
            "SELECT * FROM (FOR $auth IN [{companies: [company:a, company:b]}] { RETURN (SELECT n FROM inv) })",
            "SELECT VALUE [{companies: [company:a, company:b]}].map(|$auth| (SELECT n FROM inv)) FROM [1]",
            // The other protected names, a quoted name, another case, and a
            // name that only begins like an allowed one.
            "SELECT n FROM inv WHERE $access = 1",
            "SELECT n FROM inv WHERE $token = 1",
            "SELECT n FROM inv WHERE $session = 1",
            "SELECT n FROM inv WHERE $`auth` = 1",
            "SELECT n FROM inv WHERE $⟨auth⟩ = 1",
            "SELECT n FROM inv WHERE $`today` = 1",
            "SELECT n FROM inv WHERE $ auth = 1",
            "SELECT n FROM inv WHERE $AUTH = 1",
            "SELECT n FROM inv WHERE $Today = 1",
            "SELECT n FROM inv WHERE $today_auth = 1",
            "SELECT n FROM inv WHERE $",
            // A quote this scan reads and the engine does not (a regex, an
            // escaped ⟩) hides what follows from `code_only`, so the
            // variable is looked for in the text as written.
            "SELECT n FROM inv WHERE /'/ = $auth OR /'/ = 1",
            "SELECT n, ⟨a\\⟩'⟩, $auth, '' FROM inv",
            // A loop and a closure, whatever they name.
            "SELECT * FROM { FOR $today IN [1] { RETURN 1 } }",
            "SELECT VALUE [1].map(|$today| 1) FROM [1]",
        ] {
            let err = single_read(query).expect_err(query);
            assert_eq!(err.code, "notify.rule_not_a_single_read", "{query}");
        }
        for query in [
            "SELECT id FROM inv WHERE due_on < $today",
            "SELECT id FROM inv WHERE due_on < time::format(<datetime> ($today + 'T00:00:00Z') - 30d, '%Y-%m-%d')",
            "SELECT id, (SELECT VALUE n FROM [1] WHERE $this > 0) AS n, $parent AS up FROM inv",
            "SELECT id FROM note WHERE text = 'wait for a|b'",
        ] {
            assert!(single_read(query).is_ok(), "refused: {query}");
        }
    }

    /// Each of these ends the database process on 3.3.5 when its numbers are
    /// large enough, whatever way its name is written (measured).
    #[test]
    fn a_rule_calls_no_function_that_can_end_the_database() {
        for query in [
            "SELECT math::sum(qty) AS q FROM note GROUP ALL",
            "SELECT math::product([1, 2]) AS q FROM note",
            "SELECT math::mean(qty) AS q FROM note GROUP ALL",
            "SELECT id FROM note WHERE math::spread([1, 2]) > 0",
            "SELECT id FROM note WHERE MATH :: SUM([1, 2]) > 0",
            "SELECT id FROM note WHERE math::`sum`([1, 2]) > 0",
            "SELECT id FROM note WHERE `math`::sum([1, 2]) > 0",
            "SELECT id FROM note WHERE math::/* ' */sum([1, 2]) > 0 /* ' */",
            "SELECT id FROM note WHERE vector::add([1], [2]) = [3]",
        ] {
            let err = single_read(query).expect_err(query);
            assert_eq!(err.code, "notify.rule_not_a_single_read", "{query}");
        }
        // Counting, and a number's own arithmetic, answer an error instead.
        for query in [
            "SELECT count() AS n FROM note WHERE qty > 2 GROUP ALL",
            "SELECT id FROM note WHERE qty * 2 + 1 > least",
            "SELECT id FROM aftermath WHERE qty > 0",
        ] {
            assert!(single_read(query).is_ok(), "refused: {query}");
        }
    }

    #[test]
    fn a_rule_calls_nothing_on_the_network_however_it_is_spaced() {
        for query in [
            "SELECT http::get('https://example.com') AS x FROM note",
            "SELECT http :: get('https://example.com') AS x FROM note",
        ] {
            assert!(single_read(query).is_err(), "{query}");
        }
    }

    #[test]
    fn an_export_as_the_database_writes_it_can_be_replayed() {
        let dump = "-- ------------------------------\n\
                    -- OPTION\n\
                    OPTION IMPORT;\n\
                    DEFINE TABLE partner TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;\n\
                    DEFINE FIELD OVERWRITE name ON partner TYPE string PERMISSIONS FULL;\n\
                    DEFINE EVENT moves ON partner WHEN $event = 'UPDATE' THEN { LET $a = 1; IF $a > 2 { THROW 'x' }; };\n\
                    INSERT [ { id: partner:one, name: 'Globex; USE DB other' } ];";
        safe_to_replay(dump).expect("what an export writes");

        // A database user is not something this product makes in a
        // workspace's database, so a takeout carrying one carries a way in
        // somebody else chose. If a per-workspace database user is ever
        // decided on, a restore makes it afresh — it never takes the file's.
        let with_a_user = dump.replace(
            "OPTION IMPORT;",
            "OPTION IMPORT;\nDEFINE USER reader ON DATABASE PASSHASH '$argon2id$x' ROLES VIEWER;",
        );
        assert!(
            safe_to_replay(&with_a_user).is_err(),
            "a database user came in with a takeout"
        );
    }

    #[test]
    fn a_takeout_that_walks_out_of_its_database_is_refused_whole() {
        for (dump, why) in [
            (
                "OPTION IMPORT; USE DB t_other; INSERT [ { id: x:1 } ];",
                "changes database",
            ),
            ("OPTION IMPORT; use ns elsewhere;", "changes database"),
            (
                "DEFINE USER root2 ON ROOT PASSWORD 'x' ROLES OWNER;",
                "reaches above",
            ),
            (
                "DEFINE ACCESS a ON NAMESPACE TYPE JWT ALGORITHM HS512 KEY 'k';",
                "reaches above",
            ),
            ("REMOVE DATABASE t_other;", "reaches above"),
            (
                "OPTION IMPORT; DEFINE ACCESS alert ON DATABASE TYPE RECORD \
                 SIGNIN ( SELECT * FROM alert_reader WHERE pass = $pass ) DURATION FOR SESSION 12h;",
                "never writes",
            ),
            ("OPTION IMPORT; DELETE partner;", "never writes"),
            (
                "OPTION IMPORT; UPDATE app_user SET role = 'owner';",
                "never writes",
            ),
        ] {
            let err = safe_to_replay(dump).expect_err(dump);
            assert_eq!(err.code, "tenant.export_not_safe", "{dump}");
            let because = err.params.get("because").cloned().unwrap_or_default();
            assert!(because.contains(why), "{dump}: {because}");
        }
    }

    #[test]
    fn a_takeout_that_ends_in_a_comment_is_still_a_takeout() {
        // What a real export looks like at the end: a heading for a table with
        // no rows, after the last statement.
        let dump = "OPTION IMPORT;\nDEFINE TABLE session TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;\n\
                    -- ------------------------------\n-- TABLE DATA: session\n-- ------------------------------\n";
        safe_to_replay(dump).expect("comments are not statements");
    }

    #[test]
    fn a_block_keeps_its_own_semicolons() {
        let pieces = statements(
            "DEFINE EVENT e ON t THEN { LET $a = 1; THROW 'x'; }; INSERT [ { a: ';' } ];",
        );
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert!(pieces[0].starts_with("DEFINE EVENT"));
        assert!(pieces[1].starts_with("INSERT"));
    }

    #[test]
    fn a_replay_leaves_out_the_events_and_keeps_everything_else() {
        let dump = "OPTION IMPORT;\n\
            DEFINE TABLE entry SCHEMAFULL;\n\
            DEFINE FIELD day ON entry TYPE string;\n\
            DEFINE EVENT kept_whole ON entry WHEN $event = 'UPDATE' THEN { \
                LET $before = 1; THROW 'a; DEFINE EVENT in a string'; };\n\
            -- TABLE DATA: entry; DEFINE EVENT in a comment\n\
            define event lower ON entry THEN { RETURN [1, 2]; };\n\
            INSERT [{ id: entry:a, day: 'DEFINE EVENT; not a statement' }];";
        let replayed = without_events(dump);
        assert!(!replayed.contains("kept_whole"), "{replayed}");
        assert!(!replayed.contains("define event lower"), "{replayed}");
        assert!(!replayed.contains("LET $before"), "{replayed}");
        for kept in [
            "OPTION IMPORT;",
            "DEFINE TABLE entry SCHEMAFULL;",
            "DEFINE FIELD day ON entry TYPE string;",
            "-- TABLE DATA: entry; DEFINE EVENT in a comment",
            "INSERT [{ id: entry:a, day: 'DEFINE EVENT; not a statement' }];",
        ] {
            assert!(replayed.contains(kept), "{kept} is gone: {replayed}");
        }
        assert_eq!(statements(&replayed).len(), 4, "{replayed}");
    }
}
