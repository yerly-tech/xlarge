//! edocument (spec 184): the community e-document core.
//!
//! It checks the UBL-TR 1.2 file `invoice` already writes, keeps an incoming
//! draft, and shows the invoice and delivery PDFs the product already prints.
//! It owns the provider trait. This build wires no provider, so send is refused.
//! The live connection stays with the paid add-on and is not in this crate.

pub mod actions;
pub mod approvals;
pub mod check;
mod company;
pub mod despatch;
pub mod events;
pub mod hooks;
pub mod model;
pub mod network;
pub mod peppol;
pub mod provider;
pub mod rules;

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
pub const SURFACES: [(&str, &str); 4] = [
    ("edocument.drafts", include_str!("../surfaces/drafts.toml")),
    ("edocument.peppol", include_str!("../surfaces/peppol.toml")),
    (
        "edocument.despatch",
        include_str!("../surfaces/despatch.toml"),
    ),
    (
        "edocument.despatch_file",
        include_str!("../surfaces/despatch_file.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036).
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

/// Nothing to sow, and nothing this module runs by itself. Send is a person's
/// act, and this build has no provider to ask.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    let _ = handle;
    Ok(None)
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // The company of a row from before is `company`'s to write, from what the
    // row is of: the default fill would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[
            ("edocument_draft", "company"),
            ("account_peppol", "company"),
        ],
    )
    .await?;
    let give = company::give_old_documents_a_company(handle);
    schema::backfill(handle, &manifest, 1, give).await?;
    Ok(applied)
}

/// Apply what this module adds to other modules' tables.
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
        assert_eq!(manifest.key, "edocument");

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

    /// A file once in each company is schema version 10. The header says the same
    /// number the module declares.
    #[test]
    fn the_schema_header_says_version_10() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.schema_version, 10);
        let header = SCHEMA.lines().next().unwrap_or("");
        assert!(
            header.contains("schema version 10"),
            "schema header: {header}"
        );
    }
}
