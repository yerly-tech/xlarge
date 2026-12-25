//! currency: the currencies a workspace may write a document in, and what one
//! of them was worth in the workspace's own on a day (spec 013).
//!
//! Every currency in ISO 4217 is here; the lira, the dollar, the euro and the
//! pound are switched on, and the workspace's own is always offered. A rate is
//! typed for a day and a currency, and a second one for that day replaces the
//! first. A document keeps the rate it was written at. The Central Bank's daily
//! rates are read from the address a workspace gives (`central_bank`, spec
//! 023).

pub mod actions;
pub mod approvals;
pub mod central_bank;
pub mod events;
pub mod hooks;
pub mod iso;
pub mod lookups;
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
    ("currency.list", include_str!("../surfaces/list.toml")),
    (
        "currency.currency",
        include_str!("../surfaces/currency.toml"),
    ),
    (
        "currency.central_bank",
        include_str!("../surfaces/central_bank.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 6] = [
    include_str!("../help/central_bank.de.md"),
    include_str!("../help/central_bank.en.md"),
    include_str!("../help/central_bank.tr.md"),
    include_str!("../help/rates.de.md"),
    include_str!("../help/rates.en.md"),
    include_str!("../help/rates.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// Sow every currency in ISO 4217, on every boot. A code already here is left
/// exactly as it is, switched on or off. A code the list gains later is
/// inserted the next time the workspace boots. `seed::once` would skip that
/// workspace forever after the first sow.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    Ok(Some(actions::seed(handle).await?))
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
        assert_eq!(manifest.key, "currency");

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
    fn the_readme_and_schema_header_say_this_is_version_3_with_the_bank_reader() {
        let header = SCHEMA.lines().next().expect("a header");
        assert!(header.contains("schema version 3"), "{header}");
        let readme = include_str!("../README.md");
        assert!(
            readme.contains("| Schema version | 3 |"),
            "the readme still names another schema version"
        );
        assert!(
            !readme.contains("Not here yet"),
            "the readme still says the bank reader is not built"
        );
    }
}
