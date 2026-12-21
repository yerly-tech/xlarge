//! Import from another ERP (spec 164).
//!
//! An owner loads an export already taken out of another ERP.
//! The dry run reads a file and says what a commit would do. The commit
//! writes the partners, products, accounts, open customer invoices and one
//! opening entry that dry run accepted, and the PDF that belongs to an
//! invoice. A credit note is refused. A vendor bill is skipped. The opening
//! entry is the only journal line this load writes.

pub mod actions;
pub mod approvals;
pub mod events;
pub mod hooks;

mod invoices;
mod load;
mod opening;
mod pdf;
mod plan;
mod rename;

/// The PDF reader, so a test can feed it hostile bytes without a workspace.
/// Nothing outside this module calls it.
#[doc(hidden)]
pub use pdf::plan as plan_pdfs;
mod rpc;
mod sheet;
mod xls;
mod xlsx;

pub use sheet::{Table, read};

use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::{db::Handle, schema};

/// The key this module had in earlier builds, the one place it is written.
/// A workspace brought up by this build has its tables, its marks and its
/// grants moved from it to this module's key (`rename`).
pub const EARLIER_KEY: &str = "odoo";

/// This module's declaration, parsed from the file next to the code.
pub fn manifest() -> Result<ModuleManifest> {
    ModuleManifest::parse(include_str!("../module.toml"))
}

/// What this module adds to other modules' tables.
pub const EXTENDS: &str = include_str!("../extends.surql");

/// The schema this module owns.
pub const SCHEMA: &str = include_str!("../schema.surql");

/// The screens this module ships, as data.
pub const SURFACES: [(&str, &str); 1] =
    [("erp_import.load", include_str!("../surfaces/load.toml"))];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module: one article per file and language.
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

/// Nothing to give a workspace yet. The chart, the rates and the units stay
/// where their owners sowed them.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    let _ = handle;
    Ok(None)
}

/// Bring one tenant's database up to this module's schema version. What the
/// workspace kept under the earlier key moves first, so the apply is an
/// upgrade of those tables and not a second, empty set beside them.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    let moved = rename::move_workspace(handle).await?;
    let applied = schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await?;
    Ok(applied || moved)
}

/// Move a workspace's tables, people's grants, jobs and marks from
/// [`EARLIER_KEY`] to this module's key. A boot runs it before it reads which
/// modules the workspace carries: that read looks for this key. Returns
/// whether anything was under the earlier key.
pub async fn move_earlier_key(handle: &Handle) -> Result<bool> {
    rename::move_workspace(handle).await
}

/// Move one workspace's rows in the platform's database from
/// [`EARLIER_KEY`]: its grant, its app day, what it pays for, the app its
/// free plan keeps, and the server's free list. `platform` is a handle on the platform's database.
pub async fn move_earlier_grants(platform: &Handle, tenant: &str) -> Result<()> {
    rename::move_platform(platform, tenant).await
}

/// Move the price list's lines for this app from [`EARLIER_KEY`] to this
/// module's key, in every version (`xlarge_platform::prices::move_app_lines`).
/// `platform` is a handle on the platform's database.
pub async fn move_earlier_prices(platform: &Handle) -> Result<()> {
    let manifest = manifest()?;
    xlarge_platform::prices::move_app_lines(platform, EARLIER_KEY, &manifest.key).await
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
        assert_eq!(manifest.key, "erp_import");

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
