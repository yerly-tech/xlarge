//! Spec 207. The community core names no sector crate and no enterprise
//! crate.
//!
//! The core is everything in the public `xlarge`. The four laboratory modules
//! (`lab_methods`, `lab_samples`, `lab_results`, `lab_reports`) and the
//! laboratory vertical left it for the private `xlarge-lims` (spec 207 step
//! 2.5). A crossing is a `Cargo.toml` dependency on one of those crates, or a
//! Rust file that names one (`xlarge_module_lab_methods`,
//! `xlarge_vertical_laboratory`, …). Comments count: a path in a comment is
//! still a name.
//!
//! Until step 2.5 the crossings of the day were an exact allow-list that could
//! only shrink, each with the section of the boundary map (spec 219) that
//! recorded it. It is empty now, so there is none: a sector crate named
//! anywhere in the core fails, and so does an enterprise one. A vertical
//! reaches the core through the seams of boundary map §4, never the other way.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The sector crates, by their Cargo package name and their Rust name, with
/// the short name a finding uses.
/// `module_map.rs` reads the short names as the refusal of the four
/// laboratory modules of spec 207's map.
pub(crate) const SECTOR: [(&str, &str, &str); 5] = [
    (
        "xlarge-module-lab-methods",
        "xlarge_module_lab_methods",
        "lab_methods",
    ),
    (
        "xlarge-module-lab-samples",
        "xlarge_module_lab_samples",
        "lab_samples",
    ),
    (
        "xlarge-module-lab-results",
        "xlarge_module_lab_results",
        "lab_results",
    ),
    (
        "xlarge-module-lab-reports",
        "xlarge_module_lab_reports",
        "lab_reports",
    ),
    (
        "xlarge-vertical-laboratory",
        "xlarge_vertical_laboratory",
        "vertical_laboratory",
    ),
];

/// Every enterprise module in spec 207's module map that is not in the core:
/// the nine that go to `xlarge-lims` and what is left of the old commercial
/// tier. Amendment 1 sends five of the tier's seven to the core: each stays
/// refused here until the task that lands it, and `module_map.rs` holds this
/// list to the pinned module map. `esign`, `procedures` and `stats` landed in
/// step 3.B, `qms` and `recall` in step 3.C, and are community crates now.
pub(crate) const ENTERPRISE_KEYS: [&str; 11] = [
    "accreditation",
    "coa",
    "eln",
    "qc",
    "readiness",
    "standards",
    "stability",
    "refstd",
    "impartiality",
    "einvoice",
    "filing",
];

pub(crate) fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root")
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if matches!(
                name,
                "target"
                    | "node_modules"
                    | ".git"
                    | ".references"
                    | "brain"
                    | "graphify-out"
                    | "enterprise"
                    | "dist"
            ) {
                continue;
            }
            collect(&path, out);
        } else if name == "Cargo.toml" || name.ends_with(".rs") {
            out.push(path);
        }
    }
}

/// `name` appears in `text` as a whole identifier.
fn names(text: &str, name: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(word) && !after.is_some_and(word)
    })
}

/// Every dependency a manifest declares: (kind, package name, path or git).
fn dependencies(manifest: &toml::Table) -> Vec<(&'static str, String, String)> {
    fn read(
        kind: &'static str,
        table: Option<&toml::Value>,
        out: &mut Vec<(&'static str, String, String)>,
    ) {
        let Some(table) = table.and_then(|t| t.as_table()) else {
            return;
        };
        for (key, value) in table {
            let package = value
                .get("package")
                .and_then(|p| p.as_str())
                .unwrap_or(key)
                .to_string();
            let source = ["path", "git"]
                .iter()
                .filter_map(|k| value.get(k).and_then(|v| v.as_str()))
                .collect::<Vec<_>>()
                .join(" ");
            out.push((kind, package, source));
        }
    }
    let mut out = Vec::new();
    let sections = [
        ("", "dependencies"),
        ("dev:", "dev-dependencies"),
        ("build:", "build-dependencies"),
    ];
    for (kind, section) in sections {
        read(kind, manifest.get(section), &mut out);
    }
    if let Some(targets) = manifest.get("target").and_then(|t| t.as_table()) {
        for target in targets.values() {
            for (kind, section) in sections {
                read(kind, target.get(section), &mut out);
            }
        }
    }
    if let Some(workspace) = manifest.get("workspace") {
        read("", workspace.get("dependencies"), &mut out);
    }
    out
}

struct Scan {
    files: usize,
    /// File to the short names it crosses to.
    sector: BTreeMap<String, BTreeSet<String>>,
    /// File to the enterprise names it carries.
    enterprise: BTreeMap<String, BTreeSet<String>>,
}

fn scan() -> Scan {
    let root = root();
    let mut paths = Vec::new();
    for dir in ["src", "docs/examples", "fixtures"] {
        collect(&root.join(dir), &mut paths);
    }
    paths.push(root.join("Cargo.toml"));
    paths.sort();
    let mut scan = Scan {
        files: 0,
        sector: BTreeMap::new(),
        enterprise: BTreeMap::new(),
    };
    for path in paths {
        let relative = path
            .strip_prefix(&root)
            .expect("under the root")
            .to_string_lossy()
            .replace('\\', "/");
        // The boundary tests name the crates in order to refuse them.
        if relative.ends_with("tests/edition_boundary.rs")
            || relative.ends_with("tests/enterprise_boundary.rs")
        {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a readable source file");
        scan.files += 1;
        let mut sector = BTreeSet::new();
        let mut enterprise = BTreeSet::new();
        if relative.ends_with("Cargo.toml") {
            let manifest: toml::Table = text
                .parse()
                .unwrap_or_else(|e| panic!("{relative} is not TOML: {e}"));
            for (kind, package, source) in dependencies(&manifest) {
                if let Some((_, _, short)) = SECTOR.iter().find(|(p, _, _)| *p == package) {
                    sector.insert(format!("{kind}{short}"));
                }
                let enterprise_crate = package == "xlarge-enterprise"
                    || ENTERPRISE_KEYS
                        .iter()
                        .any(|key| package == format!("xlarge-module-{key}"));
                if enterprise_crate || source.contains("enterprise") {
                    enterprise.insert(format!("{kind}{package}"));
                }
            }
        } else {
            for (_, rust, short) in SECTOR {
                if names(&text, rust) {
                    sector.insert(short.to_string());
                }
            }
            for key in ENTERPRISE_KEYS {
                let rust = format!("xlarge_module_{key}");
                if names(&text, &rust) {
                    enterprise.insert(rust);
                }
            }
            if names(&text, "xlarge_enterprise") {
                enterprise.insert("xlarge_enterprise".into());
            }
            if text.contains("src/enterprise/") {
                enterprise.insert("src/enterprise/".into());
            }
        }
        if !sector.is_empty() {
            scan.sector.insert(relative.clone(), sector);
        }
        if !enterprise.is_empty() {
            scan.enterprise.insert(relative, enterprise);
        }
    }
    scan
}

/// What the scan read on its first green run, 2026-11-23 (1,625 manifests and
/// Rust files, the laboratory's own never among them), less a fifth. A scan
/// that reads nothing passes by reading nothing.
const FILES_FLOOR: usize = 1300;

#[test]
fn the_core_names_no_sector_crate() {
    let scan = scan();
    assert!(
        scan.files >= FILES_FLOOR,
        "read only {} files; the scan lost its way",
        scan.files
    );
    let found: Vec<String> = scan
        .sector
        .iter()
        .map(|(file, names)| {
            format!(
                "{file}: {}",
                names.iter().cloned().collect::<Vec<_>>().join(" ")
            )
        })
        .collect();
    assert!(
        found.is_empty(),
        "spec 207: the core names a laboratory crate, which lives in xlarge-lims.\n\
         A vertical reaches the core through an extension point (boundary map §4).\n{}",
        found.join("\n")
    );
}

/// The laboratory's crates are not in this checkout: a folder of theirs come
/// back would be a sector's code inside the core.
#[test]
fn no_laboratory_crate_is_in_the_core() {
    let root = root();
    for folder in [
        "src/modules/lab_methods",
        "src/modules/lab_samples",
        "src/modules/lab_results",
        "src/modules/lab_reports",
        "src/verticals/laboratory",
    ] {
        assert!(
            !root.join(folder).exists(),
            "{folder} is back in the core; it lives in xlarge-lims (spec 207 step 2.5)"
        );
    }
}

/// ADR 0006 put the laboratory first and promised it on a self-hosted community
/// edition. Spec 207 (2026-11-23) ended that, and the record says so: a section
/// dated that day or later names the spec and calls the promise superseded, in
/// the paragraph that quotes it, and the status line points a reader there.
#[test]
fn adr_0006_records_the_end_of_self_hosted_laboratory_work() {
    const DECIDED: &str = "2026-11-23";
    let path = root().join("docs/adr/0006-year-one-scope-and-the-first-slice.md");
    let text = std::fs::read_to_string(&path).expect("ADR 0006");
    let on_or_after = |heading: &str| {
        heading
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .any(|word| word.len() == DECIDED.len() && word >= DECIDED)
    };
    let flat = |part: &str| part.split_whitespace().collect::<Vec<_>>().join(" ");
    let recorded = text.split("\n## ").skip(1).any(|section| {
        let (heading, body) = section.split_once('\n').unwrap_or((section, ""));
        on_or_after(heading)
            && flat(section).contains("spec 207")
            && body.split("\n\n").map(flat).any(|paragraph| {
                paragraph.to_lowercase().contains("superseded")
                    && paragraph.contains("A laboratory runs its daily work on a self-hosted")
            })
    });
    assert!(
        recorded,
        "ADR 0006 still promises a self-hosted laboratory: no section dated {DECIDED} or later \
         names spec 207 and calls that sentence superseded"
    );
    let status = text
        .split("\n\n")
        .find(|paragraph| paragraph.starts_with("**Status:**"))
        .map(flat)
        .expect("ADR 0006 has a status line");
    assert!(
        status.contains("spec 207") && status.contains(DECIDED),
        "ADR 0006's status line does not name spec 207's amendment: {status}"
    );
}

#[test]
fn the_core_names_no_enterprise_crate() {
    let scan = scan();
    let found: Vec<String> = scan
        .enterprise
        .iter()
        .map(|(file, names)| {
            format!(
                "{file}: {}",
                names.iter().cloned().collect::<Vec<_>>().join(" ")
            )
        })
        .collect();
    assert!(
        found.is_empty(),
        "spec 207: these name an enterprise crate:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_word_match_is_whole() {
    assert!(names("use xlarge_module_qc::x;", "xlarge_module_qc"));
    assert!(!names("use xlarge_module_qcx::x;", "xlarge_module_qc"));
    assert!(!names("my_xlarge_module_qc", "xlarge_module_qc"));
    assert!(names(
        "xlarge_module_lab_methods::migrate(&h)",
        "xlarge_module_lab_methods"
    ));
}
