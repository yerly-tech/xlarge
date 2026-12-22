//! inspection: inspections planned, given to an authorised inspector, done
//! against a copied checklist, and frozen as a report (spec 158).

pub mod actions;
pub mod approvals;
pub mod events;
pub mod hooks;
pub mod model;
pub mod photos;
pub mod published;
pub mod register;
pub mod reports;
pub mod retention;
pub mod visits;

use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::{db::Handle, schema};

/// This module's declaration, parsed from the file next to the code.
pub fn manifest() -> Result<ModuleManifest> {
    ModuleManifest::parse(include_str!("../module.toml"))
}

/// What this module adds to other modules' tables. Empty: an inspection does
/// not grow a service job, a quality checklist or a laboratory sample.
pub const EXTENDS: &str = include_str!("../extends.surql");

/// The schema this module owns.
pub const SCHEMA: &str = include_str!("../schema.surql");

/// The screens this module ships, as data.
pub const SURFACES: [(&str, &str); 10] = [
    ("inspection.list", include_str!("../surfaces/list.toml")),
    ("inspection.one", include_str!("../surfaces/one.toml")),
    ("inspection.today", include_str!("../surfaces/today.toml")),
    (
        "inspection.regions",
        include_str!("../surfaces/regions.toml"),
    ),
    (
        "inspection.schemes",
        include_str!("../surfaces/schemes.toml"),
    ),
    (
        "inspection.templates",
        include_str!("../surfaces/templates.toml"),
    ),
    (
        "inspection.template",
        include_str!("../surfaces/template.toml"),
    ),
    (
        "inspection.authorisations",
        include_str!("../surfaces/authorisations.toml"),
    ),
    (
        "inspection.retention",
        include_str!("../surfaces/retention.toml"),
    ),
    (
        "inspection.retention_one",
        include_str!("../surfaces/retention_one.toml"),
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

/// Nothing is sown. The nightly retention pass is declared again on every
/// start so existing workspaces keep the current schedule.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "inspection.sweep_retention".into(),
            action: "inspection.sweep_retention".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(3),
            at_minute: Some(35),
        },
        "UTC",
    )
    .await?;
    Ok(None)
}

/// Bring one tenant's database up to this module's schema version. Version 1
/// could leave several current rows at one revision; keep them all as a chain
/// before the version 2 guard is built.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    if schema::migration_version(handle, &manifest.key, manifest.schema_version)
        .await?
        .is_some_and(|version| version < 2)
    {
        handle
            .conn()
            .query(
                "FOR $report IN (SELECT id, inspection, revision, issued_at FROM inspection_report
                                 WHERE replaced_by = NONE ORDER BY issued_at, id) {
                     LET $previous = (SELECT VALUE id FROM inspection_report
                                      WHERE inspection = $report.inspection
                                        AND revision = $report.revision
                                        AND (issued_at < $report.issued_at
                                             OR (issued_at = $report.issued_at AND id < $report.id))
                                      ORDER BY issued_at DESC, id DESC LIMIT 1)[0];
                     IF $previous != NONE {
                         UPDATE inspection_report SET replaced_by = $previous WHERE id = $report.id;
                     };
                 };",
            )
            .await?
            .check()?;
    }
    let applied = schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await?;
    let mut response = handle
        .conn()
        .query("SELECT VALUE file FROM inspection_report")
        .await?;
    let files: Vec<String> = response.take(0)?;
    for file in files {
        match xlarge_platform::files::get(handle, &file).await {
            Ok(attachment) if attachment.read_permission.is_none() => {
                xlarge_platform::files::set_read_permission(handle, &file, retention::READERS)
                    .await?;
            }
            Ok(_) => {}
            Err(err) if err.code == "files.not_found" => {}
            Err(err) => return Err(err),
        }
    }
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
        assert_eq!(manifest.key, "inspection");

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
