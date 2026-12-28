use super::scanner::{code_only, statements, words};
use crate::error::{AppError, Result};

/// An export either names the table after INTO or uses the first row's
/// own record id. References inside nested objects belong to other tables.
fn inserts_versions(statement: &str) -> bool {
    use crate::scan::{Token, surql_tokens};
    if !statement.contains("backfill") {
        return false;
    }
    let tokens = surql_tokens(statement);
    if let [_, Token::Ident(into), Token::Ident(table), ..] = tokens.as_slice()
        && into.eq_ignore_ascii_case("INTO")
    {
        return table == crate::schema::VERSION_TABLE;
    }
    let mut depth = 0;
    for (at, token) in tokens.iter().enumerate() {
        if let Token::Punct(p) = token {
            match p.as_str() {
                "[" | "{" | "(" => depth += 1,
                "]" | "}" | ")" => depth -= 1,
                _ => {}
            }
        }
        if depth == 2
            && matches!(token, Token::Ident(key) | Token::Str(key) if key == "id")
            && let [
                Token::Punct(colon),
                Token::Ident(table),
                Token::Punct(separator),
                ..,
            ] = &tokens[at + 1..]
            && colon == ":"
            && separator == ":"
        {
            return table == crate::schema::VERSION_TABLE;
        }
    }
    false
}

/// A takeout's rows without the events it defines: what an import replays.
///
/// An event is code, not data. The replay runs under `OPTION IMPORT`, which
/// fires none, and a restore removes every event the takeout carried right
/// after it and defines this build's own. Replayed, an event an older
/// SurrealDB wrote can be refused by this one, and the whole restore with it:
/// a takeout of the last build on SurrealDB 3.3.5 sets `$before` in an event,
/// a protected variable in 4.1. Leave completion out of the version rows
/// too, even if replay stops before the door can replace the table.
pub fn without_events(text: &str) -> String {
    let code: Vec<char> = code_only(text).chars().collect();
    let original: Vec<char> = text.chars().collect();
    let mut kept = String::with_capacity(text.len());
    let mut take = |from: usize, to: usize| {
        let head: String = code[from..to].iter().collect();
        let tokens = words(&head);
        // Each exported INSERT holds one table's rows. Omit the marks
        // here so we never run an UPDATE under the takeout's field rules.
        if tokens.first().is_some_and(|word| word == "INSERT")
            && inserts_versions(&original[from..to].iter().collect::<String>())
            && let Some(open) = code[from..to].iter().position(|c| *c == '[')
            && let Some(close) = code[from..to].iter().rposition(|c| *c == ']')
            && open < close
        {
            kept.extend(original[from..from + open].iter());
            kept.push_str("(SELECT * OMIT backfill, backfill_epoch FROM ");
            kept.extend(original[from + open..=from + close].iter());
            kept.push(')');
            kept.extend(original[from + close + 1..to].iter());
            return;
        }
        // The comments and line breaks before the statement stay, an export's
        // banners among them; the statement itself goes.
        let to = if matches!(&tokens[..], [a, b, ..] if a == "DEFINE" && b == "EVENT") {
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
