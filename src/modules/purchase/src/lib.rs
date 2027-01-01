//! purchase (spec 019): purchase orders and their approval, what arrives for
//! them into stock, and material requests.

pub mod accrued;
pub mod actions;
pub mod approvals;
pub mod bill_hold;
pub mod blankets;
pub mod bought;
pub mod debit;
pub mod events;
pub mod hooks;
pub mod intercompany;
pub mod intercompany_pay;
pub mod mailing;
pub mod matrix;
pub mod model;
pub mod orders;
pub mod payments;
pub mod prices;
pub mod published;
pub mod requests;
pub mod returns;
pub mod rfqs;
pub mod scorecards;
pub mod supplier_invoices;
pub mod terms;
mod wall;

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
    ("purchase.orders", include_str!("../surfaces/orders.toml")),
    ("purchase.order", include_str!("../surfaces/order.toml")),
    (
        "purchase.order_line",
        include_str!("../surfaces/order_line.toml"),
    ),
    (
        "purchase.requests",
        include_str!("../surfaces/requests.toml"),
    ),
    ("purchase.request", include_str!("../surfaces/request.toml")),
    ("purchase.rfqs", include_str!("../surfaces/rfqs.toml")),
    ("purchase.rfq", include_str!("../surfaces/rfq.toml")),
    (
        "purchase.rfq_quote",
        include_str!("../surfaces/rfq_quote.toml"),
    ),
    (
        "purchase.scorecard",
        include_str!("../surfaces/scorecard.toml"),
    ),
    (
        "purchase.analysis",
        include_str!("../surfaces/analysis.toml"),
    ),
    ("purchase.returns", include_str!("../surfaces/returns.toml")),
    (
        "purchase.supplier_invoice",
        include_str!("../surfaces/supplier_invoice.toml"),
    ),
    ("purchase.payment", include_str!("../surfaces/payment.toml")),
    (
        "purchase.supplier_prices",
        include_str!("../surfaces/supplier_prices.toml"),
    ),
    (
        "purchase.blankets",
        include_str!("../surfaces/blankets.toml"),
    ),
    ("purchase.blanket", include_str!("../surfaces/blanket.toml")),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 15] = [
    include_str!("../help/order.de.md"),
    include_str!("../help/order.en.md"),
    include_str!("../help/order.tr.md"),
    include_str!("../help/request.de.md"),
    include_str!("../help/request.en.md"),
    include_str!("../help/request.tr.md"),
    include_str!("../help/invoice.de.md"),
    include_str!("../help/invoice.en.md"),
    include_str!("../help/invoice.tr.md"),
    include_str!("../help/rfq.de.md"),
    include_str!("../help/rfq.en.md"),
    include_str!("../help/rfq.tr.md"),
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
///     xlarge_platform::seed::once(handle, "purchase", || actions::seed(handle)).await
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
///             key: "purchase.sweep".into(),
///             action: "purchase.sweep".into(),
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
    // Declared, not sown: a material request past its day tells its asker
    // (spec 117), in a workspace made before it too.
    requests::overdue_rule(handle).await?;
    // Asked again at every boot: a draft bill of another company takes the
    // figures its invoice kept (spec 189).
    intercompany::take_figures(handle).await?;
    xlarge_platform::seed::once(handle, "purchase", || actions::seed(handle)).await
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // The company of a request from before is worked out from who asked: the
    // default fill would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        &manifest.schema(SCHEMA),
        &[("material_request", "company")],
    )
    .await?;
    let give = requests::give_old_requests_a_company(handle);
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
    fn draft_and_submitted_orders_format_their_flags() {
        let order = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/order.toml"))
            .expect("purchase order");
        for id in ["details", "as_sent"] {
            let detail = order.components.iter().find(|part| part.id == id).unwrap();
            let rows = detail.properties["rows"].as_array().unwrap();
            for field in ["qty_warns", "locked"] {
                let row = rows
                    .iter()
                    .find(|row| row["field"].as_str() == Some(field))
                    .unwrap();
                assert_eq!(
                    row.get("format").and_then(|v| v.as_str()),
                    Some("flag"),
                    "{id}.{field}"
                );
            }
        }
    }

    #[test]
    fn rfq_help_ships_in_every_language() {
        for page in [
            include_str!("../help/rfq.de.md"),
            include_str!("../help/rfq.en.md"),
            include_str!("../help/rfq.tr.md"),
        ] {
            assert!(
                HELP.contains(&page),
                "missing help page: {}",
                page.lines().nth(3).unwrap()
            );
        }
    }

    #[test]
    fn the_manifest_parses_and_matches_what_the_module_ships() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.key, "purchase");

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
