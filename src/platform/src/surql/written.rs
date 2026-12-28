//! Which tables a text writes to.

use std::collections::{BTreeMap, BTreeSet};

use crate::scan::{Token, surql_tokens};

/// The tables a text creates, changes or deletes rows of, whether or not a
/// condition in it would have kept it from doing so.
///
/// It reads the shapes module code may use, which `tests/module_boundary.rs`
/// holds every module to: a table's name, `type::record('table', …)`, or a
/// parameter the same text bound to one of them.
pub fn written_tables(text: &str) -> BTreeSet<String> {
    let tokens = surql_tokens(text);
    let bound = bound(&tokens);
    let mut tables = BTreeSet::new();
    for at in 0..tokens.len() {
        if !starts_a_statement(&tokens, at) {
            continue;
        }
        let mut target = at + 1;
        if is_word(tokens.get(at), &["INSERT"]) {
            while is_word(tokens.get(target), &["IGNORE", "RELATION"]) {
                target += 1;
            }
            if !is_word(tokens.get(target), &["INTO"]) {
                continue;
            }
            target += 1;
        } else if is_word(tokens.get(at), &["CREATE", "UPDATE", "UPSERT", "DELETE"]) {
            while is_word(tokens.get(target), &["ONLY", "FROM"]) {
                target += 1;
            }
        } else {
            continue;
        }
        loop {
            tables.extend(table_at(&tokens, target, &bound));
            match next_target(&tokens, target) {
                Some(next) => target = next,
                None => break,
            }
        }
    }
    tables
}

fn is_word(token: Option<&Token>, words: &[&str]) -> bool {
    matches!(token, Some(Token::Ident(found))
        if words.iter().any(|word| found.eq_ignore_ascii_case(word)))
}

fn is_mark(token: Option<&Token>, mark: &str) -> bool {
    matches!(token, Some(Token::Punct(found)) if found == mark)
}

/// A field may be called `update`; a statement starts where one can.
fn starts_a_statement(tokens: &[Token], at: usize) -> bool {
    let Some(before) = at.checked_sub(1).and_then(|before| tokens.get(before)) else {
        return true;
    };
    [";", "(", "{", "}", "="]
        .iter()
        .any(|mark| is_mark(Some(before), mark))
        || is_word(Some(before), &["THEN", "ELSE", "RETURN"])
}

/// The table each `LET` parameter holds a record, or records, of.
fn bound(tokens: &[Token]) -> BTreeMap<String, String> {
    let mut bound = BTreeMap::new();
    for at in 0..tokens.len() {
        if is_word(tokens.get(at), &["LET"])
            && let Some(Token::Param(name)) = tokens.get(at + 1)
            && is_mark(tokens.get(at + 2), "=")
            && let Some(table) = table_at(tokens, at + 3, &bound)
        {
            bound.insert(name.clone(), table);
        }
    }
    bound
}

fn table_at(tokens: &[Token], at: usize, bound: &BTreeMap<String, String>) -> Option<String> {
    match tokens.get(at)? {
        Token::Ident(word) if word == "type" && is_mark(tokens.get(at + 1), "::") => {
            match tokens.get(at + 4)? {
                Token::Str(table) => Some(table.clone()),
                _ => None,
            }
        }
        Token::Ident(word) => {
            let called = is_mark(tokens.get(at + 1), "(") || is_mark(tokens.get(at + 1), "::");
            (!called).then(|| word.clone())
        }
        Token::Param(name) => bound.get(name.split('.').next()?).cloned(),
        // `(SELECT VALUE id FROM table …)`
        Token::Punct(open) if open == "(" => {
            let from = (at..tokens.len()).find(|at| is_word(tokens.get(*at), &["FROM"]))?;
            let only = usize::from(is_word(tokens.get(from + 1), &["ONLY"]));
            match tokens.get(from + 1 + only)? {
                Token::Punct(_) => None,
                _ => table_at(tokens, from + 1 + only, bound),
            }
        }
        _ => None,
    }
}

/// Where the next target of the same statement starts: `DELETE one, two`.
fn next_target(tokens: &[Token], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, token) in tokens.iter().enumerate().skip(from) {
        match token {
            Token::Punct(mark) => match mark.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.checked_sub(1)?,
                "," if depth == 0 => return Some(at + 1),
                ";" if depth == 0 => return None,
                _ => {}
            },
            word if depth == 0
                && at > from
                && is_word(
                    Some(word),
                    &[
                        "SET", "UNSET", "CONTENT", "MERGE", "PATCH", "REPLACE", "WHERE", "RETURN",
                        "TIMEOUT", "PARALLEL",
                    ],
                ) =>
            {
                return None;
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writes(text: &str) -> Vec<String> {
        written_tables(text).into_iter().collect()
    }

    #[test]
    fn every_shape_a_module_writes_in_is_read() {
        for text in [
            "CREATE invoice SET total = 1",
            "CREATE ONLY invoice CONTENT { a: 1 }",
            "SELECT * FROM partner; UPDATE type::record('invoice', $id) SET a = 1, b = 2",
            "LET $to = type::record('invoice', $id); IF $to.version = 1 THEN UPDATE $to SET a = 1 END",
            "LET $made = (UPSERT ONLY invoice:one SET a = 1);",
            "FOR $row IN $rows { DELETE invoice WHERE id = $row }",
            "INSERT IGNORE INTO invoice $rows",
            "LET $old = (SELECT * FROM ONLY invoice WHERE a = 1); DELETE $old.id",
            "RETURN (UPDATE invoice SET a = 1 RETURN AFTER)",
            "IF $x { 1 } ELSE { DELETE FROM invoice };",
        ] {
            assert_eq!(writes(text), ["invoice"], "{text}");
        }
        assert_eq!(
            writes("DELETE one, type::record('two', $id), three:x WHERE a = 1, b"),
            ["one", "three", "two"]
        );
    }

    #[test]
    fn a_read_and_a_word_inside_text_are_not_writes() {
        for text in [
            "SELECT * FROM invoice WHERE update = 1 AND delete IS NONE",
            "SELECT id, update FROM invoice",
            "RETURN 'x; DELETE invoice'",
            "-- UPDATE invoice\nRETURN 1",
            "LET $to = type::record('invoice', $id); RETURN $to.total",
        ] {
            assert!(writes(text).is_empty(), "{text}: {:?}", writes(text));
        }
    }
}
