//! Blue-green deployment, phase 1 (approved 2026-12-05): every change to
//! a module schema text raises its `schema_version`.
//!
//! At the same number a binary rolled back on purpose applies its own, older
//! text (`schema::apply` / `schema::apply_when_changed`); only a raised number
//! says "never go back past this". The table beside this file is the committed
//! baseline: each module number and the sha256 of its `schema.surql`, and of
//! `extends.surql` where one exists. `just schema-versions` recomputes it. A
//! file whose hash moved while its module number did not fails the check,
//! with the module to raise and the command to run.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::Digest;

/// What a person runs after raising a module number.
const UPDATE: &str = "just schema-versions";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root")
}

fn table_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/schema-versions.toml")
}

#[derive(Debug, Clone)]
struct Entry {
    key: String,
    /// The module folder, relative to the repository root. Empty in a row
    /// read from the table, which does not need to name it.
    folder: String,
    schema_version: u32,
    schema_sha256: String,
    extends_sha256: Option<String>,
}

fn hash(path: &Path) -> String {
    let bytes = std::fs::read(path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
    // A Windows checkout may carry CRLF; the committed text is LF, and the
    // table must say the same on both. Only a `\r` that ends a line is
    // dropped; one anywhere else is part of the schema and changes the hash.
    let mut lf = Vec::with_capacity(bytes.len());
    let mut rest = bytes.iter().peekable();
    while let Some(&byte) = rest.next() {
        if byte == b'\r' && rest.peek() == Some(&&b'\n') {
            continue;
        }
        lf.push(byte);
    }
    hex::encode(sha2::Sha256::digest(lf))
}

/// Every module whose schema a workspace applies, plus the contract worked
/// example (the file a contributor copies). `_template` is a source for `just
/// module new`, not a module: its placeholders are not a declaration.
fn module_folders() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = std::fs::read_dir(root().join("src/modules"))
        .expect("src/modules")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.is_dir()
                && !path.file_name().is_some_and(|name| name == "_template")
                && path.join("module.toml").exists()
                && path.join("schema.surql").exists()
        })
        .collect();
    folders.push(root().join("docs/examples/module-hello"));
    // The signing app declares a module and applies it from its own crate.
    folders.push(root().join("src/apps/sign"));
    folders.sort();
    folders
}

/// The two schemas the platform applies itself, each a named
/// `SCHEMA_VERSION` beside its text: no module folder, no manifest.
fn platform_entries() -> Vec<Entry> {
    [
        (
            "platform",
            xlarge_platform::tenant::SCHEMA_VERSION,
            "src/platform/schema/platform.surql",
        ),
        (
            "identity",
            xlarge_platform::identity::SCHEMA_VERSION,
            "src/platform/schema/tenant.surql",
        ),
    ]
    .into_iter()
    .map(|(key, schema_version, file)| Entry {
        key: key.to_string(),
        folder: file.to_string(),
        schema_version,
        schema_sha256: hash(&root().join(file)),
        extends_sha256: None,
    })
    .collect()
}

fn current() -> Vec<Entry> {
    let modules = module_folders().into_iter().map(|folder| {
        let manifest_path = folder.join("module.toml");
        let text = std::fs::read_to_string(&manifest_path)
            .unwrap_or_else(|err| panic!("{}: {err}", manifest_path.display()));
        let manifest = xlarge_platform::ModuleManifest::parse(&text)
            .unwrap_or_else(|err| panic!("{}: {err:?}", manifest_path.display()));
        let extends = folder.join("extends.surql");
        Entry {
            key: manifest.key,
            folder: folder
                .strip_prefix(root())
                .unwrap_or(&folder)
                .display()
                .to_string(),
            schema_version: manifest.schema_version,
            schema_sha256: hash(&folder.join("schema.surql")),
            extends_sha256: extends.exists().then(|| hash(&extends)),
        }
    });
    modules.chain(platform_entries()).collect()
}

fn parse(text: &str) -> Vec<Entry> {
    let table: toml::Table = text.parse().expect("schema-versions.toml is TOML");
    let rows = table
        .get("module")
        .and_then(|modules| modules.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    rows.iter()
        .map(|row| {
            let field = |name: &str| {
                row.get(name)
                    .and_then(|value| value.as_str())
                    .unwrap_or_else(|| panic!("a schema-versions row lacks {name}: {row:?}"))
                    .to_string()
            };
            let schema_version = row
                .get("schema_version")
                .and_then(|value| value.as_integer())
                .unwrap_or_else(|| panic!("a schema-versions row lacks schema_version: {row:?}"));
            Entry {
                key: field("key"),
                folder: String::new(),
                schema_version: u32::try_from(schema_version)
                    .unwrap_or_else(|_| panic!("schema_version {schema_version} is not a u32")),
                schema_sha256: field("schema_sha256"),
                extends_sha256: row
                    .get("extends_sha256")
                    .and_then(|value| value.as_str())
                    .map(str::to_string),
            }
        })
        .collect()
}

fn render(entries: &[Entry]) -> String {
    let mut entries = entries.to_vec();
    entries.sort_by(|a, b| a.key.cmp(&b.key));
    let mut out = String::from(
        "# The schema version and file hashes of every module, so that a change to\n\
         # schema.surql or extends.surql cannot ship without raising schema_version.\n\
         #\n\
         # `just schema-versions` writes this file. The test beside it fails when a\n\
         # file hash moved while its module number did not (blue-green\n\
         # deployment, phase 1, 2026-12-05).\n",
    );
    for entry in entries {
        out.push_str("\n[[module]]\n");
        out.push_str(&format!("key = \"{}\"\n", entry.key));
        out.push_str(&format!("schema_version = {}\n", entry.schema_version));
        out.push_str(&format!("schema_sha256 = \"{}\"\n", entry.schema_sha256));
        if let Some(extends) = &entry.extends_sha256 {
            out.push_str(&format!("extends_sha256 = \"{extends}\"\n"));
        }
    }
    out
}

/// The rows whose file changed while their module number did not.
fn changes_without_a_raise(recorded: &[Entry], current: &[Entry]) -> Vec<String> {
    let recorded: BTreeMap<&str, &Entry> = recorded
        .iter()
        .map(|entry| (entry.key.as_str(), entry))
        .collect();
    let mut out = Vec::new();
    for entry in current {
        let Some(old) = recorded.get(entry.key.as_str()) else {
            continue;
        };
        if old.schema_version != entry.schema_version {
            continue;
        }
        if old.schema_sha256 != entry.schema_sha256 || old.extends_sha256 != entry.extends_sha256 {
            out.push(format!(
                "raise schema_version for \"{}\" ({}) and update the table with: {UPDATE}",
                entry.key,
                if entry.folder.ends_with(".surql") {
                    format!("SCHEMA_VERSION beside {}", entry.folder)
                } else {
                    format!("{}/module.toml", entry.folder)
                }
            ));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Whether the table still says exactly what the files say.
fn is_current(recorded: &[Entry], current: &[Entry]) -> bool {
    if recorded.len() != current.len() {
        return false;
    }
    let recorded: BTreeMap<&str, &Entry> = recorded
        .iter()
        .map(|entry| (entry.key.as_str(), entry))
        .collect();
    current.iter().all(|entry| {
        recorded.get(entry.key.as_str()).is_some_and(|old| {
            old.schema_version == entry.schema_version
                && old.schema_sha256 == entry.schema_sha256
                && old.extends_sha256 == entry.extends_sha256
        })
    })
}

#[test]
fn every_schema_change_raises_its_module_s_schema_version() {
    let text = std::fs::read_to_string(table_path())
        .unwrap_or_else(|err| panic!("{}: {err}; run {UPDATE}", table_path().display()));
    let recorded = parse(&text);
    let current = current();
    let changes = changes_without_a_raise(&recorded, &current);
    assert!(
        changes.is_empty(),
        "a schema file changed without raising its module version:\n{}",
        changes.join("\n")
    );
    assert!(
        is_current(&recorded, &current),
        "the schema version table is out of date; update it with: {UPDATE}"
    );
}

/// The writer behind `just schema-versions`. It refuses the same change the
/// check refuses, so running it is not a way past the rule.
#[test]
#[ignore = "writes the schema-versions table; run just schema-versions"]
fn update_the_table() {
    let recorded = std::fs::read_to_string(table_path())
        .ok()
        .map(|text| parse(&text))
        .unwrap_or_default();
    let current = current();
    let changes = changes_without_a_raise(&recorded, &current);
    assert!(
        changes.is_empty(),
        "a schema file changed without raising its module version:\n{}",
        changes.join("\n")
    );
    std::fs::write(table_path(), render(&current))
        .unwrap_or_else(|err| panic!("{}: {err}", table_path().display()));
}
