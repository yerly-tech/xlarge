//! payment (spec 185): a workspace's own providers for a quote, an invoice,
//! a shop cart or a public course.
//!
//! Demo, bank transfer and iyzico. A secret is sealed on the workspace. The
//! card never lands here. Stripe is not a provider in this build.

pub mod actions;
pub mod approvals;
pub mod cards;
mod companies;
pub mod credits;
pub mod engine;
pub mod events;
pub mod hooks;
pub mod model;
pub mod paytr_fake;
pub mod port;
pub mod providers;
pub mod published;
pub mod settings;
pub mod terminal;
mod units;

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
    ("payment.refunds", include_str!("../surfaces/refunds.toml")),
    (
        "payment.return_payment",
        include_str!("../surfaces/return_payment.toml"),
    ),
    (
        "payment.settings",
        include_str!("../surfaces/settings.toml"),
    ),
    ("payment.quote_link", include_str!("../surfaces/quote.toml")),
    (
        "payment.invoice_link",
        include_str!("../surfaces/invoice.toml"),
    ),
    ("payment.cards", include_str!("../surfaces/cards.toml")),
    ("payment.credits", include_str!("../surfaces/credits.toml")),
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
///     xlarge_platform::seed::once(handle, "payment", || actions::seed(handle)).await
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
///             key: "payment.sweep".into(),
///             action: "payment.sweep".into(),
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
    // Who says yes to a change of a named transfer IBAN, unless the workspace
    // has said: a manager, never the one who asked.
    // Outside a once, so a workspace made before it has one.
    xlarge_platform::approval::ensure_default_policy(handle, settings::IBAN_CHANGE, &["manager"])
        .await?;
    // PayTR and iyzico are asked about the payments whose notice has not come,
    // each by a job of its own. A workspace with none asks nobody.
    for ask in ["payment.ask_paytr", "payment.ask_iyzico"] {
        xlarge_platform::jobs::ensure(
            handle,
            xlarge_platform::jobs::NewJob {
                key: ask.into(),
                action: ask.into(),
                input: None,
                schedule: xlarge_platform::jobs::Schedule::Every,
                every_seconds: Some(300),
                at_hour: None,
                at_minute: None,
            },
            "UTC",
        )
        .await?;
    }
    Ok(None)
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // The company of a payment from before is `companies`' to write, from what
    // was paid: the default fill would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[("payment_transaction", "company")],
    )
    .await?;
    let give = companies::give_old_payments_a_company(handle);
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
        assert_eq!(manifest.key, "payment");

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

    /// The stored-card charge form is one write (spec 032). The client reads
    /// `once` and never the action's name, so the flag has to be on the form.
    #[test]
    fn the_card_charge_form_is_taken_once() {
        let cards = SURFACES
            .iter()
            .find(|(name, _)| *name == "payment.cards")
            .map(|(_, text)| *text)
            .expect("cards surface");
        let form = cards
            .split("[[components]]")
            .find(|part| part.contains("id = \"charge\""))
            .expect("charge form");
        assert!(
            form.contains("submit = \"payment.charge_card\""),
            "the charge form submits the card charge"
        );
        assert!(
            form.contains("once = true"),
            "the charge form must be marked once so a second click is the same charge"
        );
    }
}
