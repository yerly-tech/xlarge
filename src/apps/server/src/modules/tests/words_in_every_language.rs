#![cfg(test)]
//! Every code, series, example, refusal and audit entry has words in every language.

use super::*;

/// Every code the product can answer with, found by reading the source the
/// way a person auditing it would: every refusal constructed in Rust, and
/// every code a schema throws.
fn every_code() -> BTreeSet<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut codes = BTreeSet::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                // `benches` beside `tests`: a benchmark's fake module says
                // things no person is ever shown, and a dictionary that
                // had to carry them would be words nobody reads.
                // `enterprise` is the private checkout (spec 097). Its codes are
                // not this build's dictionary.
                if !matches!(
                    name,
                    "node_modules"
                        | "target"
                        | "dist"
                        | "tests"
                        | "benches"
                        | "_template"
                        | "enterprise"
                ) {
                    stack.push(path);
                }
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if name.ends_with(".rs") {
                for constructor in [
                    "AppError::new(\"",
                    "AppError::not_found(\"",
                    "AppError::conflict(\"",
                    "AppError::forbidden(\"",
                    "AppError::gone(\"",
                    "AppError::internal(\"",
                    "AppError::unauthorized(\"",
                    "AppError::too_many(\"",
                ] {
                    for piece in text.split(constructor).skip(1) {
                        if let Some(code) = piece.split('"').next()
                            && code.contains('.')
                            && !code.contains(' ')
                        {
                            codes.insert(code.to_string());
                        }
                    }
                }
            } else if name.ends_with(".surql") {
                for piece in text.split("\"code\":\"").skip(1) {
                    if let Some(code) = piece.split('"').next() {
                        codes.insert(code.to_string());
                    }
                }
            }
        }
    }
    codes
}

/// Every number series a module numbers from has a name in every language
/// (spec 133): the owner's screen of series shows `<module>.series.<rest>`,
/// and a key with no words would be shown as the key. Read from the modules'
/// source, where a series is named: a `…SERIES` or `CODES` constant, a
/// `series::taking("…")`, or a kind's series and prefix, `=> Some(("…", "…"))`.
#[test]
fn every_number_series_has_a_name_in_every_language() {
    use std::path::Path;
    let modules = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../modules");
    let mut keys: BTreeSet<String> = BTreeSet::new();
    for module in std::fs::read_dir(&modules).expect("the modules") {
        let folder = module.expect("a module").path();
        let Some(name) = folder.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(files) = std::fs::read_dir(folder.join("src")) else {
            continue;
        };
        for file in files {
            let path = file.expect("a file").path();
            let Ok(mut text) = std::fs::read_to_string(&path) else {
                continue;
            };
            // A file split into a root and its `<stem>/` folder reads as one.
            if let Ok(parts) = std::fs::read_dir(path.with_extension("")) {
                for part in parts {
                    let part = part.expect("a file").path();
                    if let Ok(more) = std::fs::read_to_string(&part) {
                        text.push_str(&more);
                    }
                }
            }
            if !text.contains("series::") {
                continue;
            }
            for line in text.lines().filter(|line| {
                line.contains("SERIES")
                    || line.contains("CODES")
                    || line.contains("series::taking(\"")
                    || line.contains("=> Some((\"")
            }) {
                for literal in line.split('"').skip(1).step_by(2) {
                    let ours = literal
                        .strip_prefix(name)
                        .and_then(|rest| rest.strip_prefix('.'))
                        .is_some_and(|rest| {
                            !rest.is_empty()
                                && rest.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_')
                        });
                    if ours {
                        keys.insert(literal.to_string());
                    }
                }
            }
        }
    }
    assert!(
        keys.len() >= 38 && keys.contains("invoice.earsiv") && keys.contains("sales.quote"),
        "the scan missed the series it knows of: {keys:?}"
    );
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = super::dictionary(language).expect("a dictionary");
        let missing: Vec<String> = keys
            .iter()
            .map(|key| {
                let (module, rest) = key.split_once('.').expect("a module's key");
                format!("{module}.series.{rest}")
            })
            .filter(|code| words.get(code.as_str()).is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "{language} has no name for these number series: {missing:#?}"
        );
    }
}

/// An example a box shows before anything is typed is in the reader's
/// language when it is words.
///
/// About twenty were English sentences in Turkish forms — "Lab 2", "The
/// container arrived broken" — because an `example` is shown as it is
/// written (spec 007). Words are a dictionary code now, like every other
/// word on a screen. What reads the same in every language — a code like
/// `BAL-01`, a date, a number, `pH` — is written out, and this is what
/// tells the two apart: two small letters in a row, or a letter outside
/// ASCII, are words.
#[test]
fn every_example_in_words_is_in_the_readers_language() {
    let mut written = Vec::new();
    for (surface, text) in super::surfaces() {
        let table: toml::Table = toml::from_str(text).expect("a surface is TOML");
        let mut examples = Vec::new();
        collect_examples(&toml::Value::Table(table), &mut examples);
        for example in examples {
            let words = example
                .as_bytes()
                .windows(2)
                .any(|pair| pair.iter().all(u8::is_ascii_lowercase))
                || example
                    .chars()
                    .any(|ch| ch.is_alphabetic() && !ch.is_ascii());
            if words && !is_a_code(&example) {
                written.push(format!("{surface}: {example:?}"));
            }
        }
    }
    assert!(
        written.is_empty(),
        "these examples are words written out, and are shown as written to a reader \
             of any language; make each a code (`<module>.example.<field>`) with words in \
             every dictionary: {written:#?}"
    );
}

fn collect_examples(value: &toml::Value, into: &mut Vec<String>) {
    match value {
        toml::Value::Table(table) => {
            for (key, inner) in table {
                if key == "example"
                    && let toml::Value::String(example) = inner
                {
                    into.push(example.clone());
                }
                collect_examples(inner, into);
            }
        }
        toml::Value::Array(items) => {
            for item in items {
                collect_examples(item, into);
            }
        }
        _ => {}
    }
}

#[test]
fn every_code_the_product_can_answer_with_has_words_in_every_language() {
    // A code with no words is shown to a person as the code itself, which is
    // the one thing the error contract exists to prevent. The audit found
    // thirty of them; this is what stops the thirty-first.
    let codes = every_code();
    assert!(
        codes.len() > 40,
        "the scan found suspiciously few codes: {}",
        codes.len()
    );
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = super::dictionary(language).expect("a dictionary");
        let missing: Vec<&String> = codes
            .iter()
            .filter(|code| words.get(code.as_str()).is_none())
            .collect();
        assert!(
            missing.is_empty(),
            "{language} has no words for: {missing:#?}"
        );
    }
}

/// A schema `THROW` sends every value its sentence names (spec 145 F3 i18n
/// finding 2). The screen fills a missing one with `…`, so "the last reading
/// is … km" tells nobody what to type. The words are the English dictionary;
/// the values are the `params` of that `THROW`, including a `LET` it splices in.
#[test]
fn a_schema_refusal_sends_every_value_its_words_name() {
    use std::path::Path;
    let words = super::dictionary("en").expect("the dictionary");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut missed = Vec::new();
    let mut seen = 0;
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if !matches!(
                    name,
                    "node_modules" | "target" | "dist" | "tests" | "benches" | "enterprise"
                ) {
                    stack.push(path);
                }
                continue;
            }
            if name != "schema.surql" && !name.ends_with(".surql") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let mut rest = text.as_str();
            while let Some(at) = rest.find("\"code\":\"") {
                let after = &rest[at + "\"code\":\"".len()..];
                let Some(code) = after.split('"').next() else {
                    break;
                };
                let throw_at = rest[..at].rfind("THROW").unwrap_or(at);
                let tail = &rest[at..];
                let end = tail.find(';').unwrap_or(tail.len().min(800));
                let window = lets_named(&text, &rest[throw_at..at + end]);
                if let Some(sentence) = words.get(code).and_then(|value| value.as_str()) {
                    let holes = named_holes(sentence);
                    if !holes.is_empty() {
                        seen += 1;
                        let keys = param_keys(&window);
                        let absent: Vec<&String> = holes
                            .iter()
                            .filter(|hole| !keys.as_ref().is_some_and(|keys| keys.contains(*hole)))
                            .collect();
                        if !absent.is_empty() {
                            missed.push(format!(
                                "{}: {code} promises {absent:?} and the THROW does not send them",
                                path.display()
                            ));
                        }
                    }
                }
                rest = &after[code.len()..];
            }
        }
    }
    assert!(
        seen > 14,
        "the scan found {seen} schema refusals with holes; it is reading the wrong files"
    );
    assert!(missed.is_empty(), "{}", missed.join("\n"));
    // The race on a vehicle log never reaches the schema event: the guarded
    // update matches nothing and this query throws on its own (finding 2).
    let fleet = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../modules/vehicles/src/fleet.rs"),
    )
    .expect("the fleet");
    assert!(
        fleet.contains("vehicles.odometer_back") && fleet.contains("\"last\""),
        "a raced log throws vehicles.odometer_back without the last reading"
    );
}

/// `{name}` holes in a dictionary sentence, in the order they are written.
fn named_holes(sentence: &str) -> Vec<String> {
    let mut holes = Vec::new();
    let mut rest = sentence;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            break;
        };
        let name = &after[..end];
        if !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            holes.push(name.to_string());
        }
        rest = &after[end + 1..];
    }
    holes
}

/// A window with each spliced `+ $name` replaced by that `LET`'s body, so a
/// param built in the `LET` (stock's `$short`) is visible after `"params"`.
/// `$name.field` is left alone: that is a column, not a spliced value.
fn lets_named(text: &str, window: &str) -> String {
    let mut out = String::new();
    let mut rest = window;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let end = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        let name = &after[..end];
        let field = after[end..].starts_with('.');
        if !name.is_empty()
            && !field
            && let Some(def) = text.find(&format!("LET ${name} ="))
        {
            let body = &text[def + format!("LET ${name} =").len()..];
            let stop = body.find(';').unwrap_or(body.len().min(2000));
            out.push_str(&body[..stop]);
        } else {
            out.push('$');
            out.push_str(name);
        }
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// The keys of a THROW's `params` object, as the source writes them.
fn param_keys(window: &str) -> Option<std::collections::BTreeSet<String>> {
    let at = window.find("\"params\"")?;
    let body = &window[at + "\"params\"".len()..];
    let mut keys = std::collections::BTreeSet::new();
    let mut rest = body;
    while let Some(start) = rest.find('"') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('"') else {
            break;
        };
        let key = &after[..end];
        let following = after[end + 1..].trim_start();
        if !key.is_empty()
            && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && following.starts_with(':')
        {
            keys.insert(key.to_string());
        }
        rest = &after[end + 1..];
    }
    Some(keys)
}

/// A Rust refusal sends every value its sentence names (spec 145 F3 i18n
/// finding 3). The screen fills a missing one with `…`, and a value sent
/// under a different name is the same hole: `{category}` is not filled by
/// `id`.
#[test]
fn a_rust_refusal_sends_every_value_its_words_name() {
    use std::path::Path;
    let words = super::dictionary("en").expect("the dictionary");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sites = [
        (
            "modules/equipment/src/bookings.rs",
            "equipment.no_such_equipment",
        ),
        (
            "modules/campaigns/src/sending.rs",
            "campaigns.not_an_address",
        ),
        (
            "modules/campaigns/src/sending/consent.rs",
            "campaigns.not_an_address",
        ),
        ("modules/ohs/src/incidents.rs", "ohs.no_such_person"),
        (
            "modules/manufacturing/src/planning.rs",
            "manufacturing.no_such_product",
        ),
        ("modules/dealers/src/cards.rs", "dealers.not_in_catalog"),
        ("platform/src/actions/people.rs", "identity.no_such_module"),
        ("door/src/access.rs", "identity.no_such_module"),
        (
            "modules/assets/src/categories.rs",
            "assets.no_such_category",
        ),
        (
            "modules/expense/src/categories.rs",
            "expense.no_such_category",
        ),
        ("modules/payroll/src/runs.rs", "payroll.rates_missing"),
        ("modules/sales/src/matrix.rs", "sales.no_such_product"),
        ("modules/sales/src/combos.rs", "sales.no_such_product"),
    ];
    let mut missed = Vec::new();
    for (path, code) in sites {
        let text = std::fs::read_to_string(root.join(path)).unwrap_or_default();
        let sentence = words
            .get(code)
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let holes = named_holes(sentence);
        assert!(
            !holes.is_empty() && !text.is_empty(),
            "{path} / {code}: the file or the sentence is missing"
        );
        let calls = error_calls(&text, code);
        if calls.is_empty() {
            missed.push(format!("{path}: nothing builds {code}"));
            continue;
        }
        for call in calls {
            let absent: Vec<&String> = holes
                .iter()
                .filter(|hole| !call.contains(&format!(".with(\"{hole}\"")))
                .collect();
            if !absent.is_empty() {
                missed.push(format!(
                    "{path}: {code} promises {absent:?} and the call does not send them\n{call}"
                ));
            }
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n\n"));
}

/// Each `AppError::…("code")` call, through the statement that builds it.
fn error_calls(text: &str, code: &str) -> Vec<String> {
    let needle = format!("\"{code}\"");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(at) = text[from..].find(&needle) {
        let at = from + at;
        let look = text[..at].len().saturating_sub(80);
        if let Some(rel) = text[look..at].rfind("AppError::") {
            let start = look + rel;
            let call = &text[start..];
            let mut depth = 0;
            let mut started = false;
            let mut end = call.len().min(500);
            for (i, c) in call.char_indices().take(500) {
                match c {
                    '(' => {
                        depth += 1;
                        started = true;
                    }
                    ')' => {
                        depth -= 1;
                        // The chain ends when a call's parentheses close and
                        // the next thing is not another `.with` or `.on_field`.
                        if started && depth == 0 && !call[i + 1..].trim_start().starts_with('.') {
                            end = i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            out.push(call[..end].to_string());
        }
        from = at + needle.len();
    }
    out
}

/// The approval picker and the erasure log name records from across modules.
/// A translated sentence containing a raw action name is still a missing label.
#[test]
fn approval_subjects_and_erasure_kinds_have_words_in_every_language() {
    let registry = registry().expect("the registry");
    let catalog = read_personal().expect("the personal declarations");
    let mut keys = BTreeSet::new();
    for effect in effects() {
        keys.insert(format!("approvals.subject.{}", effect.subject));
    }
    for (_, action) in registry.gateable_writes() {
        let subject = xlarge_platform::approval::any_write(action);
        keys.insert(format!("approvals.subject.{subject}"));
    }
    for record in catalog.erasable() {
        keys.insert(format!("erasure.kind.{}", record.table));
        if let Some(day) = &record.kept_from {
            keys.insert(format!("erasure.from.{}", day.field));
        }
    }
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = dictionary(language).expect("a dictionary");
        for key in &keys {
            let label = words[key].as_str().unwrap_or_default();
            let name = key
                .rsplit_once(':')
                .map_or(key.as_str(), |(_, action)| action);
            assert!(
                !label.trim().is_empty() && !label.contains(name),
                "{language}: {key} = {label}"
            );
        }
    }
}

/// The audit log says what each entry did in words (spec 008): a write
/// with none is shown to an owner as `stock.set_reorder`, and the log
/// is read by the person least likely to know what that means.
#[test]
fn every_write_says_in_every_language_what_it_did() {
    let registry = super::registry().expect("the registry");
    let writes: Vec<&str> = registry
        .iter()
        .filter(|def| def.kind == xlarge_platform::registry::ActionKind::Write)
        .map(|def| def.name)
        .collect();
    assert!(writes.len() > 100, "found {} writes", writes.len());
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = super::dictionary(language).expect("a dictionary");
        let silent: Vec<&&str> = writes
            .iter()
            .filter(|name| words.get(format!("audit.action.{name}")).is_none())
            .collect();
        assert!(
            silent.is_empty(),
            "{language} has no `audit.action.<name>` for: {silent:#?}"
        );
    }
}

/// And the entries the door and the command line write themselves, which
/// never pass through the registry (signing in, a workspace made, a month
/// paid by card): every name `note(`, `note_in_the_chain(` and
/// `note_in_the_chain_by_the_machine(` are called with, read from the
/// source, since there is no list of them anywhere else.
#[test]
fn every_entry_the_door_writes_says_in_every_language_what_it_did() {
    let is_action = |literal: &str| {
        let mut parts = literal.split('.');
        let (Some(module), Some(what), None) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        [module, what].iter().all(|part| {
            !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c == '_')
        })
    };
    let mut names = BTreeSet::new();
    for (source, call) in [
        (include_str!("../../auth.rs"), "note("),
        (include_str!("../../main.rs"), "note_in_the_chain("),
        // The admin commands, out of main.rs since spec 087.
        (include_str!("../../admin/tenants.rs"), "note_in_the_chain("),
        (include_str!("../../admin/users.rs"), "note_in_the_chain("),
        (
            include_str!("../../admin/auditing.rs"),
            "note_in_the_chain(",
        ),
        // The machine's own entries: a workspace made, a month paid by card.
        (
            include_str!("../../sign_up.rs"),
            "note_in_the_chain_by_the_machine(",
        ),
        (
            include_str!("../../pay.rs"),
            "note_in_the_chain_by_the_machine(",
        ),
    ] {
        for (at, _) in source.match_indices(call) {
            let rest = &source[at + call.len()..];
            let window = &rest[..rest.len().min(300)];
            // The first string literal of the call that names an action.
            if let Some(name) = window
                .split('"')
                .skip(1)
                .step_by(2)
                .find(|literal| is_action(literal))
            {
                names.insert(name.to_string());
            }
        }
    }
    assert!(names.len() >= 10, "the scan found only {names:?}");
    for language in xlarge_platform::i18n::LANGUAGES {
        let words = super::dictionary(language).expect("a dictionary");
        let silent: Vec<&String> = names
            .iter()
            .filter(|name| words.get(format!("audit.action.{name}")).is_none())
            .collect();
        assert!(
            silent.is_empty(),
            "{language} has no `audit.action.<name>` for: {silent:#?}"
        );
    }
}
