//! Contract rule 10: a module reads and writes its own tables, and reaches
//! another module's only through what that module publishes.
//!
//! Settled on 2026-09-18 after a design review with three skeptics, who
//! refuted the first proposal and then found what a check of this rule has to
//! read to be believed. The short version of what they found:
//!
//! - **Every query in this product is a string literal**, and every scan the
//!   repository had blanked string literals first — so a check built on any of
//!   them read nothing and passed. This one decodes the literals
//!   (`scan::string_literals`), fills `format!` templates from the crate's own
//!   constants, and tokenizes the SurrealQL (`scan::surql_tokens`).
//! - **A list of forbidden table names is a list of ways round it.** A target
//!   written as a variable, a subquery, `type::table(…)` or a template hole
//!   names no table. So the rule is an allow-list: after a statement keyword,
//!   the target must be something the module owns, spelled one of a few ways
//!   this file can read. Everything else is a finding.
//! - **A name defined twice is a guard switched off.** `DEFINE … OVERWRITE`
//!   replaces an existing definition without a word — measured for functions
//!   by `idiom_18`, and for events by the restore test in the server — so one
//!   line in another module's `extends.surql` could disable the never-negative
//!   guard. Every name is defined in exactly one file.
//!
//! What this deliberately does not read, and why that is acceptable:
//! test code (`tests/` and `#[cfg(test)]`), because test setup has to cross
//! modules; the platform's own Rust, which owns its tables and reads a module's
//! only through a `Source` the module hands it; and runtime text — alert rules
//! and takeout replay — which is not module code and is gated where it runs.
//! A dynamically built table name needs a template hole, `type::table`,
//! `concat!`, a cast to a record or a non-literal `type::record` argument. A
//! hole standing alone after a statement keyword, or glued to the letters of
//! a name, is refused, and so is each of the others. What this cannot see is
//! a query assembled at run time from pieces that are each harmless — which is
//! why the connection is reachable only as `conn().query(` on text this file
//! reads, and why a module has no other way to the driver.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use xlarge_platform::manifest::{Edition, ModuleManifest};
use xlarge_platform::scan::{self, Token};

/// Floors: what the scans read on the first green run, 2026-09-18, less a
/// fifth. A scan that finds nothing to read passes by reading nothing — every
/// test here states how much it read before it states that nothing was wrong.
///
/// Measured: 295 DEFINE statements, 44 module source files, 3 dependencies
/// (stock on products, products on uom, the example on partners).
const DEFINITIONS_FLOOR: usize = 236;
const FILES_FLOOR: usize = 35;
const DEPENDENCIES_FLOOR: usize = 3;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root")
}

fn read(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    // The template every new module is copied from is read too: it is where
    // the pattern is taught, and a rule it broke would be broken by every
    // module scaffolded after it. Its key is a placeholder, read as a name.
    if path.components().any(|c| c.as_os_str() == "_template") {
        text.replace("__KEY__", "scaffold")
    } else {
        text
    }
}

// ─────────────────────────────── the world ───────────────────────────────

/// Everything the rules need to know about the build, derived from the files.
#[derive(Default)]
struct World {
    /// Table to the module that defines it, or "platform".
    owner: BTreeMap<String, String>,
    /// `(table, field)` to the table the field links to.
    links: BTreeMap<(String, String), String>,
    /// Table to the fields its owner lets others read.
    published: BTreeMap<String, BTreeSet<String>>,
    /// `(module, foreign table)` to the fields the module adds to it.
    extensions: BTreeMap<(String, String), BTreeSet<String>>,
    /// The database functions the platform defines.
    functions: BTreeSet<String>,
    /// Every module key in the build.
    keys: BTreeSet<String>,
    /// Every action a module declares. A literal that is exactly one of these
    /// names an action — the one a hook runs around — and reads nothing:
    /// `"equipment.book"` is not the field `book` of the table `equipment`.
    actions: BTreeSet<String>,
    /// `[publishes]` entries a manifest made about a table it does not own,
    /// or wrote without a table.
    not_theirs_to_publish: Vec<String>,
}

/// One module folder, as the rules read it.
struct Module {
    key: String,
    dir: PathBuf,
    manifest: ModuleManifest,
    /// Tables this module's own schema defines.
    own: BTreeSet<String>,
    /// Sequences this module's own schema defines.
    sequences: BTreeSet<String>,
}

impl Module {
    fn owns(&self, table: &str) -> bool {
        self.own.contains(table)
    }
}

/// One piece of SurrealQL, and where it came from.
struct Fragment {
    file: String,
    line: usize,
    kind: Kind,
    tokens: Vec<Token>,
    /// The table a `DEFINE EVENT … ON <t>` statement is about, for `$after`.
    event_on: Option<String>,
    /// The table a `DEFINE FIELD … ON <t>` or `DEFINE EVENT … ON <t>` is
    /// about, for `$this`.
    this_table: Option<String>,
    /// The table a `DEFINE FIELD … TYPE record<T>` links to, for `$value`.
    value_link: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Schema,
    Extends,
    Rust,
    Effect,
}

fn module_folders() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = std::fs::read_dir(root().join("src/modules"))
        .expect("src/modules")
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.join("module.toml").exists())
        .collect();
    folders.push(root().join("docs/examples/module-hello"));
    folders.sort();
    folders
}

fn modules() -> Vec<Module> {
    module_folders()
        .into_iter()
        .map(|dir| {
            let manifest = ModuleManifest::parse(&read(&dir.join("module.toml")))
                .unwrap_or_else(|err| panic!("{}: {err:?}", dir.display()));
            let tokens = scan::surql_tokens(&read(&dir.join("schema.surql")));
            Module {
                key: manifest.key.clone(),
                own: defined(&tokens, "TABLE"),
                sequences: defined(&tokens, "SEQUENCE"),
                dir,
                manifest,
            }
        })
        .collect()
}

fn is(token: Option<&Token>, word: &str) -> bool {
    matches!(token, Some(Token::Ident(found)) if found.eq_ignore_ascii_case(word))
}

fn punct(token: Option<&Token>, mark: &str) -> bool {
    matches!(token, Some(Token::Punct(found)) if found == mark)
}

fn ident(token: Option<&Token>) -> Option<&str> {
    match token {
        Some(Token::Ident(name)) => Some(name.as_str()),
        _ => None,
    }
}

/// After `DEFINE <what> [OVERWRITE | IF NOT EXISTS]`, the name.
fn defined_name(tokens: &[Token], at: usize) -> Option<(String, usize)> {
    let mut cursor = at + 2;
    while is(tokens.get(cursor), "OVERWRITE")
        || is(tokens.get(cursor), "IF")
        || is(tokens.get(cursor), "NOT")
        || is(tokens.get(cursor), "EXISTS")
    {
        cursor += 1;
    }
    // A function's name is `fn::a::b`.
    if is(tokens.get(cursor), "fn") {
        let mut name = String::from("fn");
        cursor += 1;
        while punct(tokens.get(cursor), "::") {
            name.push_str("::");
            name.push_str(ident(tokens.get(cursor + 1)).unwrap_or(""));
            cursor += 2;
        }
        return Some((name, cursor));
    }
    let mut name = ident(tokens.get(cursor))?.to_string();
    cursor += 1;
    // A nested field is named by its whole path, `parts.*.qty`: read as
    // `parts` on no table, two modules' `parts.*` on tables of their own were
    // one definition twice (spec 117).
    while punct(tokens.get(cursor), ".") {
        match tokens.get(cursor + 1) {
            Some(Token::Ident(word)) => name.push_str(&format!(".{word}")),
            Some(Token::Punct(p)) if p == "*" => name.push_str(".*"),
            _ => break,
        }
        cursor += 2;
    }
    Some((name, cursor))
}

fn defined(tokens: &[Token], what: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (at, token) in tokens.iter().enumerate() {
        if matches!(token, Token::Ident(w) if w.eq_ignore_ascii_case("DEFINE"))
            && is(tokens.get(at + 1), what)
            && let Some((name, _)) = defined_name(tokens, at)
        {
            out.insert(name);
        }
    }
    out
}

/// `ON [TABLE] <t>` after a DEFINE's name.
fn defined_on(tokens: &[Token], from: usize) -> Option<String> {
    let on = (from..tokens.len().min(from + 4)).find(|&at| is(tokens.get(at), "ON"))?;
    let at = if is(tokens.get(on + 1), "TABLE") {
        on + 2
    } else {
        on + 1
    };
    ident(tokens.get(at)).map(str::to_string)
}

/// The statements of a `.surql` file, split at top-level semicolons.
fn statements(tokens: Vec<Token>) -> Vec<Vec<Token>> {
    let mut out = vec![Vec::new()];
    let mut depth = 0i32;
    for token in tokens {
        match &token {
            Token::Punct(p) if p == "{" || p == "(" || p == "[" => depth += 1,
            Token::Punct(p) if p == "}" || p == ")" || p == "]" => depth -= 1,
            _ => {}
        }
        let end = depth == 0 && matches!(&token, Token::Punct(p) if p == ";");
        out.last_mut().expect("a statement").push(token);
        if end {
            out.push(Vec::new());
        }
    }
    out.retain(|s| !s.is_empty());
    out
}

fn world(modules: &[Module]) -> World {
    let mut world = World::default();
    let platform = root().join("src/platform/schema");
    let mut platform_text = String::new();
    for entry in std::fs::read_dir(&platform).expect("platform schema") {
        platform_text.push_str(&read(&entry.expect("a file").path()));
        platform_text.push('\n');
    }
    let platform_tokens = scan::surql_tokens(&platform_text);
    for table in defined(&platform_tokens, "TABLE") {
        world.owner.insert(table, "platform".into());
    }
    // The platform's bookkeeping, defined in Rust rather than in a file.
    for table in [
        xlarge_platform::schema::VERSION_TABLE,
        xlarge_platform::seed::SEEDED_TABLE,
    ] {
        world.owner.insert(table.into(), "platform".into());
    }
    world.functions = defined(&platform_tokens, "FUNCTION");
    for module in modules {
        world.keys.insert(module.key.clone());
        world
            .actions
            .extend(module.manifest.extends.actions.iter().cloned());
        for table in &module.own {
            world.owner.insert(table.clone(), module.key.clone());
        }
    }
    let platform_manifest =
        ModuleManifest::parse(&read(&root().join("src/platform/module.toml"))).expect("platform");
    let mut publishers: Vec<&ModuleManifest> = modules.iter().map(|m| &m.manifest).collect();
    publishers.push(&platform_manifest);
    for manifest in publishers {
        for entry in &manifest.publishes.fields {
            // Only the owner lists what may be read of its rows. Merged from
            // every manifest unchecked, one line in stock's own module.toml
            // made products' barcode readable to stock.
            match entry.split_once('.') {
                Some((table, field)) if world.owner.get(table) == Some(&manifest.key) => {
                    world
                        .published
                        .entry(table.into())
                        .or_default()
                        .insert(field.into());
                }
                _ => world.not_theirs_to_publish.push(format!(
                    "{}  R3  [publishes] {entry:?} is not a field of a table {} owns",
                    manifest.key, manifest.key
                )),
            }
        }
    }
    let mut files: Vec<(Option<&Module>, String)> = vec![(None, platform_text)];
    for module in modules {
        files.push((Some(module), read(&module.dir.join("schema.surql"))));
        files.push((Some(module), read(&module.dir.join("extends.surql"))));
    }
    for (module, text) in files {
        let tokens = scan::surql_tokens(&text);
        for (at, token) in tokens.iter().enumerate() {
            if !matches!(token, Token::Ident(w) if w.eq_ignore_ascii_case("DEFINE"))
                || !is(tokens.get(at + 1), "FIELD")
            {
                continue;
            }
            let Some((field, after)) = defined_name(&tokens, at) else {
                continue;
            };
            let Some(table) = defined_on(&tokens, after) else {
                continue;
            };
            if let Some(module) = module
                && !module.owns(&table)
            {
                world
                    .extensions
                    .entry((module.key.clone(), table.clone()))
                    .or_default()
                    .insert(field.clone());
            }
            // `record<T>` anywhere in the field's own statement — under
            // `option<…>`, `array<…>` or after a long `TYPE` — up to its `;`.
            let end = (after..tokens.len())
                .find(|&i| punct(tokens.get(i), ";"))
                .unwrap_or(tokens.len());
            for i in after..end {
                if is(tokens.get(i), "record")
                    && punct(tokens.get(i + 1), "<")
                    && let Some(target) = ident(tokens.get(i + 2))
                {
                    world
                        .links
                        .insert((table.clone(), field.clone()), target.into());
                    break;
                }
            }
        }
    }
    world
}

// ───────────────────────────── the fragments ─────────────────────────────

/// A Rust file with its test items taken out, and its string literals.
fn rust_sources(module: &Module) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let src = module.dir.join("src");
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path
                    .strip_prefix(root())
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                out.push((name, scan::without_its_tests(&read(&path))));
            }
        }
    }
    out.sort();
    out
}

/// `const NAME: &str = "…";` across a crate's sources.
fn constants(sources: &[(String, String)]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (_, text) in sources {
        let code = scan::code_only(text);
        for literal in scan::string_literals(text) {
            let before = code[..literal.at].trim_end();
            let Some(head) = before.strip_suffix('=') else {
                continue;
            };
            let line = head.rsplit('\n').next().unwrap_or("").trim_start();
            // `const`, `static`, and every visibility in front of them: a
            // `static` left out became a hole the scan could not read, and a
            // hole next to letters is a table name.
            let line = line
                .strip_prefix("pub(crate) ")
                .or_else(|| line.strip_prefix("pub(super) "))
                .or_else(|| line.strip_prefix("pub "))
                .unwrap_or(line);
            let line = if line.starts_with("pub(in ") {
                line.split_once(") ").map_or(line, |(_, rest)| rest)
            } else {
                line
            };
            if let Some(rest) = line
                .strip_prefix("const ")
                .or_else(|| line.strip_prefix("static "))
                .or_else(|| line.trim_start().strip_prefix("pub const "))
                .or_else(|| line.trim_start().strip_prefix("pub(crate) const "))
                && let Some((name, ty)) = rest.split_once(':')
                && ty.contains("str")
            {
                out.insert(name.trim().to_string(), literal.text.clone());
            }
        }
    }
    out
}

/// A `format!` template with the crate's constants filled in and every other
/// `{…}` made a hole.
fn fill(template: &str, constants: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let mut name = String::new();
                for next in chars.by_ref() {
                    if next == '}' {
                        break;
                    }
                    name.push(next);
                }
                match constants.get(name.trim()) {
                    Some(value) => out.push_str(value),
                    None => out.push_str(scan::HOLE),
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn fragments(world: &World, module: &Module) -> Vec<Fragment> {
    let mut out = Vec::new();
    for (file, kind) in [
        ("schema.surql", Kind::Schema),
        ("extends.surql", Kind::Extends),
    ] {
        let text = read(&module.dir.join(file));
        let name = module
            .dir
            .join(file)
            .strip_prefix(root())
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        for statement in statements(scan::surql_tokens(&text)) {
            let mut event_on = None;
            let mut this_table = None;
            let mut value_link = None;
            if is(statement.first(), "DEFINE")
                && let Some((defined, after)) = defined_name(&statement, 0)
            {
                let on = defined_on(&statement, after);
                if is(statement.get(1), "EVENT") {
                    event_on.clone_from(&on);
                }
                if is(statement.get(1), "FIELD") {
                    value_link = on
                        .as_ref()
                        .and_then(|t| world.links.get(&(t.clone(), defined.clone())).cloned());
                }
                this_table = on;
            }
            out.push(Fragment {
                file: name.clone(),
                line: 0,
                kind,
                tokens: statement,
                event_on,
                this_table,
                value_link,
            });
        }
    }
    let sources = rust_sources(module);
    let constants = constants(&sources);
    for (file, text) in &sources {
        let kind = if file.ends_with("src/approvals.rs") {
            Kind::Effect
        } else {
            Kind::Rust
        };
        // A string in an attribute is the compiler's — `skip_serializing_if =
        // "Option::is_none"` — and never a query, however it begins.
        let attributes: BTreeSet<usize> = text
            .lines()
            .enumerate()
            .filter(|(_, line)| line.trim_start().starts_with("#["))
            .map(|(at, _)| at + 1)
            .collect();
        for literal in scan::string_literals(text) {
            if !literal.template && world.actions.contains(literal.text.trim()) {
                continue;
            }
            if attributes.contains(&literal.line) {
                continue;
            }
            let body = if literal.template {
                fill(&literal.text, &constants)
            } else {
                literal.text.clone()
            };
            out.push(Fragment {
                file: file.clone(),
                line: literal.line,
                kind,
                tokens: scan::surql_tokens(&body),
                event_on: None,
                this_table: None,
                value_link: None,
            });
        }
    }
    out
}

// ─────────────────────────────── the rules ───────────────────────────────

/// Where a statement keyword counts as the head of a statement.
fn at_head(tokens: &[Token], at: usize) -> bool {
    if at == 0 {
        return true;
    }
    match tokens.get(at - 1) {
        Some(Token::Punct(p)) => matches!(p.as_str(), ";" | "(" | "{" | "}" | "="),
        Some(Token::Ident(w)) => ["THEN", "ELSE", "RETURN"]
            .iter()
            .any(|k| w.eq_ignore_ascii_case(k)),
        _ => false,
    }
}

/// A string literal with no whitespace and no `;` holds no statement: a bind
/// name, a JSON key, an action name, an error code. The target rule skips it.
fn could_hold_a_statement(tokens: &[Token]) -> bool {
    tokens.len() >= 2
}

/// `type::record('<t>', …)` or `type::thing('<t>', …)` at `at`: the table.
fn record_literal(tokens: &[Token], at: usize) -> Option<Result<String, ()>> {
    if !is(tokens.get(at), "type") || !punct(tokens.get(at + 1), "::") {
        return None;
    }
    if !(is(tokens.get(at + 2), "record") || is(tokens.get(at + 2), "thing"))
        || !punct(tokens.get(at + 3), "(")
    {
        return None;
    }
    Some(match tokens.get(at + 4) {
        Some(Token::Str(table)) => Ok(table.clone()),
        _ => Err(()),
    })
}

/// `type::table('<t>')` at `at` in a module's schema, its one argument a
/// literal: the table. A computed field names a table with a row rule this
/// way (SurrealDB 4 fails on the plain name), and a literal is as readable as
/// one. Code, and a name that is not a literal, have no such spelling.
fn table_literal(fragment: &Fragment, at: usize) -> Option<&str> {
    let tokens = &fragment.tokens;
    if !matches!(fragment.kind, Kind::Schema)
        || !is(tokens.get(at), "type")
        || !punct(tokens.get(at + 1), "::")
        || !is(tokens.get(at + 2), "table")
        || !punct(tokens.get(at + 3), "(")
        || !punct(tokens.get(at + 5), ")")
    {
        return None;
    }
    match tokens.get(at + 4) {
        Some(Token::Str(table)) => Some(table),
        _ => None,
    }
}

/// The names `LET $x = type::record('<t>', …)` binds in a fragment.
fn bound_records(tokens: &[Token]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for at in 0..tokens.len() {
        if is(tokens.get(at), "LET")
            && let Some(Token::Param(name)) = tokens.get(at + 1)
            && punct(tokens.get(at + 2), "=")
        {
            if let Some(Ok(table)) = record_literal(tokens, at + 3) {
                out.insert(name.clone(), table);
            } else if let Some(table) = ident(tokens.get(at + 3))
                && punct(tokens.get(at + 4), ":")
            {
                out.insert(name.clone(), table.to_string());
            }
        }
    }
    out
}

struct Finding(String);

impl Finding {
    fn at(fragment: &Fragment, rule: &str, what: String) -> Self {
        let place = if fragment.line > 0 {
            format!("{}:{}", fragment.file, fragment.line)
        } else {
            fragment.file.clone()
        };
        Self(format!("{place}  {rule}  {what}"))
    }
}

/// The index of the bracket that closes the one at `open`.
fn matching(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0i32;
    for (at, token) in tokens.iter().enumerate().skip(open) {
        match token {
            Token::Punct(p) if p == "(" || p == "[" || p == "{" => depth += 1,
            Token::Punct(p) if p == ")" || p == "]" || p == "}" => {
                depth -= 1;
                if depth == 0 {
                    return at;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// Where the record id that starts at `at` ends: a name, a number, a string,
/// or a bracketed key.
fn id_end(tokens: &[Token], at: usize) -> usize {
    match tokens.get(at) {
        Some(Token::Punct(p)) if p == "[" || p == "{" || p == "(" => matching(tokens, at) + 1,
        Some(Token::Ident(_) | Token::Number(_) | Token::Str(_)) => at + 1,
        _ => at,
    }
}

/// Where one statement target that starts at `at` ends.
fn target_end(tokens: &[Token], at: usize) -> usize {
    let table = is(tokens.get(at), "type")
        && punct(tokens.get(at + 1), "::")
        && is(tokens.get(at + 2), "table")
        && punct(tokens.get(at + 3), "(");
    if table || record_literal(tokens, at).is_some() {
        return matching(tokens, at + 3) + 1;
    }
    match tokens.get(at) {
        Some(Token::Ident(_)) if punct(tokens.get(at + 1), ":") => id_end(tokens, at + 2),
        Some(Token::Punct(p)) if p == "(" || p == "[" => matching(tokens, at) + 1,
        _ => at + 1,
    }
}

/// The fields read after a start: `.a`, `.*`, `.{a, b}`, with `[…]` skipped —
/// one entry per hop, each holding the fields read at that hop. A name
/// followed by `(` is a method, not a field, and ends the path.
fn continuation(tokens: &[Token], mut at: usize) -> Vec<Vec<String>> {
    let mut hops = Vec::new();
    for _ in 0..tokens.len() {
        if punct(tokens.get(at), "[") {
            at = matching(tokens, at) + 1;
            continue;
        }
        if !punct(tokens.get(at), ".") {
            break;
        }
        match tokens.get(at + 1) {
            Some(Token::Ident(field)) if !punct(tokens.get(at + 2), "(") => {
                hops.push(vec![field.clone()]);
                at += 2;
            }
            Some(Token::Punct(p)) if p == "*" => {
                hops.push(vec!["*".to_string()]);
                break;
            }
            Some(Token::Punct(p)) if p == "{" => {
                let close = matching(tokens, at + 1);
                let mut depth = 0i32;
                let mut fields = Vec::new();
                for token in &tokens[at + 2..close.min(tokens.len())] {
                    match token {
                        Token::Punct(q) if q == "(" || q == "[" || q == "{" => depth += 1,
                        Token::Punct(q) if q == ")" || q == "]" || q == "}" => depth -= 1,
                        Token::Ident(field) if depth == 0 => fields.push(field.clone()),
                        _ => {}
                    }
                }
                hops.push(fields);
                break;
            }
            _ => break,
        }
    }
    hops
}

/// R1, R2, R4, R6: what a fragment reaches. Returns the foreign tables it
/// reached through links and literals, for R8.
fn reaches(
    world: &World,
    module: &Module,
    fragment: &Fragment,
    found: &mut Vec<Finding>,
) -> BTreeSet<String> {
    let tokens = &fragment.tokens;
    let bound = bound_records(tokens);
    let mut touched = BTreeSet::new();
    let foreign = |table: &str| !module.owns(table) && !module.owns(&table.to_lowercase());
    let known = |name: &str| {
        world.owner.contains_key(name) || world.owner.contains_key(&name.to_lowercase())
    };

    for at in 0..tokens.len() {
        // ── R1: targets, every one of them ──
        let head_keyword = ["CREATE", "UPDATE", "UPSERT", "DELETE", "RELATE"]
            .iter()
            .any(|k| is(tokens.get(at), k))
            && at_head(tokens, at);
        let anywhere = is(tokens.get(at), "FROM") || is(tokens.get(at), "INTO");
        if (head_keyword || anywhere) && could_hold_a_statement(tokens) {
            let keyword = ident(tokens.get(at)).unwrap_or("").to_uppercase();
            let mut target = at + 1;
            if is(tokens.get(target), "ONLY") {
                target += 1;
            }
            if keyword == "RELATE" {
                found.push(Finding::at(fragment, "R1", "RELATE in module code".into()));
            } else if keyword == "DELETE" && is(tokens.get(target), "FROM") {
                // `DELETE FROM t`: the FROM is read on its own.
            } else {
                // `FROM a, b` and `DELETE a, b` name two targets, and a check
                // of the first alone let the second be anything.
                for _ in 0..tokens.len() {
                    judge_target(
                        world,
                        module,
                        fragment,
                        &keyword,
                        at,
                        target,
                        &bound,
                        &mut touched,
                        found,
                    );
                    let end = target_end(tokens, target);
                    if punct(tokens.get(end), ",") && end > target {
                        target = end + 1;
                    } else {
                        break;
                    }
                }
            }
        }

        // ── R2: what may appear anywhere ──
        if let Some(literal) = record_literal(tokens, at) {
            match literal {
                Ok(table) if foreign(&table) => {
                    touched.insert(table);
                }
                Ok(_) => {}
                Err(()) => found.push(Finding::at(
                    fragment,
                    "R2",
                    "type::record with a table that is not a literal".into(),
                )),
            }
        }
        if is(tokens.get(at), "type")
            && punct(tokens.get(at + 1), "::")
            && is(tokens.get(at + 2), "table")
            && !table_literal(fragment, at).is_some_and(|table| module.owns(table))
        {
            found.push(Finding::at(
                fragment,
                "R2",
                "type::table in module code".into(),
            ));
        }
        let in_a_type = at > 0
            && ["option", "array", "set", "either"]
                .iter()
                .any(|w| is(tokens.get(at - 1), w));
        if punct(tokens.get(at), "<") && is(tokens.get(at + 1), "record") && !in_a_type {
            // `<record<T>> $x` turns any value into an id of any table.
            found.push(Finding::at(
                fragment,
                "R2",
                "a cast to a record in module code".into(),
            ));
        }
        if let Some(Token::Ident(name)) = tokens.get(at)
            && name.contains('\u{1}')
            && could_hold_a_statement(tokens)
        {
            found.push(Finding::at(
                fragment,
                "R2",
                "a name built around a template hole, which this scan cannot read".into(),
            ));
        }
        if is(tokens.get(at), "fn") && punct(tokens.get(at + 1), "::") {
            let mut name = String::from("fn");
            let mut cursor = at + 1;
            while punct(tokens.get(cursor), "::") {
                name.push_str("::");
                name.push_str(ident(tokens.get(cursor + 1)).unwrap_or(""));
                cursor += 2;
            }
            let defining = at >= 1
                && (is(tokens.get(at - 1), "FUNCTION") || is(tokens.get(at - 1), "OVERWRITE"));
            if !defining && !world.functions.contains(&name) {
                found.push(Finding::at(
                    fragment,
                    "R2",
                    format!("{name}, which the platform does not define"),
                ));
            }
        }
        if is(tokens.get(at), "sequence")
            && punct(tokens.get(at + 1), "::")
            && is(tokens.get(at + 2), "nextval")
        {
            let named = match tokens.get(at + 4) {
                Some(Token::Str(name)) => Some(name.clone()),
                _ => None,
            };
            if !named.as_ref().is_some_and(|n| module.sequences.contains(n)) {
                found.push(Finding::at(
                    fragment,
                    "R2",
                    format!("sequence::nextval({named:?}), not a sequence this module defines"),
                ));
            }
        }

        // ── R4: what is read through a link, and from where it starts ──
        if is(tokens.get(at), "FETCH") && could_hold_a_statement(tokens) {
            found.push(Finding::at(fragment, "R4", "FETCH in module code".into()));
        }
        let after_a_dot = at > 0 && punct(tokens.get(at - 1), ".");
        // A field a table of this module links to: `product.sku`.
        if let Some(first) = ident(tokens.get(at))
            && !after_a_dot
            && (punct(tokens.get(at + 1), ".") || punct(tokens.get(at + 1), "["))
            && !punct(tokens.get(at + 1), ":")
        {
            let start = module.own.iter().find_map(|table| {
                world
                    .links
                    .get(&(table.clone(), first.to_string()))
                    .cloned()
            });
            if let Some(start) = start {
                let hops = continuation(tokens, at + 1);
                walk(world, module, fragment, &hops, &start, &mut touched, found);
            }
        }
        // An id written out: `app_user:admin.password_hash`.
        if let Some(table) = ident(tokens.get(at))
            && !after_a_dot
            && punct(tokens.get(at + 1), ":")
            && known(table)
        {
            let hops = continuation(tokens, id_end(tokens, at + 2));
            built_id(world, module, fragment, table, &hops, &mut touched, found);
        }
        // An id built in place: `type::record('app_user', $id).password_hash`,
        // with any brackets round it.
        if let Some(Ok(table)) = record_literal(tokens, at) {
            let mut end = matching(tokens, at + 3) + 1;
            while punct(tokens.get(end), ")") {
                end += 1;
            }
            let hops = continuation(tokens, end);
            built_id(world, module, fragment, &table, &hops, &mut touched, found);
        }
        // A string that is an id: `r'app_user:admin'.password_hash`.
        if let Some(Token::Str(text)) = tokens.get(at)
            && let Some((table, _)) = text.split_once(':')
            && known(table)
        {
            let hops = continuation(tokens, at + 1);
            built_id(world, module, fragment, table, &hops, &mut touched, found);
        }
        // A parameter: the event's row, the field's value, an id this
        // fragment built, or something the scan cannot pin to a table.
        if let Some(Token::Param(path)) = tokens.get(at) {
            let parts: Vec<&str> = path.split('.').collect();
            let base = parts[0];
            let mut hops: Vec<Vec<String>> =
                parts[1..].iter().map(|p| vec![(*p).to_string()]).collect();
            hops.extend(continuation(tokens, at + 1));
            if hops.is_empty() {
                continue;
            }
            let row = match base {
                "after" | "before" => fragment.event_on.clone(),
                "this" => fragment.this_table.clone(),
                "value" => fragment.value_link.clone(),
                _ => None,
            };
            if let Some(table) = row {
                walk(world, module, fragment, &hops, &table, &mut touched, found);
            } else if let Some(table) = bound.get(base) {
                built_id(world, module, fragment, table, &hops, &mut touched, found);
            } else if hops.len() > 1 || hops.iter().any(|h| h.len() != 1 || h[0] == "*") {
                // `$m.by.password_hash` where `$m` came from a subquery, or
                // `$parent…`: one field of an object is ordinary, a second hop
                // is following a link the scan cannot name, and that is a
                // read nobody can check.
                found.push(Finding::at(
                    fragment,
                    "R4",
                    format!("${path}…: a path through a value this scan cannot pin to a table"),
                ));
            }
        }
    }
    touched
}

/// One statement target, against the allow-list.
#[allow(clippy::too_many_arguments)]
fn judge_target(
    world: &World,
    module: &Module,
    fragment: &Fragment,
    keyword: &str,
    head: usize,
    target: usize,
    bound: &BTreeMap<String, String>,
    touched: &mut BTreeSet<String>,
    found: &mut Vec<Finding>,
) {
    let tokens = &fragment.tokens;
    let foreign = |table: &str| !module.owns(table) && !module.owns(&table.to_lowercase());
    if let Some(name) = ident(tokens.get(target))
        && !is(tokens.get(target), "type")
    {
        // A plain name is a finding when it is somebody else's table. A name
        // nobody's schema defines reaches nothing any module owns — and it is
        // what English looks like: an action's summary saying "back from the
        // archive" is not a query of `the`. Everything that is *not* a plain
        // name — a variable, a subquery, a hole, a built id — is refused
        // below, because those are the spellings that hide a table.
        if name.contains('\u{1}') {
            found.push(Finding::at(
                fragment,
                "R1",
                format!("{keyword} a table named around a template hole"),
            ));
        } else if foreign(name)
            && (world.owner.contains_key(name) || world.owner.contains_key(&name.to_lowercase()))
        {
            found.push(Finding::at(
                fragment,
                "R1",
                format!("{keyword} {name}, a table {} owns", owner_of(world, name)),
            ));
        }
    } else if let Some(literal) = record_literal(tokens, target) {
        match literal {
            Ok(table) if !foreign(&table) => {}
            Ok(table)
                if keyword == "UPDATE"
                    && the_one_foreign_write(world, module, tokens, head, &table) =>
            {
                touched.insert(table);
            }
            Ok(table) => found.push(Finding::at(
                fragment,
                "R1",
                format!(
                    "{keyword} type::record('{table}', …), a table {} owns",
                    owner_of(world, &table)
                ),
            )),
            Err(()) => found.push(Finding::at(
                fragment,
                "R2",
                format!("{keyword} type::record with a table that is not a literal"),
            )),
        }
    } else if table_literal(fragment, target).is_some_and(|table| module.owns(table)) {
        // The module's own table, by a literal.
    } else if let Some(Token::Param(name)) = tokens.get(target) {
        let base = name.split('.').next().unwrap_or("");
        let event_row = matches!(base, "after" | "before" | "this")
            && !name.contains('.')
            && fragment.event_on.as_deref().is_some_and(|t| !foreign(t));
        let own_bound = bound.get(name).is_some_and(|t| !foreign(t));
        if !event_row && !own_bound {
            found.push(Finding::at(
                fragment,
                "R1",
                format!(
                    "{keyword} ${name}, a target this scan cannot pin to a table the module owns"
                ),
            ));
        }
    } else {
        found.push(Finding::at(
            fragment,
            "R1",
            format!(
                "{keyword} followed by {:?}, which names no table the module owns",
                tokens.get(target)
            ),
        ));
    }
}

fn owner_of(world: &World, table: &str) -> String {
    world
        .owner
        .get(table)
        .or_else(|| world.owner.get(&table.to_lowercase()))
        .cloned()
        .unwrap_or_else(|| "nobody in this build".into())
}

/// A read off an id the module built itself: allowed on its own tables, and
/// never on another module's — "it may not follow an id it built itself".
fn built_id(
    world: &World,
    module: &Module,
    fragment: &Fragment,
    table: &str,
    hops: &[Vec<String>],
    touched: &mut BTreeSet<String>,
    found: &mut Vec<Finding>,
) {
    if hops.is_empty() {
        return;
    }
    if module.owns(table) {
        walk(world, module, fragment, hops, table, touched, found);
    } else {
        found.push(Finding::at(
            fragment,
            "R4",
            format!(
                "{table}.{}: a field read off an id built for another owner's table",
                hops[0].join(",")
            ),
        ));
        touched.insert(table.to_string());
    }
}

/// Follow a path from `table`: each field at each hop must be readable, and
/// a hop that is a link carries the walk to the table it links to.
fn walk(
    world: &World,
    module: &Module,
    fragment: &Fragment,
    hops: &[Vec<String>],
    table: &str,
    touched: &mut BTreeSet<String>,
    found: &mut Vec<Finding>,
) {
    let Some(fields) = hops.first() else {
        return;
    };
    let foreign = !module.owns(table);
    if foreign {
        touched.insert(table.to_string());
    }
    let owner = owner_of(world, table);
    // A table no folder here defines, read by a module that uses a module no
    // folder here holds: the vertical's, whose repository publishes it and
    // reads this rule against it (spec 207 step 2.5: a quote's test panel, a
    // course's method). A table nobody anywhere owns still fails below.
    let a_vertical_s = !world.owner.contains_key(table)
        && !world.owner.contains_key(&table.to_lowercase())
        && module
            .manifest
            .uses
            .iter()
            .any(|key| !world.keys.contains(key.as_str()));
    for field in fields {
        if field == "*" {
            if foreign {
                found.push(Finding::at(
                    fragment,
                    "R4",
                    format!("{table}.*, a whole foreign row"),
                ));
            }
            continue;
        }
        let own_extension = world
            .extensions
            .get(&(module.key.clone(), table.to_string()))
            .is_some_and(|mine| mine.contains(field));
        let readable = !foreign
            || field == "id"
            || own_extension
            || a_vertical_s
            || world
                .published
                .get(table)
                .is_some_and(|p| p.contains(field));
        if !readable {
            found.push(Finding::at(
                fragment,
                "R4",
                format!("{table}.{field}, which {owner} does not publish"),
            ));
        }
    }
    // Only a single field carries on: `{a, b}` reads, and ends the path.
    if let [field] = fields.as_slice()
        && let Some(next) = world.links.get(&(table.to_string(), field.clone()))
    {
        walk(world, module, fragment, &hops[1..], next, touched, found);
    }
}

/// R6: `UPDATE type::record('<T>', $param) SET <key>_… [, version += 1] …`,
/// the one write a module may make to a table it does not own.
fn the_one_foreign_write(
    world: &World,
    module: &Module,
    tokens: &[Token],
    update: usize,
    table: &str,
) -> bool {
    if !module.manifest.extends.schema.iter().any(|t| t == table) {
        return false;
    }
    let mine = world
        .extensions
        .get(&(module.key.clone(), table.to_string()))
        .cloned()
        .unwrap_or_default();
    // Past `type::record(…)`.
    let mut at = update + 1;
    let mut depth = 0i32;
    while at < tokens.len() {
        match &tokens[at] {
            Token::Punct(p) if p == "(" => depth += 1,
            Token::Punct(p) if p == ")" => {
                depth -= 1;
                if depth == 0 {
                    at += 1;
                    break;
                }
            }
            _ => {}
        }
        at += 1;
    }
    if !is(tokens.get(at), "SET") {
        return false;
    }
    let mut assignment_start = at + 1;
    let mut depth = 0i32;
    // One step per token, and the end of the tokens is the last step.
    for cursor in (at + 1)..=tokens.len() {
        let token = tokens.get(cursor);
        let ends = token.is_none()
            || depth == 0
                && (punct(token, ";")
                    || is(token, "WHERE")
                    || is(token, "RETURN")
                    || punct(token, ","));
        if ends {
            let lhs = ident(tokens.get(assignment_start));
            let allowed = match lhs {
                Some("version") => {
                    // Exactly one step, as the owner's own version rule asks:
                    // `version +=` with anything else after it moved the
                    // owner's number by whatever the module chose.
                    let one =
                        |at: usize| matches!(tokens.get(at), Some(Token::Number(n)) if n == "1");
                    let end = cursor;
                    (punct(tokens.get(assignment_start + 1), "+=")
                        && one(assignment_start + 2)
                        && end == assignment_start + 3)
                        || (punct(tokens.get(assignment_start + 1), "=")
                            && is(tokens.get(assignment_start + 2), "version")
                            && punct(tokens.get(assignment_start + 3), "+")
                            && one(assignment_start + 4)
                            && end == assignment_start + 5)
                }
                Some(field) => {
                    mine.contains(field) && field.starts_with(&format!("{}_", module.key))
                }
                None => false,
            };
            if !allowed {
                return false;
            }
            if !punct(token, ",") {
                break;
            }
            assignment_start = cursor + 1;
        }
        match token {
            Some(Token::Punct(p)) if p == "(" || p == "{" || p == "[" => depth += 1,
            Some(Token::Punct(p)) if p == ")" || p == "}" || p == "]" => depth -= 1,
            Some(Token::Ident(w))
                if ["CONTENT", "MERGE", "REPLACE", "PATCH", "UNSET"]
                    .iter()
                    .any(|k| w.eq_ignore_ascii_case(k)) =>
            {
                return false;
            }
            _ => {}
        }
    }
    true
}

/// R3: what a fragment defines.
fn defines(world: &World, module: &Module, fragment: &Fragment, found: &mut Vec<Finding>) {
    let tokens = &fragment.tokens;
    for at in 0..tokens.len() {
        let head = at_head(tokens, at);
        for word in ["REMOVE", "ALTER", "USE", "OPTION", "INFO", "LIVE", "KILL"] {
            if is(tokens.get(at), word) && head && could_hold_a_statement(tokens) {
                found.push(Finding::at(
                    fragment,
                    "R3",
                    format!("{word} in module code"),
                ));
            }
        }
        if !is(tokens.get(at), "DEFINE") || !head {
            continue;
        }
        let what = ident(tokens.get(at + 1)).unwrap_or("").to_uppercase();
        let Some((name, after)) = defined_name(tokens, at) else {
            continue;
        };
        let on = defined_on(tokens, after);
        let allowed_here: &[&str] = match fragment.kind {
            Kind::Schema => &["TABLE", "FIELD", "INDEX", "EVENT", "SEQUENCE"],
            Kind::Extends => &["FIELD", "INDEX", "EVENT"],
            Kind::Rust | Kind::Effect => &[],
        };
        if !allowed_here.contains(&what.as_str()) {
            found.push(Finding::at(
                fragment,
                "R3",
                format!("DEFINE {what} {name}, which a module may not define here"),
            ));
            continue;
        }
        match (fragment.kind, what.as_str()) {
            (Kind::Schema, "TABLE") => {}
            (Kind::Schema, "SEQUENCE") => {
                let ok = module
                    .own
                    .iter()
                    .any(|t| name.starts_with(&format!("{t}_")))
                    || name.starts_with(&format!("{}_", module.key));
                if !ok {
                    found.push(Finding::at(
                        fragment,
                        "R3",
                        format!("sequence {name} is named for nothing this module owns"),
                    ));
                }
            }
            (Kind::Schema, _) => {
                if let Some(table) = &on
                    && !module.owns(table)
                {
                    found.push(Finding::at(
                        fragment,
                        "R3",
                        format!(
                            "DEFINE {what} {name} ON {table}, which {} owns — an addition to another module's table belongs in extends.surql",
                            owner_of(world, table)
                        ),
                    ));
                }
            }
            (Kind::Extends, _) => {
                let listed = on
                    .as_ref()
                    .is_some_and(|t| module.manifest.extends.schema.iter().any(|s| s == t));
                if !listed {
                    found.push(Finding::at(
                        fragment,
                        "R3",
                        format!(
                            "DEFINE {what} {name} ON {on:?}, not a table [extends] schema lists"
                        ),
                    ));
                }
                if !name.starts_with(&format!("{}_", module.key)) {
                    found.push(Finding::at(
                        fragment,
                        "R3",
                        format!(
                            "DEFINE {what} {name}: an addition's name starts with `{}_`",
                            module.key
                        ),
                    ));
                }
            }
            _ => {}
        }
    }
}

/// R5: an effect body uses what the platform hands it and its own LETs.
fn effect_params(fragment: &Fragment, found: &mut Vec<Finding>) {
    const HANDED: [&str; 6] = ["input", "about", "asker", "request_id", "decider", "today"];
    let own: BTreeSet<String> = (0..fragment.tokens.len())
        .filter(|&at| is(fragment.tokens.get(at), "LET"))
        .filter_map(|at| match fragment.tokens.get(at + 1) {
            Some(Token::Param(name)) => Some(name.clone()),
            _ => None,
        })
        .collect();
    for token in &fragment.tokens {
        if let Token::Param(path) = token {
            let base = path.split('.').next().unwrap_or("");
            if !HANDED.contains(&base) && !own.contains(base) {
                found.push(Finding::at(
                    fragment,
                    "R5",
                    format!("${path}, which the platform does not hand an effect"),
                ));
            }
        }
    }
}

fn keyed_literals(text: &str, block: &str, keys: &[&str]) -> Vec<(String, String)> {
    // Literals following `<key>:` inside `<block> { … }`.
    let code = scan::code_only(text);
    let literals = scan::string_literals(text);
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(at) = code[from..].find(block) {
        let open = from + at + block.len();
        let mut depth = 0i32;
        let mut end = open;
        for (offset, ch) in code[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + offset;
                        break;
                    }
                }
                _ => {}
            }
        }
        for literal in literals.iter().filter(|l| l.at > open && l.at < end) {
            let before = code[..literal.at].trim_end();
            for key in keys {
                if before.ends_with(&format!("{key}:")) {
                    out.push((key.to_string(), literal.text.clone()));
                }
            }
        }
        from = end.max(open) + 1;
    }
    out
}

/// For every `<block> { … }`, each `<key>:` and the literal written straight
/// after it — or `None` when what follows is not a literal.
fn keyed_values(text: &str, block: &str, keys: &[&str]) -> Vec<(String, Option<String>)> {
    let code = scan::code_only(text);
    let literals = scan::string_literals(text);
    let mut out = Vec::new();
    let mut from = 0usize;
    while let Some(at) = code[from..].find(block) {
        let open = from + at + block.len();
        let mut depth = 1i32;
        let mut end = code.len();
        for (offset, ch) in code[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + offset;
                        break;
                    }
                }
                _ => {}
            }
        }
        for key in keys {
            let mut cursor = open;
            while let Some(found) = code[cursor..end].find(&format!("{key}:")) {
                let colon = cursor + found + key.len() + 1;
                let before = code[..cursor + found].chars().last();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    cursor = colon;
                    continue;
                }
                // Past the space after the colon, read on the text itself:
                // `code_only` blanks a literal to spaces, so skipping space on
                // it walked straight over the very literal being looked for.
                let bytes = text.as_bytes();
                let mut value_at = colon;
                while value_at < bytes.len() && bytes[value_at].is_ascii_whitespace() {
                    value_at += 1;
                }
                let literal = literals
                    .iter()
                    .find(|l| {
                        l.at == value_at || (l.at + 1 == value_at && text[l.at..].starts_with('r'))
                    })
                    .map(|l| l.text.clone());
                out.push((key.to_string(), literal));
                cursor = colon;
            }
        }
        from = end.max(open) + 1;
    }
    out
}

fn prefix(name: &str) -> &str {
    name.split('.').next().unwrap_or("")
}

// ─────────────────────────────── the tests ───────────────────────────────

fn all_findings<F>(rule: F) -> Vec<String>
where
    F: Fn(&World, &Module, &Fragment, &mut Vec<Finding>),
{
    let modules = modules();
    let world = world(&modules);
    let mut found = Vec::new();
    for module in &modules {
        for fragment in fragments(&world, module) {
            rule(&world, module, &fragment, &mut found);
        }
    }
    found.into_iter().map(|f| f.0).collect()
}

#[test]
fn a_module_reads_no_other_module_s_table_in_code() {
    let modules = modules();
    assert!(
        modules.len() >= 7,
        "only {} module folders read",
        modules.len()
    );
    let world = world(&modules);
    let mut found = Vec::new();
    let mut targets = 0usize;
    for module in &modules {
        for fragment in fragments(&world, module) {
            targets += fragment
                .tokens
                .iter()
                .filter(|t| is(Some(t), "FROM") || is(Some(t), "INTO"))
                .count();
            reaches(&world, module, &fragment, &mut found);
        }
    }
    // Floor: a scan that finds nothing to read passes by reading nothing. 28
    // on the first green run, 2026-09-18 — most lists read through the
    // platform's `page::read`, which builds its own FROM — so a count below 80%
    // of that means the scan stopped reading, not that the code stopped
    // querying.
    assert!(
        targets >= 22,
        "only {targets} FROM/INTO found; the scan read almost nothing"
    );
    let found: Vec<String> = found.into_iter().map(|f| f.0).collect();
    assert!(
        found.is_empty(),
        "{} finding(s):\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn a_module_defines_only_what_it_owns() {
    let mut found = all_findings(defines);

    // Every name is defined in exactly one file of the build.
    let modules = modules();
    let world = world(&modules);
    let mut seen: BTreeMap<(String, String, String), String> = BTreeMap::new();
    let mut files: Vec<(String, String)> = Vec::new();
    for entry in std::fs::read_dir(root().join("src/platform/schema")).expect("platform schema") {
        let path = entry.expect("a file").path();
        files.push((path.display().to_string(), read(&path)));
    }
    for module in &modules {
        for file in ["schema.surql", "extends.surql"] {
            let path = module.dir.join(file);
            files.push((path.display().to_string(), read(&path)));
        }
    }
    let mut definitions = 0usize;
    for (file, text) in &files {
        let tokens = scan::surql_tokens(text);
        for at in 0..tokens.len() {
            if !is(tokens.get(at), "DEFINE") {
                continue;
            }
            definitions += 1;
            let what = ident(tokens.get(at + 1)).unwrap_or("").to_uppercase();
            if !["TABLE", "FIELD", "INDEX", "EVENT", "FUNCTION", "SEQUENCE"]
                .contains(&what.as_str())
            {
                continue;
            }
            let Some((name, after)) = defined_name(&tokens, at) else {
                continue;
            };
            let on = defined_on(&tokens, after).unwrap_or_default();
            let key = (what.clone(), on.clone(), name.clone());
            if let Some(first) = seen.insert(key, file.clone())
                && &first != file
            {
                found.push(format!(
                    "{file}  R3  DEFINE {what} {name} ON {on} is also defined in {first}"
                ));
            }
        }
    }

    // Floor: a scan that read no definitions finds no duplicates.
    assert!(
        definitions >= DEFINITIONS_FLOOR,
        "only {definitions} DEFINE statements read"
    );

    // A key that is another key and more would make every `<key>_` prefix
    // ambiguous.
    for a in &world.keys {
        for b in &world.keys {
            if a != b && a.starts_with(&format!("{b}_")) {
                found.push(format!("module keys  R3  {a} begins with {b}_"));
            }
        }
    }

    // The platform's functions write nothing: an alert rule a manager writes
    // may call any of them.
    let platform = files
        .iter()
        .filter(|(f, _)| f.contains("src/platform/schema"))
        .map(|(_, t)| t.clone())
        .collect::<String>();
    for statement in statements(scan::surql_tokens(&platform)) {
        if is(statement.first(), "DEFINE") && is(statement.get(1), "FUNCTION") {
            for (at, token) in statement.iter().enumerate() {
                let writes = [
                    "CREATE", "UPDATE", "UPSERT", "DELETE", "INSERT", "RELATE", "DEFINE", "REMOVE",
                ]
                .iter()
                .any(|w| is(Some(token), w));
                if writes && at > 2 && at_head(&statement, at) {
                    found.push(format!(
                        "src/platform/schema  R3  a platform function writes: {token:?}"
                    ));
                }
            }
        }
    }

    found.extend(world.not_theirs_to_publish.iter().cloned());
    // A published field is a field the owner's own schema defines, or the
    // promise is empty.
    for (table, fields) in &world.published {
        let owner = owner_of(&world, table);
        let owners_files: Vec<&(String, String)> = files
            .iter()
            .filter(|(file, _)| {
                if owner == "platform" {
                    file.contains("src/platform/schema")
                } else if owner == "hello" {
                    file.contains("module-hello/schema.surql")
                } else {
                    file.contains(&format!("/{owner}/schema.surql"))
                }
            })
            .collect();
        for field in fields {
            let defined_here = owners_files.iter().any(|(_, text)| {
                let tokens = scan::surql_tokens(text);
                (0..tokens.len()).any(|at| {
                    is(tokens.get(at), "DEFINE")
                        && is(tokens.get(at + 1), "FIELD")
                        && defined_name(&tokens, at).is_some_and(|(name, after)| {
                            &name == field && defined_on(&tokens, after).as_deref() == Some(table)
                        })
                })
            });
            if !defined_here {
                found.push(format!(
                    "[publishes]  R3  {table}.{field} is published and not defined"
                ));
            }
        }
    }
    assert!(
        found.is_empty(),
        "{} finding(s):\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn an_approval_effect_uses_only_what_the_platform_hands_it() {
    let mut found = Vec::new();
    let mut effects = 0usize;
    let mut askings = 0usize;
    for module in modules() {
        for (file, text) in rust_sources(&module) {
            // Found by the block, in whichever file it is written: choosing by
            // file name let an effect kept anywhere but `approvals.rs` go
            // unread. And every part of it is a literal written inline — a
            // constant or an expression is text this scan cannot pin down.
            for (block, keys) in [
                ("EffectDef {", &["subject", "action", "body"][..]),
                ("Asking {", &["subject", "action"][..]),
            ] {
                for (key, value) in keyed_values(&text, block, keys) {
                    let Some(value) = value else {
                        found.push(format!(
                            "{file}  R5  {block} {key}: is not a literal written inline"
                        ));
                        continue;
                    };
                    if key == "body" {
                        effects += 1;
                        let fragment = Fragment {
                            file: file.clone(),
                            line: 0,
                            kind: Kind::Effect,
                            tokens: scan::surql_tokens(&value),
                            event_on: None,
                            this_table: None,
                            value_link: None,
                        };
                        let mut findings = Vec::new();
                        effect_params(&fragment, &mut findings);
                        found.extend(findings.into_iter().map(|f| f.0));
                    } else {
                        if block == "Asking {" && key == "subject" {
                            askings += 1;
                        }
                        if prefix(&value) != module.key {
                            found.push(format!(
                                "{file}  R5  {block} {key}: {value:?} is not {}'s own",
                                module.key
                            ));
                        }
                    }
                }
            }
        }
    }
    // Floors, measured 2026-09-18: stock has one effect and one request.
    assert!(
        effects >= 1,
        "no effect body was read; this would pass by reading nothing"
    );
    assert!(
        askings >= 1,
        "no request was read; this would pass by reading nothing"
    );
    assert!(
        found.is_empty(),
        "{} finding(s):\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn a_module_reaches_another_module_only_through_its_published_door() {
    let mut found = Vec::new();
    let mut files_read = 0usize;
    for module in modules() {
        let sources = rust_sources(&module);
        files_read += sources.len();
        let crate_of = |name: &str| format!("xlarge_module_{}", name.replace('-', "_"));
        for (file, text) in &sources {
            let code = scan::code_only(text);
            for forbidden in [
                ".platform(",
                ".use_db(",
                ".use_ns(",
                "RecordId",
                "concat!",
                "macro_rules!",
                "include!(",
                "#[path",
            ] {
                if code.contains(forbidden) {
                    found.push(format!("{file}  R7  {forbidden}"));
                }
            }
            // The connection is for queries, and a query is text this scan
            // reads. `.select(…)`, `.upsert(…)` and friends name a table in a
            // way nothing here sees. Matched on the word `conn` however it is
            // called — `conn ()`, `Handle::conn(h)`, a connection kept in a
            // variable — and on the driver's own type, so a connection cannot
            // arrive by a path that never spells `conn()`.
            for (at, _) in code.match_indices("conn") {
                let before = code[..at].chars().last();
                let after_word = code[at + 4..].chars().next();
                let is_word = !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    && !after_word.is_some_and(|c| c.is_alphanumeric() || c == '_');
                if !is_word {
                    continue;
                }
                let rest: String = code[at + 4..]
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .take(9)
                    .collect();
                if rest != "().query(" {
                    found.push(format!(
                        "{file}  R7  the connection used for something other than .query("
                    ));
                }
            }
            for (at, _) in code.match_indices("Surreal") {
                let after_word = code[at + 7..].chars().next();
                if !after_word.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    found.push(format!("{file}  R7  the driver's own type in module code"));
                }
            }

            // Another module's crate, only through its `published` door.
            let mut from = 0usize;
            while let Some(at) = code[from..].find("xlarge_module_") {
                let start = from + at;
                let name: String = code[start + "xlarge_module_".len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                let rest = &code[start + "xlarge_module_".len() + name.len()..];
                if !rest.starts_with("::published") {
                    found.push(format!(
                        "{file}  R7  xlarge_module_{name} reached other than through ::published"
                    ));
                }
                if !module
                    .manifest
                    .depends_on
                    .iter()
                    .chain(&module.manifest.uses)
                    .any(|d| crate_of(d) == format!("xlarge_module_{name}"))
                {
                    found.push(format!(
                        "{file}  R7  xlarge_module_{name} is not in depends_on or uses"
                    ));
                }
                from = start + 1;
            }
            // What a published door may do: read.
            if file.ends_with("src/published.rs") || file.contains("src/published/") {
                for literal in scan::string_literals(text) {
                    let tokens = scan::surql_tokens(&literal.text);
                    for (at, token) in tokens.iter().enumerate() {
                        let writes = [
                            "CREATE", "UPDATE", "UPSERT", "DELETE", "INSERT", "RELATE", "DEFINE",
                            "REMOVE",
                        ]
                        .iter()
                        .any(|w| is(Some(token), w));
                        if writes && at_head(&tokens, at) && could_hold_a_statement(&tokens) {
                            found.push(format!(
                                "{file}:{}  R7  a published door writes",
                                literal.line
                            ));
                        }
                    }
                }
            }
            // Platform helpers that take a module's key as text take this
            // module's own.
            for literal in scan::string_literals(text) {
                let before = code[..literal.at].trim_end();
                if before.ends_with("seed::once(handle,") && literal.text != module.key {
                    found.push(format!("{file}  R7  seed::once for {:?}", literal.text));
                }
                if (before.ends_with("event::publish(handle,")
                    || before.ends_with("series::next(handle,"))
                    && prefix(&literal.text) != module.key
                {
                    found.push(format!(
                        "{file}  R7  a name of another module's: {:?}",
                        literal.text
                    ));
                }
                if before.ends_with("include_str!(") && !literal.text.starts_with("../") {
                    found.push(format!("{file}  R7  include_str!({:?})", literal.text));
                }
                if before.ends_with("table:") && !module.owns(&literal.text) {
                    found.push(format!("{file}  R7  a Source over {:?}", literal.text));
                }
            }
            for call in ["schema::apply(", "schema::apply_when_changed("] {
                let mut from = 0usize;
                while let Some(at) = code[from..].find(call) {
                    let start = from + at + call.len();
                    // The call's own closing paren, counted: the key argument
                    // is itself `format!(…)`, and the first `)` is its end.
                    let mut depth = 1i32;
                    let mut end = code.len();
                    for (offset, ch) in code[start..].char_indices() {
                        match ch {
                            '(' => depth += 1,
                            ')' => {
                                depth -= 1;
                                if depth == 0 {
                                    end = start + offset;
                                    break;
                                }
                            }
                            _ => {}
                        }
                    }
                    let args = &text[start..end];
                    if !(args.contains("&manifest.key")
                        || args.contains("&format!(\"{}__extends\", manifest.key)"))
                    {
                        found.push(format!(
                            "{file}  R7  {call} with a key that is not this module's"
                        ));
                    }
                    from = start;
                }
            }
        }
        if module.dir.join("build.rs").exists() {
            found.push(format!("{}  R7  a build script", module.dir.display()));
        }
        // Cargo: every module crate under [dependencies] is a declared
        // dependency the module actually uses.
        let cargo = read(&module.dir.join("Cargo.toml"));
        let dependencies = cargo
            .split("[dependencies]")
            .nth(1)
            .and_then(|rest| rest.split("\n[").next())
            .unwrap_or("");
        // A module crate under another name, or in the table form, is a
        // module the checks below would not recognise: refused, so there is
        // one spelling for a dependency on a module.
        let mut section = String::new();
        for line in cargo.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                section = line.to_string();
            }
            let a_dependency =
                section.contains("dependencies") && !section.contains("dev-dependencies");
            if a_dependency
                && line.contains("\"xlarge-module-")
                && !line.starts_with("xlarge-module-")
            {
                found.push(format!(
                    "{}/Cargo.toml  R7  a module crate under another name: {line}",
                    module.key
                ));
            }
            if line.starts_with("[") && line.contains("xlarge-module-") {
                found.push(format!(
                    "{}/Cargo.toml  R7  a module crate declared as a table: {line}",
                    module.key
                ));
            }
        }
        for line in dependencies.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("xlarge-module-") {
                let name: String = rest
                    .chars()
                    .take_while(|c| *c != ' ' && *c != '=')
                    .collect();
                // A crate name is spelled with dashes and a module key with
                // underscores, and until `lab_samples` depended on
                // `lab_methods` every key was one word and the two spellings
                // agreed by accident. Compared raw, a declared dependency read
                // as an undeclared one.
                let spelled = |n: &str| n.replace('-', "_");
                if !module
                    .manifest
                    .depends_on
                    .iter()
                    .chain(&module.manifest.uses)
                    .any(|d| spelled(d) == spelled(&name))
                {
                    found.push(format!(
                        "{}/Cargo.toml  R7  xlarge-module-{name} is not in depends_on or uses",
                        module.key
                    ));
                }
                let used = sources.iter().any(|(_, t)| {
                    scan::code_only(t).contains(&format!("{}::published", crate_of(&name)))
                });
                if !used {
                    found.push(format!(
                        "{}/Cargo.toml  R7  xlarge-module-{name} is a dependency nothing uses",
                        module.key
                    ));
                }
            }
        }
    }
    assert!(
        files_read >= FILES_FLOOR,
        "only {files_read} module source files read"
    );
    assert!(
        found.is_empty(),
        "{} finding(s):\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn a_module_depends_on_exactly_what_it_references() {
    let modules = modules();
    let world = world(&modules);
    let mut found = Vec::new();
    let editions: BTreeMap<String, Edition> = modules
        .iter()
        .map(|m| (m.key.clone(), m.manifest.edition))
        .collect();
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut edges = 0usize;
    for module in &modules {
        let mut derived = BTreeSet::new();
        let mut note = |table: &str| {
            if let Some(owner) = world.owner.get(table)
                && owner != &module.key
                && owner != "platform"
            {
                derived.insert(owner.clone());
            }
        };
        for table in &module.manifest.extends.schema {
            note(table);
        }
        for ((table, _), target) in &world.links {
            if module.owns(table) {
                note(target);
            }
        }
        let mut ignored = Vec::new();
        for fragment in fragments(&world, module) {
            for table in reaches(&world, module, &fragment, &mut ignored) {
                note(&table);
            }
        }
        let sources = rust_sources(module);
        for (_, text) in &sources {
            let code = scan::code_only(text);
            for key in &world.keys {
                if code.contains(&format!("xlarge_module_{key}::")) && key != &module.key {
                    derived.insert(key.clone());
                }
            }
            // Actions, events and screens this module names: hooks,
            // subscribers and calls through the registry.
            for (_, name) in keyed_literals(text, "HookDef {", &["action"])
                .into_iter()
                .chain(keyed_literals(text, "SubscriberDef {", &["event"]))
            {
                if world.keys.contains(prefix(&name)) && prefix(&name) != module.key {
                    derived.insert(prefix(&name).to_string());
                }
            }
            for literal in scan::string_literals(text) {
                let before = code[..literal.at].trim_end();
                // A published lookup asked by name through the platform
                // (spec 207 step 1.4): the name inside one `lookup::ask(…)`.
                let asked = before
                    .rfind("lookup::ask")
                    .is_some_and(|at| !before[at..].contains(';'));
                if before.ends_with(".call(&ctx,") || before.ends_with(".call(ctx,") || asked {
                    let name = literal.text.as_str();
                    if world.keys.contains(prefix(name)) && prefix(name) != module.key {
                        derived.insert(prefix(name).to_string());
                    }
                }
            }
        }
        // Screens: the pickers and buttons name other modules' actions.
        if let Ok(entries) = std::fs::read_dir(module.dir.join("surfaces")) {
            for entry in entries.flatten() {
                for line in read(&entry.path()).lines() {
                    let line = line.trim();
                    // Another module's screen named anywhere — a button,
                    // where a save leads — is a module this one reaches.
                    if let Some(at) = line.find("\"screen:") {
                        let name = &line[at + "\"screen:".len()..];
                        if world.keys.contains(prefix(name)) && prefix(name) != module.key {
                            derived.insert(prefix(name).to_string());
                        }
                    }
                    for key in ["from", "action"] {
                        if let Some(value) = line.strip_prefix(key).map(str::trim_start)
                            && let Some(value) = value.strip_prefix('=')
                        {
                            let name = value.trim().trim_matches('"');
                            let name = name.split('"').next().unwrap_or(name);
                            if !name.starts_with("screen:")
                                && world.keys.contains(prefix(name))
                                && prefix(name) != module.key
                            {
                                derived.insert(prefix(name).to_string());
                            }
                        }
                    }
                }
            }
        }
        edges += derived.len();
        // What it may reach only where the workspace has it (spec 081) is
        // reached all the same, and declared in the other list.
        let declared: BTreeSet<String> = module
            .manifest
            .depends_on
            .iter()
            .chain(&module.manifest.uses)
            .cloned()
            .collect();
        for twice in module
            .manifest
            .uses
            .iter()
            .filter(|key| module.manifest.depends_on.contains(key))
        {
            found.push(format!(
                "{}  R8  lists {twice} in both depends_on and uses",
                module.key
            ));
        }
        for missing in derived.difference(&declared) {
            found.push(format!(
                "{}  R8  reaches {missing} and does not list it in depends_on or uses",
                module.key
            ));
        }
        // A module it uses may be one no folder here holds: a vertical's, in
        // its own repository (spec 207 step 2.5: the laboratory's four). What
        // reaches it is read where that repository builds both; here it is
        // neither stale nor unknown. One it depends on must be here.
        let elsewhere =
            |key: &String| module.manifest.uses.contains(key) && !world.keys.contains(key.as_str());
        for stale in declared.difference(&derived) {
            if elsewhere(stale) {
                continue;
            }
            found.push(format!(
                "{}  R8  lists {stale} in depends_on or uses and reaches nothing of it",
                module.key
            ));
        }
        for needed in &declared {
            if elsewhere(needed) {
                continue;
            }
            if !world.keys.contains(needed) {
                found.push(format!(
                    "{}  R8  depends on {needed}, which is not a module",
                    module.key
                ));
            }
            if module.manifest.edition == Edition::Community
                && editions.get(needed) == Some(&Edition::Enterprise)
            {
                found.push(format!(
                    "{}  R8  a community module depends on the enterprise {needed}",
                    module.key
                ));
            }
        }
        graph.insert(module.key.clone(), declared);
    }
    // No cycles: a cycle has no order for a workspace to take them in.
    fn visit(
        key: &str,
        graph: &BTreeMap<String, BTreeSet<String>>,
        path: &mut Vec<String>,
        found: &mut Vec<String>,
    ) {
        if path.iter().any(|k| k == key) {
            found.push(format!(
                "depends_on  R8  a cycle: {} -> {key}",
                path.join(" -> ")
            ));
            return;
        }
        path.push(key.to_string());
        for next in graph.get(key).into_iter().flatten() {
            visit(next, graph, path, found);
        }
        path.pop();
    }
    for key in graph.keys() {
        visit(key, &graph, &mut Vec::new(), &mut found);
    }
    assert!(
        edges >= DEPENDENCIES_FLOOR,
        "only {edges} dependencies derived"
    );
    found.sort();
    found.dedup();
    assert!(
        found.is_empty(),
        "{} finding(s):\n{}",
        found.len(),
        found.join("\n")
    );
}

/// The scanner refuses every way round it that has been found — by the design
/// review, and by an attack on its first version that found twenty more — and
/// lets the ordinary sentences of this product's SurrealQL through. Known, not
/// every: a new way round it is a new line here, before it is a fix.
///
/// Run on the same rule functions as the tests above, over a small world
/// written out here: stock owns its ledger and extends `product`, products
/// publishes `sku` and nothing else, the platform publishes `app_user.email`.
/// A check that passed the real tree and was never shown a bypass would be a
/// check nobody knows can fail.
/// What module code may still use of the ways into another workspace: the
/// file, the shape, and why. Empty since 2026-12-09, when the website's site
/// lookup moved behind `site_host::Hosts`. An entry whose shape is no longer
/// in its file is a finding too, so this list cannot outlive its reason.
const OPENS_ANOTHER_WORKSPACE: &[(&str, &str, &str)] = &[];

/// Floor for the scan above: 886 module source files on its first run,
/// 2026-12-09, less a fifth.
const MODULE_RUST_FLOOR: usize = 708;

/// ADR 0010 and ADR 0040: a handler cannot open a workspace by name. The
/// context holds the server's database, and `Ctx::system` opens any
/// workspace from it by key, so the only thing that keeps a module to its own
/// workspace is that module code calls neither. `Ctx::in_a_member` is the
/// one door across, and it checks the group and the owner itself.
///
/// Read with whitespace taken out, so a call split over lines is one call. A
/// renamed `Ctx` would hide the type's name, so a rename is refused too.
#[test]
fn a_module_opens_no_other_workspace_and_holds_no_server_database() {
    const SHAPES: &[(&str, &str)] = &[
        (
            "Ctx::system(",
            "opens any workspace by its key, as the machine",
        ),
        (
            "Ctx::operator(",
            "opens any workspace by its key, as the operator",
        ),
        (
            "Ctx::db(",
            "the server's database, from which every workspace opens",
        ),
        (
            ".db()",
            "the server's database, from which every workspace opens",
        ),
        ("Ctxas", "a renamed context hides the calls above"),
    ];
    let mut found = Vec::new();
    let mut allowed_seen = BTreeSet::new();
    let mut files_read = 0usize;
    for module in modules() {
        for (file, text) in rust_sources(&module) {
            files_read += 1;
            let code = scan::code_only(&text);
            // Each character kept, with the line it came from.
            let (squeezed, lines): (String, Vec<usize>) = code
                .lines()
                .enumerate()
                .flat_map(|(n, line)| {
                    line.chars()
                        .filter(|c| !c.is_whitespace())
                        .map(move |c| (c, n + 1))
                })
                .unzip();
            for (shape, why) in SHAPES {
                for (at, _) in squeezed.match_indices(shape) {
                    let allowed = OPENS_ANOTHER_WORKSPACE
                        .iter()
                        .position(|(f, s, _)| *f == file && s == shape);
                    if let Some(entry) = allowed {
                        allowed_seen.insert(entry);
                        continue;
                    }
                    let line = squeezed[..at].chars().count();
                    found.push(format!("{file}:{}: `{shape}` {why}", lines[line]));
                }
            }
        }
    }
    for (entry, (file, shape, why)) in OPENS_ANOTHER_WORKSPACE.iter().enumerate() {
        if !allowed_seen.contains(&entry) {
            found.push(format!(
                "{file}: `{shape}` is allowed ({why}) and no longer there; take it off the list"
            ));
        }
    }
    assert!(
        files_read >= MODULE_RUST_FLOOR,
        "only {files_read} module source files read; this would pass by reading nothing"
    );
    assert!(
        found.is_empty(),
        "{} finding(s) in {files_read} module source files read:\n{}",
        found.len(),
        found.join("\n")
    );
}

#[test]
fn the_rule_10_scanner_refuses_the_known_bypass_shapes() {
    let manifest = |key: &str, extends: &str, depends: &str| {
        ModuleManifest::parse(&format!(
            "key = \"{key}\"\nname = \"{key}\"\ngroup = \"g\"\nedition = \"community\"\n\
             schema_version = 1\ndepends_on = [{depends}]\n[extends]\nschema = [{extends}]\n"
        ))
        .expect("a manifest")
    };
    let module =
        |key: &str, own: &[&str], extends: &str, depends: &str, sequences: &[&str]| Module {
            key: key.into(),
            dir: PathBuf::new(),
            manifest: manifest(key, extends, depends),
            own: own.iter().map(|t| t.to_string()).collect(),
            sequences: sequences.iter().map(|t| t.to_string()).collect(),
        };
    let stock = module(
        "stock",
        &["stock_move", "stock_lot", "stock_on_hand"],
        "\"product\"",
        "\"products\"",
        &[],
    );
    let hello = module("hello", &["greeting"], "\"partner\"", "\"partners\"", &[]);
    let partners = module("partners", &["partner"], "", "", &["partner_code_seq"]);

    let mut world = World::default();
    for (table, owner) in [
        ("stock_move", "stock"),
        ("stock_lot", "stock"),
        ("stock_on_hand", "stock"),
        ("product", "products"),
        ("partner", "partners"),
        ("greeting", "hello"),
        ("uom", "uom"),
        ("app_user", "platform"),
    ] {
        world.owner.insert(table.into(), owner.into());
    }
    for ((table, field), target) in [
        (("stock_move", "product"), "product"),
        (("stock_move", "by"), "app_user"),
        (("stock_lot", "product"), "product"),
        (("product", "unit"), "uom"),
    ] {
        world
            .links
            .insert((table.into(), field.into()), target.into());
    }
    world.published.insert(
        "product".into(),
        ["sku".to_string(), "unit".to_string()].into(),
    );
    world
        .published
        .insert("app_user".into(), ["email".to_string()].into());
    world.extensions.insert(
        ("stock".into(), "product".into()),
        ["stock_lot_tracked".to_string()].into(),
    );
    world.extensions.insert(
        ("hello".into(), "partner".into()),
        ["hello_greeted_at".to_string()].into(),
    );
    world.functions.insert("fn::fold_key".into());
    for key in ["stock", "hello", "partners", "products", "uom"] {
        world.keys.insert(key.into());
    }

    let check = |module: &Module, kind: Kind, event_on: Option<&str>, text: &str| {
        let fragment = Fragment {
            file: "corpus".into(),
            line: 1,
            kind,
            tokens: scan::surql_tokens(text),
            event_on: event_on.map(str::to_string),
            this_table: event_on.map(str::to_string),
            value_link: None,
        };
        let mut found = Vec::new();
        reaches(&world, module, &fragment, &mut found);
        defines(&world, module, &fragment, &mut found);
        if kind == Kind::Effect {
            effect_params(&fragment, &mut found);
        }
        found.into_iter().map(|f| f.0).collect::<Vec<_>>()
    };

    let refused: &[(&Module, Kind, Option<&str>, &str)] = &[
        (&stock, Kind::Rust, None, "SELECT * FROM product"),
        (&stock, Kind::Rust, None, "select * from Product"),
        (&stock, Kind::Rust, None, "SELECT * FROM `product`"),
        (&stock, Kind::Rust, None, "SELECT * FROM ⟨product⟩"),
        (&stock, Kind::Rust, None, "SELECT * FROM product:x"),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM type::record('product', $x)",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "LET $p = type::record('product', $x); SELECT sku FROM $p",
        ),
        (&stock, Kind::Rust, None, "SELECT * FROM $any"),
        (
            &stock,
            Kind::Rust,
            None,
            "UPDATE (SELECT * FROM stock_move) SET qty = 1",
        ),
        (
            &stock,
            Kind::Schema,
            Some("stock_move"),
            "UPDATE $after.product SET name = 'x'",
        ),
        (&stock, Kind::Rust, None, "INSERT INTO product { sku: 'x' }"),
        (&stock, Kind::Rust, None, "UPSERT product:x SET sku = 'y'"),
        (&stock, Kind::Rust, None, "DELETE product"),
        (
            &stock,
            Kind::Rust,
            None,
            "RELATE stock_move:a->moved->stock_lot:b",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            &format!("SELECT * FROM {}", scan::HOLE),
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM type::record($t, $x)",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM type::table('product')",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM type::table('stock_move')",
        ),
        (
            &stock,
            Kind::Schema,
            None,
            "DEFINE FIELD OVERWRITE x ON stock_move COMPUTED (SELECT VALUE id FROM type::table('product'))",
        ),
        (
            &stock,
            Kind::Schema,
            None,
            "DEFINE FIELD OVERWRITE x ON stock_move COMPUTED (SELECT VALUE id FROM type::table($t))",
        ),
        (
            &stock,
            Kind::Schema,
            None,
            "DEFINE FIELD OVERWRITE x ON stock_move COMPUTED (SELECT VALUE id FROM type::table('stock_move'), product)",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM /* hidden */ product",
        ),
        (
            &hello,
            Kind::Extends,
            None,
            "DEFINE EVENT OVERWRITE stock_move_guard ON TABLE stock_move WHEN true THEN {}",
        ),
        (
            &hello,
            Kind::Extends,
            None,
            "DEFINE FIELD OVERWRITE qty ON stock_move TYPE decimal",
        ),
        (
            &stock,
            Kind::Schema,
            None,
            "DEFINE FUNCTION OVERWRITE fn::stock_x() { RETURN 1 }",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "REMOVE EVENT stock_move_guard ON TABLE stock_move",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT by.password_hash FROM stock_move",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT product.unit.code FROM stock_move",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "LET $u = type::record('app_user', $id); RETURN $u.email",
        ),
        (&stock, Kind::Rust, None, "SELECT product.* FROM stock_move"),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_move FETCH product",
        ),
        (
            &hello,
            Kind::Rust,
            None,
            "UPDATE type::record('partner', $id) SET name = 'x', version += 1",
        ),
        (
            &stock,
            Kind::Effect,
            None,
            "UPDATE $request SET state = 'approved'",
        ),
        (
            &stock,
            Kind::Effect,
            None,
            "CREATE stock_move SET by = $r.requested_by",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_move WHERE x = fn::products_secret($y)",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "RETURN sequence::nextval('partner_code_seq')",
        ),
        // Found by the attack of 2026-09-18, each one a way round the first
        // version of this scanner.
        (
            &stock,
            Kind::Rust,
            None,
            "RETURN type::record('app_user', $id).password_hash",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT (type::record('app_user', $id)).password_hash AS h FROM stock_move",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT (<record<app_user>> $x).password_hash AS h FROM stock_move",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "RETURN app_user:admin.password_hash",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "RETURN r'app_user:admin'.password_hash",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT $this.by.password_hash AS h FROM stock_move",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "LET $m = (SELECT * FROM ONLY stock_move LIMIT 1); RETURN $m.by.password_hash",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT (SELECT VALUE $parent.by.password_hash FROM ONLY stock_lot LIMIT 1) AS h FROM stock_move",
        ),
        (
            &stock,
            Kind::Schema,
            Some("stock_move"),
            "RETURN $value.by.password_hash",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT by.{email, password_hash} AS who FROM stock_move",
        ),
        (
            &stock,
            Kind::Schema,
            Some("stock_move"),
            "RETURN $after.by.*",
        ),
        (
            &stock,
            Kind::Schema,
            Some("stock_move"),
            "RETURN $after.product.{name, barcode}",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_move, product",
        ),
        (&stock, Kind::Rust, None, "DELETE stock_lot, product"),
        (
            &stock,
            Kind::Rust,
            None,
            "UPDATE stock_move, product SET qty = 1",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            &format!("SELECT * FROM prod{}", scan::HOLE),
        ),
        (
            &stock,
            Kind::Rust,
            None,
            &format!("SELECT * FROM {}uct", scan::HOLE),
        ),
        (
            &stock,
            Kind::Extends,
            Some("product"),
            "DEFINE EVENT OVERWRITE stock_reads_two_hops ON TABLE product WHEN $after.unit.factor > 0 THEN { CREATE stock_move SET reason = 'x' }",
        ),
        (
            &hello,
            Kind::Rust,
            None,
            "UPDATE type::record('partner', $id) SET hello_greeted_at = time::now(), version += -1",
        ),
        (
            &hello,
            Kind::Rust,
            None,
            "UPDATE type::record('partner', $id) SET hello_greeted_at = time::now(), version += 2",
        ),
    ];
    let mut let_through = Vec::new();
    for (module, kind, event_on, text) in refused {
        if check(module, *kind, *event_on, text).is_empty() {
            let_through.push(format!("{}: {text}", module.key));
        }
    }
    assert!(
        let_through.is_empty(),
        "the scanner let a way round rule 10 through:\n{}",
        let_through.join("\n")
    );

    let allowed: &[(&Module, Kind, Option<&str>, &str)] = &[
        (
            &stock,
            Kind::Schema,
            None,
            "DEFINE FIELD OVERWRITE x ON stock_move COMPUTED (SELECT VALUE id FROM type::table('stock_lot'))",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT record::id(product) AS product FROM stock_move",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_move WHERE product = $p",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "CREATE stock_move SET product = type::record('product', $x)",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT product.sku AS sku, by.email AS by FROM stock_move",
        ),
        (
            &stock,
            Kind::Schema,
            Some("stock_move"),
            "DEFINE EVENT OVERWRITE stock_move_guard ON TABLE stock_move WHEN $event = 'CREATE' THEN { IF $after.product.stock_lot_tracked = true { THROW '{\"code\":\"stock.lot_required\"}' }; UPSERT type::record('stock_on_hand', [$after.product]) SET qty = 1 }",
        ),
        (
            &stock,
            Kind::Schema,
            None,
            "DEFINE TABLE OVERWRITE stock_move SCHEMAFULL PERMISSIONS FOR create, update WHERE true",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_move -- FROM product",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "INSERT INTO stock_on_hand { qty: 1 } ON DUPLICATE KEY UPDATE qty += 1",
        ),
        (
            &hello,
            Kind::Rust,
            None,
            "UPDATE type::record('partner', $id) SET hello_greeted_at = time::now(), version += 1",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "CREATE stock_move CONTENT { product: $product }",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_lot WHERE code_key = fn::fold_key($x)",
        ),
        (
            &partners,
            Kind::Rust,
            None,
            "RETURN sequence::nextval('partner_code_seq')",
        ),
        (&stock, Kind::Rust, None, "Take stock in from outside"),
        (
            &stock,
            Kind::Effect,
            None,
            "LET $qty = type::decimal($input.qty); CREATE stock_move SET qty = $qty, by = $asker, reference = $request_id",
        ),
        (
            &stock,
            Kind::Extends,
            Some("product"),
            "DEFINE EVENT OVERWRITE stock_unit_frozen ON TABLE product WHEN $after.id != NONE THEN {}",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_move WHERE product IN [$a, $b] AND qty > 0",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "LET $x = (SELECT * FROM ONLY stock_move LIMIT 1); RETURN $x.qty",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT product.unit AS unit FROM stock_move",
        ),
        (
            &stock,
            Kind::Schema,
            Some("stock_move"),
            "RETURN $after.lot.product",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT * FROM stock_move, stock_lot",
        ),
        (
            &stock,
            Kind::Rust,
            None,
            "SELECT record::id(type::record('stock_lot', $x)) AS id FROM stock_move",
        ),
    ];
    let mut refused_wrongly = Vec::new();
    for (module, kind, event_on, text) in allowed {
        let found = check(module, *kind, *event_on, text);
        if !found.is_empty() {
            refused_wrongly.push(format!(
                "{}: {text}\n    {}",
                module.key,
                found.join("\n    ")
            ));
        }
    }
    assert!(
        refused_wrongly.is_empty(),
        "the scanner refused ordinary SurrealQL:\n{}",
        refused_wrongly.join("\n")
    );
}

/// A module's schema is one `schema.surql`, not a numbered series (ADR 0009),
/// and the record of what carries a version (ADR 0004) has to say the same: a
/// contributor who reads that its version is a sequence of migration files
/// writes one, and nothing here would ever run it.
#[test]
fn a_module_has_no_migrations_folder_and_adr_0004_promises_none() {
    let mut found = Vec::new();
    let mut folders_read = 0usize;
    let mut waiting = vec![root().join("src/modules")];
    while let Some(folder) = waiting.pop() {
        folders_read += 1;
        for entry in std::fs::read_dir(&folder).expect("a folder under src/modules") {
            let path = entry.expect("an entry under src/modules").path();
            if !path.is_dir() {
                continue;
            }
            if path.file_name().is_some_and(|name| name == "migrations") {
                found.push(format!(
                    "{}: a module's schema is its one `schema.surql`; nothing runs this folder",
                    path.display()
                ));
            }
            waiting.push(path);
        }
    }
    assert!(
        folders_read > module_folders().len(),
        "only {folders_read} folders read under src/modules; this would pass by reading nothing"
    );

    let adr = root().join("docs/adr/0004-what-gets-a-version-number.md");
    let text = std::fs::read_to_string(&adr).expect("ADR 0004");
    // The table only: the note below it quotes the row it replaced.
    let row = text
        .lines()
        .find(|line| line.starts_with("| Database schema"))
        .expect("the database schema row in ADR 0004's table");
    if row.contains("sequential migration files") {
        found.push(format!(
            "ADR 0004 still gives the schema's version to numbered files: {row}"
        ));
    }
    for named in ["`schema.surql`", "`module.toml`"] {
        if !row.contains(named) {
            found.push(format!(
                "ADR 0004's schema row does not name {named}: {row}"
            ));
        }
    }
    assert!(
        found.is_empty(),
        "{} finding(s):\n{}",
        found.len(),
        found.join("\n")
    );
}
