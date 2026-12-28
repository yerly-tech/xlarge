//! crm: leads in the workspace's own pipeline, their activities, won to a
//! partner and a quote, lost with a reason, the pipeline's figures, and the
//! website's inquiry form (spec 091).

pub mod actions;
pub mod approvals;
pub mod deals;
pub mod depth;
pub mod duplicates;
pub mod events;
pub mod forecast;
pub mod hooks;
pub mod inbound;
pub mod meetings;
pub mod merge;
pub mod mine;
pub mod model;
pub mod pipeline;
pub mod plans;
pub mod published;
pub mod reveal;
pub mod thread;
pub mod whatsapp;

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
pub const SURFACES: [(&str, &str); 17] = [
    ("crm.leads", include_str!("../surfaces/leads.toml")),
    ("crm.lead", include_str!("../surfaces/lead.toml")),
    ("crm.pipeline", include_str!("../surfaces/pipeline.toml")),
    ("crm.stages", include_str!("../surfaces/stages.toml")),
    ("crm.stage", include_str!("../surfaces/stage.toml")),
    ("crm.form", include_str!("../surfaces/form.toml")),
    (
        "crm.partner_leads",
        include_str!("../surfaces/partner_leads.toml"),
    ),
    ("crm.deals", include_str!("../surfaces/deals.toml")),
    ("crm.deal", include_str!("../surfaces/deal.toml")),
    ("crm.pipelines", include_str!("../surfaces/pipelines.toml")),
    ("crm.figures", include_str!("../surfaces/figures.toml")),
    ("crm.whatsapp", include_str!("../surfaces/whatsapp.toml")),
    ("crm.mine", include_str!("../surfaces/mine.toml")),
    ("crm.reveal", include_str!("../surfaces/reveal.toml")),
    ("crm.forecast", include_str!("../surfaces/forecast.toml")),
    (
        "crm.activity_plans",
        include_str!("../surfaces/activity_plans.toml"),
    ),
    (
        "crm.activity_plan",
        include_str!("../surfaces/activity_plan.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 9] = [
    include_str!("../help/about.en.md"),
    include_str!("../help/about.tr.md"),
    include_str!("../help/about.de.md"),
    include_str!("../help/form.en.md"),
    include_str!("../help/form.tr.md"),
    include_str!("../help/form.de.md"),
    include_str!("../help/whatsapp.en.md"),
    include_str!("../help/whatsapp.tr.md"),
    include_str!("../help/whatsapp.de.md"),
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
///     xlarge_platform::seed::once(handle, "crm", || actions::seed(handle)).await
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
///             key: "crm.sweep".into(),
///             action: "crm.sweep".into(),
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
    // The morning's bell for activities due that day: a declaration, applied
    // again at every boot, so outside the once.
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "crm.activities_due".into(),
            action: "crm.activities_due".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(5),
            at_minute: Some(0),
        },
        "UTC",
    )
    .await?;
    // The stage robot, a few minutes after the bell, outside the once so a
    // changed hour reaches a workspace that already has the job.
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "crm.stage_robot".into(),
            action: "crm.stage_robot".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(5),
            at_minute: Some(10),
        },
        "UTC",
    )
    .await?;
    plans::sow(handle).await?;
    xlarge_platform::seed::once(handle, "crm", || pipeline::sow(handle)).await
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    let applied = schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await?;
    // A newborn skips the schema's recompute. The ordinary seed still
    // declares plans for the company receiving the module.
    schema::backfill(handle, &manifest, 1, async {
        deals::carry(handle).await?;
        plans::carry(handle).await
    })
    .await?;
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
        assert_eq!(manifest.key, "crm");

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
    fn the_schema_header_names_the_version_the_module_ships() {
        let manifest = manifest().expect("module.toml");
        let header = SCHEMA.lines().next().expect("a header");
        assert!(
            header.contains(&format!("schema version {}", manifest.schema_version)),
            "{header}"
        );
    }
}
