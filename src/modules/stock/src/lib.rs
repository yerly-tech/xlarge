//! stock.
//!
//! Copied from `src/modules/_template` by `just module new stock`. Everything
//! below is a working shape, not a placeholder: it compiles, it has one action,
//! one screen and tests that try to break its rules. Replace the parts that are
//! about stock and keep the shape.

pub mod actions;
pub mod approvals;
pub mod batches;
pub mod carriers;
pub mod counts;
pub mod delivery;
pub mod despatch;
pub mod events;
pub mod for_sale;
pub mod fulfil;
pub mod hooks;
pub mod kits;
pub mod landed;
pub mod levels;
pub mod model;
pub mod packages;
pub mod picking_batch;
pub mod published;
pub mod putaway;
pub mod removal;
pub mod reorder;
pub mod routes;
pub mod transfers;
pub mod unit_cost;
pub mod value_share;
pub mod warehouses;
pub mod worth;

use xlarge_platform::error::Result;
use xlarge_platform::manifest::ModuleManifest;
use xlarge_platform::{db::Handle, schema};

/// A shelf is its warehouse's company (spec 189). A place with no warehouse
/// reads as `company:the`. Bind `$xl_open` and `$xl_companies` from
/// `xlarge_platform::company::bound`.
pub const SHELF_IN: &str = "($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies)";

/// The same predicate, for a query that already says `WHERE`.
pub const SHELF_AND: &str = " AND ($xl_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $xl_companies)";

/// A place, or a request for goods, is its own warehouse's company: for a query
/// that already says `WHERE`, on the editor connection.
pub const WAREHOUSE_AND: &str = " AND ($xl_open = true OR record::id(warehouse.company ?? type::record('company', 'the')) IN $xl_companies)";

/// [`WAREHOUSE_AND`] for a read of `stock_location` that takes the places
/// outside the stock too. The six a workspace is sown with (suppliers,
/// customers, production, the count, scrap, transit) stand on its first
/// warehouse and are every company's: goods reach any company's shelf from
/// them and leave it for them. Every other place is its warehouse's company.
/// They are read here and never changed: a write asks for the place's own
/// company.
pub const PLACE_AND: &str = " AND ($xl_open = true OR record::id(warehouse.company ?? type::record('company', 'the')) IN $xl_companies OR (kind != 'internal' AND code IN ['SUPPLIER', 'CUSTOMER', 'PRODUCTION', 'COUNT', 'SCRAP', 'TRANSIT']))";

/// Whether a place is one of the six of [`PLACE_AND`].
pub(crate) fn is_every_companys(code: &str, kind: &str) -> bool {
    kind != "internal"
        && matches!(
            code,
            "SUPPLIER" | "CUSTOMER" | "PRODUCTION" | "COUNT" | "SCRAP" | "TRANSIT"
        )
}

/// A delivery or a reservation is the sales order's company (spec 189).
pub const ORDER_IN: &str = "($xl_open = true OR record::id(sales_order.company ?? type::record('company', 'the')) IN $xl_companies)";

/// The same predicate, for a query that already says `WHERE`.
pub const ORDER_AND: &str = " AND ($xl_open = true OR record::id(sales_order.company ?? type::record('company', 'the')) IN $xl_companies)";

/// [`SHELF_IN`] for a paged list.
///
/// `page::read` moves a query that names `$xl_open` onto the company session.
/// That session cannot read another company's warehouse, so the shelf's
/// company comes back empty and the `?? company:the` fallback lets the row
/// through. These lists stay on the editor, which is the wall spec 189 names
/// for a child row. Bind [`page_company_binds`].
pub const SHELF_PAGE: &str = "($stock_open = true OR record::id(location.warehouse.company ?? type::record('company', 'the')) IN $stock_companies)";

/// [`WAREHOUSE_AND`] for a paged list. Same reason as [`SHELF_PAGE`].
pub const WAREHOUSE_PAGE: &str = "($stock_open = true OR record::id(warehouse.company ?? type::record('company', 'the')) IN $stock_companies)";

/// [`PLACE_AND`] for a paged list. Same reason as [`SHELF_PAGE`].
pub const PLACE_PAGE: &str = "($stock_open = true OR record::id(warehouse.company ?? type::record('company', 'the')) IN $stock_companies OR (kind != 'internal' AND code IN ['SUPPLIER', 'CUSTOMER', 'PRODUCTION', 'COUNT', 'SCRAP', 'TRANSIT']))";

/// [`ORDER_IN`] for a paged list. Same reason as [`SHELF_PAGE`]: a note is
/// reached through its order, and the company session cannot see the other
/// company's order.
pub const ORDER_PAGE: &str = "($stock_open = true OR record::id(sales_order.company ?? type::record('company', 'the')) IN $stock_companies)";

/// `$stock_open` and `$stock_companies` for the `_PAGE` predicates.
pub fn page_company_binds(
    handle: &xlarge_platform::db::Handle,
) -> Vec<(&'static str, serde_json::Value)> {
    let (open, companies) = xlarge_platform::company::bound(handle);
    vec![
        ("stock_open", serde_json::Value::Bool(open)),
        ("stock_companies", serde_json::Value::from(companies)),
    ]
}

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
pub const SURFACES: [(&str, &str); 28] = [
    // What stock is worth on a day (spec 079).
    ("stock.value", include_str!("../surfaces/value.toml")),
    (
        "stock.overview_card",
        include_str!("../surfaces/overview.toml"),
    ),
    // Stocktakes and transfers between shelves (spec 017).
    ("stock.counts", include_str!("../surfaces/counts.toml")),
    ("stock.count", include_str!("../surfaces/count.toml")),
    (
        "stock.transfers",
        include_str!("../surfaces/transfers.toml"),
    ),
    (
        "stock.transfer_document",
        include_str!("../surfaces/transfer_document.toml"),
    ),
    // A batch's screen and label (spec 016).
    ("stock.lot", include_str!("../surfaces/lot.toml")),
    (
        "stock.lot_label",
        include_str!("../surfaces/lot_label.toml"),
    ),
    // What is on hand, and stock's card on a product (spec 016).
    ("stock.on_hand", include_str!("../surfaces/on_hand.toml")),
    (
        "stock.product_stock",
        include_str!("../surfaces/product_stock.toml"),
    ),
    // Places inside places (spec 016).
    ("stock.places", include_str!("../surfaces/places.toml")),
    ("stock.place", include_str!("../surfaces/place.toml")),
    // A sales order's reservations, pick list and delivery notes (spec 015).
    (
        "stock.order_delivery",
        include_str!("../surfaces/order_delivery.toml"),
    ),
    ("stock.delivery", include_str!("../surfaces/delivery.toml")),
    (
        "stock.delivery_sheet",
        include_str!("../surfaces/delivery_sheet.toml"),
    ),
    // The note's file (spec 163). The download on the note asks for this
    // screen as XML; the note and its PDF are the screens beside it.
    (
        "stock.delivery_file",
        include_str!("../surfaces/delivery_file.toml"),
    ),
    (
        "stock.deliveries",
        include_str!("../surfaces/deliveries.toml"),
    ),
    (
        "stock.adjust_form",
        include_str!("../surfaces/adjust_form.toml"),
    ),
    ("stock.list", include_str!("../surfaces/list.toml")),
    ("stock.issue", include_str!("../surfaces/issue.toml")),
    ("stock.receive", include_str!("../surfaces/receive.toml")),
    (
        "stock.batches_form",
        include_str!("../surfaces/batches_form.toml"),
    ),
    (
        "stock.pick_batches",
        include_str!("../surfaces/pick_batches.toml"),
    ),
    (
        "stock.pick_phone",
        include_str!("../surfaces/pick_phone.toml"),
    ),
    ("stock.carriers", include_str!("../surfaces/carriers.toml")),
    ("stock.routes", include_str!("../surfaces/routes.toml")),
    (
        "stock.procurements",
        include_str!("../surfaces/procurements.toml"),
    ),
    (
        "stock.procurement",
        include_str!("../surfaces/procurement.toml"),
    ),
];

/// Dictionaries, compiled in so a missing one is a build error.
pub const EN: &str = include_str!("../i18n/en.toml");
pub const TR: &str = include_str!("../i18n/tr.toml");
pub const DE: &str = include_str!("../i18n/de.toml");

/// How to do things in this module (spec 036): one article per file and
/// language in `help/`, read by YerlyBot's bubble.
pub const HELP: [&str; 21] = [
    include_str!("../help/despatch.de.md"),
    include_str!("../help/despatch.en.md"),
    include_str!("../help/despatch.tr.md"),
    include_str!("../help/serials.de.md"),
    include_str!("../help/serials.en.md"),
    include_str!("../help/serials.tr.md"),
    include_str!("../help/count.de.md"),
    include_str!("../help/count.en.md"),
    include_str!("../help/count.tr.md"),
    include_str!("../help/issue.de.md"),
    include_str!("../help/issue.en.md"),
    include_str!("../help/issue.tr.md"),
    include_str!("../help/ship.de.md"),
    include_str!("../help/ship.en.md"),
    include_str!("../help/ship.tr.md"),
    include_str!("../help/value.de.md"),
    include_str!("../help/value.en.md"),
    include_str!("../help/value.tr.md"),
    include_str!("../help/transfer.de.md"),
    include_str!("../help/transfer.en.md"),
    include_str!("../help/transfer.tr.md"),
];

pub fn dictionary(language: &str) -> &'static str {
    match language {
        "tr" => TR,
        "de" => DE,
        _ => EN,
    }
}

/// What a workspace starts with when this module is granted: the six places,
/// who decides a stocktake difference, and the alert that a batch past its day
/// is still on a shelf.
pub async fn seed(handle: &Handle) -> Result<Option<usize>> {
    // The daily look at what has fallen to its reorder point (spec 016):
    // declared on every start, outside the once, so a workspace sown before
    // it existed is given it. A job rather than an alert rule, because a rule
    // is one read with no `$parent`, and a level is a sum against its own point.
    xlarge_platform::jobs::ensure(
        handle,
        xlarge_platform::jobs::NewJob {
            key: "stock.tell_low".into(),
            action: "stock.tell_low".into(),
            input: None,
            schedule: xlarge_platform::jobs::Schedule::Every,
            every_seconds: Some(86_400),
            at_hour: None,
            at_minute: None,
        },
        // `Every` counts seconds from the last run and reads no timezone.
        "UTC",
    )
    .await?;
    actions::declare_rules(handle).await?;
    // In transit (spec 017), given to a workspace sown before it existed.
    transfers::ensure_transit_place(handle).await?;
    // Requests asked before a request had a company (specs 189, 199).
    actions::place_waiting_requests(handle).await?;
    xlarge_platform::seed::once(handle, "stock", || actions::seed(handle)).await
}

/// Bring one tenant's database up to this module's schema version.
pub async fn migrate(handle: &Handle) -> Result<bool> {
    let manifest = manifest()?;
    // A warehouse has a company since schema version 31.
    let before = schema::migration_version(handle, &manifest.key, manifest.schema_version).await?;
    if before.is_some_and(|before| (31..55).contains(&before)) {
        actions::give_old_outside_places_a_company(handle).await?;
    }
    // The company of a rule from before is each company's that kept it: the
    // default fill would send every one to `company:the`.
    let applied = schema::apply_leaving(
        handle,
        &manifest.key,
        manifest.schema_version,
        SCHEMA,
        &[("stock_reorder_rule", "company")],
    )
    .await?;
    schema::backfill(handle, &manifest, 2, async {
        reorder::give_old_rules_a_company(handle).await?;
        worth::checkpoint::upgrade(handle).await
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
    fn transfer_help_ships_in_every_language() {
        for page in [
            include_str!("../help/transfer.de.md"),
            include_str!("../help/transfer.en.md"),
            include_str!("../help/transfer.tr.md"),
        ] {
            assert!(
                HELP.contains(&page),
                "missing help page: {}",
                page.lines().nth(3).unwrap()
            );
        }
    }

    /// The two predicates and `is_every_companys` name the same six places,
    /// and they are the outside places a workspace is sown with.
    #[test]
    fn the_places_every_company_uses_are_the_ones_sown() {
        for (code, kind) in actions::sown_places() {
            assert_eq!(is_every_companys(code, kind), kind != "internal", "{code}");
            for wall in [PLACE_AND, PLACE_PAGE] {
                let named = wall.contains(&format!("'{code}'"));
                assert_eq!(named, kind != "internal", "{code} in {wall}");
            }
        }
        assert_eq!(
            PLACE_AND.matches("', '").count(),
            PLACE_PAGE.matches("', '").count()
        );
        assert!(!is_every_companys("SCRAP", "internal"));
        assert!(!is_every_companys("SOUTH-SUPPLIER", "supplier"));
    }

    #[test]
    fn the_manifest_parses_and_matches_what_the_module_ships() {
        let manifest = manifest().expect("module.toml");
        assert_eq!(manifest.key, "stock");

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
