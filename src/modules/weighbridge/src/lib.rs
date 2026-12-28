//! weighbridge: weighing tickets with their first and second weights and the
//! net read, deleted only by a manager with the reason (spec 127).

pub mod actions;
pub mod approvals;
pub mod events;
pub mod hooks;
pub mod model;
pub mod tickets;

use xlarge_platform::error::{AppError, Result};

/// The weighbridge's scale, read through the local device bridge (spec 192,
/// group H). Whole grams; a ticket shows whole grams or kilograms.
pub async fn read_scale(device: &str) -> Result<i64> {
    // `scale` waits at most `devices::BRIDGE_WAIT`. The socket itself does not.
    xlarge_platform::devices::scale(device).await
}

/// The same read with the caller's deadline, so a test can prove a silent
/// bridge is refused without waiting out `devices::BRIDGE_WAIT`.
pub async fn read_scale_within(device: &str, wait: std::time::Duration) -> Result<i64> {
    xlarge_platform::devices::scale_within(device, wait).await
}

/// The same reading in whole kilograms, rounded down for a caller that asks for them.
///
/// Under one kilogram, a negative reading included, is `weighbridge.bad_weight`
/// rather than 0. The caller has not said whether this will be the first
/// weight or the second, so the refusal names no field.
pub async fn read_scale_kg(device: &str) -> Result<i64> {
    let grams = read_scale(device).await?;
    if grams < 1_000 {
        return Err(AppError::new("weighbridge.bad_weight"));
    }
    Ok(grams / 1000)
}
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
pub const SURFACES: [(&str, &str); 2] = [
    ("weighbridge.list", include_str!("../surfaces/list.toml")),
    (
        "weighbridge.ticket",
        include_str!("../surfaces/ticket.toml"),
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
///     xlarge_platform::seed::once(handle, "weighbridge", || actions::seed(handle)).await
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
///             key: "weighbridge.sweep".into(),
///             action: "weighbridge.sweep".into(),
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
    let _ = handle;
    Ok(None)
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    let applied = schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await?;
    schema::backfill(handle, &manifest, 1, tickets::convert_kilograms(handle)).await?;
    // A missing partner or product can become available on a later boot.
    tickets::copy_missing_names(handle).await?;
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
        assert_eq!(manifest.key, "weighbridge");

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
    fn the_help_names_the_scale_button_and_does_not_call_the_cable_later() {
        // turkish-on-purpose: the test checks the Turkish help's old wording.
        for article in HELP {
            assert!(
                !article.contains("later step")
                    && !article.contains("sonraki bir adımdır")
                    && !article.contains("späterer Schritt"),
                "the screen already has the button: {article}"
            );
            assert!(
                article.contains("Read the scale")
                    || article.contains("Teraziyi oku")
                    || article.contains("Waage lesen"),
                "the article should name the button: {article}"
            );
        }
    }
}
