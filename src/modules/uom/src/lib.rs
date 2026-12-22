//! uom.
//!
//! Copied from `src/modules/_template` by `just module new uom`. Everything
//! below is a working shape, not a placeholder: it compiles, it has one action,
//! one screen and tests that try to break its rules. Replace the parts that are
//! about uom and keep the shape.

pub mod actions;
pub mod approvals;
pub mod events;
pub mod hooks;
pub mod model;
pub mod published;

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
pub const SURFACES: [(&str, &str); 3] = [
    ("uom.list", include_str!("../surfaces/list.toml")),
    // A new unit, its symbol with it (spec 010).
    ("uom.form", include_str!("../surfaces/form.toml")),
    ("uom.unit", include_str!("../surfaces/unit.toml")),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 3] = [
    include_str!("../help/add.de.md"),
    include_str!("../help/add.en.md"),
    include_str!("../help/add.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// Sow this module's starting data, once per workspace, ever.
///
/// `seed::once` records that it happened in the workspace's own database, so a
/// person who deletes a default deleted it on purpose and does not get it back
/// the next time the module is granted.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    xlarge_platform::seed::once(handle, "uom", || actions::seed(handle)).await
}

/// The schema version that gave a unit its symbol (spec 010).
const SYMBOLS_FROM: u32 = 3;

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    let before = schema::migration_version(handle, &manifest.key, manifest.schema_version).await?;
    let applied = schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await?;
    // `apply` stores the version before the symbol pass. A pass that dies is
    // still `owed` on its own row, and the next boot finishes it even though
    // the version is already current. A workspace that was already past the
    // symbol version, or one being born, is marked done without filling: a
    // symbol somebody cleared must not be put back.
    finish_symbols(handle, before).await?;
    Ok(applied)
}

async fn finish_symbols(handle: &Handle, before: Option<u32>) -> Result<()> {
    let state = actions::symbol_pass(handle).await?;
    let owes =
        state.as_deref() == Some("owed") || before.is_some_and(|version| version < SYMBOLS_FROM);
    if !owes {
        if state.as_deref() != Some("done") {
            actions::set_symbol_pass(handle, "done").await?;
        }
        return Ok(());
    }
    // Written before the fill, so a boot that dies in `give_symbols` is still
    // owed after the schema version has moved on.
    if state.as_deref() != Some("owed") {
        actions::set_symbol_pass(handle, "owed").await?;
    }
    actions::give_symbols(handle).await?;
    actions::set_symbol_pass(handle, "done").await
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
        assert_eq!(manifest.key, "uom");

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

    #[test]
    fn the_readme_and_the_schema_header_match_twelve_categories_and_version_4() {
        let readme = include_str!("../README.md");
        assert!(
            !readme.contains("one of the seven"),
            "the platform knows twelve categories, not seven"
        );
        assert!(
            readme.contains("twelve"),
            "the readme should say there are twelve categories"
        );
        let header = SCHEMA.lines().next().unwrap_or("");
        assert!(
            header.contains("version 4"),
            "module.toml says 4, the header says {header}"
        );
        assert_eq!(manifest().expect("module.toml").schema_version, 4);
    }
}
