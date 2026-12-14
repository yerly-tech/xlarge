//! Every workspace package says its licence.
//!
//! The workspace declares `license = "FSL-1.1-ALv2"` once, in
//! `[workspace.package]`, and a package only carries it when it says
//! `license.workspace = true`. Sixty-five packages did not (the internal
//! licence scan of 2026-12-10), so `xlarge-platform` and `xlarge-catalog`,
//! which other projects build on, read as having no licence at all. The module
//! template is held too: a module made from it is a workspace member the moment
//! its folder exists.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root")
}

fn read_toml(path: &Path) -> toml::Table {
    let text =
        std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    text.parse::<toml::Table>()
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn strings(table: &toml::Table, key: &str) -> Vec<String> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(toml::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Every package manifest of the workspace, from its `members` (a trailing
/// `/*` is every folder holding a Cargo.toml), less `exclude`, plus the
/// module template.
fn manifests() -> Vec<PathBuf> {
    let root = root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let workspace = workspace
        .get("workspace")
        .and_then(toml::Value::as_table)
        .expect("[workspace] in the root Cargo.toml");
    let exclude = strings(workspace, "exclude");
    let mut found = Vec::new();
    for member in strings(workspace, "members") {
        let folders = match member.strip_suffix("/*") {
            Some(parent) => {
                let mut folders: Vec<String> = std::fs::read_dir(root.join(parent))
                    .unwrap_or_else(|error| panic!("{parent}: {error}"))
                    .filter_map(Result::ok)
                    .filter(|entry| entry.path().join("Cargo.toml").is_file())
                    .map(|entry| format!("{parent}/{}", entry.file_name().to_string_lossy()))
                    .collect();
                folders.sort();
                folders
            }
            None => vec![member],
        };
        for folder in folders {
            if !exclude.contains(&folder) {
                found.push(root.join(&folder).join("Cargo.toml"));
            }
        }
    }
    found.push(root.join("src/modules/_template/Cargo.toml"));
    found
}

#[test]
fn the_workspace_names_one_licence() {
    let manifest = read_toml(&root().join("Cargo.toml"));
    let licence = manifest
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("license"))
        .and_then(toml::Value::as_str);
    assert_eq!(licence, Some("FSL-1.1-ALv2"));
}

#[test]
fn every_workspace_package_says_its_licence() {
    let manifests = manifests();
    // The guard's own guard: a glob that matched nothing would pass below.
    assert!(
        manifests.len() > 60,
        "only {} manifests found",
        manifests.len()
    );
    let mut missing = Vec::new();
    for path in &manifests {
        let manifest = read_toml(path);
        let package = manifest
            .get("package")
            .and_then(toml::Value::as_table)
            .unwrap_or_else(|| panic!("{}: no [package]", path.display()));
        let inherits = package
            .get("license")
            .and_then(toml::Value::as_table)
            .and_then(|l| l.get("workspace"))
            .and_then(toml::Value::as_bool)
            == Some(true);
        if !inherits {
            missing.push(
                path.strip_prefix(root())
                    .unwrap_or(path)
                    .display()
                    .to_string(),
            );
        }
    }
    assert!(
        missing.is_empty(),
        "these packages do not say `license.workspace = true` under [package]:\n{}",
        missing.join("\n")
    );
}

fn text(relative: &str) -> String {
    std::fs::read_to_string(root().join(relative))
        .unwrap_or_else(|error| panic!("{relative}: {error}"))
}

/// deny.toml names every BUSL crate one by one, so a new surrealdb crate in the
/// lock fails `just licences` until it is named.
#[test]
fn deny_toml_names_every_surrealdb_crate_in_the_lock() {
    let lock: toml::Table = text("Cargo.lock").parse().expect("Cargo.lock");
    let deny: toml::Table = text("deny.toml").parse().expect("deny.toml");
    let excepted: Vec<&str> = deny
        .get("licenses")
        .and_then(|l| l.get("exceptions"))
        .and_then(toml::Value::as_array)
        .expect("[licenses] exceptions")
        .iter()
        .filter(|entry| {
            entry
                .get("allow")
                .and_then(toml::Value::as_array)
                .is_some_and(|allow| allow.iter().any(|id| id.as_str() == Some("BUSL-1.1")))
        })
        .filter_map(|entry| entry.get("crate").and_then(toml::Value::as_str))
        .collect();
    let surrealdb: Vec<&str> = lock
        .get("package")
        .and_then(toml::Value::as_array)
        .expect("[[package]] in Cargo.lock")
        .iter()
        .filter_map(|package| package.get("name").and_then(toml::Value::as_str))
        .filter(|name| name.starts_with("surrealdb"))
        // Not BUSL: their own manifests say MIT and, since 0.14, Apache-2.0.
        .filter(|name| !["surrealdb-diskann", "surrealdb-protocol"].contains(name))
        .collect();
    assert!(surrealdb.len() > 10, "{surrealdb:?}");
    let missing: Vec<&&str> = surrealdb
        .iter()
        .filter(|name| !excepted.contains(name))
        .collect();
    assert!(missing.is_empty(), "not named in deny.toml: {missing:?}");
}

/// BUSL-1.1: "You must conspicuously display this License on each original or
/// modified copy of the Licensed Work." The image carries SurrealDB's full text
/// at /licenses/SurrealDB-BUSL-1.1.txt, beside THIRD-PARTY-LICENSES.txt, both
/// written in the build stage by the script `just third-party-licences` runs.
#[test]
fn the_image_carries_surrealdb_s_licence_in_full() {
    let script = text("scripts/third-party-licences.pl");
    for name in ["SurrealDB-BUSL-1.1.txt", "THIRD-PARTY-LICENSES.txt"] {
        assert!(
            script.contains(&format!("$out/{name}")),
            "the script no longer writes {name}"
        );
    }
    let dockerfile = text("deploy/Dockerfile");
    let stages: Vec<&str> = dockerfile.split("\nFROM ").collect();
    let build = stages
        .iter()
        .find(|stage| stage.contains(" AS build"))
        .expect("the build stage");
    assert!(
        build.contains("scripts/third-party-licences.pl /usr/share/xlarge/licenses"),
        "the build stage does not write the licence files"
    );
    let shipped = stages.last().expect("the last stage");
    assert!(
        shipped
            .lines()
            .any(|line| line.trim() == "COPY --from=build /usr/share/xlarge/licenses/ /licenses/"),
        "the image does not put the licence files under /licenses"
    );
    // The release folder gets the same files (`just release-licences`).
    let justfile = text("Justfile");
    let recipe = justfile
        .split("\nrelease-licences ")
        .nth(1)
        .expect("the release-licences recipe");
    let recipe = recipe.split("\n\n").next().unwrap_or_default();
    assert!(
        recipe.contains("scripts/third-party-licences.pl"),
        "{recipe}"
    );
}
