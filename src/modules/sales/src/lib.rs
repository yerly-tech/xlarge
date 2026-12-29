//! sales: quotes (spec 013), and after them orders, shipments and
//! subscriptions (spec 014).
//!
//! A quote is for one customer, in one currency; its lines keep what they were
//! priced with and nothing that can be worked out from it (contract rule 3).
//! It is numbered from the workspace's gapless series, moves from draft to sent
//! to accepted or rejected by the database's own state machine, and a revision
//! replaces a sent one. Accepting it says so in an event, in the same
//! transaction, and the laboratory opens its request from that.

pub mod accrued;
pub mod actions;
pub mod approvals;
pub mod billing;
pub mod combos;
pub mod cost;
pub mod delivery_fee;
pub mod events;
pub mod extras;
pub mod hooks;
pub mod levels;
pub mod matrix;
pub mod model;
pub mod orders;
pub mod prepay;
pub mod prices;
pub mod published;
pub mod subscriptions;
pub mod targets;
pub mod teams;
pub mod templates;
pub mod totals;
mod wall;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::error::{AppError, Result};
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
    // Subscriptions and a salesperson's month (spec 018).
    (
        "sales.subscriptions",
        include_str!("../surfaces/subscriptions.toml"),
    ),
    (
        "sales.subscription",
        include_str!("../surfaces/subscription.toml"),
    ),
    (
        "sales.performance",
        include_str!("../surfaces/performance.toml"),
    ),
    // Sales orders (spec 015).
    ("sales.orders", include_str!("../surfaces/orders.toml")),
    ("sales.order", include_str!("../surfaces/order.toml")),
    (
        "sales.order_form",
        include_str!("../surfaces/order_form.toml"),
    ),
    (
        "sales.order_line",
        include_str!("../surfaces/order_line.toml"),
    ),
    // A partner's quotes, on the partner's own screen.
    (
        "sales.partner_quotes",
        include_str!("../surfaces/partner_quotes.toml"),
    ),
    // The quote as a printed document, in the reader's language.
    (
        "sales.quote_sheet",
        include_str!("../surfaces/quote_sheet.toml"),
    ),
    ("sales.quotes", include_str!("../surfaces/quotes.toml")),
    ("sales.quote", include_str!("../surfaces/quote.toml")),
    (
        "sales.quote_form",
        include_str!("../surfaces/quote_form.toml"),
    ),
    (
        "sales.quote_line",
        include_str!("../surfaces/quote_line.toml"),
    ),
    // What a product and a test panel sell for, hung in their own screens.
    (
        "sales.product_price",
        include_str!("../surfaces/product_price.toml"),
    ),
    (
        "sales.panel_price",
        include_str!("../surfaces/panel_price.toml"),
    ),
    ("sales.teams", include_str!("../surfaces/teams.toml")),
    (
        "sales.price_rules",
        include_str!("../surfaces/price_rules.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 9] = [
    include_str!("../help/order.de.md"),
    include_str!("../help/order.en.md"),
    include_str!("../help/order.tr.md"),
    include_str!("../help/quote.de.md"),
    include_str!("../help/quote.en.md"),
    include_str!("../help/quote.tr.md"),
    include_str!("../help/subscription.de.md"),
    include_str!("../help/subscription.en.md"),
    include_str!("../help/subscription.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// Sow this module's starting data, once per workspace, ever: the quote
/// number series.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    // The subscriptions' orders (spec 018), looked for every hour, so a
    // period's order is there within the hour its day begins. Declared on
    // every start, outside the once, so a workspace sown before it is given it.
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "sales.renew_subscriptions".into(),
            action: "sales.renew_subscriptions".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(3_600),
            at_hour: None,
            at_minute: None,
        },
        // `Every` counts seconds from the last run and reads no timezone.
        "UTC",
    )
    .await?;
    xlarge_platform::seed::once(handle, "sales", || actions::seed(handle)).await
}

#[derive(Deserialize, SurrealValue)]
struct OldLoyaltyDiscount {
    id: String,
    currency: String,
    loyalty_discount: Decimal,
}

async fn loyalty_minor_units(handle: &Handle, row: &OldLoyaltyDiscount) -> Result<i64> {
    // Currency owns its places; the document migration asks its contract.
    let places = xlarge_module_currency::published::by_code(handle, &row.currency)
        .await?
        .map_or(2, |currency| u32::try_from(currency.places).unwrap_or(2));
    prepay::minor_of(row.loyalty_discount, places)
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // The company of a team or a target from before is what it names: the
    // default fill would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[("sales_team_on", "company"), ("sales_target", "company")],
    )
    .await?;
    schema::backfill(handle, &manifest, 1, async {
        convert_discounts(handle).await?;
        teams::give_old_teams_a_company(handle).await?;
        targets::give_old_targets_a_company(handle).await
    })
    .await?;
    Ok(applied)
}

async fn convert_discounts(handle: &Handle) -> Result<()> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, currency, loyalty_discount FROM quote
             WHERE type::is_decimal(loyalty_discount) AND {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let quotes: Vec<OldLoyaltyDiscount> = response.take(0).map_err(AppError::from)?;
    for row in quotes {
        let discount = loyalty_minor_units(handle, &row).await?;
        handle
            .company_read()
            .conn()
            .query(format!(
                "UPDATE type::record('quote', $id)
                 SET loyalty_discount = $discount, version = version + 1
                 WHERE type::is_decimal(loyalty_discount) AND {READ_IN}"
            ))
            .bind(("id", row.id))
            .bind(("discount", discount))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }

    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, currency, loyalty_discount FROM sales_order
             WHERE type::is_decimal(loyalty_discount) AND {READ_IN}"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies.clone()))
        .await
        .map_err(AppError::from)?;
    let orders: Vec<OldLoyaltyDiscount> = response.take(0).map_err(AppError::from)?;
    for row in orders {
        let discount = loyalty_minor_units(handle, &row).await?;
        handle
            .company_read()
            .conn()
            .query(format!(
                "UPDATE type::record('sales_order', $id)
                 SET loyalty_discount = $discount, version = version + 1
                 WHERE type::is_decimal(loyalty_discount) AND {READ_IN}"
            ))
            .bind(("id", row.id))
            .bind(("discount", discount))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies.clone()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    Ok(())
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
        assert_eq!(manifest.key, "sales");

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

    /// The readme and the schema header name the version `module.toml` ships.
    /// A header left on an older number is how a reader misses a migration.
    #[test]
    fn the_readme_and_the_schema_header_name_this_modules_version() {
        let manifest = manifest().expect("module.toml");
        let version = manifest.schema_version.to_string();
        let named = include_str!("../README.md")
            .lines()
            .find(|line| line.contains("Schema version"))
            .expect("the readme names the schema version");
        assert!(
            named.contains(&version),
            "readme says `{named}`, module.toml says {version}"
        );
        let header = SCHEMA.lines().next().expect("a schema header");
        assert!(
            header.contains(&format!("schema version {version}")),
            "schema header says `{header}`, module.toml says {version}"
        );
    }
}
