//! documents (spec 021): controlled documents with their files and versions,
//! folders, required reading, signature requests, and contracts.

pub mod actions;
pub mod approvals;
pub mod content;
pub mod contracts;
pub mod documents;
pub mod events;
pub mod hooks;
pub mod model;
pub mod post;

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
pub const SURFACES: [(&str, &str); 15] = [
    (
        "documents.documents",
        include_str!("../surfaces/documents.toml"),
    ),
    (
        "documents.document",
        include_str!("../surfaces/document.toml"),
    ),
    ("documents.file", include_str!("../surfaces/file.toml")),
    (
        "documents.revision",
        include_str!("../surfaces/revision.toml"),
    ),
    (
        "documents.revision_file",
        include_str!("../surfaces/revision_file.toml"),
    ),
    (
        "documents.folders",
        include_str!("../surfaces/folders.toml"),
    ),
    ("documents.folder", include_str!("../surfaces/folder.toml")),
    (
        "documents.my_reading",
        include_str!("../surfaces/my_reading.toml"),
    ),
    (
        "documents.signature",
        include_str!("../surfaces/signature.toml"),
    ),
    (
        "documents.contracts",
        include_str!("../surfaces/contracts.toml"),
    ),
    (
        "documents.contract",
        include_str!("../surfaces/contract.toml"),
    ),
    (
        "documents.partner_contracts",
        include_str!("../surfaces/partner_contracts.toml"),
    ),
    (
        "documents.unfiled",
        include_str!("../surfaces/unfiled.toml"),
    ),
    ("documents.stock", include_str!("../surfaces/stock.toml")),
    ("documents.post", include_str!("../surfaces/post.toml")),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 6] = [
    include_str!("../help/contracts.de.md"),
    include_str!("../help/contracts.en.md"),
    include_str!("../help/contracts.tr.md"),
    include_str!("../help/publish.de.md"),
    include_str!("../help/publish.en.md"),
    include_str!("../help/publish.tr.md"),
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
///     xlarge_platform::seed::once(handle, "documents", || actions::seed(handle)).await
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
///             key: "documents.sweep".into(),
///             action: "documents.sweep".into(),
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
    // Declared, not sown: the review and the contract alerts reach a workspace
    // made before them, and one that changed or turned them off keeps its
    // change (`notify::ensure_rule`).
    documents::review_rule(handle).await?;
    contracts::ending_rule(handle).await?;
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "documents.renew_due".into(),
            action: "documents.renew_due".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(1),
            at_minute: Some(10),
        },
        "UTC",
    )
    .await?;
    // The lock two folder moves meet on. Once per workspace: a later boot
    // must not move its clock. A workspace that already had the module gets
    // the row from the schema recompute instead.
    xlarge_platform::seed::once(handle, "documents", || {
        documents::ensure_folder_lock(handle)
    })
    .await
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // The company of a dispatch from before is that of what it is about: the
    // default fill would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[("dispatch", "company")],
    )
    .await?;
    let give = post::give_old_dispatches_a_company(handle);
    schema::backfill(handle, &manifest, 1, give).await?;
    Ok(applied)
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
        assert_eq!(manifest.key, "documents");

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
