//! expense: a person's expense claims, numbered MSR-2026-0001, each line a
//! day, a category, an amount with its VAT, a note and the receipt; submitted,
//! approved by somebody other than the claimant or sent back with a reason,
//! and paid; due to the books when approved and when paid; and a receipt's
//! picture read by the workspace's model into a line for its person to check
//! (spec 113).

pub mod actions;
pub mod advances;
pub mod approvals;
pub mod cards;
pub mod categories;
pub mod claims;
pub mod events;
pub mod hooks;
pub mod model;
pub mod receipts;
pub mod reinvoice;

use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::{db::Handle, schema};

/// This module's declaration, parsed from the file next to the code.
pub fn manifest() -> Result<ModuleManifest> {
    ModuleManifest::parse(include_str!("../module.toml"))
}

/// What this module adds to other modules' tables. Applied after every module's
/// own schema, so the owner's `DEFINE TABLE OVERWRITE` has already run.
pub const EXTENDS: &str = include_str!("../extends.surql");

/// The schema this module owns.
pub const SCHEMA: &str = include_str!("../schema.surql");

/// The screens this module ships, as data.
pub const SURFACES: [(&str, &str); 8] = [
    ("expense.list", include_str!("../surfaces/list.toml")),
    // Everybody's, for whoever approves and pays them.
    ("expense.review", include_str!("../surfaces/review.toml")),
    ("expense.claim", include_str!("../surfaces/claim.toml")),
    ("expense.line", include_str!("../surfaces/line.toml")),
    (
        "expense.categories",
        include_str!("../surfaces/categories.toml"),
    ),
    (
        "expense.category",
        include_str!("../surfaces/category.toml"),
    ),
    // A line's receipt, for its download.
    ("expense.receipt", include_str!("../surfaces/receipt.toml")),
    // Company cards, advances and their settlement (spec 178).
    (
        "expense.advances",
        include_str!("../surfaces/advances.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 3] = [
    include_str!("../help/about.en.md"),
    include_str!("../help/about.tr.md"),
    include_str!("../help/about.de.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// What a workspace is given when it is granted this module, and what it is
/// given again at every boot. The server asks every module in the build for
/// both, so this is declared even when there is nothing to give — a reader
/// should not have to wonder whether one was forgotten.
///
/// **Two halves that look alike and are not, and this is the line a module
/// author gets wrong.**
///
/// *Starting data* goes inside `seed::once`, which runs its body once per
/// workspace ever. Write it as `actions::seed`, guard every row so that writing
/// it twice changes nothing, and list it in `module.toml` under `seeds`:
///
/// ```ignore
/// pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
///     xlarge_platform::seed::once(handle, "expense", || actions::seed(handle)).await
/// }
/// ```
///
/// *The work the module runs by itself* goes here, **outside** the once, so
/// that it is applied again every time this is called:
///
/// ```ignore
///     xlarge_platform::jobs::ensure(
///         handle,
///         xlarge_platform::jobs::NewJob {
///             key: "expense.sweep".into(),
///             action: "expense.sweep".into(),
///             input: None,
///             schedule: xlarge_platform::jobs::Schedule::Every,
///             every_seconds: Some(3600),
///             at_hour: None,
///             at_minute: None,
///         },
///         "UTC",
///     )
///     .await?;
/// ```
///
/// Put it outside and the interval you change tomorrow reaches the workspaces
/// that already run the job, the way a changed schema reaches their tables.
/// Put it inside and the build that first granted the module fixes its schedule
/// for good — which is what `equipment` did for a phase, invisibly, because
/// every development database is new.
/// `no_module_declares_a_job_inside_its_seed` is the check that says so now.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    xlarge_platform::seed::once(handle, "expense", || categories::sow(handle)).await
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await
}

/// Apply what this module adds to other modules' tables.
///
/// A second pass, after every module's own schema, so the owner's
/// `DEFINE TABLE OVERWRITE` has already run.
///
/// There is no version number here, and that is the fix for a real failure: it
/// used to be applied at `manifest.schema_version`, the module's own number, so
/// editing this file alone applied nothing to any workspace that already
/// existed — while the comment here said the opposite. What decides now is the
/// file itself: `apply_when_changed` keeps a hash of what it applied, so an
/// edited `extends.surql` ships, and an unedited one is skipped.
pub async fn extend(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    schema::apply_when_changed(handle, &format!("{}__extends", manifest.key), EXTENDS).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_parses_and_matches_what_the_module_ships() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.key, "expense");

        let defined: Vec<&str> = actions::definitions().iter().map(|d| d.name).collect();
        for promised in &manifest.extends.actions {
            assert!(
                defined.contains(&promised.as_str()),
                "{promised} is declared but not written"
            );
        }
        assert_eq!(defined.len(), manifest.extends.actions.len());

        let shipped: Vec<&str> = SURFACES.iter().map(|(name, _)| *name).collect();
        for promised in &manifest.extends.surfaces {
            assert!(
                shipped.contains(&promised.as_str()),
                "{promised} is declared but not written"
            );
        }
        assert_eq!(shipped.len(), manifest.extends.surfaces.len());
    }

    /// Draft numbering by year is schema version 9. The header and the README say
    /// the same number the module declares.
    #[test]
    fn the_schema_header_and_the_readme_say_version_9() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.schema_version, 9);
        let header = SCHEMA.lines().next().unwrap_or("");
        assert!(
            header.contains("schema version 9"),
            "schema header: {header}"
        );
        let readme = include_str!("../README.md");
        assert!(
            readme.contains("| Schema version | 9 |"),
            "README still names another schema version"
        );
    }

    /// A result that carries a line stores that line's note. The chain hides a
    /// personal field only when the action names it (spec 030).
    #[test]
    fn a_result_that_carries_a_line_names_the_note_as_personal() {
        let carrying = [
            "expense.submit",
            "expense.approve",
            "expense.refuse",
            "expense.pay",
            "expense.create",
            "expense.update",
            "expense.get",
            "expense.line",
            "expense.receipt",
        ];
        for name in carrying {
            let def = actions::definitions()
                .into_iter()
                .find(|def| def.name == name)
                .unwrap_or_else(|| panic!("{name} is not an action"));
            assert!(
                def.personal.contains(&"note"),
                "{name} returns a line and does not name its note"
            );
        }
    }
}
