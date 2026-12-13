//! The RustSec triage is one list in two files.
//!
//! `docs/advisories.toml` is the source: why an advisory does not reach this
//! product, the version with the fix, and the day to look again. cargo-deny
//! reads only `deny.toml`, so that file repeats the ids. An id in one file
//! alone is an exception nobody explained, or an explanation the check ignores.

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
fn deny_toml_ignores_exactly_the_explained_advisories() {
    let docs = read_toml("docs/advisories.toml");
    let triaged = ids(&docs["triaged"], "why");
    let notices = ids(&docs["notices"], "why");
    let explained: BTreeSet<String> = triaged.union(&notices).cloned().collect();
    let ignored = ids(&read_toml("deny.toml")["advisories"]["ignore"], "reason");
    assert_eq!(
        explained, ignored,
        "docs/advisories.toml and deny.toml [advisories] ignore differ"
    );
}
