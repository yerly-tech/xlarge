//! Partners: the customers and suppliers every other module points at.
//!
//! The first module, and therefore the template. Everything a module is made of
//! appears here once: a manifest, a schema, the entity, the actions, and tests
//! that try to break the rules the schema is supposed to hold.

pub mod actions;
pub mod addin;
pub mod approvals;
pub mod autopost;
pub mod company_data;
pub mod credits;
pub mod depth;
pub mod endpoint;
pub mod events;
pub mod hooks;
pub mod merge;
pub mod model;
pub mod places;
pub mod published;
pub mod tax;

use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::{db::Handle, schema};

/// This module's declaration, parsed once from the file that sits next to the
/// code rather than from a list kept somewhere central.
pub fn manifest() -> Result<ModuleManifest> {
    ModuleManifest::parse(include_str!("../module.toml"))
}

/// What this module adds to other modules' tables. Applied after every module's
/// own schema, so the owner's `DEFINE TABLE OVERWRITE` has already run.
pub const EXTENDS: &str = include_str!("../extends.surql");

/// The schema this module owns.
pub const SCHEMA: &str = include_str!("../schema.surql");

/// The screens this module ships, as data. Parsed once, checked against the
/// catalog by a test so a broken definition cannot reach a browser.
pub const SURFACES: [(&str, &str); 4] = [
    ("partners.list", include_str!("../surfaces/list.toml")),
    ("partners.form", include_str!("../surfaces/form.toml")),
    ("partners.partner", include_str!("../surfaces/partner.toml")),
    ("partners.map", include_str!("../surfaces/map.toml")),
];

/// This module's dictionaries, compiled in so a missing one is a build error
/// rather than a blank label in production.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 6] = [
    include_str!("../help/add.de.md"),
    include_str!("../help/add.en.md"),
    include_str!("../help/add.tr.md"),
    include_str!("../help/edit.de.md"),
    include_str!("../help/edit.en.md"),
    include_str!("../help/edit.tr.md"),
];

/// The dictionary for a language, or English when we do not have it yet.
pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// The writes that change where the company's money goes when it pays a
/// supplier.
pub const BANK_WRITES: [&str; 2] = ["partners.add_bank", "partners.archive_bank"];

/// What a workspace starts with: adding a partner's bank account, or putting
/// one away, waits for a manager's yes, until the owner changes the tier on
/// the approvals screen. Once ever, so a tier the owner removed stays
/// removed; a workspace from before it is given it at its next start.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    xlarge_platform::seed::once(handle, "partners", || async {
        let mut sown = 0;
        for action in BANK_WRITES {
            let subject = xlarge_platform::approval::any_write(action);
            if xlarge_platform::approval::ensure_default_policy(handle, &subject, &["manager"])
                .await?
            {
                sown += 1;
            }
        }
        Ok(sown)
    })
    .await
}

/// Bring one tenant's database up to this module's schema version. Safe to call
/// on every boot: applying it twice changes nothing.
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
    fn the_manifest_parses_and_declares_its_actions() {
        let manifest = manifest().expect("module.toml should parse");
        assert_eq!(manifest.key, "partners");
        assert!(
            manifest
                .extends
                .actions
                .contains(&"partners.create".to_string())
        );
        assert_eq!(manifest.extends.nav.len(), 2);
    }

    #[test]
    fn every_dictionary_the_manifest_declares_exists() {
        let manifest = manifest().expect("module.toml should parse");
        assert!(manifest.extends.i18n.contains(&"en".to_string()));
        assert!(manifest.extends.i18n.contains(&"tr".to_string()));
        // The dictionaries are compiled in, so a missing one is a build error.
        assert!(!EN.is_empty() && !TR.is_empty());
    }
}
