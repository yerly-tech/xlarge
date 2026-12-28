//! A lookup by `$parent.<field>` reads the whole table it looks in, index or
//! not, once for every row it is written for: SurrealDB 3.3.4 plans it as a
//! TableScan ("unsupported predicate"), and a list of 40 rows over 20,000
//! looked-up rows took 340 ms where the same lookup by a plain parameter took
//! under 2 ms (spec 138). So the field is copied into a parameter first:
//!
//! ```text
//! { LET $v = $this.id; (SELECT … FROM msg WHERE thread = $v) }
//! ```
//!
//! and the block has no `RETURN`: inside a `WHERE` a `RETURN` leaves the whole
//! statement, which then answers the block's value instead of its rows
//! (measured on 3.3.4). This file reads the source for both, rather than
//! asking anybody to remember them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every product file a query body can live in, Rust and SurrealQL: the
/// platform, the modules and the apps. Tests are left out, as
/// `tenant_boundary` leaves them, and so is `web`.
fn product_sources() -> Vec<PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the source tree is readable") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                // `enterprise` is the private checkout (spec 097), not this build.
                if !matches!(
                    name,
                    "target" | "node_modules" | "tests" | "web" | "enterprise"
                ) {
                    stack.push(path);
                }
            } else if name.ends_with(".rs") || name.ends_with(".surql") {
                out.push(path);
            }
        }
    }
    out
}

/// The text as the database reads it. A written `\n`, `\t` or `\r` is
/// whitespace, and a `format!` string's `{{` and `}}` are one brace each. Read
/// raw, `;\nRETURN` holds the word `nRETURN` and no `RETURN` at all: a scan of
/// query bodies reads past escapes (the company's source-scan rule,
/// 2026-10-15). One character stands for two, so a line keeps its number.
fn as_the_database_reads(text: &str) -> String {
    text.replace("\\n", " ")
        .replace("\\t", " ")
        .replace("\\r", " ")
        .replace("{{", "{")
        .replace("}}", "}")
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Where `word` stands on its own in `text`, in any case: `$parent` and not
/// `$parentage`, `RETURN` and not `RETURNING`.
fn words(text: &str, word: &str) -> Vec<usize> {
    let lower = text.to_ascii_lowercase();
    let word = word.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find(&word) {
        let start = from + at;
        let end = start + word.len();
        let alone_before = start == 0 || !is_word(bytes[start - 1]) || word.starts_with('$');
        let alone_after = end >= bytes.len() || !is_word(bytes[end]);
        if alone_before && alone_after {
            found.push(start);
        }
        from = end;
    }
    found
}

/// The number of the line `at` stands on, from 1.
fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

/// Whether `at` is in a comment: on a line that starts as Rust's or
/// SurrealQL's do.
fn in_a_comment(text: &str, at: usize) -> bool {
    let start = text[..at].rfind('\n').map_or(0, |newline| newline + 1);
    let line = text[start..].trim_start();
    line.starts_with("//") || line.starts_with("--")
}

/// Where the brace or parenthesis opened at `open` closes.
fn closes_at(text: &str, open: usize) -> usize {
    let left = text.as_bytes()[open];
    let right = if left == b'(' { b')' } else { b'}' };
    let mut depth = 0usize;
    for (at, byte) in text.bytes().enumerate().skip(open) {
        match byte {
            c if c == left => depth += 1,
            c if c == right => {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    text.len()
}

/// What one file holds.
#[derive(Debug, Default, PartialEq)]
struct Found {
    /// The lines that read a field of the row through `$parent.`.
    parents: Vec<usize>,
    /// The lines of a `RETURN` inside a `{ LET $… = $this.…; … }` block.
    returns: Vec<usize>,
    /// How many such blocks there are.
    blocks: usize,
}

fn scan(raw: &str) -> Found {
    let text = as_the_database_reads(raw);
    let mut found = Found::default();
    // A field of the row: `$parent.id`. A bare `$parent` is a parameter the
    // caller bound under that name, and plain.
    for at in words(&text, "$parent") {
        if text[at + "$parent".len()..].starts_with('.') && !in_a_comment(&text, at) {
            found.parents.push(line_of(&text, at));
        }
    }
    found.parents.dedup();
    for at in words(&text, "LET") {
        if in_a_comment(&text, at) {
            continue;
        }
        let before = text[..at].trim_end();
        let after = text[at + 3..].trim_start();
        let Some(name) = after.strip_prefix('$') else {
            continue;
        };
        let name_ends = name.find(|c: char| !c.is_ascii_alphanumeric() && c != '_');
        let rest = name_ends.map_or("", |end| name[end..].trim_start());
        let copies_this = rest
            .strip_prefix('=')
            .is_some_and(|value| value.trim_start().starts_with("$this."));
        if !before.ends_with('{') || !copies_this {
            continue;
        }
        // A field's own definition (`DEFINE FIELD … COMPUTED { … }`), where a
        // `RETURN` ends the definition and nothing else: not a lookup inside
        // a query, and not one of spec 138's blocks.
        let keyword = before[..before.len() - 1]
            .trim_end()
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        if matches!(
            keyword.as_str(),
            "COMPUTED" | "VALUE" | "DEFAULT" | "ASSERT"
        ) {
            continue;
        }
        found.blocks += 1;
        let open = before.len() - 1;
        let block = &text[open..closes_at(&text, open)];
        for inside in words(block, "RETURN") {
            found.returns.push(line_of(&text, open + inside));
        }
    }
    found
}

/// The lookups by `$parent` still to be moved, by file, as lines that hold
/// one. Each task of spec 138 empties its part, and the last leaves it empty.
const STILL_TO_MOVE: &[(&str, usize)] = &[];

/// The lookups for each row the scan must see, moved or not: the blocks
/// spec 138 has made and the lines still listed above. A scan that reads
/// nothing sees none, and this is what tells it apart from a product that has
/// none. 54 at the start; a task that turns two lines into one block lowers it
/// by one, and the last leaves the number of blocks. 52: the approval inbox's
/// delegation and the roster's leave each ask for two of the row's fields in
/// one block.
const LOOKUPS_AT_LEAST: usize = 52;

#[test]
fn every_lookup_by_a_row_copies_its_field_first() {
    let src = std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .expect("the source tree");
    let mut parents: BTreeMap<String, usize> = BTreeMap::new();
    let mut returns: Vec<String> = Vec::new();
    let mut blocks = 0;
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let found = scan(&text);
        let path = std::fs::canonicalize(&path).expect("a source file");
        let name = path
            .strip_prefix(&src)
            .expect("under src")
            .display()
            .to_string();
        if !found.parents.is_empty() {
            parents.insert(name.clone(), found.parents.len());
        }
        returns.extend(found.returns.iter().map(|line| format!("{name}:{line}")));
        blocks += found.blocks;
    }
    let listed: BTreeMap<String, usize> = STILL_TO_MOVE
        .iter()
        .map(|(name, lines)| ((*name).to_string(), *lines))
        .collect();
    assert_eq!(
        parents,
        listed,
        "a lookup by $parent reads the whole table for every row. Copy the field \
         first: {{ LET $v = $this.<field>; (SELECT … WHERE x = $v) }} (spec 138). \
         What the source holds now, for STILL_TO_MOVE while spec 138 is under way:\n{}",
        parents
            .iter()
            .map(|(name, lines)| format!("    (\"{name}\", {lines}),"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(
        returns.is_empty(),
        "a RETURN inside a block leaves the whole statement when the block stands \
         in a WHERE: end the block on its value instead (spec 138): {returns:#?}"
    );
    let seen = blocks + parents.values().sum::<usize>();
    assert!(
        seen >= LOOKUPS_AT_LEAST,
        "{seen} lookups for each row seen ({blocks} blocks, the rest still listed) where \
         there are {LOOKUPS_AT_LEAST}: the scan is not reading the files it should"
    );
}

#[test]
fn the_scan_sees_every_shape_of_the_mistake() {
    let shapes: [(&str, &str, Found); 10] = [
        (
            "a field's own definition, which ends on a RETURN",
            "DEFINE FIELD OVERWRITE owed ON invoice COMPUTED {\n    LET $invoice = $this.id;\n    RETURN 1;\n};",
            Found::default(),
        ),
        (
            "a raw string",
            r##"let q = r#"SELECT (SELECT 1 FROM b WHERE a = $parent.id) FROM c"#;"##,
            Found {
                parents: vec![1],
                ..Found::default()
            },
        ),
        (
            "a format! string",
            r#"let q = format!("SELECT (SELECT 1 FROM {T} WHERE a = $parent.id) FROM c");"#,
            Found {
                parents: vec![1],
                ..Found::default()
            },
        ),
        (
            "a SurrealQL file, on its second line",
            "FOR $m IN (SELECT * FROM a\n  WHERE count(SELECT VALUE id FROM b WHERE m = $parent.id) = 0) {};",
            Found {
                parents: vec![2],
                ..Found::default()
            },
        ),
        (
            "a RETURN in a block",
            r#""SELECT { LET $v = $this.id; RETURN (SELECT 1 FROM b WHERE a = $v) } FROM c""#,
            Found {
                returns: vec![1],
                blocks: 1,
                ..Found::default()
            },
        ),
        (
            "a RETURN after a written newline, in a format! string",
            r#"format!("SELECT {{ LET $v = $this.id;\nRETURN (SELECT 1 FROM b WHERE a = $v) }} FROM c")"#,
            Found {
                returns: vec![1],
                blocks: 1,
                ..Found::default()
            },
        ),
        (
            "the block as it should be",
            r#""SELECT { LET $v = $this.id; (SELECT 1 FROM b WHERE a = $v) } FROM c""#,
            Found {
                blocks: 1,
                ..Found::default()
            },
        ),
        (
            "prose",
            "// a lookup by $parent.id scans the table\n-- and so would $parent.x here",
            Found::default(),
        ),
        (
            "a parameter the caller bound as parent",
            r#""UPDATE a SET parent = IF $parent = NONE THEN NONE ELSE type::record('a', $parent) END""#,
            Found::default(),
        ),
        (
            "another name, and a LET that copies nothing from the row",
            r#""SELECT $parentage FROM c; { LET $v = 1; RETURN $v }""#,
            Found::default(),
        ),
    ];
    for (what, text, expected) in shapes {
        assert_eq!(scan(text), expected, "{what}");
    }
}

// In a 4.1.5 event even an indexed WHERE on a table write scans every row.
// A SELECT of the keys can use the index if its parameter stands alone.
fn dotted_lookup(query: &str) -> bool {
    let Some(at) = words(query, "WHERE").first().copied() else {
        return false;
    };
    query[at..].split('$').skip(1).any(|tail| {
        tail.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || c == '_')
            .trim_start()
            .starts_with('.')
    })
}

fn scans_on_write(statement: &str) -> bool {
    ["DELETE", "UPDATE"].iter().any(|verb| {
        words(statement, verb).into_iter().any(|start| {
            // A module spells out the target table inside a FOR over the
            // selected ids, so the module ownership check can verify it.
            let before = &statement[..start];
            if let Some(at) = words(before, "FOR").last()
                && let Some((_, lookup)) = before[*at..].split_once('(')
                && dotted_lookup(lookup)
            {
                return true;
            }
            let target = statement[start + verb.len()..].trim_start();
            if target.starts_with('(') {
                // Only check the lookup. SET may use the event row freely.
                return dotted_lookup(&target[..closes_at(target, 0)]);
            }
            !target.starts_with('$')
                && !target.starts_with("TYPE::RECORD(")
                && !words(target, "WHERE").is_empty()
        })
    })
}

#[test]
fn event_writes_look_up_keys_first() {
    use xlarge_platform::surql::{code_only, statements};

    assert!(scans_on_write("DELETE t WHERE k = $P"));
    assert!(scans_on_write("UPDATE t SET v = 1 WHERE k = $P"));
    assert!(scans_on_write(
        "DELETE (SELECT VALUE id FROM t WHERE k = $M.id)"
    ));
    assert!(scans_on_write(
        "UPDATE(SELECT VALUE id FROM t WHERE k=$before.id) SET v=1"
    ));
    assert!(scans_on_write(
        "FOR $id IN (SELECT VALUE id FROM t WHERE k = $before.id) { DELETE $id"
    ));
    assert!(!scans_on_write(
        "DELETE (SELECT VALUE id FROM t WHERE k = $P)"
    ));

    assert!(!scans_on_write(
        "UPDATE (SELECT VALUE id FROM t WHERE k = $P) SET v = $after.v"
    ));

    for file in product_sources()
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "surql"))
    {
        for sql in statements(&std::fs::read_to_string(&file).expect("schema")) {
            let code = code_only(&sql).to_ascii_uppercase();
            if code.split_whitespace().take(2).eq(["DEFINE", "EVENT"]) {
                for part in code.split(';') {
                    assert!(
                        !scans_on_write(part),
                        "{}: look up ids by a plain parameter before writing: {part}",
                        file.display()
                    );
                }
            }
        }
    }
}
