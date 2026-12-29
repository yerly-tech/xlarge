//! Which tables a text writes to.

use std::collections::{BTreeMap, BTreeSet};

use crate::scan::{Token, surql_tokens};

/// The tables a text creates, changes or deletes rows of, whether or not a
/// condition in it would have kept it from doing so.
///
/// It reads the shapes module code may use, which `tests/module_boundary.rs`
/// holds every module to: a table's name, `type::record('table', …)`, or a
/// parameter the same text bound to one of them.
///
/// A table it names is refused while its module is read-only, so it names only
/// what is certain. These writes it does not see, and says nothing of: a table
/// or record whose name is not in the text (`type::table($t)`, a bare `$id`
/// bound outside it), a field of a record (`UPDATE $line.invoice`, which may
/// be another table's), a list kept in a parameter (`LET $all = [a:1]`), a
/// graph path whose last step is a filter in brackets, and what a function or
/// an event of the schema writes in its turn. No module writes in those shapes
/// today; a module that does asks `Ctx::refuse_read_only` itself.
pub fn written_tables(text: &str) -> BTreeSet<String> {
    let tokens = surql_tokens(text);
    let bound = bound(&tokens);
    let mut tables = BTreeSet::new();
    for at in 0..tokens.len() {
        if !starts_a_statement(&tokens, at) {
            continue;
        }
        let mut target = at + 1;
        if is_word(tokens.get(at), &["RELATE"]) {
            tables.extend(edge(&tokens, target).and_then(|edge| table_at(&tokens, edge, &bound)));
            continue;
        }
        if is_word(tokens.get(at), &["INSERT"]) {
            while is_word(tokens.get(target), &["IGNORE", "RELATION"]) {
                target += 1;
            }
            if !is_word(tokens.get(target), &["INTO"]) {
                continue;
            }
            // One table, and its columns or its rows after it.
            tables.extend(match tokens.get(target + 1) {
                Some(Token::Ident(table)) if !is_mark(tokens.get(target + 2), "::") => {
                    Some(table.clone())
                }
                _ => table_at(&tokens, target + 1, &bound),
            });
            continue;
        } else if is_word(tokens.get(at), &["CREATE", "UPDATE", "UPSERT", "DELETE"]) {
            while is_word(tokens.get(target), &["ONLY", "FROM"]) {
                target += 1;
            }
        } else {
            continue;
        }
        // `UPDATE [a:1, b:2]`: the list's own items are the targets.
        if is_mark(tokens.get(target), "[") {
            target += 1;
        }
        loop {
            let (named, end) = one_target(&tokens, target);
            tables.extend(table_at(&tokens, named, &bound));
            if !is_mark(tokens.get(end), ",") {
                break;
            }
            target = end + 1;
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

/// Where a `RELATE one->edge->other` names its edge, the table it writes.
fn edge(tokens: &[Token], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, token) in tokens.iter().enumerate().skip(from) {
        if let Token::Punct(mark) = token {
            match mark.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.checked_sub(1)?,
                "->" | "<-" if depth == 0 => return Some(at + 1),
                ";" if depth == 0 => return None,
                _ => {}
            }
        }
    }
    None
}

/// The `FROM` of the select that opens at `open`, and not one of a select
/// inside it or after it. A select of a field other than the id holds what the
/// field points at, which this text does not say.
fn from_of(tokens: &[Token], open: usize) -> Option<usize> {
    if is_word(tokens.get(open + 1), &["SELECT"])
        && is_word(tokens.get(open + 2), &["VALUE"])
        && matches!(tokens.get(open + 3), Some(Token::Ident(field)) if field != "id")
        && is_word(tokens.get(open + 4), &["FROM"])
    {
        return None;
    }
    let mut depth = 0usize;
    for (at, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Punct(mark) => match mark.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return None;
                    }
                }
                _ => {}
            },
            word if depth == 1 && is_word(Some(word), &["FROM"]) => return Some(at),
            _ => {}
        }
    }
    None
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
        Token::Ident(word)
            if word.eq_ignore_ascii_case("type") && is_mark(tokens.get(at + 1), "::") =>
        {
            match tokens.get(at + 4)? {
                Token::Str(table) => Some(table.clone()),
                _ => None,
            }
        }
        Token::Ident(word) => {
            let called = is_mark(tokens.get(at + 1), "(") || is_mark(tokens.get(at + 1), "::");
            (!called).then(|| word.clone())
        }
        // The record itself, or its id: any other field may be another's.
        Token::Param(name) => match name.split_once('.') {
            None => bound.get(name).cloned(),
            Some((record, "id")) => bound.get(record).cloned(),
            Some(_) => None,
        },
        // `(SELECT VALUE id FROM table …)`
        Token::Punct(open) if open == "(" => {
            let from = from_of(tokens, at)?;
            let only = usize::from(is_word(tokens.get(from + 1), &["ONLY"]));
            match tokens.get(from + 1 + only)? {
                Token::Punct(_) => None,
                _ => table_at(tokens, from + 1 + only, bound),
            }
        }
        _ => None,
    }
}

/// The target that starts at `from`: where the table it writes is named, and
/// where the target ends. A graph path writes what its last step names, so
/// `DELETE a->edge` writes `edge`. A comma at its end starts the next target of
/// the same statement: `DELETE one, two`.
fn one_target(tokens: &[Token], from: usize) -> (usize, usize) {
    let mut depth = 0usize;
    let mut named = from;
    for (at, token) in tokens.iter().enumerate().skip(from) {
        match token {
            Token::Punct(mark) => match mark.as_str() {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" if depth == 0 => return (named, at),
                ")" | "]" | "}" => depth -= 1,
                "->" | "<-" if depth == 0 => named = at + 1,
                "," | ";" if depth == 0 => return (named, at),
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
                return (named, at);
            }
            _ => {}
        }
    }
    (named, tokens.len())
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
            "INSERT INTO invoice (total, partner) VALUES (1, partner:one)",
            "INSERT INTO invoice (id, total) VALUES (1, 2) ON DUPLICATE KEY UPDATE total = 1, stock = 2",
            "UPDATE TYPE::RECORD('invoice', $id) SET a = 1",
            "insert into Type::Table('invoice') $rows",
            "RELATE partner:one->invoice->product:two SET a = 1, b = 2",
            "RELATE ONLY (SELECT id FROM partner)->invoice->$to",
            "LET $of = (SELECT (SELECT * FROM line) AS lines FROM invoice); DELETE $of",
        ] {
            assert_eq!(writes(text), ["invoice"], "{text}");
        }
        assert_eq!(
            writes("DELETE one, type::record('two', $id), three:x WHERE a = 1, b"),
            ["one", "three", "two"]
        );
        assert_eq!(
            writes("UPDATE [one:1, type::record('two', $id)] SET a = 1, b = 2"),
            ["one", "two"]
        );
        // The edge is written, and the record the path starts from is not.
        assert_eq!(writes("DELETE one:1->two WHERE a = 1"), ["two"]);
        assert_eq!(writes("DELETE $from<-two->three, four"), ["four", "three"]);
    }

    #[test]
    fn a_read_and_a_word_inside_text_are_not_writes() {
        for text in [
            "SELECT * FROM invoice WHERE update = 1 AND delete IS NONE",
            "SELECT id, update FROM invoice",
            "RETURN 'x; DELETE invoice'",
            "-- UPDATE invoice\nRETURN 1",
            "LET $to = type::record('invoice', $id); RETURN $to.total",
            "LET $all = (1 + 2); UPDATE $all; SELECT * FROM invoice",
            "LET $to = type::record('invoice', $id); UPDATE $to.partner SET a = 1",
            "LET $who = (SELECT VALUE partner FROM invoice)[0]; UPDATE $who SET a = 1",
            "INSERT INTO $table (a) VALUES (1)",
            "RELATE $from->$edge->$to",
            "SELECT relate, type FROM invoice",
        ] {
            assert!(writes(text).is_empty(), "{text}: {:?}", writes(text));
        }
    }
}
