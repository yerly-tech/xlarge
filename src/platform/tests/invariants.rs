//! `docs/invariants.md` read by a machine instead of by somebody remembering.
//!
//! The file holds 1,128 rules the previous system enforced. `docs/module-contract.md`
//! rule 12 asks that every row naming a module's tables be enforced or listed as
//! later work with the phase named — and until now that rule was kept by a person
//! ticking eleven partner rows by hand. This phase opens tables that about two
//! hundred rows name, and remembering does not survive that.
//!
//! What these checks refuse:
//!
//! - a list that cannot be parsed, or that disagrees with itself about its size
//! - a rule about a table the previous system never had
//! - a rule this edition owes that no module has claimed and nobody has parked
//! - a module that does not say what it does with the rules on its tables
//! - a rule claimed as held with no test that tries to break it
//! - a `// invariant <n>` marker that belongs to no test
//!
//! The one before the last is the point of the rest. A rule is not kept by being listed.
//!
//! `just module check` runs this with `--nocapture`, which also prints each
//! module's split.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root")
}

/// One numbered row of the list.
struct Rule {
    n: u32,
    domain: String,
    statement: String,
    tables: Vec<String>,
    edition: String,
    v1: String,
    checked: String,
}

/// Split a markdown row on unescaped pipes. Eleven rows escape a pipe inside a
/// column, and a naive split shifts every column after `Legacy` on them.
fn cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            if ch != '|' {
                cur.push('\\');
            }
            cur.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '|' {
            out.push(cur.trim().to_string());
            cur = String::new();
        } else {
            cur.push(ch);
        }
    }
    out.push(cur.trim().to_string());
    // A markdown row starts and ends with a pipe, so the first and last are empty.
    out.drain(..1);
    out.pop();
    out
}

fn rules() -> Vec<Rule> {
    let text = std::fs::read_to_string(root().join("docs/invariants.md")).expect("the rule list");
    let mut domain = String::new();
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("## ") {
            domain = name.trim().to_string();
            continue;
        }
        if !line.starts_with("| ") {
            continue;
        }
        let c = cells(line);
        let Some(first) = c.first() else { continue };
        let Ok(n) = first.parse::<u32>() else {
            continue;
        };
        assert_eq!(
            c.len(),
            11,
            "rule {n} has {} columns, not eleven:\n{line}",
            c.len()
        );
        out.push(Rule {
            n,
            domain: domain.clone(),
            statement: c[1].clone(),
            tables: c[3]
                .split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect(),
            edition: c[6].clone(),
            v1: c[7].clone(),
            checked: c[10].clone(),
        });
    }
    out
}

/// Every module folder plus the platform, which owns the approval rows and would
/// otherwise be a crate whose rules are owed by nobody.
fn manifests() -> Vec<(String, xlarge_platform::ModuleManifest)> {
    let mut out = Vec::new();
    // The platform owns the approval rows, and the fixture under `docs/` is the
    // contract's worked example: both owe the ledger an answer like any module,
    // and the fixture is the one a contributor copies.
    let mut paths = vec![
        root().join("src/platform/module.toml"),
        root().join("docs/examples/module-hello/module.toml"),
    ];
    let dir = root().join("src/modules");
    for entry in std::fs::read_dir(&dir).expect("src/modules") {
        let path = entry.expect("a module folder").path();
        // `_template` is a source for `just module new`, not a module: its
        // placeholders are not a declaration about anything.
        if path.is_dir() && !path.file_name().is_some_and(|n| n == "_template") {
            paths.push(path.join("module.toml"));
        }
    }
    for path in paths {
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("{} is missing: {err}", path.display()));
        let manifest = xlarge_platform::ModuleManifest::parse(&text)
            .unwrap_or_else(|err| panic!("{} does not parse: {err:?}", path.display()));
        out.push((manifest.key.clone(), manifest));
    }
    out
}

/// The tables that wait, with the phase that opens them.
fn parked() -> BTreeMap<String, (String, String)> {
    let text =
        std::fs::read_to_string(root().join("docs/invariants-parked.md")).expect("the parked list");
    let mut out = BTreeMap::new();
    for line in text.lines() {
        if !line.starts_with("| `") {
            continue;
        }
        let c = cells(line);
        if c.len() < 4 {
            continue;
        }
        let table = c[0].trim_matches('`').to_string();
        out.insert(table, (c[1].clone(), c[3].clone()));
    }
    out
}

#[test]
fn the_rule_list_is_shaped_the_way_the_checks_assume() {
    let rules = rules(); // the column count is asserted inside, per row
    assert!(rules.len() > 1000, "only {} rows parsed", rules.len());
    for rule in &rules {
        assert!(
            ["C", "E", "?"].contains(&rule.edition.as_str()),
            "rule {} has edition {:?}",
            rule.n,
            rule.edition
        );
        assert!(
            ["yes", "deferred", "drop"].contains(&rule.v1.as_str()),
            "rule {} has v1 {:?}",
            rule.n,
            rule.v1
        );
        assert!(!rule.tables.is_empty(), "rule {} names no table", rule.n);
        assert!(!rule.statement.is_empty(), "rule {} says nothing", rule.n);
    }
    let numbers: BTreeSet<u32> = rules.iter().map(|r| r.n).collect();
    assert_eq!(numbers.len(), rules.len(), "two rows share a number");
}

#[test]
fn the_rule_list_says_how_many_rules_it_holds() {
    let rules = rules();
    let total = rules.len();
    let text = std::fs::read_to_string(root().join("docs/invariants.md")).expect("the rule list");

    // The summary table at the top, per domain and in total.
    let mut summed = 0usize;
    for line in text.lines() {
        let c = cells(line);
        if c.len() == 6
            && let Ok(n) = c[1].parse::<usize>()
            && !c[0].starts_with("**")
        {
            let domain = c[0].clone();
            let counted = rules.iter().filter(|r| r.domain == domain).count();
            if counted > 0 {
                assert_eq!(
                    counted, n,
                    "the summary says {domain} has {n}, and it has {counted}"
                );
                summed += n;
            }
        }
    }
    assert_eq!(
        summed, total,
        "the summary's domains add up to {summed}, not {total}"
    );
    assert!(
        text.contains(&format!("| **total** | **{total}** |")),
        "the summary's total is not {total}"
    );

    // Nowhere else under docs/ may name a different total. The specs are exempt:
    // a spec may quote a number it is about to correct.
    let wrong = total.to_string();
    let pretty = format!("{},{:03}", total / 1000, total % 1000);
    for entry in walk(&root().join("docs")) {
        if entry.starts_with(root().join("docs/specs")) || entry.ends_with("invariants.md") {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(&entry) else {
            continue;
        };
        for other in ["1,124", "1124", "1,127", "1,129"] {
            if other != wrong && other != pretty && body.contains(other) {
                // 1,124 is still the honest count of what the previous system
                // enforced, so it may be named as long as it is not named as
                // this file's size.
                assert!(
                    body.contains("plus four") || body.contains("1,128"),
                    "{} names {other} without saying it is not this list's size",
                    entry.display()
                );
            }
        }
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else if path.extension().is_some_and(|e| e == "md") {
            out.push(path);
        }
    }
    out
}

#[test]
fn every_table_the_rule_list_names_is_one_the_old_system_had() {
    let text =
        std::fs::read_to_string(root().join("docs/legacy/legacy-tables.txt")).expect("the tables");
    let real: BTreeSet<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert!(real.len() > 200, "only {} tables listed", real.len());
    let mut missing: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for rule in rules() {
        for table in &rule.tables {
            if !real.contains(table.as_str()) {
                missing
                    .entry(Box::leak(table.clone().into_boxed_str()))
                    .or_default()
                    .push(rule.n);
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the list names tables the previous system never had: {missing:?}\n\
         Fifteen of these were found on 2026-09-16; three were repository method \
         names read as tables. Resolve each to the real table or correct the row."
    );
}

#[test]
fn every_rule_of_a_verified_domain_says_who_checked_it() {
    // The domains this phase opens were read back against the legacy tests; the
    // rest are still the light run and say so with an em dash. A verified domain
    // with an unchecked row is a row somebody skipped.
    const VERIFIED: [&str; 7] = [
        "uom",
        "products",
        "stock",
        "lots",
        "approvals",
        "equipment",
        "calibration",
    ];
    const WORDS: [&str; 5] = [
        "verified",
        "misread",
        "merged into",
        "not in that test",
        "new",
    ];
    let mut unchecked = Vec::new();
    for rule in rules() {
        let in_scope = VERIFIED.contains(&rule.domain.as_str())
            || (rule.domain == "hr"
                && rule
                    .tables
                    .iter()
                    .any(|t| ["employees", "positions", "departments"].contains(&t.as_str())));
        if in_scope && !WORDS.iter().any(|w| rule.checked.starts_with(w)) {
            unchecked.push(rule.n);
        }
    }
    assert!(
        unchecked.is_empty(),
        "these rows are in a verified domain and say nothing in Checked: {unchecked:?}"
    );
}

#[test]
fn the_rules_this_phase_invented_are_in_the_list_and_claimed() {
    // Four rules the previous system never had. They are written down rather
    // than assumed so that a later reader can tell what was inherited from what
    // this rewrite decided.
    let rules = rules();
    let new: Vec<&Rule> = rules.iter().filter(|r| r.checked == "new").collect();
    assert_eq!(
        new.len(),
        4,
        "expected four invented rules, found {}",
        new.len()
    );
    for rule in &new {
        assert!(
            rule.tables
                .iter()
                .any(|t| ["stock_moves", "lots"].contains(&t.as_str())),
            "rule {} is new but names neither stock_moves nor lots",
            rule.n
        );
        assert!(
            rule.checked == "new" && rule.statement.len() > 40,
            "rule {} is too short to be a rule",
            rule.n
        );
    }
    let text: String = new
        .iter()
        .map(|r| r.statement.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    for wanted in ["second person", "expiry", "scrap", "names the lot"] {
        assert!(
            text.contains(wanted),
            "the invented rules do not cover {wanted:?}"
        );
    }
}

/// The previous system's tables whose name is this module's: `uom` owns `uoms`,
/// `departments` owns `departments`. Only the plural and the singular, because
/// a guess any looser starts naming tables a module has nothing to do with, and
/// a guard that cries wolf is one nobody reads. A module whose table is named
/// something else entirely is covered by the rule-side check instead.
fn legacy_tables_named_after(key: &str) -> Vec<String> {
    let singular = key.strip_suffix('s').unwrap_or(key);
    let candidates = [key.to_string(), format!("{key}s"), singular.to_string()];
    let mut found: BTreeSet<String> = BTreeSet::new();
    for rule in rules() {
        for table in &rule.tables {
            if candidates.iter().any(|c| c == table) {
                found.insert(table.clone());
            }
        }
    }
    found.into_iter().collect()
}

/// The schema files of every module plus the platform, keyed by module.
///
/// A missing file is a failure and never an empty string: a schema this cannot
/// find declares no columns, and every check below would pass while looking at
/// nothing. The platform's own schema is two files and lives in a folder, which
/// is exactly the kind of thing a silent default hides.
fn schemas() -> Vec<(String, String)> {
    let read = |path: std::path::PathBuf| {
        std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("{} cannot be read: {err}", path.display()))
    };
    // Every table definition in this build, wherever it is written.
    //
    // It used to be the `schema.surql` files and nothing else, which left three
    // kinds of table invisible to anything reading this: what a module adds to
    // somebody else's table in `extends.surql`, and the platform's own
    // bookkeeping tables — `_seeded`, `_schema_version` — whose `DEFINE FIELD`
    // statements are string literals inside Rust. `_outbox.attempts` was
    // invisible for exactly one commit, until it moved into `tenant.surql` and
    // the check noticed it.
    //
    // A check that reads some of the schema reports clean about the rest.
    let platform = root().join("src/platform/schema");
    let fixture = root().join("docs/examples/module-hello");
    let mut out = vec![
        (
            "platform".to_string(),
            format!(
                "{}\n{}\n{}",
                read(platform.join("platform.surql")),
                read(platform.join("tenant.surql")),
                // The definitions Rust carries as text.
                definitions_written_in_rust(),
            ),
        ),
        (
            "hello".to_string(),
            format!(
                "{}\n{}",
                read(fixture.join("schema.surql")),
                read(fixture.join("extends.surql")),
            ),
        ),
    ];
    let dir = root().join("src/modules");
    for entry in std::fs::read_dir(&dir).expect("src/modules") {
        let path = entry.expect("a module folder").path();
        if !path.is_dir() || path.file_name().is_some_and(|n| n == "_template") {
            continue;
        }
        let key = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_string();
        out.push((
            key,
            format!(
                "{}\n{}",
                read(path.join("schema.surql")),
                read(path.join("extends.surql")),
            ),
        ));
    }
    out
}

/// The `DEFINE` statements the platform keeps as Rust string literals.
///
/// `_seeded`, `_schema_version` and anything else a module of the platform
/// brings into being in code rather than in a `.surql` file. They are tables
/// with columns like any other, and a rule about columns that did not read them
/// was a rule with a blind spot the size of the platform's own bookkeeping.
fn definitions_written_in_rust() -> String {
    let mut out = String::new();
    // `format!("DEFINE FIELD … ON {SEEDED_TABLE} …")` names the table through a
    // constant, so the constants are read first and put back. Without that the
    // check reports a column on a table called `{SEEDED_TABLE}`, which is a
    // complaint nobody can act on.
    let mut named: Vec<(String, String)> = Vec::new();
    let mut stack = vec![root().join("src/platform/src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the platform source") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source file");
            for line in text.lines() {
                let line = line.trim();
                let Some(rest) = line.strip_prefix("pub const ") else {
                    continue;
                };
                let Some((name, value)) = rest.split_once(": &str = ") else {
                    continue;
                };
                let value = value.trim().trim_end_matches(';').trim_matches('"');
                if !value.is_empty() && !value.contains(' ') {
                    named.push((format!("{{{name}}}"), value.to_string()));
                }
            }
        }
    }

    let mut stack = vec![root().join("src/platform/src")];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the platform source") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("a source file");
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with("//") {
                    continue;
                }
                let found = line
                    .find("DEFINE FIELD")
                    .or_else(|| line.find("DEFINE TABLE"));
                if let Some(at) = found {
                    let mut statement = line[at..].trim_end_matches(['"', ';', ',']).to_string();
                    for (placeholder, value) in &named {
                        statement = statement.replace(placeholder, value);
                    }
                    out.push_str(&statement);
                    out.push_str(";\n");
                }
            }
        }
    }
    out
}

/// Every number a module stores is one somebody decided to store.
///
/// `module.toml` has a `quantities` list described as "every number this module
/// stores". Until tonight nothing read it, so it drifted: the platform and
/// partners listed `version`, `uom` did not, and the first module written from
/// the contract alone declared none at all while storing an integer. A list
/// nobody checks is a list nobody keeps, and this one exists so that a new
/// numeric column cannot appear without somebody saying what kind of number it
/// is — the positive form of "nothing derivable is stored".
///
/// Bookkeeping counters are numbers too, and they are listed. The alternative
/// was a rule about which numbers are "business" numbers, which no machine can
/// read and every author would decide differently.
#[test]
fn every_number_a_module_stores_is_one_it_declared() {
    let declared: BTreeMap<String, BTreeSet<String>> = manifests()
        .into_iter()
        .map(|(key, m)| {
            (
                key,
                m.invariants
                    .quantities
                    .iter()
                    .cloned()
                    .collect::<BTreeSet<_>>(),
            )
        })
        .collect();

    let mut missing: Vec<String> = Vec::new();
    let mut floats: Vec<String> = Vec::new();
    let mut invented: Vec<String> = Vec::new();
    for (key, schema) in schemas() {
        let listed = declared.get(&key).cloned().unwrap_or_default();
        let mut found: BTreeSet<String> = BTreeSet::new();
        for field in schema.split("DEFINE FIELD").skip(1) {
            // `DEFINE FIELD OVERWRITE <name> ON <table> TYPE <type>`, read to
            // the end of the type word. Anything the parser cannot read is a
            // failure below, not a silent skip.
            let head: Vec<&str> = field.split_whitespace().collect();
            let Some(on) = head.iter().position(|w| *w == "ON") else {
                continue;
            };
            let Some(ty) = head.iter().position(|w| *w == "TYPE") else {
                continue;
            };
            let (Some(name), Some(table), Some(kind)) =
                (head.get(on - 1), head.get(on + 1), head.get(ty + 1))
            else {
                continue;
            };
            let kind = kind.trim_end_matches(';');
            let inner = kind
                .strip_prefix("option<")
                .map(|k| k.trim_end_matches('>'))
                .unwrap_or(kind);
            let column = format!("{table}.{name}");
            match inner {
                "int" | "decimal" | "number" => {
                    found.insert(column);
                }
                "float" => floats.push(format!("{key}: {column}")),
                _ => {}
            }
        }
        for column in found.difference(&listed) {
            missing.push(format!("{key}: {column}"));
        }
        for column in listed.difference(&found) {
            invented.push(format!("{key}: {column}"));
        }
    }

    assert!(
        floats.is_empty(),
        "a stored number is never a float — 0.1 is not 0.1 in one (docs/adr/0007, and \
         src/platform/tests/numbers.rs is the measurement):\n{floats:?}"
    );
    assert!(
        missing.is_empty(),
        "{} column(s) hold a number that no module.toml declares in `quantities`.\n\
         Add each one, or make the column something other than a number.\n{:?}",
        missing.len(),
        missing
    );
    assert!(
        invented.is_empty(),
        "{} declared quantity column(s) are not in any schema. A list that names \
         columns which do not exist stops being read.\n{:?}",
        invented.len(),
        invented
    );
}

/// A table is claimed by a module or parked waiting for one, never both.
///
/// Two places saying who owes the rules on a table is one place too many: drop
/// the table from the module and the parked row still reads as covering it, so
/// nothing is owed by anybody and no check notices. Found the night `uoms` was
/// both — held by `uom` since it opened, and still listed under "P2, module not
/// opened yet".
#[test]
fn no_table_is_both_held_by_a_module_and_parked() {
    let parked = parked();
    let mut both: Vec<String> = Vec::new();
    for (key, manifest) in manifests() {
        for table in &manifest.invariants.legacy_tables {
            if parked.contains_key(table) {
                both.push(format!("{table} (held by {key})"));
            }
        }
    }
    assert!(
        both.is_empty(),
        "{} table(s) are claimed by a module and still parked as waiting for one.\n\
         Remove the row from docs/invariants-parked.md: the module holds them now.\n{:?}",
        both.len(),
        both
    );
}

/// The rules the tests under one folder carry a `// invariant <n>` marker for.
fn markers_under(dir: &std::path::Path) -> BTreeSet<u32> {
    let mut found = BTreeSet::new();
    for path in walk_rs(dir) {
        let Ok(body) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in body.lines() {
            let Some(rest) = line.trim().strip_prefix("// invariant ") else {
                continue;
            };
            for piece in rest.split(|c: char| !c.is_ascii_digit()) {
                if let Ok(n) = piece.parse::<u32>() {
                    found.insert(n);
                }
            }
        }
    }
    found
}

/// The lines (from 1) whose `// invariant <n>` marker belongs to no test. A
/// marker belongs to a test when it stands in the comments and attributes right
/// above it, or inside its body. rustfmt closes a function at the indentation
/// it opened it with, and that line ends the body here.
fn markers_of_no_test(body: &str) -> Vec<usize> {
    let lines: Vec<&str> = body.lines().collect();
    let heads_an_item = |line: &str| {
        let line = line.trim_start();
        line.starts_with("//") || line.starts_with("#[")
    };
    let mut owned = vec![false; lines.len()];
    for (at, line) in lines.iter().enumerate() {
        let attribute = line.trim_start();
        if !["#[test]", "#[tokio::test]", "#[tokio::test("]
            .iter()
            .any(|test| attribute.starts_with(test))
        {
            continue;
        }
        let first = (0..at)
            .rev()
            .take_while(|&above| heads_an_item(lines[above]))
            .last()
            .unwrap_or(at);
        let head = (at..lines.len())
            .find(|&below| !lines[below].trim().is_empty() && !heads_an_item(lines[below]))
            .unwrap_or(at);
        let indent = &lines[head][..lines[head].len() - lines[head].trim_start().len()];
        let close = format!("{indent}}}");
        // `fn empty() {}` opens and closes on one line.
        let last = if lines[head].ends_with('}') {
            head
        } else {
            (head..lines.len())
                .find(|&below| lines[below] == close)
                .unwrap_or(head)
        };
        owned[first..=last].fill(true);
    }
    lines
        .iter()
        .zip(owned)
        .enumerate()
        .filter(|(_, (line, owned))| line.trim().starts_with("// invariant ") && !owned)
        .map(|(at, _)| at + 1)
        .collect()
}

#[test]
fn a_marker_belongs_to_the_test_it_stands_on_or_in() {
    // The sample is indented so that none of its braces ends this test early,
    // and `@` stands for the marker's words so that no number in it counts as
    // a rule the platform's tests hold.
    let body = "
    @ 1
    #[tokio::test(flavor = \"multi_thread\")]
    @ 2
    async fn marked_above() {
        if true {
            @ 3
        }
    }

    @ 4

    #[test]

    fn a_blank_line_above() {}
    @ 5

    @ 6
    fn a_helper() {
        @ 7
    }

    mod inner {
        /// What it tries.
        @ 8
        #[test]
        fn indented() {
            @ 9
        }
        @ 10
    }
"
    .replace('@', "// invariant");
    let refused: Vec<&str> = markers_of_no_test(&body)
        .into_iter()
        .filter_map(|line| body.lines().nth(line - 1))
        .map(str::trim)
        .collect();
    assert_eq!(
        refused,
        [
            "// invariant 4",
            "// invariant 5",
            "// invariant 6",
            "// invariant 7",
            "// invariant 10"
        ]
    );
}

#[test]
fn every_rule_marker_belongs_to_a_test() {
    let root = root();
    let mut read = 0;
    let mut stray: Vec<String> = Vec::new();
    for folder in [
        "src/modules",
        "src/platform",
        "src/apps/server",
        "docs/examples",
    ] {
        for path in walk_rs(&root.join(folder)) {
            let Ok(body) = std::fs::read_to_string(&path) else {
                continue;
            };
            read += 1;
            let shown = path.strip_prefix(&root).unwrap_or(&path).display();
            for line in markers_of_no_test(&body) {
                stray.push(format!("{shown}:{line}"));
            }
        }
    }
    assert!(read > 0, "no Rust file was read under {}", root.display());
    assert!(
        stray.is_empty(),
        "a `// invariant <n>` marker that belongs to no test:\n{}\n\n\
         Put it right above the test that tries to break the rule, or inside that test's body.",
        stray.join("\n")
    );
}

/// The phases that are over. A rule may not wait for one of them: it is held
/// now, or it says where it goes instead. Grows by one at the audit that closes
/// a phase — P3's found three rules still waiting for P3 (the phase-3 audit).
const CLOSED_PHASES: [&str; 4] = ["P0", "P1", "P2", "P3"];

/// The roadmap's text, or `None` in the public export, which leaves the roadmap
/// out with the specs (scripts/check-export-links.sh says why): a rule waiting for a module that
/// is not in the tree is then not held to the roadmap's names. A tree with the
/// specs folder and no roadmap still fails. The path is built from its stem so
/// that this exported file holds no pointer to the private page.
fn roadmap() -> Option<String> {
    let path = root().join("docs").join("roadmap").with_extension("md");
    if !path.exists() && !root().join("docs").join("specs").is_dir() {
        eprintln!("no roadmap in this tree (the public export): a later module is not held to it");
        return None;
    }
    Some(std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
}

#[test]
fn every_module_declares_what_it_does_with_its_rules() {
    let all = manifests();
    let roadmap = roadmap();
    for (key, manifest) in manifests() {
        let inv = &manifest.invariants;
        // An empty list is a real answer: a module the previous system never
        // had owes nothing, and there will be more of those as this one grows.
        // What it must not be is "nobody filled this in", so the emptiness is
        // measured rather than trusted — a legacy table named after this module
        // has to be accounted for. A module that forgets a table not named
        // after it is caught by `no_rule_this_edition_owes_is_owed_by_nobody`,
        // which works from the rules rather than from what any module thought
        // to mention.
        if inv.legacy_tables.is_empty() {
            let namesakes = legacy_tables_named_after(&key);
            assert!(
                namesakes.is_empty(),
                "{key} declares no legacy_tables, but the previous system had {namesakes:?}. \
                 Claim them, or say in [invariants.refuted] why they are not this module's."
            );
        }
        for table in &inv.legacy_tables {
            assert!(
                rules().iter().any(|r| r.tables.contains(table)),
                "{key} claims the table {table}, which no rule names"
            );
        }
        let held: BTreeSet<u32> = inv.held.iter().copied().collect();
        for n in inv.later.keys().chain(inv.refuted.keys()) {
            let n: u32 = n
                .parse()
                .unwrap_or_else(|_| panic!("{key}: {n} is not a rule number"));
            assert!(!held.contains(&n), "{key} both holds and defers rule {n}");
        }
        for (n, phase) in &inv.later {
            assert!(
                phase.starts_with('P') || phase.chars().all(|c| c.is_ascii_lowercase() || c == '-'),
                "{key}: rule {n} is later, but {phase:?} is neither a phase nor a module"
            );
            // A promise is kept by somebody: a phase still ahead, a module
            // that holds the rule today, or a module the roadmap names. A
            // rule waiting for a closed phase, or pointed at a module that
            // holds nothing, was owed by nobody (the phase-3 audit).
            let rule: u32 = n
                .parse()
                .unwrap_or_else(|_| panic!("{key}: {n} is not a rule number"));
            if phase.starts_with('P') {
                assert!(
                    !CLOSED_PHASES.contains(&phase.as_str()),
                    "{key}: rule {n} waits for {phase}, which is closed: hold it, or say where it goes now"
                );
            } else if let Some((owner_key, owner)) =
                all.iter().find(|(k, _)| *k == phase.replace('-', "_"))
            {
                // Held there, or — for a module with no table of its own, which
                // cannot list a rule about another's — tried by a test there.
                assert!(
                    owner.invariants.held.contains(&rule)
                        || markers_under(&root().join("src/modules").join(owner_key))
                            .contains(&rule),
                    "{key}: rule {n} is later, in {phase}, which neither holds it nor tests it"
                );
            } else if let Some(roadmap) = &roadmap {
                assert!(
                    roadmap.contains(phase.as_str()) || roadmap.contains(&phase.replace('-', "_")),
                    "{key}: rule {n} is later, in {phase}, a module the roadmap does not name"
                );
            }
        }
        for (n, reason) in &inv.refuted {
            assert!(
                reason.len() > 20 && !reason.starts_with('P'),
                "{key}: rule {n} is refuted with {reason:?} — a refusal is a reason, and a rule \
                 that is merely early belongs in later"
            );
        }
    }
}

#[test]
fn no_rule_this_edition_owes_is_owed_by_nobody() {
    let rules = rules();
    let manifests = manifests();
    let parked = parked();
    let claimed: BTreeSet<&str> = manifests
        .iter()
        .flat_map(|(_, m)| m.invariants.legacy_tables.iter().map(String::as_str))
        .collect();

    let mut orphans: Vec<(u32, Vec<String>)> = Vec::new();
    for rule in &rules {
        // This build is the community edition; an enterprise-only rule is not
        // owed here. A rule outside year one is not owed yet.
        if rule.edition == "E" || rule.v1 != "yes" {
            continue;
        }
        if rule.tables.iter().any(|t| claimed.contains(t.as_str())) {
            continue;
        }
        let unparked: Vec<String> = rule
            .tables
            .iter()
            .filter(|t| !parked.contains_key(*t))
            .cloned()
            .collect();
        if !unparked.is_empty() {
            orphans.push((rule.n, unparked));
        }
    }
    assert!(
        orphans.is_empty(),
        "{} rules this edition owes are claimed by no module and parked by nobody.\n\
         Either a module declares one of their tables in [invariants].legacy_tables, \
         or docs/invariants-parked.md gives every table a phase and a reason.\n{:?}",
        orphans.len(),
        &orphans[..orphans.len().min(20)]
    );
}

#[test]
fn every_rule_a_module_claims_to_hold_names_a_test() {
    // A rule is not kept by being listed. The marker is `// invariant <n>` on
    // the test that tries to break it. One marker may carry two numbers, because
    // the list has near-duplicates and a second empty test is worse than an
    // honest pair.
    //
    // **Per module, not one heap.** Every marker in the repository used to go
    // into one set and each module's claims were looked up in it, so a rule
    // naming two modules' tables was satisfied for both by one module's test:
    // `products` claimed rules 13 and 14 and `partners` carried the only
    // markers. A module that holds a rule has a test that tries to break it —
    // *in that module*, against that module's tables, which is the only place
    // the answer can be different.
    let markers_in = |dir: &std::path::Path| -> BTreeSet<u32> {
        let mut found = BTreeSet::new();
        for path in walk_rs(dir) {
            let Ok(body) = std::fs::read_to_string(&path) else {
                continue;
            };
            for line in body.lines() {
                let Some(rest) = line.trim().strip_prefix("// invariant ") else {
                    continue;
                };
                for piece in rest.split(|c: char| !c.is_ascii_digit()) {
                    if let Ok(n) = piece.parse::<u32>() {
                        found.insert(n);
                    }
                }
            }
        }
        found
    };

    let mut unmarked: Vec<String> = Vec::new();
    for (key, manifest) in manifests() {
        let dir = match key.as_str() {
            "platform" => root().join("src/platform/tests"),
            "hello" => root().join("docs/examples/module-hello"),
            other => root().join("src/modules").join(other),
        };
        let mut mine = markers_in(&dir);
        // The platform is tried through its own door as well: the server's
        // tests reach it the way every request does.
        if key == "platform" {
            mine.extend(markers_in(&root().join("src/apps/server/src")));
        }
        for n in &manifest.invariants.held {
            if !mine.contains(n) {
                unmarked.push(format!("{key} holds {n} and has no test marked for it"));
            }
        }
    }
    assert!(
        unmarked.is_empty(),
        "claimed as held with no test that tries to break them:\n{}\n\n\
         Mark the test with `// invariant <n>`, in that module's own tests. A rule naming two \
         modules' tables needs a test in each: one module's answer is not the other's.",
        unmarked.join("\n")
    );
}

fn walk_rs(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk_rs(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    out
}

#[test]
fn the_split_each_module_declares_is_printed() {
    // Not an assertion: the report `just module check` exists to show. It runs
    // with --nocapture, and a number moving in this output is the thing a
    // reviewer looks at.
    let rules = rules();
    // `just module check` with no key passes an empty string rather than
    // leaving the variable unset, and an empty filter matches no module at all:
    // the report printed nothing and said ok, which is the shape of a check that
    // has quietly stopped looking.
    let only = std::env::var("XLARGE_MODULE")
        .ok()
        .filter(|k| !k.is_empty());
    println!();
    for (key, manifest) in manifests() {
        if only.as_ref().is_some_and(|k| k != &key) {
            continue;
        }
        let inv = &manifest.invariants;
        let owed = rules
            .iter()
            .filter(|r| r.edition != "E" && r.v1 == "yes")
            .filter(|r| r.tables.iter().any(|t| inv.legacy_tables.contains(t)))
            .count();
        println!(
            "{key}: {} held, {} later, {} refuted — of {owed} this edition owes on {} table(s)",
            inv.held.len(),
            inv.later.len(),
            inv.refuted.len(),
            inv.legacy_tables.len(),
        );
        let accounted = inv.held.len() + inv.later.len() + inv.refuted.len();
        assert_eq!(
            accounted, owed,
            "{key} accounts for {accounted} rules and owes {owed}: every row naming its tables \
             is held, later or refuted — none may be left out"
        );
    }
}
