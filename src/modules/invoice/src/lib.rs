//! invoice (spec 020): invoices, their profiles and numbers, the UBL-TR file,
//! and the workspace's fiscal identity.

pub(crate) mod abroad;
pub mod actions;
pub(crate) mod allocation;
pub mod approvals;
pub mod collections;
pub mod company_partner;
pub mod down;
pub mod emv;
pub mod epc;
pub mod events;
pub mod exemption;
pub mod files;
pub mod fiscal;
pub mod grids;
pub mod hooks;
pub mod identity;
pub mod intercompany;
pub mod invoices;
pub mod letters;
pub mod mailing;
pub mod margins;
pub(crate) mod meet;
pub mod model;
pub mod needs;
pub mod notes;
pub mod payee;
pub mod posting;
pub mod published;
pub mod purchases;
pub mod rounding;
pub mod rules;
pub mod tags;
pub mod tax_engine;
pub mod terms;
pub mod ubl;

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
pub const SURFACES: [(&str, &str); 22] = [
    (
        "invoice.invoices",
        include_str!("../surfaces/invoices.toml"),
    ),
    ("invoice.invoice", include_str!("../surfaces/invoice.toml")),
    ("invoice.sheet", include_str!("../surfaces/sheet.toml")),
    ("invoice.ubl", include_str!("../surfaces/ubl.toml")),
    ("invoice.peppol", include_str!("../surfaces/peppol.toml")),
    ("invoice.cii", include_str!("../surfaces/cii.toml")),
    (
        "invoice.xrechnung_ubl",
        include_str!("../surfaces/xrechnung_ubl.toml"),
    ),
    (
        "invoice.xrechnung_cii",
        include_str!("../surfaces/xrechnung_cii.toml"),
    ),
    ("invoice.facturx", include_str!("../surfaces/facturx.toml")),
    (
        "invoice.identity",
        include_str!("../surfaces/identity.toml"),
    ),
    (
        "invoice.partner_fiscal",
        include_str!("../surfaces/partner_fiscal.toml"),
    ),
    (
        "invoice.withholding",
        include_str!("../surfaces/withholding.toml"),
    ),
    (
        "invoice.fiscal_positions",
        include_str!("../surfaces/fiscal_positions.toml"),
    ),
    // What happens after an invoice is issued (spec 026).
    ("invoice.payment", include_str!("../surfaces/payment.toml")),
    ("invoice.return", include_str!("../surfaces/return.toml")),
    (
        "invoice.return_sheet",
        include_str!("../surfaces/return_sheet.toml"),
    ),
    (
        "invoice.receivables",
        include_str!("../surfaces/receivables.toml"),
    ),
    ("invoice.aging", include_str!("../surfaces/aging.toml")),
    (
        "invoice.invoiced",
        include_str!("../surfaces/invoiced.toml"),
    ),
    ("invoice.margins", include_str!("../surfaces/margins.toml")),
    (
        "invoice.fiscal_position",
        include_str!("../surfaces/fiscal_position.toml"),
    ),
    (
        "invoice.tax_policy",
        include_str!("../surfaces/tax_policy.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// The written walks this module ships (spec 150, part D). Checked at boot.
pub const GUIDES: [&str; 1] = [include_str!("../guides/first.toml")];

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 15] = [
    include_str!("../help/despatch.de.md"),
    include_str!("../help/despatch.en.md"),
    include_str!("../help/despatch.tr.md"),
    include_str!("../help/issue.de.md"),
    include_str!("../help/issue.en.md"),
    include_str!("../help/issue.tr.md"),
    include_str!("../help/withholding.de.md"),
    include_str!("../help/withholding.en.md"),
    include_str!("../help/withholding.tr.md"),
    include_str!("../help/payment.de.md"),
    include_str!("../help/payment.en.md"),
    include_str!("../help/payment.tr.md"),
    include_str!("../help/return.de.md"),
    include_str!("../help/return.en.md"),
    include_str!("../help/return.tr.md"),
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
///     xlarge_platform::seed::once(handle, "invoice", || actions::seed(handle)).await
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
///             key: "invoice.sweep".into(),
///             action: "invoice.sweep".into(),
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
    // Declared, not sown: the overdue alert and its escalation reach a
    // workspace made before them, and one that changed or turned them off
    // keeps its change (`notify::ensure_rule`, spec 026).
    collections::alert_rules(handle).await?;
    // The export position is the country package's (spec 186). A workspace
    // that has chosen a country loads it from the package. One that has not
    // chosen still gets it here, and a name or a map it set stays (spec 178).
    if xlarge_platform::country::chosen(handle).await?.is_none() {
        fiscal::ensure(handle).await?;
    }
    // Declared, so a workspace moving here mid-year raises the count to
    // follow its last invoice before it issues its first (spec 133).
    for key in invoices::SERIES {
        invoices::the_series(handle, key).await?;
    }
    // Issued lines written before their rate had a declaration tag take it
    // once. A workspace that already ran this keeps the marker and skips.
    invoices::backfill_tags(handle).await?;
    // An invoice issued before the seller account was copied takes, once,
    // the account its files printed then.
    payee::backfill(handle).await?;
    // An invoice issued before its lines kept what they came to keeps, once,
    // the amounts its screen showed.
    invoices::backfill_figures(handle).await?;
    // Asked again at every boot: a draft counts at the places its file prints.
    invoices::drafts_at_the_file_s_places(handle).await?;
    Ok(None)
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    let applied = schema::apply(handle, &manifest.key, manifest.schema_version, SCHEMA).await?;
    // Every company receives the partner that is that company, including one
    // written before the field (spec 189). This runs every time, not only
    // when the schema changed. Partners may not be migrated yet; then this
    // does nothing and [`extend`] writes the partner.
    company_partner::ensure_all(handle).await?;
    allocation::freeze_payments(handle).await?;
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
    let applied =
        schema::apply_when_changed(handle, &format!("{}__extends", manifest.key), EXTENDS).await?;
    // Every module's own schema has been applied, including partners when
    // this module was carried and migrated first (spec 189).
    company_partner::ensure_all_after_schemas(handle).await?;
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_parses_and_matches_what_the_module_ships() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.key, "invoice");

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

    /// The module's own page and the schema comment name what the files write.
    #[test]
    fn the_readme_and_the_schema_header_match_the_files() {
        let readme = include_str!("../README.md");
        assert!(
            !readme.contains("no Leitweg-ID is stored"),
            "the readme still says no Leitweg-ID is stored"
        );
        assert!(
            !readme.contains("because no bank account is stored"),
            "the readme still says no bank account is stored"
        );
        assert!(
            readme.contains("partner's Leitweg-ID") && readme.contains("code 58"),
            "the readme should name the stored Leitweg-ID and payment means 58"
        );
        let header = SCHEMA.lines().next().expect("a schema header");
        let version = manifest().expect("module.toml").schema_version;
        assert!(
            header.contains(&format!("schema version {version}:")),
            "schema header is {header}; module.toml says {version}"
        );
    }
}
