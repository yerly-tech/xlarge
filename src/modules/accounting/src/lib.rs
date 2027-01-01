//! accounting: the double-entry ledger (spec 027).
//!
//! The chart of accounts, sown from the Turkish uniform chart; the journal,
//! whose entries are balanced, written whole and never changed, corrected only
//! by a reversal; the months, closed by the owner. Every rule the previous
//! system kept in one Rust function is the database's here.

pub mod accrued;
pub mod actions;
pub mod analytic;
pub mod approvals;
pub mod autopost;
pub mod budget;
pub mod chart;
pub mod check;
pub mod deferral;
pub mod events;
pub mod hooks;
pub mod intake;
pub mod kpi;
pub mod ledger;
pub mod model;
pub mod posting;
pub mod profit;
pub mod published;
pub mod statements;

use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::{db::Handle, schema};

/// This module's declaration, parsed from the file next to the code.
pub fn manifest() -> Result<ModuleManifest> {
    xlarge_platform::books::register_month_check(|handle, period| {
        Box::pin(published::month_is_closed(handle, period))
    });
    ModuleManifest::parse(include_str!("../module.toml"))
}

/// What this module adds to other modules' tables. Applied after every module's
/// own schema, so the owner's `DEFINE TABLE OVERWRITE` has already run.
pub const EXTENDS: &str = include_str!("../extends.surql");

/// The schema this module owns.
pub const SCHEMA: &str = include_str!("../schema.surql");

/// Counts for the ledger repair, versioned with that pass.
pub const BACKFILL_INDEXES: &str = include_str!("../backfill_indexes.surql");

/// The screens this module ships, as data.
pub const SURFACES: [(&str, &str); 26] = [
    (
        "accounting.accounts",
        include_str!("../surfaces/accounts.toml"),
    ),
    (
        "accounting.account",
        include_str!("../surfaces/account.toml"),
    ),
    (
        "accounting.entries",
        include_str!("../surfaces/entries.toml"),
    ),
    ("accounting.entry", include_str!("../surfaces/entry.toml")),
    (
        "accounting.periods",
        include_str!("../surfaces/periods.toml"),
    ),
    (
        "accounting.deferrals",
        include_str!("../surfaces/deferrals.toml"),
    ),
    (
        "accounting.accrual_start",
        include_str!("../surfaces/accrual_start.toml"),
    ),
    (
        "accounting.accrual_orders",
        include_str!("../surfaces/accrual_orders.toml"),
    ),
    (
        "accounting.accrual_preview",
        include_str!("../surfaces/accrual_preview.toml"),
    ),
    (
        "accounting.accrual_pair",
        include_str!("../surfaces/accrual_pair.toml"),
    ),
    (
        "accounting.profiles",
        include_str!("../surfaces/profiles.toml"),
    ),
    (
        "accounting.trial_balance",
        include_str!("../surfaces/trial_balance.toml"),
    ),
    (
        "accounting.balance_sheet",
        include_str!("../surfaces/balance_sheet.toml"),
    ),
    (
        "accounting.income_statement",
        include_str!("../surfaces/income_statement.toml"),
    ),
    (
        "accounting.partner_statement",
        include_str!("../surfaces/partner_statement.toml"),
    ),
    (
        "accounting.findings",
        include_str!("../surfaces/findings.toml"),
    ),
    (
        "accounting.partner_balance",
        include_str!("../surfaces/partner_balance.toml"),
    ),
    (
        "accounting.receivables",
        include_str!("../surfaces/receivables.toml"),
    ),
    (
        "accounting.profitability",
        include_str!("../surfaces/profitability.toml"),
    ),
    ("accounting.kpis", include_str!("../surfaces/kpis.toml")),
    (
        "accounting.overview_card",
        include_str!("../surfaces/overview.toml"),
    ),
    (
        "accounting.payables",
        include_str!("../surfaces/payables.toml"),
    ),
    (
        "accounting.analytic",
        include_str!("../surfaces/analytic.toml"),
    ),
    (
        "accounting.analytic_report",
        include_str!("../surfaces/analytic_report.toml"),
    ),
    (
        "accounting.invoice_analytic",
        include_str!("../surfaces/invoice_analytic.toml"),
    ),
    (
        "accounting.budgets",
        include_str!("../surfaces/budgets.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 15] = [
    include_str!("../help/books.de.md"),
    include_str!("../help/books.en.md"),
    include_str!("../help/books.tr.md"),
    include_str!("../help/closing.de.md"),
    include_str!("../help/closing.en.md"),
    include_str!("../help/closing.tr.md"),
    include_str!("../help/entry.de.md"),
    include_str!("../help/entry.en.md"),
    include_str!("../help/entry.tr.md"),
    include_str!("../help/statements.de.md"),
    include_str!("../help/statements.en.md"),
    include_str!("../help/statements.tr.md"),
    include_str!("../help/profitability.de.md"),
    include_str!("../help/profitability.en.md"),
    include_str!("../help/profitability.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// What a workspace is given when it is granted this module, and what it is
/// given again at every boot.
///
/// The work the ledger runs by itself is declared first, outside the once, so
/// a changed schedule reaches every workspace: every night, what was issued,
/// paid and returned is posted (spec 027). The starting data — the chart and
/// the posting profiles — is sown once, and what a later build adds to it is
/// added at every boot where it is missing (spec 079).
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    // Before the night's posting run: drafts whose day has arrived go first,
    // so the posting run can see an invoice the job just issued (spec 196).
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "accounting.autopost".into(),
            action: "accounting.autopost".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(23),
            at_minute: Some(0),
        },
        "UTC",
    )
    .await?;
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "accounting.post".into(),
            action: "accounting.post".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Daily,
            every_seconds: None,
            at_hour: Some(23),
            at_minute: Some(30),
        },
        "UTC",
    )
    .await?;
    // Twice a day, documents and the journal are compared.
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "accounting.check".into(),
            action: "accounting.check".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(43_200),
            at_hour: None,
            at_minute: None,
        },
        "UTC",
    )
    .await?;
    let sown = xlarge_platform::seed::once(handle, "accounting", || async {
        Ok(chart_if_the_country_has_not_chosen(handle).await? + posting::seed(handle).await?)
    })
    .await?;
    // And again outside the once, as a declaration a later build adds to:
    // neither an account nor a profile can be deleted (one is archived, the
    // other kept), and each is added only where its code or key is missing,
    // so a boot brings a workspace that already exists what a later build
    // added — 621 and the profiles goods are posted by (spec 079) — and
    // changes nothing the owner set.
    let added = chart_if_the_country_has_not_chosen(handle).await?
        + posting::seed(handle).await?
        + analytic::seed(handle).await?;
    Ok(Some(sown.unwrap_or(0) + added))
}

/// The chart is Turkiye's package (spec 186). A workspace that has chosen a
/// country loads it from the package, so a later country is not given this
/// chart. One that has not chosen still gets it here.
async fn chart_if_the_country_has_not_chosen(handle: &Handle) -> Result<usize> {
    if xlarge_platform::country::chosen(handle).await?.is_some() {
        Ok(0)
    } else {
        ledger::seed(handle).await
    }
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // The company of a distribution from before is its document's: the default
    // fill would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[("analytic_distribution", "company")],
    )
    .await
    .map_err(|err| err.with("migration", "accounting schema"))?;
    schema::backfill_checked(
        handle,
        &manifest,
        1,
        BACKFILL_INDEXES,
        ledger::paired(handle),
        async {
            ledger::backfill_ledgers(handle).await?;
            analytic::give_old_distributions_a_company(handle).await
        },
    )
    .await
    .map_err(|err| err.with("migration", "ledger backfill"))?;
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
        assert_eq!(manifest.key, "accounting");

        let defined: Vec<&str> = actions::definitions().iter().map(|d| d.name).collect();
        for promised in &manifest.extends.actions {
            assert!(
                defined.contains(&promised.as_str())
                    || accrued::WORKFLOW_ACTIONS.contains(&promised.as_str()),
                "{promised} is declared but not written"
            );
        }
        assert_eq!(
            defined.len() + accrued::WORKFLOW_ACTIONS.len(),
            manifest.extends.actions.len()
        );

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
    fn the_readme_names_the_schema_version() {
        let version = manifest().expect("module.toml").schema_version;
        let line = include_str!("../README.md")
            .lines()
            .find(|line| line.contains("Schema version"))
            .expect("the schema version row");
        assert!(
            line.contains(&version.to_string()),
            "{line} should name {version}"
        );
    }
}
