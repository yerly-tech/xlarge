//! Rules about the source itself, for mistakes the compiler cannot see.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Every Rust file of the product: the platform, the modules and the apps.
fn product_sources() -> Vec<PathBuf> {
    product_files(".rs")
}

/// Every SurrealQL file of the product, in the same folders.
fn product_schemas() -> Vec<PathBuf> {
    product_files(".surql")
}

fn product_files(ending: &str) -> Vec<PathBuf> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut out = Vec::new();
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the source tree is readable") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                // `enterprise` is the private checkout (spec 097). It is not
                // this build, and these rules do not read it.
                if !matches!(
                    name,
                    "target" | "node_modules" | "tests" | "web" | "enterprise"
                ) {
                    stack.push(path);
                }
            } else if name.ends_with(ending) {
                out.push(path);
            }
        }
    }
    out
}

/// A decimal box accepts the local decimal mark before three digits. An
/// amount must ask whether those digits were meant as thousands instead.
#[test]
fn money_boxes_on_every_surface_ask_about_thousands() {
    const AMOUNTS: &[&str] = &[
        "amount",
        "fromamount",
        "net",
        "vat",
        "gross",
        "total",
        "tip",
        "cash",
        "openingcash",
        "countedcash",
        "card",
        "transfer",
        "balance",
        "creditlimit",
        "worth",
        "cost",
        "salvage",
        "fee",
        "value",
        "mealdaily",
        "traveldaily",
        "extra",
        "budget",
        "advance",
    ];

    fn inspect(surface: &str, node: &toml::Value, parent: &str, wrong: &mut Vec<String>) {
        if let Some(items) = node.as_array() {
            for item in items {
                inspect(surface, item, "", wrong);
            }
        }
        let Some(table) = node.as_table() else { return };
        // Detail edits may name a different field or inherit the row's.
        let field = table
            .get("field")
            .and_then(toml::Value::as_str)
            .unwrap_or(parent);
        for (key, child) in table {
            let inherited = if key == "edit" { field } else { "" };
            inspect(surface, child, inherited, wrong);
        }
        if table.get("input").and_then(toml::Value::as_str) != Some("decimal") {
            return;
        }
        let name = field.replace('_', "").to_ascii_lowercase();
        let exception = match (surface, field) {
            ("sales.price_rules", "amount") => Some("unit price or percentage"),
            ("subcontracting.list", "fee") => Some("fee per unit"),
            ("accounting.kpis" | "okr.key_result", "value") => Some("user-defined measure"),
            ("equipment.item", "value") => Some("meter reading"),
            ("quality.point" | "manufacturing.batch", "value") => Some("test reading"),
            _ => None,
        };
        if AMOUNTS.contains(&name.as_str()) && exception.is_none() {
            let id = table
                .get("id")
                .and_then(toml::Value::as_str)
                .unwrap_or("edit");
            wrong.push(format!("{surface} ({id}): {field}"));
        }
    }

    let mut wrong = Vec::new();
    for path in product_files(".toml") {
        if path.parent().is_some_and(|dir| dir.ends_with("surfaces")) {
            let text = std::fs::read_to_string(&path).expect("a surface");
            let doc: toml::Value = toml::from_str(&text).expect("surface TOML");
            inspect(
                doc["surface"].as_str().expect("surface name"),
                &doc,
                "",
                &mut wrong,
            );
        }
    }
    wrong.sort();
    assert!(wrong.is_empty(), "use input = \"money\" for {wrong:#?}");
}

/// `money` draws a value as it stands and `kurus` divides whole minor units
/// first, so an amount named for its minor unit is never drawn with `money`.
#[test]
fn whole_minor_units_are_never_drawn_as_major_ones() {
    fn inspect(value: &toml::Value, surface: &str, wrong: &mut Vec<String>) {
        match value {
            toml::Value::Array(parts) => {
                for part in parts {
                    inspect(part, surface, wrong);
                }
            }
            toml::Value::Table(table) => {
                let text = |key: &str| table.get(key).and_then(toml::Value::as_str);
                let name = text("field").or(text("value")).unwrap_or_default();
                let small = name.to_ascii_lowercase();
                if text("format") == Some("money")
                    && (small.ends_with("kurus") || small.ends_with("minor"))
                {
                    wrong.push(format!("{surface}: {name}"));
                }
                for part in table.values() {
                    inspect(part, surface, wrong);
                }
            }
            _ => {}
        }
    }

    let mut wrong = Vec::new();
    for path in product_files(".toml") {
        if path.parent().is_some_and(|dir| dir.ends_with("surfaces")) {
            let text = std::fs::read_to_string(&path).expect("a surface");
            let doc: toml::Value = toml::from_str(&text).expect("surface TOML");
            inspect(&doc, &path.display().to_string(), &mut wrong);
        }
    }
    assert!(wrong.is_empty(), "use format = \"kurus\" for {wrong:#?}");
}

/// The text from `start` to the `;` that ends the Rust statement, stepping over
/// string literals, which may hold a `;` of their own.
fn statement_from(text: &str, start: usize) -> &str {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'r' if text[i..].starts_with("r#\"") => {
                i += text[i + 3..].find("\"#").map_or(bytes.len(), |end| end + 5);
                continue;
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b';' if depth <= 0 => return &text[start..i],
            _ => {}
        }
        i += 1;
    }
    &text[start..]
}

/// The variable a `let` binds, given the text from the previous statement to
/// the value.
fn bound_name(before: &str) -> Option<String> {
    if !before.contains("let ") {
        return None;
    }
    let after_let = before.rsplit("let ").next()?;
    let name = after_let
        .trim_start_matches("mut ")
        .split([' ', ':', '='])
        .next()?;
    (!name.is_empty()).then(|| name.to_string())
}

/// Whether what `name` holds is taken from or checked in `later`: directly,
/// after more binds, or after being awaited into another variable. A query
/// built up one bind at a time looks like the last two.
fn looked_at(later: &str, name: &str) -> bool {
    // `.take_errors()` is a stricter look than `.check()`, not a looser one: it
    // reads every statement's error rather than only the lowest-numbered, which
    // is what a transaction needs — every statement of a failed one carries a
    // placeholder except the one that actually failed.
    if later.contains(&format!("{name}.take("))
        || later.contains(&format!("{name}.check()"))
        || later.contains(&format!("{name}.take_errors()"))
    {
        return true;
    }
    let awaited = format!("= {name}.await");
    later.match_indices(&awaited).any(|(at, _)| {
        let before = &later[later[..at].rfind(';').unwrap_or(0)..at];
        let rest = &later[at..];
        let end = rest.find(';').unwrap_or(rest.len());
        rest[..end].contains(".check()")
            || bound_name(before).is_some_and(|next| next != name && looked_at(&rest[end..], &next))
    })
}

#[test]
fn every_statement_sent_to_the_database_has_its_result_looked_at() {
    // The driver reports a statement that failed inside the response, not as an
    // error from `.await`. A write whose response is dropped fails in silence:
    // the audit found a stream ticket handed out that was never stored, and a
    // sign-out that would have said yes whether or not it ended anything.
    let mut unchecked = Vec::new();
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        for (at, _) in text.match_indices(".query(") {
            let statement = statement_from(&text, at);
            // `.take_errors()` is a stricter look than `.check()`, not a
            // looser one: it reads every statement's error rather than the
            // lowest-numbered, which is what a transaction needs, because every
            // statement of a failed one reports a placeholder except the one
            // that failed. `.take(` alone would match it, and does — this line
            // says out loud that it is meant to.
            if statement.contains(".check()")
                || statement.contains(".take(")
                || statement.contains(".take_errors()")
            {
                continue;
            }
            // `Conn::query` hands the driver's query back to whoever asked, and
            // every one of those is read here at its own `.query(`.
            if path.ends_with("src/db/conn.rs") && text[..at].ends_with("self.shared") {
                continue;
            }
            let before = &text[text[..at].rfind(';').unwrap_or(0)..at];
            let later = &text[at + statement.len()..];
            // Handed to the helper that retries a colliding write, which checks.
            if before.contains("retrying_on_conflict(") {
                continue;
            }
            // Read by `take_errors()` further down the same function, through a
            // `match` this scan cannot follow. Narrow on purpose: the look must
            // still happen, and it must happen before the next function starts.
            let rest_of_fn = &later[..later
                .find("\nasync fn ")
                .or(later.find("\nfn "))
                .unwrap_or(later.len())];
            if rest_of_fn.contains(".take_errors()") {
                continue;
            }
            if bound_name(before).is_some_and(|name| looked_at(later, &name)) {
                continue;
            }
            let line = text[..at].lines().count();
            unchecked.push(format!("{}:{line}", path.display()));
        }
    }
    assert!(
        unchecked.is_empty(),
        "these statements can fail without anybody finding out:\n{}",
        unchecked.join("\n")
    );
}

/// Every string literal of a Rust file, with where it starts: plain, raw
/// (`r"…"`, `r#"…"#`), stepping over comments and the character `'"'`.
fn string_literals(text: &str) -> Vec<(usize, String)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        // Bytes, not `str`: a slice may only start where a character does.
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            i += text[i..].find('\n').unwrap_or(bytes.len() - i);
        } else if rest.starts_with(b"'\"'") || rest.starts_with(b"'\\\"'") {
            i += if bytes[i + 1] == b'\\' { 4 } else { 3 };
        } else if rest.starts_with(b"r#\"") {
            let end = text[i + 3..]
                .find("\"#")
                .map_or(bytes.len(), |end| i + 3 + end);
            out.push((i, text[i + 3..end].to_string()));
            i = end + 2;
        } else if rest.starts_with(b"r\"") {
            let end = text[i + 2..]
                .find('"')
                .map_or(bytes.len(), |end| i + 2 + end);
            out.push((i, text[i + 2..end].to_string()));
            i = end + 1;
        } else if bytes[i] == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            out.push((start, text[start + 1..i.min(bytes.len())].to_string()));
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

#[test]
fn frequent_writes_name_their_table() {
    use xlarge_platform::scan::{self, Token};

    // In a block SurrealDB can inspect every table. The two top-level channel
    // sends and quote acceptance below already resolve their targets by id.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let writes = ["UPDATE", "UPSERT", "CREATE", "DELETE"];
    for file in [
        "platform/src/second_step.rs",
        "platform/src/approval.rs",
        "platform/src/actions/people.rs",
        "platform/src/talk/channel.rs",
        "platform/src/inbound.rs",
        "platform/src/incoming/landing.rs",
        "platform/src/support.rs",
        "platform/src/import/job.rs",
        "modules/sales/src/actions/decisions.rs",
        "modules/purchase/src/orders/lines.rs",
        "modules/stock/src/value_share.rs",
        "modules/pos/src/offline.rs",
    ] {
        let text = std::fs::read_to_string(src.join(file)).expect("a source file");
        for sql in scan::string_literals(&text) {
            let mut tokens = scan::surql_tokens(&sql.text);
            tokens.retain(|t| !matches!(t, Token::Ident(w) if w.eq_ignore_ascii_case("ONLY")));
            for pair in tokens.windows(2) {
                if let [Token::Ident(verb), Token::Param(target)] = pair
                    && writes.iter().any(|w| verb.eq_ignore_ascii_case(w))
                    && !(file.ends_with("/channel.rs") && target == "c")
                    && !(file.ends_with("/decisions.rs") && target == "quote")
                {
                    panic!("{file}:{}: name the table in {verb} ${target}", sql.line);
                }
            }
        }
    }
}

/// A change to one record made at the version a person saw says when it
/// changed nothing (spec 072). `UPDATE … WHERE version = $version` matches no
/// row once somebody else has written, commits nothing and answers `Ok`: the
/// person is told their edit was saved, and it was not. Twenty-five writes in
/// seven places did that, and the ledger's and the bank's (spec 071).
///
/// So each one either refuses in its own SurrealQL —
/// `LET $x = (UPDATE … RETURN …); IF array::len($x) = 0 { THROW … };` — or
/// hands the rows it changed back to a Rust variable, which a later line looks
/// at. A conditional write that is not made at a version (a last-used time
/// written at most every ten minutes) is not read here: changing no row is its
/// right answer.
#[test]
fn a_write_at_a_version_says_when_it_changed_nothing() {
    let mut silent = Vec::new();
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        for (at, literal) in string_literals(&text) {
            let flat = literal.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut from = 0;
            while let Some(found) = flat[from..].find("UPDATE type::record(") {
                let start = from + found;
                from = start + 1;
                let end = flat[start..]
                    .find(';')
                    .map_or(flat.len(), |end| start + end);
                let statement = &flat[start..end];
                let Some(condition) = statement.find(" WHERE ").map(|at| &statement[at..]) else {
                    continue;
                };
                if !condition.contains("version = $") {
                    continue;
                }
                // Refused in its own SurrealQL.
                let before = flat[..start].trim_end();
                if let Some(name) = before
                    .strip_suffix("= (")
                    .and_then(|bound| bound.rsplit("LET $").next())
                    .map(str::trim)
                {
                    let after = &flat[end..];
                    if after.contains(&format!("array::len(${name})"))
                        || after.contains(&format!("RETURN ${name}"))
                    {
                        continue;
                    }
                }
                // Its rows handed back to a Rust variable.
                let opened = text[..at].rfind([';', '{', '}']).map_or(0, |at| at + 1);
                let holder = &text[opened..at];
                if condition.contains(" RETURN ")
                    && (holder.contains("let ")
                        || holder.contains("touched(")
                        || holder.contains(" = "))
                {
                    continue;
                }
                let line = text[..at].lines().count();
                silent.push(format!("{}:{line}", path.display()));
            }
        }
    }
    assert!(
        silent.is_empty(),
        "these writes are made at a version and answer as written when the version \
         moved and nothing was changed — refuse with `stale` in the SurrealQL \
         (LET $x = (UPDATE … RETURN VALUE id); IF array::len($x) = 0 {{ THROW … }}), \
         or look at the rows it returns:\n{}",
        silent.join("\n")
    );
}

/// The server paths a TypeScript file writes, with the line of each and the
/// text just before it: every quoted or template literal outside comments
/// that starts with one of `paths`.
fn server_paths_in(text: &str, paths: &[&str]) -> Vec<(usize, String, String)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            i += text[i..].find('\n').unwrap_or(bytes.len() - i);
        } else if rest.starts_with(b"/*") {
            i += text[i..].find("*/").map_or(bytes.len() - i, |end| end + 2);
        } else if bytes[i] == b'/' && starts_a_pattern(&text[..i]) {
            // A pattern such as `/filename="([^"]+)"/` holds quotes that are
            // not strings; read past it, its classes included, on its line.
            let mut class = false;
            i += 1;
            while i < bytes.len() && bytes[i] != b'\n' && (class || bytes[i] != b'/') {
                match bytes[i] {
                    b'\\' => i += 1,
                    b'[' => class = true,
                    b']' => class = false,
                    _ => {}
                }
                i += 1;
            }
            i += 1;
        } else if matches!(bytes[i], b'"' | b'\'' | b'`') {
            let quote = bytes[i];
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            let literal = &text[start + 1..i.min(bytes.len())];
            if paths.iter().any(|path| literal.starts_with(path)) {
                let line = text[..start].lines().count().max(1);
                let before = text[..start].chars().rev().take(9).collect::<String>();
                out.push((line, literal.to_string(), before.chars().rev().collect()));
            }
            i += 1;
        } else {
            i += 1;
        }
    }
    out
}

/// Whether a `/` after `before` opens a pattern rather than dividing: it does
/// where a value is expected, after an operator, an opening bracket, a comma
/// or `return`. Not after `<`, which in JSX closes a tag (`</p>`).
fn starts_a_pattern(before: &str) -> bool {
    let trimmed = before.trim_end();
    match trimmed.chars().last() {
        None => true,
        Some(c) if "(,=:[!&|?{};+-*%>~^".contains(c) => true,
        Some(_) => trimmed.ends_with("return") || trimmed.ends_with("typeof"),
    }
}

/// A client bundled inside an app has an origin of its own, where a path on
/// the page's origin reaches nothing (spec 073). Every call the web client
/// makes to the server goes through `door.ts`'s `toServer`, which puts the
/// door's address in front of it when the client was built with `VITE_DOOR`.
/// The session travels as a bearer the client keeps, never a cookie: a door
/// answering an app's origin over CORS sends no credentials.
#[test]
fn a_client_call_reaches_the_server_through_its_door() {
    let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web/src");
    let mut loose = Vec::new();
    let mut seen = 0;
    for entry in std::fs::read_dir(&web).expect("the web client's source") {
        let path = entry.expect("an entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !(name.ends_with(".ts") || name.ends_with(".tsx")) || name == "door.ts" {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a source file");
        for (line, literal, before) in
            server_paths_in(&text, &["/api/", "/oauth", "/.well-known", "/mcp"])
        {
            seen += 1;
            if !before.ends_with("toServer(") {
                loose.push(format!("{name}:{line} {literal}"));
            }
        }
    }
    assert!(
        seen > 10,
        "the scan found {seen} calls; it is reading the wrong files"
    );
    assert!(
        loose.is_empty(),
        "these reach the server on the page's own origin, which a client bundled \
         in an app does not share — write them as toServer(\"…\"):\n{}",
        loose.join("\n")
    );
}

/// Whoever acted is named by their account, never by their address (spec
/// 029). An address kept in a row, a log line or the chain stays when the
/// account is deleted and ties its id back to a person; the account says the
/// address whenever it is asked (`fn::who`). The address is read in these
/// places only, each for the person it belongs to.
#[test]
fn nobody_is_recorded_by_their_address() {
    const READ_FOR_THEMSELVES: [(&str, &str); 4] = [
        // The signed-in person's own session, answered to them.
        ("door/src/shell.rs", "\"email\": ctx.principal().email,"),
        // Their own address at the foot of a page they print; a page the
        // workspace itself sent names nobody (spec 076).
        ("door/src/http/report.rs", "ctx.principal().email.as_str()"),
        // Whether the version in force is still theirs to read: compared,
        // never kept.
        (
            "modules/documents/src/documents.rs",
            "let me = &ctx.principal().email;",
        ),
        // Whether they own another workspace of their group too, to read its
        // figures (spec 083): their account there found by it, never kept.
        (
            "platform/src/context.rs",
            "let owner = crate::identity::get_user(other.handle(), &self.principal.email)",
        ),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut kept = Vec::new();
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let at = path
            .strip_prefix(&src)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if !(line.contains("principal().email") || line.contains("principal.email")) {
                continue;
            }
            if READ_FOR_THEMSELVES
                .iter()
                .any(|(file, allowed)| at.ends_with(file) && line == *allowed)
            {
                continue;
            }
            kept.push(format!("{at}:{}: {line}", number + 1));
        }
    }
    assert!(
        kept.is_empty(),
        "these name somebody by their address; name the account \
         (`principal().user`) and show the address with `fn::who`:\n{}",
        kept.join("\n")
    );
}

/// Who acted on a row may be nobody with an account: the machine, a script, a
/// dealer's or a customer's own door. `created_by.email` is then nothing, and
/// one such row stops every read of it into a text that may not be empty. A
/// PayTR notice did that to a workspace's invoices. So a read of who acted
/// goes through `fn::named`, or `fn::who` where the row keeps a text.
///
/// The files below are of before, and each was read: only a signed-in person
/// can write those rows, or the text may be empty. Their number only goes down.
#[test]
fn who_acted_is_read_by_a_name_even_when_no_person_did() {
    const ONLY_A_PERSON: [(&str, usize); 43] = [
        ("modules/assets/src/register.rs", 1),
        ("modules/attendance/src/accrual.rs", 2),
        ("modules/attendance/src/leave.rs", 2),
        ("modules/attendance/src/roster.rs", 2),
        ("modules/communication/src/addin.rs", 1),
        ("modules/customer_portal/src/actions.rs", 1),
        ("modules/documents/src/documents.rs", 3),
        ("modules/documents/src/post.rs", 1),
        ("modules/emergency/src/plans.rs", 1),
        ("modules/equipment/src/bookings.rs", 1),
        ("modules/expense/src/reinvoice.rs", 1),
        ("modules/feedback/src/suggestions.rs", 1),
        ("modules/manufacturing/src/floor.rs", 2),
        ("modules/ohs/src/incidents.rs", 1),
        ("modules/ohs/src/risks.rs", 1),
        ("modules/payment/src/cards.rs", 2),
        ("modules/payroll/src/rates.rs", 1),
        ("modules/pos/src/counter.rs", 2),
        ("modules/pos/src/counter/sessions.rs", 1),
        ("modules/project/src/work.rs", 1),
        ("modules/purchase/src/intercompany_pay.rs", 1),
        ("modules/purchase/src/orders.rs", 1),
        ("modules/purchase/src/payments.rs", 2),
        ("modules/purchase/src/requests.rs", 1),
        ("modules/purchase/src/returns.rs", 1),
        ("modules/purchase/src/scorecards.rs", 1),
        ("modules/qms/src/annual.rs", 1),
        ("modules/qms/src/audits.rs", 3),
        ("modules/qms/src/capa.rs", 1),
        ("modules/qms/src/objectives.rs", 2),
        ("modules/qms/src/reviews.rs", 1),
        ("modules/qms/src/risks.rs", 2),
        ("modules/qms/src/satisfaction.rs", 2),
        ("modules/quality/src/checklists.rs", 3),
        ("modules/quality/src/complaints.rs", 1),
        ("modules/trainings/src/courses.rs", 1),
        ("modules/vehicles/src/fleet.rs", 2),
        ("modules/workplace/src/cleaning.rs", 1),
        ("platform/src/agents/memory.rs", 2),
        ("platform/src/erasure/actions.rs", 3),
        ("platform/src/import/job.rs", 1),
        ("platform/src/report_requests.rs", 2),
        ("platform/src/report_schedules.rs", 1),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = std::collections::BTreeMap::new();
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let at = path
            .strip_prefix(&src)
            .unwrap_or(&path)
            .display()
            .to_string();
        let reads = acted_by_an_account(&text);
        if reads > 0 {
            found.insert(at, reads);
        }
    }
    let known: std::collections::BTreeMap<String, usize> = ONLY_A_PERSON
        .iter()
        .map(|(file, reads)| ((*file).to_string(), *reads))
        .collect();
    let wrong: Vec<String> = found
        .keys()
        .chain(known.keys())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter(|file| found.get(*file) != known.get(*file))
        .map(|file| {
            format!(
                "{file}: {} reads, {} known",
                found.get(file).unwrap_or(&0),
                known.get(file).unwrap_or(&0)
            )
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "a row the machine wrote has nobody's address: read who acted with \
         `fn::named(created_by) AS …` and give the screen's field `enum_prefix = \"\"`; \
         a file that has fewer is to be counted down:\n{}",
        wrong.join("\n")
    );
}

/// How often `text` reads `by.email AS` or `…_by.name AS`, with or without the
/// `END` of an `IF` between.
fn acted_by_an_account(text: &str) -> usize {
    let mut reads = 0;
    for column in ["by.email", "by.name"] {
        for (at, _) in text.match_indices(column) {
            let word = text[..at]
                .chars()
                .next_back()
                .is_none_or(|before| before == '_' || !(before.is_alphanumeric() || before == '$'));
            let mut after = text[at + column.len()..].split_whitespace();
            let next = after.next().unwrap_or("");
            let whole = text[at + column.len()..].starts_with(char::is_whitespace);
            if word && whole && (next == "AS" || (next == "END" && after.next() == Some("AS"))) {
                reads += 1;
            }
        }
    }
    reads
}

#[test]
fn a_read_of_who_acted_is_found_in_each_of_its_shapes() {
    for (text, reads) in [
        ("created_by.email AS recorded_by", 1),
        ("by.name\n   AS by, voided_by.email END AS voided_by", 2),
        (
            "fn::named(created_by) AS by, standby.email AS x, $by.email AS y",
            0,
        ),
        ("created_by.email ?? '' AS by, created_by.emails AS z", 0),
    ] {
        assert_eq!(acted_by_an_account(text), reads, "{text}");
    }
}

/// The same rule for the log, read from every field a log line is given.
///
/// The scan above looks for `principal().email`, and a sign-in names its
/// account through the `User` it has just read: `user = user.email` wrote an
/// address into the server's log at every sign-in for a week after spec 029
/// said the log names the account id (Yerly Tech, from the console's log,
/// 2026-10-05). So every `trace!` to `error!` is read whole, its message left
/// out, and a field that holds an address in its name or its value fails.
#[test]
fn no_log_line_names_an_address() {
    /// Lines only a development build writes, for a developer at a terminal.
    const FOR_A_DEVELOPER: [(&str, &str, &str); 2] = [
        (
            "apps/server/src/auth.rs",
            "email = code.email",
            "a sign-in code written out for the address it was made for, in a \
             debug build only and only when `XLARGE_CODE_TO_LOG` is set",
        ),
        (
            // In the admin module since spec 087 split main.rs.
            "apps/server/src/admin/users.rs",
            "user = user.email",
            "the throwaway developer account of a throwaway database, whose \
             address is a constant of this file and nobody's",
        ),
    ];
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut named = Vec::new();
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let at = path
            .strip_prefix(&src)
            .unwrap_or(&path)
            .display()
            .to_string();
        for (start, fields) in log_fields(&text) {
            let lower = fields.to_lowercase();
            if !["email", "address", "recipient"]
                .iter()
                .any(|word| lower.contains(word))
            {
                continue;
            }
            if FOR_A_DEVELOPER
                .iter()
                .any(|(file, allowed, _)| at.ends_with(file) && fields.contains(allowed))
            {
                continue;
            }
            let line = text[..start].lines().count();
            named.push(format!("{at}:{line}: {fields}"));
        }
    }
    assert!(
        named.is_empty(),
        "these log lines name somebody by their address; name the account \
         (`user.id`, `principal().user`):\n{}",
        named.join("\n")
    );
}

/// Every log line in a file: where it starts, and its fields with every string
/// literal taken out, so that a message that mentions an address is not one.
fn log_fields(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for level in ["trace!(", "debug!(", "info!(", "warn!(", "error!("] {
        let mut from = 0;
        while let Some(found) = text[from..].find(level) {
            let start = from + found;
            from = start + level.len();
            // A macro of that name, not the end of another word.
            let before = text[..start].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let mut fields = String::new();
            let mut depth = 1;
            let mut chars = text[from..].chars();
            let mut in_string = false;
            while let Some(c) = chars.next() {
                if in_string {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => in_string = false,
                        _ => {}
                    }
                    continue;
                }
                match c {
                    '"' => {
                        in_string = true;
                        fields.push_str("\"\"");
                        continue;
                    }
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                fields.push(c);
            }
            out.push((
                start,
                fields.split_whitespace().collect::<Vec<_>>().join(" "),
            ));
        }
    }
    out
}

#[test]
fn the_log_scan_reads_fields_and_not_messages() {
    let text = r#"
        tracing::info!(user = user.email, kind, "signed in");
        tracing::warn!(user = user.id, "an email address was refused");
        warn!(
            to = %message.recipient,
            "sent"
        );
        not_a_warn!(email);
    "#;
    let found: Vec<String> = log_fields(text).into_iter().map(|(_, f)| f).collect();
    assert_eq!(
        found,
        [
            "user = user.email, kind, \"\"",
            "user = user.id, \"\"",
            "to = %message.recipient, \"\"",
        ]
    );
}

#[test]
fn the_database_the_guide_names_is_the_one_the_stack_starts() {
    // Two ways to install, one database version, and the published image tags
    // carry a `v` the guide's prose does not. `surrealdb/surrealdb:3.2.4` is
    // not a tag that exists, so the first command in the guide answered "not
    // found" and no amount of reading the Rust would have said why.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let compose =
        std::fs::read_to_string(root.join("deploy/docker-compose.yml")).expect("the compose file");
    let pinned = compose
        .lines()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("image: surrealdb/surrealdb:"))
        .expect("the compose file starts a database");
    let (tag, digest) = pinned
        .split_once('@')
        .expect("the database image is pinned by digest");

    let guide = std::fs::read_to_string(root.join("deploy/README.md")).expect("the deploy guide");
    let named = guide
        .split("Install ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .expect("the guide says which version to install");

    assert_eq!(
        tag,
        format!("v{named}"),
        "the guide installs {named} by hand and the stack starts {tag}"
    );
    assert_eq!(
        digest, "sha256:e6be8b4861a993cf2a6214723540c090716efb95c205e8be10904d56327467dc",
        "the stack starts the image Docker Hub published for {tag}"
    );
}

#[test]
fn the_takeout_before_a_ship_fails_when_a_workspace_is_not_taken_out() {
    // The box runs `xlarge-backup once` in the takeout container before a ship
    // changes the stack, and stops the ship when it fails (spec 024). The loop
    // the container runs only says so in its log, which was right for a night
    // and wrong for this: a ship must not go ahead over a missing takeout.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let work = std::env::temp_dir().join(format!("xlarge-takeout-{}-{stamp}", std::process::id()));
    let bin = work.join("bin");
    let backups = work.join("backups");
    std::fs::create_dir_all(&bin).expect("a folder for the stand-in");
    std::fs::create_dir_all(&backups).expect("a folder for the takeouts");
    // A stand-in for the server's binary: three workspaces, one deleted, and
    // one whose export fails when FAIL names it.
    std::fs::write(
        bin.join("xlarge-server"),
        "#!/bin/sh\n\
         case \"$1 $2 $3\" in\n\
         \"admin tenant list\") [ -n \"$NO_LIST\" ] && exit 1; printf 'good active\\nbad active\\ngone deleted\\n' ;;\n\
         \"admin tenant export\") [ \"$5\" = \"$FAIL\" ] && exit 1; echo takeout > \"$7\" ;;\n\
         esac\n",
    )
    .expect("the stand-in");
    let chmod = std::process::Command::new("chmod")
        .args(["+x", bin.join("xlarge-server").to_str().expect("a path")])
        .status()
        .expect("chmod runs");
    assert!(chmod.success());
    let once = |fail: &str, no_list: &str| {
        std::process::Command::new("sh")
            .arg(root.join("deploy/server/backup.sh"))
            .arg("once")
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("XLARGE_BACKUPS", &backups)
            .env("FAIL", fail)
            .env("NO_LIST", no_list)
            .env("XLARGE_BACKUP_WAIT_SECONDS", "0")
            .output()
            .expect("the takeout script runs")
    };
    let taken = |key: &str| {
        std::fs::read_dir(&backups)
            .expect("the takeouts")
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| name.starts_with(&format!("{key}-")))
            .collect::<Vec<_>>()
    };

    let whole = backups.join(".whole");
    let first_failed = once("bad", "");
    assert!(!first_failed.status.success(), "{first_failed:?}");
    assert!(
        !whole.exists(),
        "a round that missed a workspace does not say it was whole"
    );
    let all_well = once("", "");
    assert!(all_well.status.success(), "{all_well:?}");
    assert!(whole.exists(), "a whole round says so, for the healthcheck");
    assert_eq!(taken("good").len(), 1);
    assert_eq!(taken("bad").len(), 1);
    assert!(
        taken("gone").is_empty(),
        "a deleted workspace has nothing to take out"
    );

    let one_failed = once("bad", "");
    assert!(
        !one_failed.status.success(),
        "a failed takeout must stop the ship"
    );
    assert!(
        taken("bad").iter().all(|name| !name.ends_with(".part")),
        "half a takeout is never left where a restore would find it"
    );

    let no_list = once("", "1");
    assert!(
        !no_list.status.success(),
        "no list of workspaces is no takeout at all"
    );

    std::fs::remove_dir_all(&work).ok();
}

struct BackupRound {
    output: std::process::Output,
    calls: String,
    whole: bool,
    taken: bool,
}

fn backup_round(once: bool, answer: &str) -> BackupRound {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let work = std::env::temp_dir().join(format!("xlarge-round-{}-{answer}", std::process::id()));
    std::fs::create_dir(&work).expect("a fresh backup folder");
    // Record each list and each wait. Stop the loop at its first overnight
    // sleep, or if a broken retry bound would keep the test running.
    for (name, script) in [
        (
            "xlarge-server",
            r#"#!/bin/sh
case "$1 $2 $3" in
  "admin tenant list")
    echo list >> calls
    [ "$(grep -c list calls)" -ge 3 ] || exit 1
    case "$ANSWER" in
      ready) echo 'good active' ;;
      empty) exit 0 ;;
      *) exit 1 ;;
    esac ;;
  "admin tenant export") echo takeout > "$7" ;;
esac
"#,
        ),
        (
            "sleep",
            r#"#!/bin/sh
echo "$1" >> calls
if [ "$1" = 86400 ] || [ "$(grep -c list calls)" -gt 3 ]; then
  kill -TERM "$PPID"
fi
"#,
        ),
    ] {
        let path = work.join(name);
        std::fs::write(&path, script).expect("stand-in");
        assert!(
            std::process::Command::new("chmod")
                .arg("+x")
                .arg(path)
                .status()
                .expect("chmod")
                .success()
        );
    }
    let mut command = std::process::Command::new("sh");
    command
        .current_dir(&work)
        .arg(root.join("deploy/server/backup.sh"))
        .env(
            "PATH",
            format!(
                "{}:{}",
                work.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("XLARGE_BACKUPS", "backups")
        .env("ANSWER", answer);
    if once {
        command
            .arg("once")
            .env_remove("XLARGE_BACKUP_RETRY_SECONDS")
            .env_remove("XLARGE_BACKUP_WAIT_SECONDS");
    } else {
        command
            .env("XLARGE_BACKUP_RETRY_SECONDS", "1")
            .env("XLARGE_BACKUP_WAIT_SECONDS", "2");
    }
    let output = command.output().expect("backup runs");
    let calls = std::fs::read_to_string(work.join("calls")).expect("calls");
    let whole = work.join("backups/.whole").exists();
    let taken = std::fs::read_dir(work.join("backups"))
        .expect("takeouts")
        .flatten()
        .any(|entry| entry.path().extension().is_some_and(|ext| ext == "xlarge"));
    std::fs::remove_dir_all(work).expect("clean up");
    BackupRound {
        output,
        calls,
        whole,
        taken,
    }
}

#[test]
fn backup_round_waits_for_the_list() {
    let round = backup_round(false, "ready");
    assert_eq!(round.calls, "list\n1\nlist\n1\nlist\n86400\n");
    assert!(round.whole && round.taken);
}

#[test]
fn backup_round_accepts_an_empty_list() {
    let round = backup_round(false, "empty");
    assert!(round.whole && !round.taken);
}

#[test]
fn backup_round_reports_an_unavailable_list() {
    let round = backup_round(false, "down");
    assert_eq!(round.calls, "list\n1\nlist\n1\nlist\n86400\n");
    assert!(
        String::from_utf8_lossy(&round.output.stderr)
            .contains("takeout FAILED: no list of workspaces")
    );
    assert!(!round.whole && !round.taken);
}

#[test]
fn backup_round_once_waits_only_three_seconds() {
    let round = backup_round(true, "upgrade");
    assert_eq!(round.calls, "list\n3\nlist\n");
    assert_eq!(round.output.status.code(), Some(1));
    assert!(!round.whole && !round.taken);
}

/// The platform this machine builds for, as cargo spells it.
fn host_triple() -> String {
    let said = std::process::Command::new(env!("CARGO"))
        .arg("-vV")
        .output()
        .expect("cargo says what it builds for");
    String::from_utf8_lossy(&said.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .expect("cargo names a host")
        .to_string()
}

/// A version like `1.94` or `1.88.0`, as numbers that compare.
fn version_of(text: &str) -> Vec<u64> {
    text.split('.')
        .filter_map(|part| part.parse().ok())
        .collect()
}

#[test]
fn the_image_builds_with_a_rust_new_enough_for_every_dependency() {
    // The Dockerfile named Rust 1.90 and the workspace claimed 1.85, while a
    // dependency needed 1.94: the documented install would have failed at its
    // first crate, and nothing here ran the image to notice.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    // Asked about this machine, not about every machine. Without the filter,
    // cargo answers for every platform it could ever build for and wants the
    // crates to prove it — including an Android one this product will never
    // compile — so on a machine that has only ever built for itself the
    // question cannot be answered offline at all. The answer that matters is
    // about the platform the image builds, which is the platform the checks run
    // on; a dependency that is only reached on another one is caught there.
    let host = host_triple();
    let metadata = std::process::Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--offline",
            "--filter-platform",
            &host,
        ])
        .current_dir(&root)
        .output()
        .expect("cargo metadata runs");
    assert!(
        metadata.status.success(),
        "{}",
        String::from_utf8_lossy(&metadata.stderr)
    );
    let metadata: serde_json::Value = serde_json::from_slice(&metadata.stdout).expect("json");
    let (needed, by) = metadata["packages"]
        .as_array()
        .expect("packages")
        .iter()
        // Dependencies only: this workspace's own crates say what it claims,
        // which is the thing being checked.
        .filter(|package| !package["source"].is_null())
        .filter_map(|package| {
            let version = package["rust_version"].as_str()?;
            Some((version_of(version), package["name"].as_str()?.to_string()))
        })
        .max()
        .expect("somebody declares a version");

    let dockerfile =
        std::fs::read_to_string(root.join("deploy/Dockerfile")).expect("the Dockerfile");
    let image = dockerfile
        .lines()
        .find_map(|line| line.strip_prefix("FROM rust:"))
        .and_then(|rest| rest.split('-').next())
        .expect("a rust image");
    assert!(
        version_of(image) >= needed,
        "the image has Rust {image}, and {by} needs {needed:?}"
    );

    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).expect("the manifest");
    let claimed = manifest
        .lines()
        .find_map(|line| line.strip_prefix("rust-version = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .expect("a rust-version");
    assert!(
        version_of(claimed) >= needed,
        "the workspace says Rust {claimed} is enough, and {by} needs {needed:?}"
    );
}

#[test]
fn the_image_is_built_with_the_rust_the_pin_names() {
    // `rust-toolchain.toml` says `stable`, and it used to travel into the image
    // with `COPY . .` — where rustup obeys it over the toolchain the image has
    // installed. So the release image fetched whatever `stable` meant on the
    // day somebody built it, while `docs/upstream.toml` pinned a version and
    // the Dockerfile named one: a pin nothing kept. Two things hold it now, and
    // this is the test of both — the image names the pinned version, and the
    // file that would override it never reaches the build.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let upstream = std::fs::read_to_string(root.join("docs/upstream.toml")).expect("upstream.toml");
    let watched: toml::Value = toml::from_str(&upstream).expect("upstream.toml parses");
    let pinned = watched["watch"]
        .as_array()
        .expect("things being watched")
        .iter()
        .find(|entry| entry["name"].as_str() == Some("rust"))
        .and_then(|entry| entry["pin"].as_str())
        .expect("rust is watched, with a pin");

    let dockerfile =
        std::fs::read_to_string(root.join("deploy/Dockerfile")).expect("the Dockerfile");
    let image = dockerfile
        .lines()
        .find_map(|line| line.strip_prefix("FROM rust:"))
        .and_then(|rest| rest.split('-').next())
        .expect("a rust image");
    assert_eq!(
        image, pinned,
        "docs/upstream.toml pins Rust {pinned} and deploy/Dockerfile builds on {image}"
    );

    let ignored = std::fs::read_to_string(root.join(".dockerignore")).expect(".dockerignore");
    assert!(
        ignored
            .lines()
            .any(|line| line.trim() == "rust-toolchain.toml"),
        ".dockerignore lets rust-toolchain.toml into the build context, where rustup obeys it \
         over the image's own Rust {image}"
    );
}

/// The jobs of one workflow file, each with its steps, every step as its own
/// lines with comment lines left out. Read by indentation, the way the files
/// here are written; no YAML parser is a dependency of this crate.
fn workflow_jobs(text: &str) -> Vec<(String, Vec<Vec<String>>)> {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect();
    let Some(start) = lines.iter().position(|line| *line == "jobs:") else {
        return Vec::new();
    };
    let mut jobs: Vec<(String, Vec<Vec<String>>)> = Vec::new();
    let mut steps_at: Option<usize> = None;
    for line in &lines[start + 1..] {
        if line.trim().is_empty() {
            continue;
        }
        let at = indent(line);
        if at == 0 {
            break;
        }
        if at == 2 {
            let name = line.trim().trim_end_matches(':').to_string();
            jobs.push((name, Vec::new()));
            steps_at = None;
            continue;
        }
        let Some((_, steps)) = jobs.last_mut() else {
            continue;
        };
        if line.trim() == "steps:" {
            steps_at = Some(at);
            continue;
        }
        let Some(steps_at) = steps_at else {
            continue;
        };
        if at <= steps_at {
            continue;
        }
        if at == steps_at + 2 && line.trim_start().starts_with("- ") {
            steps.push(Vec::new());
        }
        if let Some(step) = steps.last_mut() {
            step.push(line.to_string());
        }
    }
    jobs
}

/// A step's key, `- uses: x` and `uses: x` alike: the value it holds.
fn step_value<'a>(step: &'a [String], key: &str) -> Option<&'a str> {
    step.iter().find_map(|line| {
        let line = line.trim_start();
        let line = line.strip_prefix("- ").unwrap_or(line);
        line.strip_prefix(key)?.strip_prefix(':').map(str::trim)
    })
}

/// The script of a step's `run: |` block, without its indentation.
fn step_script(step: &[String]) -> Option<String> {
    let indent = |line: &str| line.len() - line.trim_start().len();
    let opened = step
        .iter()
        .position(|line| line.trim_start().trim_start_matches("- ") == "run: |")?;
    let key_at = step[opened].find("run:")?;
    let body: Vec<&String> = step[opened + 1..]
        .iter()
        .take_while(|line| line.trim().is_empty() || indent(line) > key_at)
        .collect();
    let cut = body
        .iter()
        .filter(|line| !line.trim().is_empty())
        .map(|line| indent(line))
        .min()?;
    let mut script = String::new();
    for line in body {
        script.push_str(line.get(cut..).unwrap_or(""));
        script.push('\n');
    }
    Some(script)
}

/// The step that fetches this repository: the one that makes the checkout.
fn fetches_the_repository(step: &[String]) -> bool {
    step_script(step).is_some_and(|script| script.contains("git init"))
}

/// Every workflow file: its name and its text.
fn workflows() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows");
    let mut found: Vec<(String, String)> = std::fs::read_dir(&dir)
        .expect("the workflows")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("yml"))
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .expect("a name")
                .to_string();
            (name, std::fs::read_to_string(&path).expect("a workflow"))
        })
        .collect();
    found.sort();
    found
}

#[test]
fn every_workflow_job_fetches_the_repository_before_it_uses_a_local_action() {
    // A runner starts every job in an empty folder. `uses: ./.github/actions/x`
    // reads the action from that folder, so a local action as the first step,
    // the one meant to fetch the repository, finds nothing and the job fails
    // before it starts. Each job fetches with an inline script first; the
    // local actions come after it.
    let mut wrong = Vec::new();
    let mut fetches = Vec::new();
    let mut jobs = 0;
    for (file, text) in workflows() {
        for (job, steps) in workflow_jobs(&text) {
            jobs += 1;
            let fetch = steps.iter().position(|step| fetches_the_repository(step));
            let local = steps.iter().position(|step| {
                step_value(step, "uses").is_some_and(|uses| uses.starts_with("./"))
            });
            match (fetch, local) {
                (Some(fetch), Some(local)) if fetch < local => {}
                (Some(_), None) => {}
                (None, None) => wrong.push(format!("{file}: {job} never fetches the repository")),
                _ => wrong.push(format!(
                    "{file}: {job} uses a local action before it fetches the repository"
                )),
            }
            if let Some(fetch) = fetch {
                fetches.push((format!("{file}: {job}"), steps[fetch].clone()));
            }
        }
    }
    assert!(jobs >= 8, "the workflows were not read: {jobs} jobs");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    // One script, copied into every job: a fix to one copy is a fix to all.
    let (first, first_step) = &fetches[0];
    let script = step_script(first_step).expect("a script");
    for (job, step) in &fetches {
        assert_eq!(
            step_script(step).as_deref(),
            Some(script.as_str()),
            "{job} fetches with a different script from {first}"
        );
        assert_eq!(
            step_value(step, "shell"),
            Some("bash"),
            "{job}: bash, on Windows too"
        );
        assert_eq!(
            step_value(step, "GITHUB_TOKEN"),
            Some("${{ github.token }}"),
            "{job} does not hand the run's token to the fetch"
        );
        let depth = step_value(step, "FETCH_DEPTH");
        assert!(
            matches!(depth, Some("\"0\"") | Some("\"1\"")),
            "{job} says no FETCH_DEPTH of \"0\" or \"1\": {depth:?}"
        );
    }
    // The drill upgrades an earlier build, so it needs the history.
    let drill = fetches
        .iter()
        .find(|(job, _)| job == "self-host-drill.yml: drill")
        .expect("the drill fetches");
    assert_eq!(step_value(&drill.1, "FETCH_DEPTH"), Some("\"0\""));
}

/// A git command in a folder, with nothing of this machine's or of a commit
/// hook's git settings: a hook's GIT_DIR would point it at this repository.
fn hermetic(program: &str, dir: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.current_dir(dir);
    for (key, _) in std::env::vars() {
        if key.starts_with("GIT_") {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    command
}

/// Runs git in a folder and says what it printed.
fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = hermetic("git", dir).args(args).output().expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn the_fetch_script_of_the_workflows_checks_out_the_commit() {
    // The script every job starts with, taken out of the workflow and run the
    // way the runner runs it: in an empty folder, against a repository named
    // by GitHub's variables. A local bare repository stands in for GitHub.
    let (_, text) = workflows()
        .into_iter()
        .find(|(file, _)| file == "ci.yml")
        .expect("ci.yml");
    let jobs = workflow_jobs(&text);
    let script = jobs
        .iter()
        .flat_map(|(_, steps)| steps)
        .find(|step| fetches_the_repository(step))
        .and_then(|step| step_script(step))
        .expect("ci.yml fetches the repository with a script");

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let work = std::env::temp_dir().join(format!("xlarge-fetch-{}-{stamp}", std::process::id()));
    let origin = work.join("origin");
    let server = work.join("server");
    std::fs::create_dir_all(origin.join(".github/actions/rust")).expect("a folder");
    std::fs::create_dir_all(server.join("yerly")).expect("a folder");
    git_in(&origin, &["init", "-q", "."]);
    std::fs::write(
        origin.join(".github/actions/rust/action.yml"),
        "name: before\n",
    )
    .expect("a file");
    git_in(&origin, &["add", "."]);
    git_in(
        &origin,
        &["commit", "-q", "--no-gpg-sign", "-m", "earlier build"],
    );
    let earlier = git_in(&origin, &["rev-parse", "HEAD"]);
    git_in(&origin, &["tag", "v0.0.1"]);
    std::fs::write(
        origin.join(".github/actions/rust/action.yml"),
        "name: rust\n",
    )
    .expect("a file");
    git_in(
        &origin,
        &["commit", "-q", "--no-gpg-sign", "-am", "this build"],
    );
    let sha = git_in(&origin, &["rev-parse", "HEAD"]);
    git_in(
        &work,
        &["clone", "-q", "--bare", "origin", "server/yerly/xlarge.git"],
    );
    let script_file = work.join("fetch.sh");
    std::fs::write(&script_file, &script).expect("the script");
    // A stand-in for the run's credential, made here so no literal of one is
    // in the tree.
    let stand_in = format!("run-{stamp}-{}", std::process::id());

    for depth in ["1", "0"] {
        let job = work.join(format!("job-{depth}"));
        std::fs::create_dir_all(&job).expect("an empty folder");
        let out = hermetic("bash", &job)
            .arg(&script_file)
            .env("GITHUB_SERVER_URL", format!("file://{}", server.display()))
            .env("GITHUB_REPOSITORY", "yerly/xlarge")
            .env("GITHUB_SHA", &sha)
            .env("GITHUB_TOKEN", &stand_in)
            .env("FETCH_DEPTH", depth)
            .output()
            .expect("bash runs");
        assert!(
            out.status.success(),
            "the fetch at depth {depth} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(job.join(".github/actions/rust/action.yml")).ok(),
            Some("name: rust\n".to_string()),
            "depth {depth}: the local action is not in the checkout"
        );
        assert_eq!(git_in(&job, &["rev-parse", "HEAD"]), sha, "depth {depth}");
        let config = std::fs::read_to_string(job.join(".git/config")).expect("a git config");
        assert!(
            !config.contains(&stand_in) && !config.contains("extraheader"),
            "depth {depth}: the token was written to .git/config:\n{config}"
        );
        let history = hermetic("git", &job)
            .args(["cat-file", "-e", &format!("{earlier}^{{commit}}")])
            .output()
            .expect("git runs")
            .status
            .success();
        if depth == "1" {
            assert!(!history, "depth 1 fetched the history");
            assert_eq!(
                git_in(&job, &["rev-parse", "--is-shallow-repository"]),
                "true"
            );
        } else {
            assert!(
                history,
                "the full form has no earlier build to upgrade from"
            );
            assert_eq!(git_in(&job, &["rev-parse", "v0.0.1^{commit}"]), earlier);
        }
    }
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn the_changed_crates_step_finds_what_to_compare_with() {
    // The step that tests the crates a change touched, run as the runner runs
    // it (`bash -e`) up to the point where it knows the changed files. A new
    // repository's first commit has no parent: the step says so and ends
    // green, where `git diff HEAD^` would end the job.
    let (_, text) = workflows()
        .into_iter()
        .find(|(file, _)| file == "ci.yml")
        .expect("ci.yml");
    let jobs = workflow_jobs(&text);
    let script = jobs
        .iter()
        .flat_map(|(_, steps)| steps)
        .filter_map(|step| step_script(step))
        .find(|script| script.contains("git diff --name-only"))
        .expect("ci.yml compares the commit with its base");
    let (compare, _) = script
        .split_once("cargo metadata")
        .expect("the step maps the files to crates after it compares");

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let work = std::env::temp_dir().join(format!("xlarge-changed-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&work).expect("a folder");
    let script_file = work.join("compare.sh");
    std::fs::write(
        &script_file,
        format!("{compare}\necho 'on to the crates'\n"),
    )
    .expect("the script");

    // Two repositories standing in for GitHub: one commit, and two.
    let commit = |origin: &Path, name: &str| {
        std::fs::write(origin.join(name), "text\n").expect("a file");
        git_in(origin, &["add", "."]);
        git_in(origin, &["commit", "-q", "--no-gpg-sign", "-m", name]);
        git_in(origin, &["rev-parse", "HEAD"])
    };
    for name in ["one", "two"] {
        std::fs::create_dir_all(work.join(name)).expect("a folder");
        git_in(&work.join(name), &["init", "-q", "."]);
        // GitHub hands out any commit by its id.
        git_in(
            &work.join(name),
            &["config", "uploadpack.allowAnySHA1InWant", "true"],
        );
    }
    let only = commit(&work.join("one"), "first.txt");
    let first = commit(&work.join("two"), "first.txt");
    let second = commit(&work.join("two"), "second.txt");

    let run = |label: &str, origin: &str, sha: &str, base: Option<&str>| {
        let job = work.join(format!("job {label}"));
        std::fs::create_dir_all(&job).expect("an empty folder");
        let url = format!("file://{}", work.join(origin).display());
        git_in(&job, &["init", "-q", "."]);
        git_in(&job, &["remote", "add", "origin", &url]);
        git_in(&job, &["fetch", "-q", "--depth=1", "origin", sha]);
        git_in(&job, &["checkout", "-q", "--detach", "FETCH_HEAD"]);
        let mut step = hermetic("bash", &job);
        step.arg("-e").arg(&script_file).env("GITHUB_SHA", sha);
        match base {
            Some(base) => step.env("BASE", base),
            None => step.env_remove("BASE"),
        };
        let out = step.output().expect("bash runs");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        println!(
            "{label}: exit {:?}\n{said}{}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code(), said)
    };
    // What GitHub sends as `before` for the first push of a branch.
    let zero = "0".repeat(40);
    let root_zero = run("one commit, zero base", "one", &only, Some(&zero));
    let root_unset = run("one commit, no base", "one", &only, None);
    let parent_zero = run("two commits, zero base", "two", &second, Some(&zero));
    let parent_unset = run("two commits, no base", "two", &second, None);
    let named = run("two commits, base named", "two", &second, Some(&first));
    let _ = std::fs::remove_dir_all(&work);

    let no_parent = "this commit has no parent to compare with; \
                     clippy and rustfmt are the check for it\n";
    let since = |base: &str| format!("changed since {base}:\nsecond.txt\non to the crates\n");
    assert_eq!(root_zero, (Some(0), no_parent.to_string()));
    assert_eq!(parent_zero, (Some(0), since("HEAD^")));
    assert_eq!(named, (Some(0), since(&first)));
    assert_eq!(root_unset, (Some(0), no_parent.to_string()));
    assert_eq!(parent_unset, (Some(0), since("HEAD^")));
}

#[test]
fn a_change_runs_the_tests_that_read_the_file() {
    // The path check of ci.yml, run on one changed file at a time as the
    // runner runs it (`bash -e`), from the point where it knows the files.
    let (_, text) = workflows()
        .into_iter()
        .find(|(file, _)| file == "ci.yml")
        .expect("ci.yml");
    let jobs = workflow_jobs(&text);
    let script = jobs
        .iter()
        .flat_map(|(_, steps)| steps)
        .filter_map(|step| step_script(step))
        .find(|script| script.contains("git diff --name-only"))
        .expect("ci.yml compares the commit with its base");
    let (_, sorts) = script
        .split_once("cargo metadata --no-deps --format-version 1 > /dev/null\n")
        .expect("the step sorts the files after it reads the manifests");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let work = std::env::temp_dir().join(format!("xlarge-paths-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&work).expect("a folder");
    let answer = |changed: &str| {
        let output = work.join("output");
        std::fs::write(&output, "").expect("an output file");
        let status = hermetic("bash", &work)
            .args(["-e", "-c", sorts])
            .env("changed", changed)
            .env("GITHUB_OUTPUT", &output)
            .status()
            .expect("bash runs");
        assert!(status.success(), "{changed}: the path check failed");
        let said = std::fs::read_to_string(&output).expect("the output");
        said.lines().map(str::to_string).collect::<Vec<_>>()
    };
    // The file that changed, whether the Rust suite runs, whether the phone's does.
    let asked = [
        ("src/apps/phone/client/shell.ts", true, true),
        ("src/apps/phone/a2ui-nsh.rev", true, true),
        ("design/safir/tokens.json", true, true),
        ("stack.just", true, true),
        (".github/workflows/ci.yml", true, true),
        ("src/catalog/catalog.json", true, true),
        ("src/apps/web/src/write-key.ts", true, true),
        // Behind a file that already asks for the Rust suite.
        ("Cargo.toml\nsrc/apps/phone/client/shell.ts", true, true),
        ("src/apps/server/src/main.rs", true, false),
        // Files that tests read and nothing compiles.
        ("README.md", true, false),
        ("README.tr.md", true, false),
        ("CONTRIBUTING.md", true, false),
        ("docs/self-host.md", true, false),
        ("docs/invariants.md", true, false),
        ("deploy/README.md", true, false),
        ("deploy/docker-compose.yml", true, false),
        ("src/modules/stock/README.md", true, false),
        ("scripts/rehearse/self-host.sh", true, false),
        // Behind a file no test opens.
        ("changes/fixed-a-thing.md\ndocs/apps.md", true, false),
        ("changes/fixed-a-thing.md", false, false),
        ("docs/brand/mark.svg", false, false),
    ];
    let said: Vec<_> = asked.iter().map(|(path, ..)| answer(path)).collect();
    let _ = std::fs::remove_dir_all(&work);
    for ((path, suite, phone), said) in asked.iter().zip(said) {
        let wanted = [format!("suite={suite}"), format!("phone={phone}")];
        assert_eq!(said, wanted, "{path}");
    }

    let (_, phone) = jobs
        .iter()
        .find(|(job, _)| job == "phone")
        .expect("ci.yml has a job for the phone app");
    let position = |wanted: &str| {
        phone
            .iter()
            .position(|step| step.iter().any(|line| line.contains(wanted)))
            .unwrap_or_else(|| panic!("the phone job has no `{wanted}`"))
    };
    let checked = position("sha256sum --check");
    position("just phone-lint");
    assert!(checked < position("just phone-check"));
    assert!(checked < position("just phone-test"));

    // The summary job is the one a merge waits for.
    let (_, summary) = text.split_once("\n  tests:\n").expect("the summary job");
    let needs = summary
        .lines()
        .find(|line| line.trim_start().starts_with("needs:"))
        .expect("what the summary needs");
    assert!(needs.contains("phone"), "{needs}");
}

/// The Rust version `docs/upstream.toml` pins.
fn pinned_rust() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let upstream = std::fs::read_to_string(root.join("docs/upstream.toml")).expect("upstream.toml");
    let watched: toml::Value = toml::from_str(&upstream).expect("upstream.toml parses");
    watched["watch"]
        .as_array()
        .expect("things being watched")
        .iter()
        .find(|entry| entry["name"].as_str() == Some("rust"))
        .and_then(|entry| entry["pin"].as_str())
        .expect("rust is watched, with a pin")
        .to_string()
}

#[test]
fn the_rust_action_makes_every_later_step_use_the_pinned_rust() {
    // The action installed the pinned Rust and made it rustup's default, but
    // `rust-toolchain.toml` says `stable`, and rustup obeys that file over its
    // default. So every `cargo` after the action ran on whatever `stable`
    // meant on the day, not on the version the image and docs/upstream.toml
    // name. The action's own script is run here, with stand-ins for rustup,
    // rustc and cargo, the way a runner runs a composite step.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pin = pinned_rust();
    let action = std::fs::read_to_string(root.join(".github/actions/rust/action.yml"))
        .expect("the rust action");
    let lines: Vec<String> = action.lines().map(str::to_string).collect();
    let script = step_script(&lines).expect("the rust action runs a script");

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let work =
        std::env::temp_dir().join(format!("xlarge-rust-action-{}-{stamp}", std::process::id()));
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).expect("a folder for the stand-ins");
    // rustup writes down what it was asked. rustc answers the way rustup's
    // proxy does: RUSTUP_TOOLCHAIN first, else the `stable` of the toolchain
    // file, here a version that is not the pin; REPORT makes it name another.
    let stand_ins = [
        (
            "rustup",
            "#!/bin/sh\necho \"$*\" >> \"$WORK/rustup.log\"\n".to_string(),
        ),
        (
            "rustc",
            "#!/bin/sh\n\
             version=\"${REPORT:-${RUSTUP_TOOLCHAIN:-0.0.1}}\"\n\
             echo \"rustc $version (0000000 2026-01-01)\"\n"
                .to_string(),
        ),
        (
            "cargo",
            "#!/bin/sh\necho \"cargo ${RUSTUP_TOOLCHAIN:-0.0.1} (0000000 2026-01-01)\"\n"
                .to_string(),
        ),
    ];
    for (name, text) in &stand_ins {
        std::fs::write(bin.join(name), text).expect("a stand-in");
        let chmod = std::process::Command::new("chmod")
            .args(["+x", bin.join(name).to_str().expect("a path")])
            .status()
            .expect("chmod runs");
        assert!(chmod.success());
    }
    let script_file = work.join("rust.sh");
    std::fs::write(&script_file, &script).expect("the script");

    let run = |case: &str, report: &str| {
        let job = work.join(case);
        std::fs::create_dir_all(&job).expect("a job folder");
        let github_env = job.join("github_env");
        std::fs::write(&github_env, "").expect("the runner's env file");
        let mut command = std::process::Command::new("bash");
        command
            .args(["--noprofile", "--norc", "-eo", "pipefail"])
            .arg(&script_file)
            .current_dir(&job)
            // This test itself may run under a rustup proxy, which sets it.
            .env_remove("RUSTUP_TOOLCHAIN")
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            )
            .env("GITHUB_ENV", &github_env)
            .env("WORK", &job);
        if !report.is_empty() {
            command.env("REPORT", report);
        }
        let out = command.output().expect("bash runs");
        let env = std::fs::read_to_string(&github_env).expect("the runner's env file");
        let asked = std::fs::read_to_string(job.join("rustup.log")).unwrap_or_default();
        (out, env, asked)
    };

    let (out, env, asked) = run("pinned", "");
    assert!(
        out.status.success(),
        "the action failed with the pinned Rust: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        env.lines()
            .any(|line| line == format!("RUSTUP_TOOLCHAIN={pin}")),
        "the later steps are not told RUSTUP_TOOLCHAIN={pin}, so rust-toolchain.toml's \
         `stable` wins there; GITHUB_ENV holds:\n{env}"
    );
    let installed: Vec<&str> = asked
        .lines()
        .filter_map(|line| line.strip_prefix("toolchain install "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    assert_eq!(
        installed,
        vec![pin.as_str()],
        "the action installs another Rust than the pin; rustup was asked:\n{asked}"
    );

    let (out, _, _) = run("other", "0.0.2");
    assert!(
        !out.status.success(),
        "the action went on with rustc 0.0.2 while the pin is {pin}: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    let _ = std::fs::remove_dir_all(&work);
}

/// A version is a pre-release when a hyphen and a label follow MAJOR.MINOR.PATCH
/// (`2.0.0-rc.17`, `1.0.0-beta.2`). A leading `v`, `=`, `^` or `~` is set aside.
/// A `0.x` version is a stable line.
fn version_is_prerelease(version: &str) -> bool {
    let version = version.trim().trim_start_matches(['=', '^', '~']);
    let version = version.strip_prefix('v').unwrap_or(version);
    let Some((core, label)) = version.split_once('-') else {
        return false;
    };
    if label.is_empty() {
        return false;
    }
    let mut parts = core.split('.');
    for _ in 0..3 {
        let Some(part) = parts.next() else {
            return false;
        };
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
    }
    parts.next().is_none()
}

/// Pre-release versions declared directly in a package.json.
fn declared_prereleases(document: &serde_json::Value) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    for section in [
        "dependencies",
        "devDependencies",
        "optionalDependencies",
        "peerDependencies",
    ] {
        let Some(table) = document.get(section).and_then(|value| value.as_object()) else {
            continue;
        };
        for (name, version) in table {
            let Some(version) = version.as_str() else {
                continue;
            };
            if version_is_prerelease(version) {
                found.insert((name.clone(), version.to_string()));
            }
        }
    }
    found
}

/// Pre-release versions a package-lock.json actually resolved.
fn resolved_prereleases(document: &serde_json::Value) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    let packages = document
        .get("packages")
        .and_then(|value| value.as_object())
        .expect("package-lock.json lists packages");
    for (path, meta) in packages {
        let Some(version) = meta.get("version").and_then(|value| value.as_str()) else {
            continue;
        };
        if version_is_prerelease(version) {
            let name = path
                .rsplit_once("node_modules/")
                .map(|(_, name)| name)
                .unwrap_or(path);
            found.insert((name.to_string(), version.to_string()));
        }
    }
    found
}

/// Pre-release crate versions in a Cargo.lock.
fn crate_prereleases(document: &toml::Value) -> BTreeSet<(String, String)> {
    let mut found = BTreeSet::new();
    let packages = document
        .get("package")
        .and_then(|value| value.as_array())
        .expect("Cargo.lock lists packages");
    for package in packages {
        let Some(name) = package.get("name").and_then(|value| value.as_str()) else {
            continue;
        };
        let Some(version) = package.get("version").and_then(|value| value.as_str()) else {
            continue;
        };
        if version_is_prerelease(version) {
            found.insert((name.to_string(), version.to_string()));
        }
    }
    found
}

/// Every direct npm dependency is stable. Solid 2 left its prerelease line on
/// 2026-11-20, so the former exceptions are closed. The native compiler's
/// `@emnapi/core` and `@emnapi/runtime` 2.0.0-beta.2 are the only resolved
/// exceptions. A2UI is a specification, pinned at the published tag v1.0.
#[test]
fn the_only_prereleases_are_the_ones_this_product_names() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let web = root.join("src/apps/web");
    let package: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(web.join("package.json")).expect("package.json"),
    )
    .expect("package.json parses");
    let lock: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(web.join("package-lock.json")).expect("package-lock.json"),
    )
    .expect("package-lock.json parses");
    assert_eq!(
        declared_prereleases(&package),
        BTreeSet::new(),
        "a direct npm dependency is a pre-release"
    );
    assert_eq!(
        resolved_prereleases(&lock),
        BTreeSet::from([
            ("@emnapi/core".to_string(), "2.0.0-beta.2".to_string()),
            ("@emnapi/runtime".to_string(), "2.0.0-beta.2".to_string()),
        ]),
        "package-lock.json resolved a pre-release outside the native compiler's emnapi packages"
    );

    let upstream = std::fs::read_to_string(root.join("docs/upstream.toml")).expect("upstream.toml");
    let watched: toml::Value = toml::from_str(&upstream).expect("upstream.toml parses");
    let watch = watched["watch"].as_array().expect("things being watched");
    let a2ui = watch
        .iter()
        .find(|entry| entry["name"].as_str() == Some("a2ui"))
        .expect("a2ui is watched");
    let a2ui_pin = a2ui["pin"].as_str().expect("a2ui has a pin");
    assert!(
        !version_is_prerelease(a2ui_pin),
        "A2UI is a specification and its pin {a2ui_pin} is a published tag"
    );
    assert_ne!(
        a2ui.get("prereleases").and_then(|flag| flag.as_bool()),
        Some(true),
        "A2UI is a specification; docs/upstream.toml pins {a2ui_pin}"
    );
    let flagged: BTreeSet<&str> = watch
        .iter()
        .filter(|entry| entry.get("prereleases").and_then(|flag| flag.as_bool()) == Some(true))
        .map(|entry| entry["name"].as_str().expect("a watched name"))
        .collect();
    assert_eq!(
        flagged,
        BTreeSet::new(),
        "a stable dependency is still marked prereleases = true"
    );
    let chosen = [
        ("@solidjs/router", "2.0.0"),
        ("@solidjs/vite-plugin", "3.0.1"),
        ("@solidjs/web", "2.0.5"),
        ("solid-js", "2.0.5"),
    ];
    for (name, version) in chosen {
        let Some(entry) = watch
            .iter()
            .find(|entry| entry["name"].as_str() == Some(name))
        else {
            continue;
        };
        let pin = entry["pin"].as_str().unwrap_or("");
        assert_eq!(
            pin, version,
            "{name} is {version} in package.json and {pin} in docs/upstream.toml"
        );
    }
    for entry in watch {
        let name = entry["name"].as_str().expect("a watched name");
        let Some(pin) = entry.get("pin").and_then(|value| value.as_str()) else {
            continue;
        };
        if version_is_prerelease(pin) {
            assert!(
                chosen.iter().any(|(chosen_name, _)| *chosen_name == name),
                "{name} {pin} is a pre-release outside the Solid packages this product chooses"
            );
        }
    }

    let cargo_text = std::fs::read_to_string(root.join("Cargo.lock")).expect("Cargo.lock");
    let cargo: toml::Value = toml::from_str(&cargo_text).expect("Cargo.lock parses");
    let crates = crate_prereleases(&cargo);
    // webauthn-rs 0.6.3 selects this through crypto-glue 0.2.3 (spec 206).
    let webauthn = BTreeSet::from([("kbkdf".to_string(), "0.1.0-rc.1".to_string())]);
    assert_eq!(crates, webauthn, "an unnamed crate is a pre-release");
}

/// Every Markdown and Rust file a reader of this repository reads, outside the
/// folders that are somebody else's (`.references`), private (`brain`) or
/// retired (`.archive`).
fn prose_and_code() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the tree is readable") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if !name.starts_with('.')
                    && !matches!(
                        name,
                        "target" | "node_modules" | "brain" | "graphify-out" | "enterprise"
                    )
                {
                    stack.push(path);
                }
            } else if name.ends_with(".md") || name.ends_with(".rs") {
                out.push(path);
            }
        }
    }
    out
}

/// A decision that is promised is written `ADR **NNNN**`, and a number is
/// promised in one place only, and only while nobody has written that ADR.
/// Every other mention of an ADR by number points at one that exists or at one
/// promised.
///
/// Both failures happened while spec 003 was being written: the roadmap
/// promised 0010 and 0011, which were already phase-1 decisions, and the spec
/// gave 0016 to two different decisions — then 0015 to 0019 were written for
/// other things while the spec still promised 0015 and 0016.
#[test]
fn no_adr_number_is_promised_twice_or_already_taken() {
    let adr_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/adr");
    let written: std::collections::BTreeSet<String> = std::fs::read_dir(&adr_dir)
        .expect("docs/adr")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().to_string_lossy().to_string();
            (name.len() > 4 && name[..4].chars().all(|c| c.is_ascii_digit()))
                .then(|| name[..4].to_string())
        })
        .collect();
    assert!(written.len() >= 15, "only {} ADRs found", written.len());

    let number_after = |text: &str, at: usize| -> Option<String> {
        let digits: String = text[at..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        (digits.len() == 4).then_some(digits)
    };
    let mut promised: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    let mut mentioned: Vec<(String, String)> = Vec::new();
    for path in prose_and_code() {
        if path.starts_with(&adr_dir) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let shown = path.display().to_string();
        for (at, _) in text.match_indices("ADR **") {
            if let Some(n) = number_after(&text, at + "ADR **".len()) {
                promised.entry(n).or_default().push(shown.clone());
            }
        }
        for (at, _) in text.match_indices("ADR ") {
            if let Some(n) = number_after(&text, at + "ADR ".len()) {
                mentioned.push((n, shown.clone()));
            }
        }
    }

    let mut wrong = Vec::new();
    for (n, places) in &promised {
        if places.len() > 1 {
            wrong.push(format!(
                "ADR {n} is promised in {} places: {places:?}",
                places.len()
            ));
        }
        if written.contains(n) {
            wrong.push(format!(
                "ADR {n} is promised in {places:?} and already written for something; \
                 promise the next free number, or write it as a plain reference"
            ));
        }
    }
    for (n, place) in &mentioned {
        if !written.contains(n) && !promised.contains_key(n) {
            wrong.push(format!(
                "{place} mentions ADR {n}, which is neither written nor promised"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_filtered_cargo_run_needs_a_pass_and_a_successful_exit() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let empty = "test result: ok. 0 passed; 0 failed; 1 ignored";
    let one = "test result: ok. 1 passed; 0 failed; 0 ignored";
    for (report, status, expected) in [
        (String::new(), 0, false),
        (empty.to_string(), 0, false),
        (format!("{empty}\n{one}"), 0, true),
        (one.to_string(), 1, false),
    ] {
        let out = hermetic("bash", &root)
            .args([
                "-c",
                r#"cargo() { echo "$REPORT"; return "$STATUS"; }
                source scripts/test-nonempty.sh"#,
            ])
            .env("REPORT", &report)
            .env("STATUS", status.to_string())
            .output()
            .expect("bash runs the filter guard");
        assert_eq!(out.status.success(), expected, "{report}, exit {status}");
    }
}

#[test]
fn every_test_file_runs() {
    // Each crate's integration tests are one binary, `tests/it.rs`, but for
    // the few that need a process of their own, and its manifest says
    // `autotests = false` so cargo does not link another binary for every
    // file in `tests/` (each one links every dependency again; the folder of
    // build output had grown past 200 GB). The price is that cargo
    // no longer finds a new file: one that `it.rs` does not name as a module,
    // and that the manifest does not name as a binary of its own, compiles
    // nowhere and its tests pass by never running.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut wrong = Vec::new();
    let mut crates = 0;
    let mut stack = vec![src];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("the source tree is readable") {
            let path = entry.expect("an entry").path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // `enterprise` is the private checkout, with its own test layout.
            if path.is_dir() && !matches!(name, "target" | "node_modules" | "web" | "enterprise") {
                stack.push(path);
            }
        }
        let tests = dir.join("tests");
        let Ok(entries) = std::fs::read_dir(&tests) else {
            continue;
        };
        let files: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| name.ends_with(".rs"))
            .collect();
        if files.is_empty() || !dir.join("Cargo.toml").exists() {
            continue;
        }
        crates += 1;
        let shown = dir.display().to_string();
        let manifest: toml::Value =
            toml::from_str(&std::fs::read_to_string(dir.join("Cargo.toml")).expect("a manifest"))
                .expect("the manifest parses");
        if manifest["package"]
            .get("autotests")
            .and_then(toml::Value::as_bool)
            != Some(false)
        {
            wrong.push(format!("{shown}/Cargo.toml does not say autotests = false"));
        }
        let binaries: Vec<String> = manifest
            .get("test")
            .and_then(toml::Value::as_array)
            .map(|all| {
                all.iter()
                    .filter_map(|t| {
                        t.get("path")?
                            .as_str()?
                            .strip_prefix("tests/")
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A file is a module of `it.rs` only while `it.rs` is itself a binary;
        // a crate whose every file needs a process of its own has no `it.rs`.
        let it = if binaries.iter().any(|b| b == "it.rs") {
            std::fs::read_to_string(tests.join("it.rs")).unwrap_or_default()
        } else {
            String::new()
        };
        let modules: Vec<&str> = it
            .lines()
            .filter_map(|line| line.trim().strip_prefix("mod ")?.strip_suffix(';'))
            .collect();
        for file in &files {
            let stem = file.trim_end_matches(".rs");
            let named = binaries.contains(file) || modules.contains(&stem);
            if !named {
                wrong.push(format!("{shown}/tests/{file} is neither a module of tests/it.rs nor a [[test]] of its own"));
            }
            if binaries.contains(file) && modules.contains(&stem) && file != "it.rs" {
                wrong.push(format!("{shown}/tests/{file} runs twice: a module of tests/it.rs and a [[test]] of its own"));
            }
        }
    }
    assert!(
        crates > 20,
        "only {crates} crates with tests were found: the walk is wrong"
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Every place an outbox row is written names `script_depth`.
///
/// The column defaults to zero. A writer that leaves it out starts the next
/// script at depth zero, and a subscription to that event runs again, one
/// level deeper in work and no deeper in the count. The walk reads the
/// statement itself, so a new writer cannot forget the field.
#[test]
fn every_outbox_write_sets_script_depth() {
    let marker = "CREATE type::record('_outbox'";
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let kept = xlarge_platform::scan::without_its_tests(&text);
        for literal in xlarge_platform::scan::string_literals(&kept) {
            let mut rest = literal.text.as_str();
            while let Some(at) = rest.find(marker) {
                let window = &rest[at..];
                let end = window.find(';').unwrap_or(window.len());
                let piece = &window[..end];
                let shown = format!("{}:{}", path.display(), literal.line);
                if !piece.contains("script_depth") {
                    missing.push(format!("{shown} {piece}"));
                }
                found.push(shown);
                rest = &rest[at + marker.len()..];
            }
        }
    }
    assert!(
        found.len() >= 4,
        "the walk saw {} outbox writes, so it is not looking: {found:?}",
        found.len()
    );
    assert!(
        missing.is_empty(),
        "an outbox row is written without script_depth:\n{}",
        missing.join("\n")
    );
}

/// The lists a query works out with a closure over a parameter inside a
/// condition, as written: `WHERE id IN $ids.map(|$id| …)`, the same with
/// `array::map` or `filter`, behind IN, INSIDE and CONTAINS or in front of
/// them. A text that holds only a condition, to be joined to a query
/// elsewhere, is read as one.
///
/// A list made from the row's own fields is not one of them: it is another
/// list for every row. Neither is a list with no closure (`$rows.id`,
/// `array::distinct($ids)`). A list that reaches the condition through a hole
/// of the text (`IN {LIST}`) is not seen.
fn lists_worked_out_in_a_condition(surql: &str) -> Vec<String> {
    use xlarge_platform::scan::{Token, surql_tokens};

    let tokens = surql_tokens(surql);
    let word = |at: usize| match tokens.get(at) {
        Some(Token::Ident(word)) => word.to_ascii_uppercase(),
        _ => String::new(),
    };
    let mark = |at: usize| match tokens.get(at) {
        Some(Token::Punct(mark)) => mark.as_str(),
        _ => "",
    };
    let opens = |at: usize| matches!(mark(at), "(" | "[" | "{");
    let closes = |at: usize| matches!(mark(at), ")" | "]" | "}");
    let compares = |at: usize| {
        let word = word(at);
        word == "IN" || word.ends_with("INSIDE") || word.starts_with("CONTAINS")
    };
    // Where a list beside the operator ends, outside its own brackets.
    let ends = |at: usize| {
        matches!(mark(at), "," | ";" | "&" | "|" | "=" | "!=")
            || compares(at)
            || matches!(
                word(at).as_str(),
                "AND" | "OR" | "NOT" | "WHERE" | "ORDER" | "GROUP" | "LIMIT" | "RETURN"
            )
    };
    // A closure over a parameter: the first thing the list is made from.
    let worked_out = |from: usize, to: usize| {
        let closure = (from..to)
            .any(|at| mark(at) == "|" && matches!(tokens.get(at + 1), Some(Token::Param(_))));
        let source = (from..to).find(|&at| {
            matches!(tokens[at], Token::Param(_) | Token::Hole)
                || matches!(tokens[at], Token::Ident(_))
                    && mark(at + 1) != "::"
                    && (at == 0 || mark(at - 1) != "::")
                    // A cast, `<array<record>> $ids`, names a type.
                    && (at == 0 || mark(at - 1) != "<")
        });
        let over_a_parameter = source.is_some_and(|at| match &tokens[at] {
            Token::Param(name) => !matches!(name.split('.').next(), Some("this" | "parent")),
            _ => false,
        });
        closure && over_a_parameter
    };

    let mut found = Vec::new();
    // Whether each open bracket stands in a condition; the text itself first.
    let mut condition = vec![true];
    for at in 0..tokens.len() {
        let here = condition.last().copied().unwrap_or(false);
        if opens(at) {
            condition.push(here);
        } else if closes(at) {
            if condition.len() > 1 {
                condition.pop();
            }
        } else if word(at) == "WHERE" {
            *condition.last_mut().expect("the text itself") = true;
        } else if mark(at) == ";"
            || matches!(
                word(at).as_str(),
                "SELECT"
                    | "CREATE"
                    | "UPDATE"
                    | "UPSERT"
                    | "DELETE"
                    | "INSERT"
                    | "RELATE"
                    | "LET"
                    | "IF"
                    | "FOR"
                    | "THROW"
                    | "DEFINE"
            )
            || matches!(&tokens[at], Token::Ident(word)
                if matches!(word.as_str(), "ORDER" | "GROUP" | "LIMIT" | "RETURN" | "FETCH"))
        {
            *condition.last_mut().expect("the text itself") = false;
        }
        if !(here && compares(at)) {
            continue;
        }
        let mut depth = 0usize;
        let mut to = at + 1;
        while to < tokens.len() {
            if opens(to) {
                depth += 1;
            } else if closes(to) {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else if depth == 0 && ends(to) {
                break;
            }
            to += 1;
        }
        let mut from = at;
        while from > 0 {
            let before = from - 1;
            if closes(before) {
                depth += 1;
            } else if opens(before) {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else if depth == 0 && ends(before) {
                break;
            }
            from = before;
        }
        if worked_out(at + 1, to) || worked_out(from, at) {
            let shown: Vec<String> = tokens[from..to]
                .iter()
                .map(|token| match token {
                    Token::Ident(word) | Token::Number(word) | Token::Punct(word) => word.clone(),
                    Token::Param(name) => format!("${name}"),
                    Token::Str(text) => format!("'{text}'"),
                    Token::Hole => "{…}".to_string(),
                })
                .collect();
            found.push(shown.join(" "));
        }
    }
    found
}

/// A list worked out inside a condition is worked out again for every row the
/// query reads. Measured on SurrealDB 4.1.5, a store on disk, 3,000 ids over
/// 3,000 rows: seconds with `WHERE id IN $ids.map(|$id| …)`, hundredths of one
/// with the list in a `LET` first.
#[test]
fn a_list_in_a_condition_is_worked_out_before_the_query() {
    for bad in [
        "SELECT id FROM t WHERE id IN $ids.map(|$id| type::record('t', $id))",
        "SELECT id FROM t WHERE a = 1 AND b INSIDE array::map($ids, |$id| type::record('t', $id)) ORDER BY id",
        "SELECT id FROM t WHERE id NOT IN ($ids.filter(|$id| $id != NONE))",
        "SELECT id FROM t WHERE id IN array::distinct(array::map($ids ?? [], |$id| $id.x))",
        "SELECT id FROM t WHERE id IN <array<record>> $ids.map(|$id| $id.x)",
        "SELECT id FROM t WHERE $ids.map(|$id| type::record('t', $id)) CONTAINS id",
        "SELECT id FROM t WHERE tags CONTAINSANY $tags.map(|$tag| $tag.name)",
        "LET $x = (UPDATE t SET a = 1 WHERE id IN $ids.map(|$id| $id.x) AND a = NONE RETURN VALUE id);",
        "SELECT (SELECT id FROM u WHERE v IN $ids.map(|$id| $id.x)) AS u FROM t",
        "id IN $ids.map(|$id| type::record('t', $id))",
    ] {
        assert_eq!(lists_worked_out_in_a_condition(bad).len(), 1, "{bad}");
    }
    for good in [
        "LET $records = $ids.map(|$id| type::record('t', $id)); SELECT id FROM t WHERE id IN $records",
        "SELECT id FROM t WHERE id IN $rows.id AND b IN array::distinct($ids)",
        "SELECT id FROM t WHERE tags.map(|$tag| $tag.name) CONTAINS $name",
        "SELECT id FROM t WHERE array::len(object::entries(v).filter(|$e| $e[0] IN $keys)) > 0",
        "SELECT id FROM t WHERE $name IN $this.tags.map(|$tag| $tag.name)",
        "SELECT id, $ids.map(|$id| $id.x) AS x FROM t WHERE a IN $b ORDER BY id",
        "FOR $id IN $ids.map(|$id| $id.x) { CREATE t SET a = $id }",
    ] {
        assert!(lists_worked_out_in_a_condition(good).is_empty(), "{good}");
    }

    let mut found = Vec::new();
    let mut read = 0;
    for path in product_sources() {
        let text = std::fs::read_to_string(&path).expect("a source file");
        let kept = xlarge_platform::scan::without_its_tests(&text);
        for literal in xlarge_platform::scan::string_literals(&kept) {
            if !literal.text.contains('|') {
                continue;
            }
            read += 1;
            for list in lists_worked_out_in_a_condition(&literal.text) {
                found.push(format!("{}:{}: {list}", path.display(), literal.line));
            }
        }
    }
    assert!(read > 50, "only {read} texts were read: the walk is wrong");
    let mut schemas = 0;
    for path in product_schemas() {
        schemas += 1;
        let text = std::fs::read_to_string(&path).expect("a schema file");
        for list in lists_worked_out_in_a_condition(&text) {
            found.push(format!("{}: {list}", path.display()));
        }
    }
    assert!(
        schemas > 20,
        "only {schemas} schemas were read: the walk is wrong"
    );
    assert!(
        found.is_empty(),
        "these lists are worked out again for every row the query reads. Work each \
         out once, before the query, and give it a name:\n  \
         LET $records = $ids.map(|$id| type::record('employees', $id));\n  \
         SELECT … FROM employees WHERE id IN $records;\n\
         The LET is a statement: the answer is then `take(1)`, and `.check()` before it \
         keeps a refused id an error. A plain list lets the database read by an index, so \
         say ORDER BY where the order of the rows matters:\n{}",
        found.join("\n")
    );
}

/// `node_modules` is never tracked, and neither is a symlink whose target
/// leaves its own folder. A trailing slash in `.gitignore` ignores a
/// directory and still accepts a symlink of that name; the name alone ignores
/// both. A worker once committed `src/apps/web/node_modules` as a link to
/// another folder on the machine.
#[test]
fn node_modules_and_a_symlink_into_another_folder_are_never_tracked() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root");
    let ignore = std::fs::read_to_string(root.join(".gitignore")).expect(".gitignore");
    assert!(
        ignore.lines().any(|line| line.trim() == "node_modules"),
        ".gitignore must name node_modules with no trailing slash"
    );

    let listed = std::process::Command::new("git")
        .args(["ls-files", "-s", "-z"])
        .current_dir(&root)
        .output()
        .expect("git ls-files");
    assert!(
        listed.status.success(),
        "git ls-files: {}",
        String::from_utf8_lossy(&listed.stderr)
    );
    let mut wrong = Vec::new();
    for entry in listed.stdout.split(|byte| *byte == 0) {
        if entry.is_empty() {
            continue;
        }
        let entry = String::from_utf8_lossy(entry);
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split_whitespace();
        let mode = parts.next().unwrap_or("");
        let hash = parts.next().unwrap_or("");
        if path.split('/').any(|part| part == "node_modules") {
            wrong.push(format!("tracked node_modules: {path}"));
        }
        if mode != "120000" {
            continue;
        }
        let shown = std::process::Command::new("git")
            .args(["cat-file", "-p", hash])
            .current_dir(&root)
            .output()
            .expect("git cat-file");
        assert!(
            shown.status.success(),
            "git cat-file {hash}: {}",
            String::from_utf8_lossy(&shown.stderr)
        );
        let target = String::from_utf8_lossy(&shown.stdout);
        let target = target.trim_end_matches(['\n', '\r']);
        // A link to a name in the same folder stays. Anything else is another folder.
        if target.starts_with('/')
            || target.contains("..")
            || target.contains('/')
            || target.contains('\\')
        {
            wrong.push(format!("{path} -> {target}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "the tree tracks node_modules or a symlink into another folder:\n{}",
        wrong.join("\n")
    );
}

/// The highest Node 22 minimum of the web client's locked packages that are
/// not optional, as `22.12`. An optional package (a wasm32 build, say) is
/// left out: npm skips it where it does not fit.
fn locked_node_22_floor(lock: &serde_json::Value) -> (u64, u64) {
    let packages = lock["packages"]
        .as_object()
        .expect("the lockfile's packages");
    let mut floor = None;
    for package in packages.values() {
        if package["optional"].as_bool() == Some(true) {
            continue;
        }
        let Some(range) = package["engines"]["node"].as_str() else {
            continue;
        };
        for alternative in range.split("||") {
            let version = alternative
                .trim()
                .trim_start_matches(['>', '=', '^', '~', ' ']);
            let numbers = version_of(version);
            if numbers.first() == Some(&22) {
                let minor = numbers.get(1).copied().unwrap_or(0);
                floor = Some(floor.map_or(minor, |highest: u64| highest.max(minor)));
            }
        }
    }
    let minor = floor.expect("a locked package names a Node 22 minimum");
    (22, minor)
}

/// The lines of `text` from the first that starts, trimmed, with `first` to
/// the next one at the same indent that is `last`, the indent taken off.
fn block_between(text: &str, first: &str, last: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.trim_start().starts_with(first))
        .unwrap_or_else(|| panic!("a line starting with {first:?}"));
    let indent = lines[start].len() - lines[start].trim_start().len();
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.len() - line.trim_start().len() == indent && line.trim() == last)
        .map(|offset| start + 1 + offset)
        .unwrap_or_else(|| panic!("the {last:?} that ends {first:?}"));
    lines[start..=end]
        .iter()
        .map(|line| line.get(indent..).unwrap_or("").to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The script of the composite action's one `run: |` step, its indent taken off.
fn action_script(action: &str) -> String {
    let lines: Vec<&str> = action.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.trim() == "run: |")
        .expect("the action runs a script")
        + 1;
    let indent = lines[start].len() - lines[start].trim_start().len();
    lines[start..]
        .iter()
        .take_while(|line| line.trim().is_empty() || line.len() - line.trim_start().len() >= indent)
        .map(|line| line.get(indent..).unwrap_or("").to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The contributor check and CI's node action took any Node
/// 22 while the locked web client needs 22.12 (`@axe-core/playwright`, vite):
/// on 22.11 the check passed and `npm ci` then refused the lockfile. The
/// floor is read from the lockfile, so a new lock that moves it fails here.
#[test]
fn the_contributor_check_and_ci_ask_for_the_node_the_locked_web_client_needs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |path: &str| {
        std::fs::read_to_string(root.join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
    };
    let lock: serde_json::Value =
        serde_json::from_str(&read("src/apps/web/package-lock.json")).expect("the lockfile");
    let (major, minor) = locked_node_22_floor(&lock);
    let floor = format!("{major}.{minor}");
    let justfile = read("Justfile");
    let action = read(".github/actions/node/action.yml");
    let mut wrong = Vec::new();
    for (path, text) in [
        ("Justfile", justfile.as_str()),
        (".github/actions/node/action.yml", action.as_str()),
        ("README.md", read("README.md").as_str()),
        ("CONTRIBUTING.md", read("CONTRIBUTING.md").as_str()),
    ] {
        let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !words.contains(&format!("{floor} or newer")) {
            wrong.push(format!(
                "{path} must say Node {floor} or newer, the lockfile's floor"
            ));
        }
    }

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let work =
        std::env::temp_dir().join(format!("xlarge-node-floor-{}-{stamp}", std::process::id()));
    let bin = work.join("bin");
    std::fs::create_dir_all(&bin).expect("a folder for the stand-in");
    std::fs::write(bin.join("node"), "#!/bin/sh\necho \"v$NODE_SAYS\"\n").expect("the stand-in");
    let chmod = std::process::Command::new("chmod")
        .args(["+x", bin.join("node").to_str().expect("a path")])
        .status()
        .expect("chmod runs");
    assert!(chmod.success());

    // The recipe's own version test, between `missing=0` and its verdict.
    let recipe = justfile
        .split("\ncontributor-check:")
        .nth(1)
        .expect("the contributor-check recipe");
    let check = format!(
        "missing=0\n{}\n[ \"$missing\" -eq 0 ]\n",
        block_between(recipe, "if command -v node", "fi")
    );
    let script = action_script(&action);
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let run = |script: &str, version: &str| {
        std::process::Command::new("bash")
            .args(["-c", script])
            .env("PATH", &path)
            .env("NODE_SAYS", version)
            .env("GITHUB_PATH", work.join("github_path"))
            .output()
            .expect("bash runs")
    };
    let too_old = format!("{major}.{}.0", minor.saturating_sub(1));
    let enough = format!("{major}.{minor}.0");
    for (what, script) in [
        ("the contributor check", &check),
        ("the node action", &script),
    ] {
        for version in [too_old.as_str(), "20.19.0"] {
            if run(script, version).status.success() {
                wrong.push(format!("{what} takes node {version}"));
            }
        }
        for version in [enough.as_str(), "22.13.1", "23.0.0", "24.1.2"] {
            let new = run(script, version);
            if !new.status.success() {
                wrong.push(format!(
                    "{what} refuses node {version}: {}{}",
                    String::from_utf8_lossy(&new.stdout),
                    String::from_utf8_lossy(&new.stderr)
                ));
            }
        }
    }
    std::fs::remove_dir_all(&work).ok();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Compose mounts a secret file with the owner and the mode it has on the
/// machine, and the database and the server run as users of their own. On Linux
/// a 0600 file stopped the database at `Permission denied`, so the files are
/// 0644 and the 0700 folder around them keeps other local users out. Every place
/// that makes them says both.
#[test]
fn the_guides_and_the_drills_make_secret_files_the_containers_can_read() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut wrong = Vec::new();
    for (path, folder, files) in [
        ("README.md", "deploy/secrets", "deploy/secrets/*"),
        ("README.tr.md", "deploy/secrets", "deploy/secrets/*"),
        ("deploy/README.md", "deploy/secrets", "deploy/secrets/*"),
        ("docs/self-host.md", "deploy/secrets", "deploy/secrets/*"),
        (
            "scripts/rehearse/self-host.sh",
            "\"$WORK/secrets\"",
            "\"$WORK\"/secrets/*",
        ),
        (
            "scripts/rehearse/docker.sh",
            "\"$WORK/secrets\"",
            "\"$WORK\"/secrets/*",
        ),
    ] {
        let text = std::fs::read_to_string(root.join(path)).expect(path);
        let modes: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|line| line.starts_with("chmod ") && line.contains("/secrets"))
            .collect();
        let expected = [format!("chmod 700 {folder}"), format!("chmod 644 {files}")];
        if modes != expected {
            wrong.push(format!("{path}: {modes:?}, not {expected:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_changelog_fold_appends_each_entry_once_in_filename_order() {
    use std::fs;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_nanos();
    let work =
        std::env::temp_dir().join(format!("xlarge-changelog-{}-{stamp}", std::process::id()));
    let changes = work.join("changes");
    fs::create_dir_all(&changes).expect("a changes folder");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/changelog-fold.sh");
    let fold = || {
        hermetic("bash", &work)
            .arg(&script)
            .output()
            .expect("bash runs")
    };
    let log = work.join("CHANGELOG.md");
    let original =
        "## [0.1.0] - unreleased\n\n### Added\n\n- Old\n\n### Fixed\n\n- Earlier\n\n[0.1.0]: link";
    fs::write(&log, original).expect("write the changelog");
    fs::write(changes.join("added-z.md"), "- Last\n").expect("write the entry");
    fs::write(changes.join("added-a.md"), "- First\n  continued\n").expect("write the entry");
    fs::write(changes.join("fixed-a.md"), "- Repair").expect("write the entry");

    let result = fold();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(String::from_utf8_lossy(&result.stdout).contains("fixed-a.md"));
    let expected = original
        .replace("- Old", "- Old\n- First\n  continued\n- Last")
        .replace("- Earlier", "- Earlier\n- Repair");
    assert_eq!(fs::read_to_string(&log).expect("the changelog"), expected);
    assert!(
        fs::read_dir(&changes)
            .expect("the changes folder")
            .next()
            .is_none()
    );
    assert!(fold().status.success());
    assert_eq!(fs::read_to_string(&log).expect("the changelog"), expected);

    fs::write(changes.join("added-ok.md"), "- Keep me\n").expect("write the entry");
    for (name, entry) in [("wrong.md", "- Bad name\n"), ("fixed-b.md", "No bullet\n")] {
        let bad = changes.join(name);
        fs::write(&bad, entry).expect("write the entry");
        assert!(!fold().status.success());
        assert_eq!(fs::read_to_string(&log).expect("the changelog"), expected);
        assert!(changes.join("added-ok.md").exists());
        fs::remove_file(bad).expect("remove the invalid entry");
    }
    fs::remove_dir_all(work).expect("remove the test folder");
}

/// The files of the server and its door that open a workspace's database with
/// nothing closed, each with what it does there. A read-only module can be
/// written through such a handle, so none of these writes in one for whoever
/// is outside: a door that does opens a `Ctx`, or `context::for_a_visitor`.
const OPENS_WITH_NOTHING_CLOSED: [(&str, &str); 18] = [
    ("server/src/admin/auditing.rs", "the operator's own command"),
    ("server/src/admin/backups.rs", "the operator's own command"),
    ("server/src/admin/tenants.rs", "the operator's own command"),
    ("server/src/admin/users.rs", "the operator's own command"),
    (
        "server/src/background.rs",
        "declares the platform's jobs and builds the search index",
    ),
    ("server/src/company.rs", "the console: counts and people"),
    (
        "server/src/connector.rs",
        "reads whether the connector is open",
    ),
    ("server/src/demo.rs", "makes and seeds a demo workspace"),
    (
        "server/src/demo/pool.rs",
        "takes a demo workspace that was made ahead",
    ),
    (
        "server/src/eval148/seeding.rs",
        "seeds a workspace to measure with",
    ),
    (
        "server/src/instrument_door.rs",
        "reads whose key it is; the readings go through a `Ctx`",
    ),
    (
        "server/src/pay.rs",
        "writes the audit line of a card payment",
    ),
    (
        "server/src/sign_up.rs",
        "makes the owner of a new workspace",
    ),
    (
        "server/src/trial.rs",
        "reads the chain for the most used app",
    ),
    ("door/src/company.rs", "the console: support conversations"),
    ("door/src/http/export.rs", "reads for an export"),
    ("door/src/jobs.rs", "declares the drain of the outbox"),
    ("door/src/workspaces.rs", "reads who is signed in"),
];

/// The doors that write in a module although it is read-only, each with why.
const HEARD_WHILE_READ_ONLY: [(&str, &str, &str); 6] = [
    (
        "server/src/iyzico_door.rs",
        "still_writing_in(\"payment\")",
        "the customer has paid, whether iyzico's server or their browser says so",
    ),
    (
        "server/src/paytr_door.rs",
        "still_writing_in(\"payment\")",
        "the customer has paid, and a provider that is refused asks again and again",
    ),
    (
        "server/src/modules/wiring.rs",
        "hears_while_read_only(\"payment.iyzico_webhook\")",
        "the same, for a notice that is an action",
    ),
    (
        "server/src/unsubscribe.rs",
        "still_writing_in(\"campaigns\")",
        "a person may stop the mails whatever the business pays for",
    ),
    (
        "server/src/site/account.rs",
        "still_writing_in(\"website\")",
        "a person may stop the newsletter whatever the business pays for",
    ),
    (
        "server/src/site/pages.rs",
        "still_writing_in(\"website\")",
        "a visitor's answer about cookies is kept as it was given",
    ),
];

/// Every way of making a context closes the read-only modules, and a public
/// page takes `for_a_visitor`. What is left is a door that takes the open
/// handle by itself, or that opens a module it should not: both are named here.
#[test]
fn no_door_writes_in_a_read_only_module_without_being_named() {
    let mut open = BTreeSet::new();
    let mut heard = Vec::new();
    // Inside the tree: a checkout in a folder named for a walk is no walk.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for path in product_sources() {
        let inside = path.strip_prefix(&root).expect("a file of the tree");
        let name = format!("/{}", inside.to_string_lossy().replace('\\', "/"));
        if name.contains("/fixtures/") || name.contains("walk") || name.ends_with("tests.rs") {
            continue;
        }
        let whole = std::fs::read_to_string(&path).expect("a source file");
        // Its tests come last.
        let text = whole
            .split("#[cfg(test)]\nmod tests {")
            .next()
            .unwrap_or_default();
        for call in [".still_writing_in(", ".hears_while_read_only("] {
            for (at, _) in text.match_indices(call) {
                let said: String = text[at + 1..].chars().take(80).collect();
                heard.push((name.clone(), said));
            }
        }
        if !name.contains("/server/src/") && !name.contains("/door/src/") {
            continue;
        }
        if text.match_indices(".tenant(").any(|(at, _)| {
            let before = text[..at].trim_end();
            before.ends_with("db") || before.ends_with("db()")
        }) {
            open.insert(name);
        }
    }
    let unnamed: Vec<_> = open
        .iter()
        .filter(|name| {
            !OPENS_WITH_NOTHING_CLOSED
                .iter()
                .any(|(file, _)| name.ends_with(file))
        })
        .collect();
    assert!(
        unnamed.is_empty(),
        "these open a workspace with nothing closed; use a Ctx or for_a_visitor: {unnamed:#?}"
    );
    let gone: Vec<_> = OPENS_WITH_NOTHING_CLOSED
        .iter()
        .filter(|(file, _)| !open.iter().any(|name| name.ends_with(file)))
        .collect();
    assert!(gone.is_empty(), "named and no longer there: {gone:#?}");

    let unnamed: Vec<_> = heard
        .iter()
        .filter(|(name, said)| {
            !HEARD_WHILE_READ_ONLY
                .iter()
                .any(|(file, call, _)| name.ends_with(file) && said.starts_with(call))
        })
        .collect();
    assert!(
        unnamed.is_empty(),
        "these write in a module that is read-only; name them with why: {unnamed:#?}"
    );
    for (file, call, _) in HEARD_WHILE_READ_ONLY {
        assert!(
            heard
                .iter()
                .any(|(name, said)| name.ends_with(file) && said.starts_with(call)),
            "{file} no longer has {call}"
        );
    }
}
