//! calibration: which instruments are under calibration control, every
//! reading ever issued for them, and the gate phase 3 stands on
//! (`published::lock_status`). `README.md` says every rule in plain words.

pub mod actions;
pub mod approvals;
pub mod bookings;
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
pub const SURFACES: [(&str, &str); 7] = [
    ("calibration.list", include_str!("../surfaces/list.toml")),
    // Calibration on the management overview (spec 038).
    (
        "calibration.overview_card",
        include_str!("../surfaces/overview.toml"),
    ),
    // The instruments by calibration state on the first screen (spec 038).
    (
        "calibration.figures_card",
        include_str!("../surfaces/figures.toml"),
    ),
    ("calibration.due", include_str!("../surfaces/due.toml")),
    (
        "calibration.enrol_form",
        include_str!("../surfaces/enrol_form.toml"),
    ),
    (
        "calibration.record_form",
        include_str!("../surfaces/record_form.toml"),
    ),
    // Hung in equipment's bookings screen (ADR 0025, spec 034).
    (
        "calibration.due_in_bookings",
        include_str!("../surfaces/due_in_bookings.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 3] = [
    include_str!("../help/record.de.md"),
    include_str!("../help/record.en.md"),
    include_str!("../help/record.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// What a workspace starts with when this module is granted: the alert that a
/// reading in force has run past its day.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    // Declared, not sown: a workspace made before the warning existed is given
    // it, and one that turned it off keeps it off (`notify::ensure_rule`).
    actions::seed_due_soon(handle).await?;
    actions::upgrade_overdue(handle).await?;
    xlarge_platform::seed::once(handle, "calibration", || actions::seed(handle)).await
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
        assert_eq!(manifest.key, "calibration");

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
}
