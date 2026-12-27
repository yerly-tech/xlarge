//! The RustSec triage is one list in two files.
//!
//! `docs/advisories.toml` is the source: why an advisory does not reach this
//! product, the version with the fix, and the day to look again. cargo-deny
//! reads only `deny.toml`, so that file repeats the ids. An id in one file
//! alone is an exception nobody explained, or an explanation the check ignores.
//! The phone app's own crate has a lock and a list of its own, held the same way.

use std::collections::BTreeSet;
use std::path::Path;

fn read_toml(relative: &str) -> toml::Table {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(relative);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{relative}: {error}"))
        .parse()
        .unwrap_or_else(|error| panic!("{relative}: {error}"))
}

/// The ids of these rows, each of which must give its reason under `reason`.
fn ids(rows: &toml::Value, reason: &str) -> BTreeSet<String> {
    rows.as_array()
        .expect("a list of advisories")
        .iter()
        .map(|row| {
            let field = |key: &str| row.get(key).and_then(toml::Value::as_str).unwrap_or("");
            let id = field("id");
            assert!(!id.is_empty(), "no id: {row}");
            assert!(!field(reason).trim().is_empty(), "{id} gives no {reason}");
            id.to_string()
        })
        .collect()
}

#[test]
fn deny_toml_ignores_exactly_the_triaged_advisories() {
    let triaged = ids(&read_toml("docs/advisories.toml")["triaged"], "why");
    let ignored = ids(&read_toml("deny.toml")["advisories"]["ignore"], "reason");
    assert_eq!(
        triaged, ignored,
        "docs/advisories.toml (left) and deny.toml's [advisories] ignore (right) differ"
    );
}

#[test]
fn the_phone_apps_list_is_its_own_and_says_when_to_look_again() {
    let docs = read_toml("docs/advisories.toml");
    let triaged = &docs["phone"]["triaged"];
    let ignored = &read_toml("src/apps/phone/safe/deny.toml")["advisories"]["ignore"];
    assert_eq!(
        ids(triaged, "why"),
        ids(ignored, "reason"),
        "docs/advisories.toml's phone.triaged (left) and src/apps/phone/safe/deny.toml (right) differ"
    );
    ids(triaged, "wrong_if");
    for row in triaged.as_array().expect("a list of advisories") {
        let day = row.get("until").and_then(toml::Value::as_datetime);
        assert!(day.is_some(), "no day to look again: {row}");
    }
}

#[test]
fn every_lock_that_ships_is_asked_about_here_and_in_ci() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |file: &str| std::fs::read_to_string(root.join(file)).expect(file);
    let (just, ci) = (read("Justfile"), read(".github/workflows/ci.yml"));
    for check in ["check licenses", "check advisories"] {
        let of = |text: &str| -> Vec<String> {
            text.lines()
                .map(|line| line.trim().trim_start_matches("- run: "))
                .filter(|line| line.starts_with("cargo deny ") && line.contains(check))
                .map(str::to_string)
                .collect()
        };
        assert_eq!(of(&just), of(&ci), "the recipe and CI run the same");
        assert!(
            of(&just)
                .iter()
                .any(|line| line.contains("--manifest-path src/apps/phone/safe/Cargo.toml")),
            "{check}: the phone app's lock is not asked about"
        );
    }
}
