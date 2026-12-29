//! employees: the people who work in a workspace, and the positions they hold.
//!
//! What a card keeps, how long, and who may see which part of it is the
//! decision of 2026-09-18 (spec 003, employees); `README.md` says
//! every rule in plain words.

pub mod actions;
pub mod approvals;
pub mod chart;
pub mod contracts;
pub mod events;
pub mod hooks;
pub mod model;
pub mod published;
pub mod skills;
pub mod tags;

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
pub const SURFACES: [(&str, &str); 16] = [
    (
        "employees.account_card",
        include_str!("../surfaces/account_card.toml"),
    ),
    (
        "employees.directory",
        include_str!("../surfaces/directory.toml"),
    ),
    ("employees.list", include_str!("../surfaces/list.toml")),
    ("employees.card", include_str!("../surfaces/card.toml")),
    // Hung in a department's own screen (ADR 0025, spec 009).
    (
        "employees.department_people",
        include_str!("../surfaces/department_people.toml"),
    ),
    ("employees.form", include_str!("../surfaces/form.toml")),
    (
        "employees.positions",
        include_str!("../surfaces/positions.toml"),
    ),
    (
        "employees.position_form",
        include_str!("../surfaces/position_form.toml"),
    ),
    (
        "employees.unlinked",
        include_str!("../surfaces/unlinked.toml"),
    ),
    // Spec 118: the org chart, and four eyes before somebody leaves.
    (
        "employees.org_chart",
        include_str!("../surfaces/org_chart.toml"),
    ),
    (
        "employees.settings",
        include_str!("../surfaces/settings.toml"),
    ),
    // Spec 178: skill types, skills and levels, and the gap report.
    ("employees.skills", include_str!("../surfaces/skills.toml")),
    (
        "employees.workplaces",
        include_str!("../surfaces/workplaces.toml"),
    ),
    (
        "employees.leaving_reasons",
        include_str!("../surfaces/leaving_reasons.toml"),
    ),
    (
        "employees.contracts",
        include_str!("../surfaces/contracts.toml"),
    ),
    // Spec 178, C38: a catalogue of tags a card can carry.
    ("employees.tags", include_str!("../surfaces/tags.toml")),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 9] = [
    include_str!("../help/account.de.md"),
    include_str!("../help/account.en.md"),
    include_str!("../help/account.tr.md"),
    include_str!("../help/card.de.md"),
    include_str!("../help/card.en.md"),
    include_str!("../help/card.tr.md"),
    include_str!("../help/directory.de.md"),
    include_str!("../help/directory.en.md"),
    include_str!("../help/directory.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// What a workspace starts with when this module is granted: the default
/// positions, once and only once, and the reporting-line key every change of
/// manager writes (schema.surql explains why that key has to exist before two
/// people race for it).
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    // Who decides a leaving under four eyes, unless the workspace has said:
    // a manager, never the one who asked (spec 118). Outside the once, so a
    // workspace made before it has one.
    xlarge_platform::approval::ensure_default_policy(handle, chart::LEAVING, &["manager"]).await?;
    xlarge_platform::seed::once(handle, "employees", || actions::seed(handle)).await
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
        assert_eq!(manifest.key, "employees");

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

    /// The phone is personal on every action of this module, including the
    /// reads: a hook on any of them is never handed a number.
    #[test]
    fn every_action_of_this_module_declares_the_phone_personal() {
        for def in actions::definitions() {
            assert!(
                def.personal.contains(&"phone"),
                "{} does not declare the phone personal",
                def.name
            );
        }
    }

    /// `employees.link` is a verb nobody has given a meaning to, which is what
    /// keeps it the owner's alone. The day somebody gives `link` a meaning,
    /// this goes red and the question is asked again on purpose.
    #[test]
    fn the_link_permission_reaches_the_owner_alone() {
        use xlarge_platform::identity::Role;
        use xlarge_platform::permission::{Verb, allows};
        assert_eq!(Verb::of("employees.link"), Verb::Unknown);
        assert!(allows(Role::Owner, "employees.link"));
        for role in [Role::Manager, Role::Operator, Role::Accountant, Role::Staff] {
            assert!(!allows(role, "employees.link"), "{role:?} may link");
        }
        let link = actions::definitions()
            .into_iter()
            .find(|def| def.name == "employees.link_user")
            .expect("declared");
        assert_eq!(link.permission, "employees.link");
    }

    /// The README's schema version is the manifest's. A reader who stops at
    /// an older number misses skills, contracts, tags, workplaces, and hour cost.
    #[test]
    fn the_readme_names_the_schema_version() {
        let manifest = manifest().expect("module.toml");
        let readme = include_str!("../README.md");
        let line = readme
            .lines()
            .find(|line| line.contains("Schema version"))
            .expect("the schema version row");
        let cell = line.split('|').nth(2).map(str::trim);
        let version = manifest.schema_version.to_string();
        assert_eq!(cell, Some(version.as_str()), "README says {line:?}");
        let header = SCHEMA.lines().next().unwrap_or_default();
        assert!(
            header.contains(&format!("schema version {version}.")),
            "schema header {header:?} does not match {version}"
        );
    }

    /// Schema guards and scheduled bell rules cannot call `published::of_user`,
    /// so the owner publishes the account link they read inside the database.
    #[test]
    fn the_account_link_is_published_for_database_rules() {
        let manifest = manifest().expect("module.toml");
        assert!(
            manifest
                .publishes
                .fields
                .iter()
                .any(|field| field == "employees.user"),
            "the account link is not published: {:?}",
            manifest.publishes.fields
        );
    }
}
