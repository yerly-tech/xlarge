//! Warehouses, the places they own, and the operation types between them
//! (spec 181, slice 1).
//!
//! The migration attaches every place that already exists to Ana depo and
//! records a usage beside its kind. It does not rewrite the kind: the ledger
//! still decides a shelf by `kind`, and a supplier's balance is not stock.

use rust_decimal::Decimal;
use serde_json::Value;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::schema;

use xlarge_module_stock::actions;
use xlarge_module_stock::model::Moving;
use xlarge_module_stock::warehouses::{self, NewWarehouse};

const TODAY: &str = "2026-09-18";

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn rows(handle: &Handle, sql: &str) -> Result<Vec<Value>> {
    handle
        .conn()
        .query(sql)
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// Yesterday's stock file: this one, without the warehouse, and with the
/// recompute that already existed. The warehouse's own statements stay out,
/// so the test is the upgrade and not a workspace born on this build.
fn yesterday() -> String {
    let today = xlarge_module_stock::SCHEMA;
    let v17 = today
        .find("-- stock, schema version 17 (spec 181)")
        .expect("the warehouse's definitions");
    let marker = today.find(schema::RECOMPUTE_MARKER).expect("recompute");
    let warehouse = today
        .find("-- warehouse (spec 181)")
        .expect("the warehouse's recompute");
    let marker_line = today[marker..]
        .find('\n')
        .map(|end| marker + end + 1)
        .unwrap_or(today.len());
    format!(
        "{}\n{}\n{}",
        today[..v17].trim_end(),
        schema::RECOMPUTE_MARKER,
        today[marker_line..warehouse].trim_end()
    )
}

async fn base() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    Ok((db, handle))
}

/// On-hand quantities and values survive the warehouse, and every place that
/// was already there keeps its kind while gaining Ana depo and a usage.
#[tokio::test]
async fn a_migration_keeps_every_quantity_and_value_and_attaches_ana_depo() -> Result<()> {
    let (_db, handle) = base().await?;
    schema::apply(&handle, "stock", 16, &yesterday()).await?;
    xlarge_module_stock::extend(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:stock SET code = 'STOCK', name = 'Warehouse', kind = 'internal';
             CREATE stock_location:supplier SET code = 'SUPPLIER', name = 'Suppliers', kind = 'supplier';
             CREATE stock_location:customer SET code = 'CUSTOMER', name = 'Customers',
                 kind = 'customer', issues_to_work = true;
             CREATE stock_location:production SET code = 'PRODUCTION', name = 'Production',
                 kind = 'production', issues_to_work = true;
             CREATE stock_location:scrap SET code = 'SCRAP', name = 'Scrap', kind = 'scrap';
             CREATE stock_location:count SET code = 'COUNT', name = 'Stocktake', kind = 'inventory';
             CREATE stock_location:transit SET code = 'TRANSIT', name = 'In transit', kind = 'transit';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID-1".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let who = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?
    .id;
    actions::move_stock(
        &handle,
        &who,
        "receipt",
        Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("10"),
            unit: None,
            value: Some(d("2500")),
            reference: None,
        },
        TODAY,
    )
    .await?;

    let on_hand = rows(&handle, "SELECT key, qty FROM stock_on_hand ORDER BY key").await?;
    let moves = rows(
        &handle,
        "SELECT qty, value, reason FROM stock_move ORDER BY id",
    )
    .await?;
    let costs = rows(&handle, "SELECT qty, value FROM stock_cost ORDER BY id").await?;
    let kinds = rows(
        &handle,
        "SELECT code, kind FROM stock_location ORDER BY code",
    )
    .await?;
    assert!(
        on_hand
            .iter()
            .any(|row| row["qty"].to_string().contains('1')),
        "the receipt did not land: {on_hand:?}"
    );
    assert!(
        moves
            .iter()
            .any(|row| row["value"].to_string().contains("2500")),
        "the receipt carried no value: {moves:?}"
    );

    xlarge_module_stock::migrate(&handle).await?;

    assert_eq!(
        rows(&handle, "SELECT key, qty FROM stock_on_hand ORDER BY key").await?,
        on_hand,
        "a quantity moved when the warehouse arrived"
    );
    assert_eq!(
        rows(
            &handle,
            "SELECT qty, value, reason FROM stock_move ORDER BY id"
        )
        .await?,
        moves,
        "a value moved when the warehouse arrived"
    );
    assert_eq!(
        rows(&handle, "SELECT qty, value FROM stock_cost ORDER BY id").await?,
        costs,
        "a cost moved when the warehouse arrived"
    );

    let places = rows(
        &handle,
        "SELECT code, kind, usage, warehouse.code AS warehouse FROM stock_location ORDER BY code",
    )
    .await?;
    for before in &kinds {
        let code = before["code"].as_str().unwrap();
        let place = places
            .iter()
            .find(|row| row["code"].as_str() == Some(code))
            .unwrap_or_else(|| panic!("{code} disappeared"));
        assert_eq!(place["kind"], before["kind"], "{code} changed kind");
        assert_eq!(place["warehouse"], "ANA", "{code} is not in Ana depo");
        let usage = match before["kind"].as_str().unwrap() {
            "supplier" => "supplier",
            "customer" => "customer",
            "production" => "production",
            "transit" => "transit",
            "inventory" | "scrap" => "inventory",
            _ => "internal",
        };
        assert_eq!(place["usage"], usage, "{code}");
    }

    let types = rows(
        &handle,
        "SELECT code, kind, sequence, source.code AS source, destination.code AS destination
         FROM stock_operation_type ORDER BY sequence",
    )
    .await?;
    let brief: Vec<(&str, &str, &str, &str)> = types
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap(),
                row["kind"].as_str().unwrap(),
                row["source"].as_str().unwrap_or(""),
                row["destination"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        brief,
        vec![
            ("IN", "receipt", "SUPPLIER", "STOCK"),
            ("INT", "internal", "STOCK", "STOCK"),
            ("MO", "manufacturing", "PRODUCTION", "STOCK"),
            ("OUT", "delivery", "STOCK", "CUSTOMER"),
        ]
    );

    let versions = rows(
        &handle,
        "SELECT code, version FROM stock_location ORDER BY code",
    )
    .await?;
    warehouses::ensure_default(&handle).await?;
    assert_eq!(
        rows(
            &handle,
            "SELECT code, version FROM stock_location ORDER BY code"
        )
        .await?,
        versions,
        "running the migration again moved a version"
    );
    Ok(())
}

/// A workspace born on this build never runs the recompute. The seed is what
/// gives it Ana depo, the same places and the same operation types.
#[tokio::test]
async fn a_new_workspace_gets_ana_depo_when_it_is_seeded() -> Result<()> {
    let (_db, handle) = base().await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    assert!(
        rows(&handle, "SELECT code FROM stock_warehouse")
            .await?
            .is_empty(),
        "a newborn workspace ran the upgrade"
    );

    actions::seed(&handle).await?;
    let houses = warehouses::warehouses(&handle, Page::default()).await?;
    assert_eq!(houses.rows.len(), 1);
    assert_eq!(houses.rows[0].code, "ANA");
    assert_eq!(houses.rows[0].name, "Ana depo");
    assert_eq!(houses.rows[0].receipt_steps, 1);
    assert_eq!(houses.rows[0].delivery_steps, 1);
    assert!(!houses.rows[0].quality_on_receipt);

    let places = rows(
        &handle,
        "SELECT code, kind, usage, warehouse.code AS warehouse FROM stock_location WHERE code IN ['STOCK', 'SUPPLIER', 'CUSTOMER', 'PRODUCTION', 'COUNT', 'SCRAP'] ORDER BY code",
    )
    .await?;
    let got: Vec<(&str, &str, &str)> = places
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap(),
                row["kind"].as_str().unwrap(),
                row["usage"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("COUNT", "inventory", "inventory"),
            ("CUSTOMER", "customer", "customer"),
            ("PRODUCTION", "production", "production"),
            ("SCRAP", "scrap", "inventory"),
            ("STOCK", "internal", "internal"),
            ("SUPPLIER", "supplier", "supplier"),
        ]
    );
    assert!(places.iter().all(|row| row["warehouse"] == "ANA"));
    assert_eq!(
        rows(&handle, "SELECT code FROM stock_location")
            .await?
            .len(),
        6,
        "Ana depo grew empty docks in front of the shelf"
    );

    let types = warehouses::operation_types(&handle, Page::default(), Some("ANA")).await?;
    let codes: Vec<&str> = types.rows.iter().map(|row| row.code.as_str()).collect();
    assert_eq!(codes, vec!["IN", "INT", "MO", "OUT"]);

    let versions = rows(
        &handle,
        "SELECT code, version FROM stock_location ORDER BY code",
    )
    .await?;
    actions::seed(&handle).await?;
    assert_eq!(
        rows(
            &handle,
            "SELECT code, version FROM stock_location ORDER BY code"
        )
        .await?,
        versions,
        "seeding again moved a version"
    );
    Ok(())
}

/// Opening a warehouse makes the view, the five places under it, and the four
/// operation types. A step count outside the range is refused, and so is a
/// second warehouse with the same code, and an address that is not a partner.
#[tokio::test]
async fn opening_a_warehouse_makes_its_places_and_refuses_a_bad_one() -> Result<()> {
    let (_db, handle) = base().await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    handle
        .conn()
        .query("DEFINE TABLE IF NOT EXISTS partner SCHEMALESS;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let refused = warehouses::add_warehouse(
        &handle,
        NewWarehouse {
            code: "EAST".into(),
            name: "East".into(),
            address: None,
            receipt_steps: Some(3),
            delivery_steps: Some(1),
            quality_on_receipt: None,
        },
    )
    .await
    .expect_err("three receipt steps");
    assert_eq!(refused.code, "stock.warehouse_steps");
    assert_eq!(refused.field.as_deref(), Some("receiptSteps"));
    assert!(
        rows(&handle, "SELECT code FROM stock_warehouse")
            .await?
            .is_empty()
    );

    let missing = warehouses::add_warehouse(
        &handle,
        NewWarehouse {
            code: "EAST".into(),
            name: "East".into(),
            address: Some("nobody".into()),
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await
    .expect_err("no such partner");
    assert_eq!(missing.code, "stock.no_such_partner");
    assert_eq!(missing.field.as_deref(), Some("address"));

    handle
        .conn()
        .query("CREATE partner:yard SET code = 'YARD', name = 'Yard'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let house = warehouses::add_warehouse(
        &handle,
        NewWarehouse {
            code: " EAST ".into(),
            name: " East store ".into(),
            address: Some("yard".into()),
            receipt_steps: Some(2),
            delivery_steps: Some(3),
            quality_on_receipt: Some(true),
        },
    )
    .await?;
    assert_eq!(house.code, "EAST");
    assert_eq!(house.name, "East store");
    assert_eq!(house.receipt_steps, 2);
    assert_eq!(house.delivery_steps, 3);
    assert!(house.quality_on_receipt);
    assert_eq!(house.address.as_deref(), Some("yard"));

    let places = rows(
        &handle,
        "SELECT code, usage, parent.code AS parent FROM stock_location WHERE warehouse.code = 'EAST' ORDER BY code",
    )
    .await?;
    let got: Vec<(&str, &str, Option<&str>)> = places
        .iter()
        .map(|row| {
            (
                row["code"].as_str().unwrap(),
                row["usage"].as_str().unwrap(),
                row["parent"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            ("EAST-INPUT", "internal", Some("EAST-VIEW")),
            ("EAST-OUT", "internal", Some("EAST-VIEW")),
            ("EAST-PACK", "internal", Some("EAST-VIEW")),
            ("EAST-QUALITY", "internal", Some("EAST-VIEW")),
            ("EAST-STOCK", "internal", Some("EAST-VIEW")),
            ("EAST-VIEW", "view", None),
        ]
    );

    let types = warehouses::operation_types(&handle, Page::default(), Some("EAST")).await?;
    let hops: Vec<(&str, &str, Option<&str>, Option<&str>)> = types
        .rows
        .iter()
        .map(|row| {
            (
                row.code.as_str(),
                row.kind.as_str(),
                row.source.as_deref(),
                row.destination.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        hops,
        vec![
            ("IN", "receipt", Some("EAST-INPUT"), Some("EAST-STOCK")),
            ("INT", "internal", Some("EAST-STOCK"), Some("EAST-STOCK")),
            (
                "MO",
                "manufacturing",
                Some("EAST-QUALITY"),
                Some("EAST-STOCK")
            ),
            ("OUT", "delivery", Some("EAST-STOCK"), Some("EAST-OUT")),
        ]
    );

    let again = warehouses::add_warehouse(
        &handle,
        NewWarehouse {
            code: "EAST".into(),
            name: "Another".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await
    .expect_err("the code is taken");
    assert_eq!(again.code, "stock.warehouse_code_taken");
    assert_eq!(again.field.as_deref(), Some("code"));
    assert_eq!(again.params.get("code").map(String::as_str), Some("EAST"));
    Ok(())
}

/// The place in transit is on Ana depo from its first write, on a workspace
/// that has no warehouse yet too, and neither a second start nor the seed's
/// own pass writes it again.
#[tokio::test]
async fn the_place_in_transit_is_on_ana_depo_from_its_first_write() -> Result<()> {
    let (_db, handle) = base().await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    let transit = "SELECT warehouse.code AS warehouse, usage, version
                   FROM stock_location WHERE code = 'TRANSIT'";
    let first = [serde_json::json!({ "warehouse": "ANA", "usage": "transit", "version": 1 })];

    xlarge_module_stock::transfers::ensure_transit_place(&handle).await?;
    assert_eq!(rows(&handle, transit).await?, first);
    xlarge_module_stock::transfers::ensure_transit_place(&handle).await?;
    actions::seed(&handle).await?;
    assert_eq!(rows(&handle, transit).await?, first);
    Ok(())
}
