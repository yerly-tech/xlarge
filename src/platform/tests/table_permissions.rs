//! Spec 177. Every workspace table is `PERMISSIONS FOR select FULL` or
//! `PERMISSIONS NONE`. A table with no clause fails by its name. A
//! secret-shaped field whose table is not in [`xlarge_platform::surql::PRIVATE`]
//! fails by the field's name, unless the field itself is `PERMISSIONS NONE`.
//!
//! Secret-shaped is a field name that contains `password`, `passhash`,
//! `secret` or `apikey`, or contains `token` and is not `tokens_in`,
//! `tokens_out` or `token_endpoint` (those are a count or a URL), or is
//! `code_hash` (how a login code is stored). A helpdesk `ticket` link and a
//! bare `hash` are not secret-shaped.

use std::path::{Path, PathBuf};

use xlarge_platform::company::{self, TAGGED};
use xlarge_platform::surql::PRIVATE;

/// Company-tagged tables a company session reads and never writes. A payroll
/// run closes only with its entry for the books, in one transaction. A payment
/// moves only as its provider or the engine says, with its invoice's payment.
const READ_ONLY: &[&str] = &["payroll_run", "payment_transaction", "card_charge"];

#[test]
fn every_workspace_table_is_select_full_or_none_and_a_secret_field_is_named() {
    let mut failures = Vec::new();
    for (path, line_no, code) in definitions() {
        if let Some(table) = table_name(&code) {
            let wanted = if PRIVATE.contains(&table.as_str()) {
                "PERMISSIONS NONE"
            } else if READ_ONLY.contains(&table.as_str()) {
                company::RULE_READ_ONLY
            } else if TAGGED.contains(&table.as_str()) && table.starts_with("crm_") {
                company::RULE_REF
            } else if TAGGED.contains(&table.as_str()) {
                company::RULE
            } else {
                "PERMISSIONS FOR select FULL"
            };
            let got = clause(&code);
            if got != wanted {
                failures.push(format!(
                    "{}:{}: {table} is {got}, and it must be {wanted}",
                    path.display(),
                    line_no
                ));
            }
        }
        if let Some((field, table)) = field_on(&code)
            && secret_shaped(&field)
            && !PRIVATE.contains(&table.as_str())
            && clause(&code) != "PERMISSIONS NONE"
        {
            failures.push(format!(
                "{}:{}: {table}.{field} is secret-shaped, readable, and {table} is not in the private set",
                path.display(),
                line_no
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "a workspace table is unclassified, or a secret-shaped field is readable:\n{}",
        failures.join("\n")
    );
}

/// What the line grants. `missing` is a table with no clause. Anything else
/// is named as it is written, so `PERMISSIONS FULL` fails by those words.
fn clause(code: &str) -> String {
    if code.contains("PERMISSIONS FOR select FULL") {
        "PERMISSIONS FOR select FULL".to_string()
    } else if code.contains("PERMISSIONS NONE") {
        "PERMISSIONS NONE".to_string()
    } else if let Some(at) = code.find("PERMISSIONS") {
        code[at..].trim_end_matches(';').to_string()
    } else {
        "unclassified".to_string()
    }
}

fn table_name(code: &str) -> Option<String> {
    let words: Vec<&str> = code.split_whitespace().collect();
    if words.first() != Some(&"DEFINE") || words.get(1) != Some(&"TABLE") {
        return None;
    }
    let mut i = 2;
    if words.get(i) == Some(&"OVERWRITE") {
        i += 1;
    } else if words.get(i) == Some(&"IF") {
        i += 3;
    }
    words
        .get(i)
        .map(|word| word.trim_end_matches([';', ',']).to_string())
}

fn field_on(code: &str) -> Option<(String, String)> {
    let words: Vec<&str> = code.split_whitespace().collect();
    if words.first() != Some(&"DEFINE") || words.get(1) != Some(&"FIELD") {
        return None;
    }
    let mut i = 2;
    if words.get(i) == Some(&"OVERWRITE") {
        i += 1;
    }
    if words.get(i) == Some(&"IF") {
        i += 3;
    }
    let field = words.get(i)?.trim_end_matches(';');
    if words.get(i + 1) != Some(&"ON") {
        return None;
    }
    let table = words.get(i + 2)?.trim_end_matches([';', ',']);
    Some((field.to_string(), table.to_string()))
}

fn secret_shaped(field: &str) -> bool {
    let name = field.to_ascii_lowercase();
    if matches!(name.as_str(), "tokens_in" | "tokens_out" | "token_endpoint") {
        return false;
    }
    if name == "code_hash" {
        return true;
    }
    ["password", "passhash", "secret", "apikey"]
        .iter()
        .any(|word| name.contains(word))
        || name.contains("token")
}

fn definitions() -> Vec<(PathBuf, usize, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src")
        .parent()
        .expect("the repository")
        .to_path_buf();
    let mut found = Vec::new();
    walk(&root, &root, &mut found);
    for rel in [
        "src/platform/src/schema.rs",
        "src/platform/src/seed.rs",
        "src/platform/src/index_build.rs",
        "src/platform/src/db.rs",
        "src/platform/src/similar.rs",
    ] {
        let path = root.join(rel);
        let text = std::fs::read_to_string(&path).expect("a product source");
        for (n, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            if code.contains("DEFINE TABLE OVERWRITE")
                || code.contains("DEFINE TABLE IF NOT EXISTS")
            {
                found.push((
                    path.clone(),
                    n + 1,
                    code.trim().trim_matches('"').to_string(),
                ));
            }
        }
    }
    found
}

fn walk(root: &Path, dir: &Path, found: &mut Vec<(PathBuf, usize, String)>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.split('/').any(|part| {
            matches!(
                part,
                "target" | "node_modules" | ".git" | "tests" | "fixtures" | "benches"
            )
        }) {
            continue;
        }
        if path.is_dir() {
            walk(root, &path, found);
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name != "schema.surql" && name != "tenant.surql" {
            continue;
        }
        if rel.ends_with("platform/schema/platform.surql") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a schema");
        for (n, line) in text.lines().enumerate() {
            let code = match line.find("--") {
                Some(at) => line[..at].trim().to_string(),
                None => line.trim().to_string(),
            };
            if code.starts_with("DEFINE TABLE") || code.starts_with("DEFINE FIELD") {
                found.push((path.clone(), n + 1, code));
            }
        }
    }
}
