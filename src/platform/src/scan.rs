//! Reading this repository's own source, for the checks that do it.
//!
//! Several rules in this product are kept by a test that reads the code rather
//! than by the compiler: no float holds a quantity, no text from outside
//! reaches a query body, no test loops without a ceiling, no action throws away
//! what it could not parse. Each of those has to answer the same two questions
//! first — *where does the code stop and a comment begin*, and *where does a
//! test module start* — and each was answering them for itself.
//!
//! That is how the third copy drifts. One of them read `--` only at the start
//! of a line; one took the last double quote in a file to be the end of a
//! format string; one dropped everything after the first unbalanced brace,
//! which on a file with a `{` inside a string literal meant it read the first
//! few hundred lines and reported clean about the rest. A scan with a hiding
//! place in it is worse than no scan, because it is believed.
//!
//! So the two questions are answered once, here, and the checks say what they
//! are looking for rather than how to look.
//!
//! This is in the library rather than beside one of the tests because tests in
//! different crates cannot share a helper any other way, and three crates have
//! scans. At runtime the product reads only SurrealQL with it (`surql_tokens`):
//! a schema file's tables, and the tables a query writes.

/// The text with every comment and every string literal blanked to spaces, byte
/// for byte, so offsets and line numbers still line up with the original.
///
/// Both blankings matter, in both directions. A scan that reads raw text finds
/// what it is looking for in prose — a doc comment explaining a rule fails the
/// test for that rule — and judges a line written inside a string as if it were
/// code. What is left after this is what the compiler sees.
///
/// Handles what Rust actually has: line comments, **nested** block comments,
/// normal strings with escapes, raw strings with any number of hashes, and char
/// literals — while leaving a lifetime alone, because `'static` is code and
/// blanking it would hide some.
pub fn code_only(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = bytes.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for byte in out.iter_mut().take(to.min(bytes.len())).skip(from) {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
    };
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let end = text[i..].find('\n').map_or(bytes.len(), |at| i + at);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let start = i;
                let mut depth = 1usize;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                blank(&mut out, start, i);
            }
            b'r' if matches!(bytes.get(i + 1), Some(&b'"') | Some(&b'#')) => {
                let mut hashes = 0usize;
                let mut cursor = i + 1;
                while bytes.get(cursor) == Some(&b'#') {
                    hashes += 1;
                    cursor += 1;
                }
                if bytes.get(cursor) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                let closing = format!("\"{}", "#".repeat(hashes));
                let end = text[cursor + 1..]
                    .find(&closing)
                    .map_or(bytes.len(), |at| cursor + 1 + at + closing.len());
                blank(&mut out, i, end);
                i = end;
            }
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                blank(&mut out, start, i);
            }
            b'\'' => {
                // A char literal, or a lifetime. `'a'` and `'\n'` are literals;
                // `'static` is not.
                let literal = match bytes.get(i + 1) {
                    Some(&b'\\') => text[i + 2..].find('\'').map(|at| i + 2 + at + 1),
                    Some(_) if bytes.get(i + 2) == Some(&b'\'') => Some(i + 3),
                    _ => None,
                };
                match literal {
                    Some(end) => {
                        blank(&mut out, i, end);
                        i = end;
                    }
                    None => i += 1,
                }
            }
            _ => i += 1,
        }
    }
    String::from_utf8(out).expect("blanking kept every byte a valid one")
}

/// One string literal of a Rust file, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Literal {
    /// Where the literal starts in the file, in bytes: its opening quote, or
    /// the `r` of a raw string.
    pub at: usize,
    /// The line the literal starts on, counting from one.
    pub line: usize,
    /// What the program sees: escapes decoded, a backslash-newline continuation
    /// folded away with the indentation after it.
    pub text: String,
    /// The first argument of a `format!(`, where `{NAME}` is filled in from a
    /// constant and anything else in braces is a hole the scan cannot read.
    pub template: bool,
}

/// Every string literal in a Rust file, with its contents, not its blanks.
///
/// `code_only` blanks the literals, which is right for asking what the
/// compiler sees and exactly wrong for a scan of SurrealQL — every query in
/// this product *is* a string literal, so a check built on the blanked text
/// read nothing and passed. This walks the same states and hands the contents
/// back instead: comments skipped, char literals and lifetimes told apart, raw
/// strings taken verbatim.
pub fn string_literals(text: &str) -> Vec<Literal> {
    let bytes = text.as_bytes();
    let code = code_only(text);
    let line_at = |at: usize| text[..at].matches('\n').count() + 1;
    let is_template = |at: usize| {
        let before = code[..at].trim_end();
        before.ends_with("format!(")
    };
    let mut found = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                i = text[i..].find('\n').map_or(bytes.len(), |at| i + at);
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let mut depth = 1usize;
                i += 2;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
            }
            b'r' if matches!(bytes.get(i + 1), Some(&b'"') | Some(&b'#'))
                && !is_ident_byte(i.checked_sub(1).map(|b| bytes[b])) =>
            {
                let mut hashes = 0usize;
                let mut cursor = i + 1;
                while bytes.get(cursor) == Some(&b'#') {
                    hashes += 1;
                    cursor += 1;
                }
                if bytes.get(cursor) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                let closing = format!("\"{}", "#".repeat(hashes));
                let body_start = cursor + 1;
                let body_end = text[body_start..]
                    .find(&closing)
                    .map_or(bytes.len(), |at| body_start + at);
                found.push(Literal {
                    at: i,
                    line: line_at(i),
                    text: text[body_start..body_end].to_string(),
                    template: is_template(i),
                });
                i = (body_end + closing.len()).min(bytes.len());
            }
            b'"' => {
                let start = i;
                i += 1;
                let mut out = String::new();
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => {
                            let (decoded, used) = decode_escape(&text[i..]);
                            out.push_str(&decoded);
                            i += used;
                        }
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => {
                            let ch = text[i..].chars().next().unwrap_or(' ');
                            out.push(ch);
                            i += ch.len_utf8();
                        }
                    }
                }
                found.push(Literal {
                    at: start,
                    line: line_at(start),
                    text: out,
                    template: is_template(start),
                });
            }
            b'\'' => {
                let literal = match bytes.get(i + 1) {
                    Some(&b'\\') => text[i + 2..].find('\'').map(|at| i + 2 + at + 1),
                    Some(_) if bytes.get(i + 2) == Some(&b'\'') => Some(i + 3),
                    _ => None,
                };
                i = literal.unwrap_or(i + 1);
            }
            _ => i += 1,
        }
    }
    found
}

fn is_ident_byte(byte: Option<u8>) -> bool {
    byte.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// One escape at the start of `rest`, which begins with a backslash: what it
/// means, and how many bytes it took.
fn decode_escape(rest: &str) -> (String, usize) {
    let mut chars = rest.chars();
    chars.next();
    match chars.next() {
        Some('n') => ("\n".into(), 2),
        Some('t') => ("\t".into(), 2),
        Some('r') => ("\r".into(), 2),
        Some('0') => ("\0".into(), 2),
        Some('\\') => ("\\".into(), 2),
        Some('"') => ("\"".into(), 2),
        Some('\'') => ("'".into(), 2),
        Some('\n') => {
            // A continuation: the newline and the indentation after it go.
            let after = &rest[2..];
            let skipped = after.len() - after.trim_start().len();
            (String::new(), 2 + skipped)
        }
        Some('u') => {
            let end = rest.find('}').map_or(rest.len(), |at| at + 1);
            let hex = rest.get(3..end.saturating_sub(1)).unwrap_or("");
            let ch = u32::from_str_radix(hex, 16)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or(' ');
            (ch.to_string(), end)
        }
        Some(other) => (other.to_string(), 1 + other.len_utf8()),
        None => (String::new(), 1),
    }
}

/// A SurrealQL token, as far as the checks that read module code need one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// A name, unquoted from backticks or angle quotes, as written.
    Ident(String),
    /// `$name`, with any `.field.field` that follows it.
    Param(String),
    /// A quoted string's contents.
    Str(String),
    /// A number as written: `1`, `0dec`, `2.5`.
    Number(String),
    /// `::`, `->`, `<-`, `<->`, `<~`, `+=`, `-=`, or one character.
    Punct(String),
    /// A place in a `format!` template the scan cannot read.
    Hole,
}

/// The marker a `format!` hole is written as before tokenizing: two bytes no
/// query in this product contains.
pub const HOLE: &str = "\u{1}\u{1}";

/// SurrealQL, as tokens: comments gone, names unquoted, strings kept.
pub fn surql_tokens(text: &str) -> Vec<Token> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let starts_ident = |c: char| c.is_alphabetic() || c == '_';
    let continues_ident = |c: char| c.is_alphanumeric() || c == '_';
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c.is_whitespace() {
            i += 1;
        } else if c == '\u{1}'
            && !chars
                .get(i + 2)
                .is_some_and(|after| continues_ident(*after) || *after == '\u{1}')
        {
            tokens.push(Token::Hole);
            i += if next == Some('\u{1}') { 2 } else { 1 };
        } else if (c == '-' && next == Some('-')) || (c == '/' && next == Some('/')) || c == '#' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i += 2;
        } else if c == '\'' || c == '"' {
            let (content, end) = quoted(&chars, i);
            tokens.push(Token::Str(content));
            i = end;
        } else if matches!(c, 'r' | 's' | 'd' | 'u' | 'b')
            && matches!(next, Some('\'') | Some('"'))
            && !chars
                .get(i.wrapping_sub(1))
                .is_some_and(|p| continues_ident(*p))
        {
            let (content, end) = quoted(&chars, i + 1);
            tokens.push(Token::Str(content));
            i = end;
        } else if c == '`' {
            let end = chars[i + 1..]
                .iter()
                .position(|&x| x == '`')
                .map_or(chars.len(), |at| i + 1 + at);
            tokens.push(Token::Ident(chars[i + 1..end].iter().collect()));
            i = end + 1;
        } else if c == '⟨' {
            let end = chars[i + 1..]
                .iter()
                .position(|&x| x == '⟩')
                .map_or(chars.len(), |at| i + 1 + at);
            tokens.push(Token::Ident(chars[i + 1..end].iter().collect()));
            i = end + 1;
        } else if c == '$' {
            let mut end = i + 1;
            while end < chars.len() && continues_ident(chars[end]) {
                end += 1;
            }
            while end + 1 < chars.len() && chars[end] == '.' && starts_ident(chars[end + 1]) {
                end += 1;
                while end < chars.len() && continues_ident(chars[end]) {
                    end += 1;
                }
            }
            tokens.push(Token::Param(chars[i + 1..end].iter().collect()));
            i = end;
        } else if c.is_ascii_digit() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_alphanumeric()
                    || chars[i] == '.' && chars.get(i + 1).is_some_and(char::is_ascii_digit))
            {
                i += 1;
            }
            tokens.push(Token::Number(chars[start..i].iter().collect()));
        } else if starts_ident(c) || c == '\u{1}' {
            // A hole glued to letters is part of one name: `prod{x}` in a
            // template is a table named by whatever `x` holds, and reading it
            // as `prod` and a separate hole would let the name through.
            let mut end = i;
            while end < chars.len() && (continues_ident(chars[end]) || chars[end] == '\u{1}') {
                end += 1;
            }
            tokens.push(Token::Ident(chars[i..end].iter().collect()));
            i = end;
        } else {
            let three: String = chars[i..(i + 3).min(chars.len())].iter().collect();
            let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
            let punct = if three == "<->" {
                three
            } else if ["::", "->", "<-", "<~", "+=", "-=", "!=", "<=", ">=", "??"]
                .contains(&two.as_str())
            {
                two
            } else {
                c.to_string()
            };
            i += punct.chars().count();
            tokens.push(Token::Punct(punct));
        }
    }
    tokens
}

/// A quoted string starting at `at`: its contents and where it ends.
fn quoted(chars: &[char], at: usize) -> (String, usize) {
    let quote = chars[at];
    let mut i = at + 1;
    let mut out = String::new();
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                }
                i += 2;
            }
            c if c == quote => return (out, i + 1),
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    (out, i)
}

/// The file with its `#[cfg(test)]` modules removed, so a unit test inside a
/// source file is judged by the same rule as a test in `tests/`: it may hold
/// the very shape the rule forbids, in order to show what it does.
///
/// The module's braces are counted rather than the file being cut at the first
/// `#[cfg(test)]`. Cutting made everything written below a test module
/// invisible, which is a hiding place.
///
/// The braces are counted **on `code_only`**, and that is not a detail. Counted
/// on the raw text, a `{` inside a string literal — `format!("{}")`, a JSON
/// fixture, a refusal message — threw the count off; the search for the closing
/// brace then ran off the end of the file and the whole remainder was dropped.
/// On `http.rs` that meant the scan read the head of the file and reported
/// clean about everything after it.
pub fn without_its_tests(text: &str) -> String {
    let blanked = code_only(text);
    // A file that is a test module from its first line, `#![cfg(test)]`
    // above everything it holds (the server's `*_walks.rs`, spec 087), is
    // test code whole, as a `#[cfg(test)] mod tests { … }` is.
    if blanked.trim_start().starts_with("#![cfg(test)]") {
        return String::new();
    }
    let mut out = String::with_capacity(text.len());
    let mut from = 0usize;
    while let Some(at) = blanked[from..].find("#[cfg(test)]") {
        let at = from + at;
        out.push_str(&text[from..at]);
        // Past this attribute and any others stacked on the same item, whose
        // own brackets can hold anything.
        let item = skip_attributes(&blanked, at);
        // The item ends at the first `;` or at the brace that closes its first
        // `{`, whichever comes first. Taking the first `{` in the file instead
        // made `#[cfg(test)] mod tests;` swallow the body of whatever came
        // next — production code, gone from every scan built on this one.
        let first_semicolon = blanked[item..].find(';').map(|at| item + at);
        let first_brace = blanked[item..].find('{').map(|at| item + at);
        let open = match (first_semicolon, first_brace) {
            (Some(semicolon), Some(brace)) if semicolon < brace => {
                from = semicolon + 1;
                continue;
            }
            (Some(semicolon), None) => {
                from = semicolon + 1;
                continue;
            }
            (_, Some(brace)) => brace,
            (None, None) => {
                // An attribute on nothing: keep the rest and stop.
                out.push_str(&text[at..]);
                return out;
            }
        };
        let mut depth = 0i32;
        let mut end = None;
        for (offset, ch) in blanked[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(open + offset + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        match end {
            Some(end) => from = end,
            // Unbalanced even after blanking: something is wrong with the file,
            // and reporting clean about the rest of it would be the failure
            // this whole module exists to stop.
            None => {
                out.push_str(&text[at..]);
                return out;
            }
        }
    }
    out.push_str(&text[from..]);
    out
}

/// Where the item under an attribute begins: past `#[…]` after `#[…]`, each
/// with its brackets counted, and the space between them.
fn skip_attributes(blanked: &str, mut at: usize) -> usize {
    let bytes = blanked.as_bytes();
    loop {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if !blanked[at..].starts_with("#[") {
            return at;
        }
        let mut depth = 0i32;
        let mut cursor = at + 1;
        while cursor < bytes.len() {
            match bytes[cursor] {
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            cursor += 1;
        }
        at = (cursor + 1).min(bytes.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_literal_is_read_for_what_the_program_sees() {
        let text = concat!(
            "// \"not a literal\"\n",
            "const FIELDS: &str = \"id, \\\n    name\";\n",
            "let q = format!(\"SELECT {FIELDS} FROM t WHERE x = {{a}}\");\n",
            "let raw = r#\"FROM \"quoted\" here\"#;\n",
            "let c = '\"';\n",
            "fn f<'a>(x: &'a str) {}\n",
        );
        let found = string_literals(text);
        let texts: Vec<&str> = found.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "id, name",
                "SELECT {FIELDS} FROM t WHERE x = {{a}}",
                "FROM \"quoted\" here"
            ],
            "{found:?}"
        );
        assert!(!found[0].template && found[1].template && !found[2].template);
        // Line 4: the constant above it spans two, by its continuation.
        assert_eq!(found[1].line, 4);
    }

    #[test]
    fn surrealql_is_read_as_tokens() {
        let tokens = surql_tokens(
            "SELECT `sku`, ⟨name⟩ FROM product -- FROM hidden\n\
             WHERE x = type::record('product', $id) AND $after.product.sku /* FROM gone */ \
             <-> y; UPDATE t SET n += 1dec",
        );
        assert!(tokens.contains(&Token::Ident("sku".into())));
        assert!(tokens.contains(&Token::Ident("name".into())));
        assert!(
            !tokens.contains(&Token::Ident("hidden".into())),
            "a comment was read"
        );
        assert!(
            !tokens.contains(&Token::Ident("gone".into())),
            "a block comment was read"
        );
        assert!(tokens.contains(&Token::Str("product".into())));
        assert!(tokens.contains(&Token::Param("after.product.sku".into())));
        assert!(tokens.contains(&Token::Punct("::".into())));
        assert!(tokens.contains(&Token::Punct("<->".into())));
        assert!(tokens.contains(&Token::Punct("+=".into())));
        assert_eq!(
            surql_tokens(&format!("FROM {HOLE}")),
            vec![Token::Ident("FROM".into()), Token::Hole]
        );
    }

    /// A test item with no body of its own hides nothing written after it.
    ///
    /// `#[cfg(test)] mod tests;` — a test module kept in its own file — has no
    /// brace. The search for the item's block went on to the next `{` in the
    /// file, which is the body of whatever production function comes next, and
    /// removed it. Every scan built on this — the tenant boundary among them —
    /// then reported clean about code it had never read. Found by the design
    /// review of contract rule 10, 2026-09-18.
    #[test]
    fn a_test_item_with_no_body_hides_nothing_after_it() {
        for text in [
            "#[cfg(test)]\nmod tests;\nfn after() { let seen = 1; }\n",
            "#[cfg(test)]\nuse std::fmt;\nfn after() { let seen = 1; }\n",
            "#[cfg(test)]\n#[allow(unused)]\nmod tests;\nfn after() { let seen = 1; }\n",
            "#[cfg(test)]\nconst N: usize = 1;\nfn after() { let seen = 1; }\n",
        ] {
            let kept = without_its_tests(text);
            assert!(
                kept.contains("fn after() { let seen = 1; }"),
                "the production code after a brace-less test item was dropped: {text:?} -> {kept:?}"
            );
            assert!(
                !kept.contains("mod tests;"),
                "the test item itself stayed: {kept:?}"
            );
        }
        // And a test module with a body still goes, whole, with what follows
        // kept.
        let text = "#[cfg(test)]\nmod tests { fn t() {} }\nfn after() {}\n";
        let kept = without_its_tests(text);
        assert!(
            !kept.contains("fn t()") && kept.contains("fn after()"),
            "{kept:?}"
        );
    }

    /// A file that is a test module from its first line goes whole (spec
    /// 087); one that only mentions the attribute later keeps its code.
    #[test]
    fn a_file_that_is_all_test_is_test_code_whole() {
        let whole = "//! Walks.\n#![cfg(test)]\nfn walk() { let typed = 1; }\n";
        assert_eq!(without_its_tests(whole), "");
        let later = "fn real() {}\n// #![cfg(test)] in prose\n";
        assert!(without_its_tests(later).contains("fn real()"));
    }

    #[test]
    fn prose_is_not_code_and_code_inside_a_string_is_not_code_either() {
        let text = concat!(
            "// let hidden = 1;\n",
            "/* a /* nested */ block with let buried = 2; */\n",
            "let real = \"let quoted = 3;\";\n",
            "let raw = r#\"let also_quoted = 4;\"#;\n",
            "let ch = '\"';\n",
            "let lifetime: &'static str = \"x\";\n",
            "let kept = 5;\n",
        );
        let code = code_only(text);
        assert_eq!(code.len(), text.len(), "offsets have to survive");
        for gone in ["hidden", "buried", "quoted", "also_quoted"] {
            assert!(!code.contains(gone), "{gone} is not code: {code}");
        }
        for stays in ["let real", "let raw", "let kept", "'static"] {
            assert!(code.contains(stays), "{stays} is code: {code}");
        }
    }

    /// A brace inside a string does not make the rest of the file invisible.
    ///
    /// This is the bug, not a hypothetical: counted on raw text, the `{` in a
    /// format string threw the depth off, the closing brace was never found and
    /// everything below was dropped. The scan then reported clean about a file
    /// it had read the first few hundred lines of.
    #[test]
    fn a_brace_inside_a_string_does_not_swallow_the_rest_of_the_file() {
        let text = concat!(
            "fn before() {}\n",
            "#[cfg(test)]\n",
            "mod tests {\n",
            "    fn inside() { let s = \"{\"; }\n",
            "}\n",
            "fn after() {}\n",
        );
        let kept = without_its_tests(text);
        assert!(kept.contains("fn before"), "{kept}");
        assert!(
            kept.contains("fn after"),
            "the rest of the file survives: {kept}"
        );
        assert!(
            !kept.contains("fn inside"),
            "the test module is gone: {kept}"
        );
    }

    #[test]
    fn a_file_with_no_tests_comes_back_whole() {
        let text = "fn one() {}\nfn two() {}\n";
        assert_eq!(without_its_tests(text), text);
    }
}
