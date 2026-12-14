use crate::scan::{Token, surql_tokens};

/// The tables and the fields one schema text defines: `(table, field, type)`,
/// the type as written with no spaces and in small letters.
pub(crate) fn defined(text: &str) -> (Vec<String>, Vec<(String, String, String)>) {
    let tokens = surql_tokens(text);
    let word = |at: usize| match tokens.get(at) {
        Some(Token::Ident(found)) => Some(found.to_ascii_uppercase()),
        _ => None,
    };
    let ident = |at: usize| match tokens.get(at) {
        Some(Token::Ident(found)) => Some(found.clone()),
        _ => None,
    };
    let mut tables = Vec::new();
    let mut fields = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if word(i).as_deref() != Some("DEFINE") {
            i += 1;
            continue;
        }
        let what = word(i + 1);
        let mut at = i + 2;
        // OVERWRITE, or IF NOT EXISTS.
        while matches!(
            word(at).as_deref(),
            Some("OVERWRITE" | "IF" | "NOT" | "EXISTS")
        ) {
            at += 1;
        }
        match what.as_deref() {
            Some("TABLE") => {
                if let Some(name) = ident(at) {
                    tables.push(name);
                }
            }
            Some("FIELD") => {
                // A field's name up to `ON`: `lines[*].qty` is several tokens,
                // and only a top-level name is ever declared personal.
                let mut name = String::new();
                while at < tokens.len() && word(at).as_deref() != Some("ON") {
                    match &tokens[at] {
                        Token::Ident(part) | Token::Punct(part) => name.push_str(part),
                        _ => {}
                    }
                    at += 1;
                }
                at += 1;
                if word(at).as_deref() == Some("TABLE") {
                    at += 1;
                }
                let Some(table) = ident(at) else {
                    i = at;
                    continue;
                };
                at += 1;
                let mut ty = String::new();
                if word(at).as_deref() == Some("TYPE") {
                    at += 1;
                    while at < tokens.len() {
                        match &tokens[at] {
                            Token::Punct(mark) if mark == ";" => break,
                            Token::Ident(found)
                                if matches!(
                                    found.to_ascii_uppercase().as_str(),
                                    "ASSERT"
                                        | "VALUE"
                                        | "DEFAULT"
                                        | "READONLY"
                                        | "PERMISSIONS"
                                        | "COMMENT"
                                        | "FLEXIBLE"
                                        | "REFERENCE"
                                        | "COMPUTED"
                                ) =>
                            {
                                break;
                            }
                            Token::Ident(part) | Token::Punct(part) | Token::Number(part) => {
                                ty.push_str(&part.to_ascii_lowercase())
                            }
                            _ => {}
                        }
                        at += 1;
                    }
                }
                fields.push((table, name, ty));
            }
            _ => {}
        }
        i = at.max(i + 1);
    }
    (tables, fields)
}

/// A table's or a field's name as this product writes them, and nothing a
/// query could read as more than a name.
pub(crate) fn plain(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
}
