//! A warehouse belongs to one company (spec 189). Its moves, pickings and
//! valuation lines follow it. A person who belongs only to one company does
//! not see another's. A transfer between two companies' shelves is refused.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_sales::model::NewLine;
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_module_stock::actions;
use xlarge_module_stock::batches;
use xlarge_module_stock::counts;
use xlarge_module_stock::delivery::{self, ShipLine};
use xlarge_module_stock::landed::{self, At, NewLanded};
use xlarge_module_stock::levels;
use xlarge_module_stock::model::{Moving, NewLot};
use xlarge_module_stock::packages::{self, NewPackage, PackLine};
use xlarge_module_stock::picking_batch::{self, Opening};
use xlarge_module_stock::published;
use xlarge_module_stock::putaway::{self, NewPutaway, NewStorageCategory};
use xlarge_module_stock::removal;
use xlarge_module_stock::reorder::{self, NewRule};
use xlarge_module_stock::routes;
use xlarge_module_stock::transfers::{self, NewTransfer};
use xlarge_module_stock::unit_cost;
use xlarge_module_stock::warehouses::{self, NewWarehouse};
use xlarge_module_stock::worth;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn page() -> Page {
    Page {
        limit: Some(200),
        ..Page::default()
    }
}

async fn workspace() -> Result<(Db, Handle, String)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    let owner = identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    Ok((db, handle, owner.id))
}

async fn open_as(db: &Db, token: &str) -> Result<Ctx> {
    Ctx::open(db, &Store::in_memory(), "acme", token).await
}

#[tokio::test]
async fn a_warehouse_and_its_stock_stay_behind_their_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));

    let opened = warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    actions::move_stock(
        south.handle(),
        south.actor(),
        "receipt",
        Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "SOUTH-STOCK".into(),
            qty: d("2"),
            unit: None,
            value: Some(d("10")),
            reference: Some("R-SOUTH".into()),
        },
        "2026-11-17",
    )
    .await?;
    handle
        .conn()
        .query(
            "CREATE stock_picking SET
                 code = 'SO-PICK', origin = 'south-origin', sequence = 1,
                 operation = 'OUT', source = 'SOUTH-STOCK', destination = 'CUSTOMER',
                 state = 'draft', company = type::record('company', 'south'),
                 warehouse = type::record('stock_warehouse', $wh);",
        )
        .bind(("wh", opened.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let mut companies = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company) FROM stock_move WHERE reference = 'R-SOUTH';
             SELECT VALUE record::id(company) FROM stock_move_cost WHERE reference = 'R-SOUTH';",
        )
        .await
        .map_err(AppError::from)?;
    let move_companies: Vec<String> = companies.take(0).map_err(AppError::from)?;
    let cost_companies: Vec<String> = companies.take(1).map_err(AppError::from)?;
    assert!(!move_companies.is_empty());
    assert!(move_companies.iter().all(|company| company == "south"));
    assert!(!cost_companies.is_empty());
    assert!(cost_companies.iter().all(|company| company == "south"));

    let day = NaiveDate::from_ymd_opt(2026, 11, 17).expect("a day");
    let south_worth = worth::on_day(south.handle(), day, "UTC").await?;
    assert!(south_worth.iter().any(|row| row.sku == "ACID-1"));
    let south_moves = actions::moves(south.handle(), page()).await?;
    assert!(
        south_moves
            .rows
            .iter()
            .any(|row| row.reference.as_deref() == Some("R-SOUTH"))
    );
    let south_houses = warehouses::warehouses(south.handle(), page()).await?;
    assert!(south_houses.rows.iter().any(|row| row.code == "SOUTH"));
    let south_picks = routes::pickings_of(south.handle(), "south-origin").await?;
    assert_eq!(south_picks.len(), 1);

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "clerk@acme.test", "a long enough password").await?;
    let only_the = open_as(&db, &clerk_grant.token).await?;
    assert_eq!(only_the.companies(), vec!["the".to_string()]);
    let home_worth = worth::on_day(only_the.handle(), day, "UTC").await?;
    assert!(home_worth.iter().all(|row| row.sku != "ACID-1"));
    let home_moves = actions::moves(only_the.handle(), page()).await?;
    assert!(
        home_moves
            .rows
            .iter()
            .all(|row| row.reference.as_deref() != Some("R-SOUTH"))
    );
    let home_houses = warehouses::warehouses(only_the.handle(), page()).await?;
    assert!(home_houses.rows.iter().any(|row| row.code == "ANA"));
    assert!(home_houses.rows.iter().all(|row| row.code != "SOUTH"));
    let home_picks = routes::pickings_of(only_the.handle(), "south-origin").await?;
    assert!(home_picks.is_empty());

    identity::set_current_company(&handle, &session, &user, "the").await?;
    let back = open_as(&db, &token).await?;
    assert_eq!(back.current_company().as_deref(), Some("the"));
    let moved = actions::move_stock(
        back.handle(),
        back.actor(),
        "transfer",
        Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "STOCK".into(),
            to: "SOUTH-STOCK".into(),
            qty: d("1"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-11-17",
    )
    .await;
    match moved {
        Err(err) => assert_eq!(err.code, "stock.other_company"),
        Ok(_) => panic!("a transfer between two companies was accepted"),
    }
    let drafted = transfers::new_transfer(
        &back,
        NewTransfer {
            from: "STOCK".into(),
            to: "SOUTH-STOCK".into(),
            note: None,
        },
    )
    .await;
    match drafted {
        Err(err) => assert_eq!(err.code, "stock.other_company"),
        Ok(_) => panic!("a transfer document between two companies was accepted"),
    }
    Ok(())
}

/// A warehouse written before the company field still reads as `company:the`.
/// Moves stay append-only, so the migration does not rewrite them: a missing
/// company reads as the first company.
#[tokio::test]
async fn an_old_warehouse_stays_with_the_company() -> Result<()> {
    let (_db, handle, _owner) = workspace().await?;
    handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON stock_warehouse;
             REMOVE FIELD IF EXISTS company ON stock_picking;
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&handle).await?;
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
             FROM stock_warehouse WHERE code = 'ANA'",
        )
        .await
        .map_err(AppError::from)?;
    let companies: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(companies, vec!["the".to_string()]);
    Ok(())
}

async fn shelf(ctx: &Ctx, place: &str, qty: &str, value: &str, reference: &str) -> Result<String> {
    let moved = actions::move_stock(
        ctx.handle(),
        ctx.actor(),
        "receipt",
        Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: place.into(),
            qty: d(qty),
            unit: None,
            value: Some(d(value)),
            reference: Some(reference.into()),
        },
        "2026-11-17",
    )
    .await?;
    Ok(moved
        .into_iter()
        .find(|line| line.location == place)
        .expect("the shelf line")
        .id)
}

fn acid_worth(
    rows: &[xlarge_module_stock::worth::Worth],
) -> Option<xlarge_module_stock::worth::Worth> {
    rows.iter().find(|row| row.sku == "ACID-1").cloned()
}

/// A landed cost takes the company of its receipts. Another company does not
/// read it, a mix of companies is refused, and the books entry names that
/// company. Posting the other company's cost does not change this company's
/// valuation.
#[tokio::test]
async fn a_landed_cost_stays_with_the_receipts_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    let home_move = shelf(&home, "STOCK", "10", "1000", "R-HOME").await?;

    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    let south_move = shelf(&south, "SOUTH-STOCK", "2", "20", "R-SOUTH").await?;
    let mixed = landed::add(
        south.handle(),
        south.actor(),
        "2026-11-17",
        NewLanded {
            code: "MIX".into(),
            kind: "freight".into(),
            method: "equal".into(),
            amount: 100,
            moves: vec![home_move.clone(), south_move.clone()],
            note: None,
        },
    )
    .await;
    assert_eq!(
        mixed.expect_err("two companies").code,
        "stock.landed_other_company"
    );

    identity::set_current_company(&handle, &session, &user, "the").await?;
    let back = open_as(&db, &token).await?;
    let made = landed::add(
        back.handle(),
        back.actor(),
        "2026-11-17",
        NewLanded {
            code: "HOME-NAV".into(),
            kind: "freight".into(),
            method: "qty".into(),
            amount: 300,
            moves: vec![home_move],
            note: None,
        },
    )
    .await?;
    assert_eq!(made.company, "the");
    let posted = landed::post(
        &back,
        At {
            id: made.id.clone(),
            version: made.version,
        },
    )
    .await?;
    assert_eq!(posted.state, "posted");
    assert_eq!(posted.company, "the");
    let mut response = handle
        .conn()
        .query("SELECT VALUE payload.company FROM _outbox WHERE payload.reference = 'HOME-NAV'")
        .await
        .map_err(AppError::from)?;
    let booked: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(booked, vec![serde_json::json!("the")]);

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "clerk@acme.test", "a long enough password").await?;
    let only = open_as(&db, &clerk_grant.token).await?;
    let day = NaiveDate::from_ymd_opt(2026, 11, 17).expect("a day");
    let before = worth::on_day(only.handle(), day, "UTC").await?;

    let south_doc = landed::add(
        south.handle(),
        south.actor(),
        "2026-11-17",
        NewLanded {
            code: "SOUTH-NAV".into(),
            kind: "customs".into(),
            method: "qty".into(),
            amount: 500,
            moves: vec![south_move.clone()],
            note: None,
        },
    )
    .await?;
    assert_eq!(south_doc.company, "south");
    landed::post(
        &south,
        At {
            id: south_doc.id.clone(),
            version: south_doc.version,
        },
    )
    .await?;
    let after = worth::on_day(only.handle(), day, "UTC").await?;
    assert_eq!(acid_worth(&before), acid_worth(&after));

    let hidden = landed::document(only.handle(), &south_doc.id).await;
    assert_eq!(
        hidden.expect_err("the other company").code,
        "stock.no_such_landed_cost"
    );
    let rows = landed::list(only.handle(), page()).await?;
    assert!(rows.rows.iter().all(|row| row.id != south_doc.id));
    assert!(rows.rows.iter().any(|row| row.code == "HOME-NAV"));
    let stolen = landed::add(
        only.handle(),
        only.actor(),
        "2026-11-17",
        NewLanded {
            code: "STOLEN".into(),
            kind: "freight".into(),
            method: "qty".into(),
            amount: 100,
            moves: vec![south_move],
            note: None,
        },
    )
    .await;
    assert_eq!(
        stolen.expect_err("the move is hidden").code,
        "stock.no_such_move"
    );

    let reading = only.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT code FROM stock_landed_cost")
        .await
        .map_err(AppError::from)?;
    let seen: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        !seen.contains("SOUTH-NAV"),
        "a query on the company session still hides the other company's cost; saw {seen}"
    );
    assert!(seen.contains("HOME-NAV"), "saw {seen}");
    reading
        .conn()
        .query(
            "UPDATE type::record('stock_landed_cost', $id) SET
                 note = 'stolen', version = version + 1",
        )
        .bind(("id", south_doc.id.clone()))
        .await
        .ok();
    let kept = landed::document(&handle, &south_doc.id).await?;
    assert_eq!(kept.note, None);
    assert_eq!(kept.company, "south");
    Ok(())
}

/// A landed cost written before the field reads as the workspace's first
/// company, and a migrate leaves it readable.
#[tokio::test]
async fn a_landed_cost_from_before_the_field_still_reads() -> Result<()> {
    let (_db, handle, owner) = workspace().await?;
    handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON stock_landed_cost")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query(
            "CREATE stock_landed_cost:old SET code = 'OLD-NAV', kind = 'freight',
                 method = 'equal', amount = 100, day = '2026-11-17',
                 by = type::record('app_user', $by);",
        )
        .bind(("by", owner))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON stock_landed_cost TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let old = landed::document(&handle, "old").await?;
    assert_eq!(old.code, "OLD-NAV");
    assert_eq!(old.company, "the");
    xlarge_module_stock::migrate(&handle).await?;
    let old = landed::document(&handle, "old").await?;
    assert_eq!(old.code, "OLD-NAV");
    assert_eq!(old.company, "the");
    Ok(())
}

/// A pick list takes the company of its transfers. Another company does not
/// read it, and transfers from two companies are not one list.
#[tokio::test]
async fn a_pick_list_stays_with_its_transfers_company() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    let home_pick = routes::open_picking(
        home.handle(),
        "HOME-O",
        "pick",
        "STOCK",
        "CUSTOMER",
        "ACID-1",
        d("1"),
    )
    .await?;

    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&handle, "ACID-1")
        .await?
        .expect("a product");
    handle
        .conn()
        .query(
            "CREATE stock_picking:southpick SET
                 code = 'SOUTH-PICK', origin = 'south-origin', sequence = 1,
                 operation = 'pick', source = 'SOUTH-STOCK', destination = 'CUSTOMER',
                 state = 'draft', company = type::record('company', 'south');
             CREATE stock_picking_line SET
                 picking = stock_picking:southpick,
                 product = type::record('product', $product),
                 qty = 1dec, done = 0dec;",
        )
        .bind(("product", product.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    assert!(
        routes::lines_of(&handle.only_in("the")?, "southpick")
            .await?
            .is_empty()
    );
    let mixed = picking_batch::open(
        &south,
        Opening {
            kind: "batch".into(),
            pickings: vec![home_pick.id.clone(), "southpick".into()],
            responsible: owner.clone(),
        },
    )
    .await;
    assert_eq!(
        mixed.expect_err("two companies").code,
        "stock.batch_other_company"
    );

    identity::set_current_company(&handle, &session, &user, "the").await?;
    let back = open_as(&db, &token).await?;
    let made = picking_batch::open(
        &back,
        Opening {
            kind: "batch".into(),
            pickings: vec![home_pick.id],
            responsible: owner.clone(),
        },
    )
    .await?;
    assert_eq!(made.company, "the");
    assert!(made.code.starts_with("TOP-"));

    let south_list = picking_batch::open(
        &south,
        Opening {
            kind: "batch".into(),
            pickings: vec!["southpick".into()],
            responsible: owner.clone(),
        },
    )
    .await?;
    assert_eq!(south_list.company, "south");

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk-pick@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "clerk-pick@acme.test", "a long enough password").await?;
    let only = open_as(&db, &clerk_grant.token).await?;
    let hidden = picking_batch::get(only.handle(), &south_list.id).await;
    assert_eq!(
        hidden.expect_err("the other company").code,
        "stock.no_such_pick_batch"
    );
    let rows = picking_batch::list(only.handle()).await?;
    assert!(rows.iter().all(|row| row.id != south_list.id));
    assert!(rows.iter().any(|row| row.code == made.code));
    let reading = only.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT code FROM stock_pick_batch")
        .await
        .map_err(AppError::from)?;
    let seen: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        !seen.contains(&south_list.code),
        "a query on the company session still hides the other company's list; saw {seen}"
    );
    reading
        .conn()
        .query("UPDATE type::record('stock_pick_batch', $id) SET driver = 'stolen'")
        .bind(("id", south_list.id.clone()))
        .await
        .ok();
    let kept = picking_batch::get(&handle, &south_list.id).await?;
    assert_eq!(kept.driver, None);
    assert_eq!(kept.company, "south");
    Ok(())
}

/// A pick list written before the field reads as the workspace's first company.
#[tokio::test]
async fn a_pick_list_from_before_the_field_still_reads() -> Result<()> {
    let (_db, handle, owner) = workspace().await?;
    handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON stock_pick_batch")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query(
            "CREATE stock_pick_batch:old SET code = 'TOP-OLD', kind = 'batch',
                 responsible = type::record('app_user', $by);",
        )
        .bind(("by", owner))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON stock_pick_batch TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let old = picking_batch::get(&handle, "old").await?;
    assert_eq!(old.code, "TOP-OLD");
    assert_eq!(old.company, "the");
    xlarge_module_stock::migrate(&handle).await?;
    let old = picking_batch::get(&handle, "old").await?;
    assert_eq!(old.code, "TOP-OLD");
    assert_eq!(old.company, "the");
    Ok(())
}

/// A transfer between one company's shelves is that company's document.
/// A person in another company does not list it, read
/// it, add to it, send, receive or cancel it, nor start one between those
/// shelves, and the shelves keep what they hold. The company's own person
/// still does all of it. Every call goes through the registry, as the door's.
#[tokio::test]
async fn a_transfer_stays_with_its_shelves_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    transfers::ensure_transit_place(&handle).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    for (code, name) in [("SOUTH", "South depot"), ("SOUTH2", "South annex")] {
        warehouses::add_warehouse(
            south.handle(),
            NewWarehouse {
                code: code.into(),
                name: name.into(),
                address: None,
                receipt_steps: None,
                delivery_steps: None,
                quality_on_receipt: None,
            },
        )
        .await?;
    }
    actions::move_stock(
        south.handle(),
        south.actor(),
        "receipt",
        Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "SOUTH-STOCK".into(),
            qty: d("5"),
            unit: None,
            value: Some(d("50")),
            reference: Some("R-SOUTH-TRF".into()),
        },
        "2026-11-17",
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&handle, "ACID-1")
        .await?
        .expect("a product")
        .id;
    let drafted = registry
        .call(
            &south,
            "stock.new_transfer",
            json!({ "from": "SOUTH-STOCK", "to": "SOUTH2-STOCK" }),
        )
        .await?;
    let id = drafted["id"].as_str().expect("an id").to_string();
    let code = drafted["code"].as_str().expect("a code").to_string();
    registry
        .call(
            &south,
            "stock.transfer_line",
            json!({ "id": id, "sku": "ACID-1", "qty": "2" }),
        )
        .await?;
    let stored: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE IF company = NONE THEN 'none' ELSE record::id(company) END
             FROM type::record('stock_transfer', $id)",
        )
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(stored, vec!["south".to_string()]);

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk-transfer@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant = identity::sign_in(
        &handle,
        "clerk-transfer@acme.test",
        "a long enough password",
    )
    .await?;
    let only_the = open_as(&db, &clerk_grant.token).await?;
    assert_eq!(only_the.companies(), vec!["the".to_string()]);

    let listed = registry
        .call(&only_the, "stock.transfers", json!({ "limit": 200 }))
        .await?;
    let rows = listed["rows"].as_array().cloned().unwrap_or_default();
    assert!(
        rows.iter().all(|row| row["id"] != json!(id)),
        "the other company's transfer was on the list: {listed}"
    );
    let found = registry
        .call(
            &only_the,
            "stock.transfers",
            json!({ "limit": 200, "query": code }),
        )
        .await?;
    assert!(
        found["rows"].as_array().is_none_or(Vec::is_empty),
        "a search found the other company's transfer: {found}"
    );
    for (action, input) in [
        ("stock.transfer_document", json!({ "id": id })),
        (
            "stock.transfer_line",
            json!({ "id": id, "sku": "ACID-1", "qty": "1" }),
        ),
        ("stock.send_transfer", json!({ "id": id })),
        ("stock.receive_transfer", json!({ "id": id })),
        ("stock.cancel_transfer", json!({ "id": id })),
    ] {
        let refused = registry
            .call(&only_the, action, input)
            .await
            .expect_err(action);
        assert_eq!(refused.code, "stock.no_such_transfer", "{action}");
    }
    let started = registry
        .call(
            &only_the,
            "stock.new_transfer",
            json!({ "from": "SOUTH-STOCK", "to": "SOUTH2-STOCK" }),
        )
        .await
        .expect_err("a transfer between another company's shelves");
    assert_eq!(started.code, "stock.no_such_location");
    let reading = only_the.handle().company_read();
    let seen: Vec<String> = reading
        .conn()
        .query("SELECT VALUE code FROM stock_transfer")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(
        !seen.contains(&code),
        "a query on the company session still showed the other company's transfer"
    );

    let kept = transfers::transfer(&handle, &id).await?;
    assert_eq!(kept.state, "draft");
    assert_eq!(kept.lines.len(), 1);
    assert_eq!(place_qty(&handle, "SOUTH-STOCK", &product).await?, d("5"));
    assert_eq!(place_qty(&handle, "TRANSIT", &product).await?, d("0"));
    assert_eq!(place_qty(&handle, "SOUTH2-STOCK", &product).await?, d("0"));

    let listed = registry
        .call(&south, "stock.transfers", json!({ "limit": 200 }))
        .await?;
    assert!(
        listed["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["id"] == json!(id))),
        "south's own person lost the transfer: {listed}"
    );
    let read = registry
        .call(&south, "stock.transfer_document", json!({ "id": id }))
        .await?;
    assert_eq!(read["code"], json!(code));
    registry
        .call(
            &south,
            "stock.transfer_line",
            json!({ "id": id, "sku": "ACID-1", "qty": "1" }),
        )
        .await?;
    registry
        .call(&south, "stock.send_transfer", json!({ "id": id }))
        .await?;
    assert_eq!(place_qty(&handle, "SOUTH-STOCK", &product).await?, d("2"));
    assert_eq!(place_qty(&handle, "TRANSIT", &product).await?, d("3"));
    // The place is everybody's, what is on its way is the sender's.
    for (who, way) in [(&south, "3"), (&only_the, "0")] {
        let seen = levels::levels(who.handle(), Some(&product), "2026-10-02").await?;
        let seen: Decimal = seen.iter().map(|level| level.in_transit).sum();
        assert_eq!(seen, d(way));
    }
    let received = registry
        .call(&south, "stock.receive_transfer", json!({ "id": id }))
        .await?;
    assert_eq!(received["state"], json!("received"));
    assert_eq!(place_qty(&handle, "TRANSIT", &product).await?, d("0"));
    assert_eq!(place_qty(&handle, "SOUTH2-STOCK", &product).await?, d("3"));
    let second = registry
        .call(
            &south,
            "stock.new_transfer",
            json!({ "from": "SOUTH2-STOCK", "to": "SOUTH-STOCK" }),
        )
        .await?;
    let cancelled = registry
        .call(
            &south,
            "stock.cancel_transfer",
            json!({ "id": second["id"] }),
        )
        .await?;
    assert_eq!(cancelled["state"], json!("cancelled"));
    Ok(())
}

/// A transfer written before the company field is given the company of the
/// shelf it leaves when the module is brought forward, not `company:the`
/// for every old row.
#[tokio::test]
async fn an_old_transfer_takes_its_shelfs_company() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let home = open_as(&db, &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &grant.token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON stock_transfer;
             LET $south_stock = (SELECT VALUE id FROM stock_location WHERE code = 'SOUTH-STOCK')[0];
             LET $south_input = (SELECT VALUE id FROM stock_location WHERE code = 'SOUTH-INPUT')[0];
             LET $stock = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0];
             LET $shelf = (CREATE ONLY stock_location CONTENT { code: 'SHELF-2', name: 'Shelf 2',
                                                               kind: 'internal' } RETURN VALUE id);
             CREATE stock_transfer:old_south SET code = 'TRF-OLD-S', from_location = $south_stock,
                 to_location = $south_input, by = type::record('app_user', $by);
             CREATE stock_transfer:old_home SET code = 'TRF-OLD-H', from_location = $stock,
                 to_location = $shelf, by = type::record('app_user', $by);
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .bind(("by", owner))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&handle).await?;

    let stored: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE IF company = NONE THEN 'none' ELSE record::id(company) END
             FROM [stock_transfer:old_south, stock_transfer:old_home]",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(stored, vec!["south".to_string(), "the".to_string()]);

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk-old@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "clerk-old@acme.test", "a long enough password").await?;
    let only_the = open_as(&db, &clerk_grant.token).await?;
    let hidden = registry
        .call(
            &only_the,
            "stock.transfer_document",
            json!({ "id": "old_south" }),
        )
        .await
        .expect_err("the other company's old transfer");
    assert_eq!(hidden.code, "stock.no_such_transfer");
    let own = registry
        .call(
            &only_the,
            "stock.transfer_document",
            json!({ "id": "old_home" }),
        )
        .await?;
    assert_eq!(own["code"], json!("TRF-OLD-H"));
    let theirs = registry
        .call(
            &south,
            "stock.transfer_document",
            json!({ "id": "old_south" }),
        )
        .await?;
    assert_eq!(theirs["company"], json!("south"));
    Ok(())
}

/// A shelf with no warehouse is `company:the`, at every stock wall.
/// Between it and another company's shelf, neither a transfer
/// document nor a move by hand is made, either way, and a draft written to it
/// before the wall held is refused when it is sent. Every call goes through the
/// registry, as the door's; the shelves and the running costs stay as they were.
#[tokio::test]
async fn a_shelf_with_no_warehouse_is_the_first_company_at_every_stock_wall() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    transfers::ensure_transit_place(&handle).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    let depot = warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    shelf(&south, "SOUTH-STOCK", "5", "50", "R-SOUTH-LOOSE").await?;
    let product = xlarge_module_products::published::by_sku(&handle, "ACID-1")
        .await?
        .expect("a product")
        .id;

    // Old data: a shelf that was South's when a draft was written to it, and
    // has since lost its warehouse.
    handle
        .conn()
        .query(
            "CREATE stock_location CONTENT { code: 'LOOSE', name: 'Loose shelf', kind: 'internal',
                 warehouse: type::record('stock_warehouse', $wh) };",
        )
        .bind(("wh", depot.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let old = registry
        .call(
            &south,
            "stock.new_transfer",
            json!({ "from": "SOUTH-STOCK", "to": "LOOSE" }),
        )
        .await?;
    let old_id = old["id"].as_str().expect("an id").to_string();
    registry
        .call(
            &south,
            "stock.transfer_line",
            json!({ "id": old_id, "sku": "ACID-1", "qty": "1" }),
        )
        .await?;
    handle
        .conn()
        .query(
            "UPDATE stock_location SET warehouse = NONE, version = version + 1
                 WHERE code = 'LOOSE';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let loose_house: Vec<bool> = handle
        .conn()
        .query("SELECT VALUE warehouse = NONE FROM stock_location WHERE code = 'LOOSE'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(loose_house, vec![true], "the shelf still has a warehouse");

    identity::set_current_company(&handle, &session, &user, "the").await?;
    let back = open_as(&db, &token).await?;
    shelf(&back, "LOOSE", "3", "60", "R-LOOSE").await?;

    let costs = || async {
        let rows: Vec<CostRow> = handle
            .conn()
            .query(
                "SELECT record::id(company ?? type::record('company', 'the')) AS company,
                        qty, value FROM stock_cost ORDER BY company",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        Ok::<_, AppError>(
            rows.into_iter()
                .map(|row| (row.company, row.qty, row.value))
                .collect::<Vec<_>>(),
        )
    };
    let costs_before = costs().await?;
    assert_eq!(
        costs_before,
        vec![
            ("south".to_string(), d("5"), d("50")),
            ("the".to_string(), d("3"), d("60")),
        ]
    );

    for (ctx, from, to) in [
        (&south, "SOUTH-STOCK", "LOOSE"),
        (&back, "LOOSE", "SOUTH-STOCK"),
    ] {
        let drafted = registry
            .call(ctx, "stock.new_transfer", json!({ "from": from, "to": to }))
            .await
            .expect_err("a transfer document between two companies");
        assert_eq!(drafted.code, "stock.other_company", "{from} to {to}");
        let moved = registry
            .call(
                ctx,
                "stock.transfer",
                json!({ "sku": "ACID-1", "from": from, "to": to, "qty": "1" }),
            )
            .await
            .expect_err("a move between two companies");
        assert_eq!(moved.code, "stock.other_company", "{from} to {to}");
    }
    let sent = registry
        .call(&south, "stock.send_transfer", json!({ "id": old_id }))
        .await
        .expect_err("an old draft between two companies");
    assert_eq!(sent.code, "stock.other_company");

    let kept = transfers::transfer(&handle, &old_id).await?;
    assert_eq!(kept.state, "draft");
    assert_eq!(place_qty(&handle, "SOUTH-STOCK", &product).await?, d("5"));
    assert_eq!(place_qty(&handle, "LOOSE", &product).await?, d("3"));
    assert_eq!(place_qty(&handle, "TRANSIT", &product).await?, d("0"));
    assert_eq!(costs().await?, costs_before);
    Ok(())
}

/// A stocktake belongs to the company of the shelf it counts: a person of
/// another company does not list, read, count, close or cancel it, nor open
/// one on that company's shelf.
#[tokio::test]
async fn a_stocktake_stays_with_its_shelfs_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    // South's manager, who decides a stocktake difference south asks for.
    let decider = identity::create_user(
        &handle,
        NewUser {
            email: "south-count@acme.test".into(),
            name: "South".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &decider.id).await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    actions::move_stock(
        south.handle(),
        south.actor(),
        "receipt",
        Moving {
            sku: "ACID-1".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "SOUTH-STOCK".into(),
            qty: d("5"),
            unit: None,
            value: Some(d("50")),
            reference: Some("R-SOUTH-COUNT".into()),
        },
        "2026-11-17",
    )
    .await?;
    let counted = registry
        .call(
            &south,
            "stock.open_count",
            json!({ "place": "SOUTH-STOCK" }),
        )
        .await?;
    let id = counted["id"].as_str().expect("an id").to_string();
    let code = counted["code"].as_str().expect("a code").to_string();
    registry
        .call(
            &south,
            "stock.count_line",
            json!({ "id": id, "sku": "ACID-1", "place": "SOUTH-STOCK", "counted": "4" }),
        )
        .await?;
    // A second stocktake with nothing counted: closing it raises nothing, so
    // only the wall stands between it and a person of another company.
    let quiet = registry
        .call(
            &south,
            "stock.open_count",
            json!({ "place": "SOUTH-STOCK" }),
        )
        .await?;
    let quiet = quiet["id"].as_str().expect("an id").to_string();
    let stored: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE IF company = NONE THEN 'none' ELSE record::id(company) END
             FROM [type::record('stock_count', $id), type::record('stock_count', $quiet)]",
        )
        .bind(("id", id.clone()))
        .bind(("quiet", quiet.clone()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(stored, vec!["south".to_string(), "south".to_string()]);

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk-count@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "clerk-count@acme.test", "a long enough password").await?;
    let only_the = open_as(&db, &clerk_grant.token).await?;
    assert_eq!(only_the.companies(), vec!["the".to_string()]);

    let listed = registry
        .call(&only_the, "stock.counts", json!({ "limit": 200 }))
        .await?;
    let rows = listed["rows"].as_array().cloned().unwrap_or_default();
    assert!(
        rows.iter()
            .all(|row| row["id"] != json!(id) && row["id"] != json!(quiet)),
        "the other company's stocktake was on the list: {listed}"
    );
    let found = registry
        .call(
            &only_the,
            "stock.counts",
            json!({ "limit": 200, "query": code }),
        )
        .await?;
    assert!(
        found["rows"].as_array().is_none_or(Vec::is_empty),
        "a search found the other company's stocktake: {found}"
    );
    for (action, input) in [
        ("stock.count", json!({ "id": id })),
        (
            "stock.count_line",
            json!({ "id": id, "sku": "ACID-1", "place": "SOUTH-STOCK", "counted": "1" }),
        ),
        ("stock.close_count", json!({ "id": id })),
        ("stock.close_count", json!({ "id": quiet })),
        ("stock.cancel_count", json!({ "id": id })),
        ("stock.cancel_count", json!({ "id": quiet })),
    ] {
        let refused = registry
            .call(&only_the, action, input.clone())
            .await
            .expect_err(action);
        // A shelf that is named is looked for before the stocktake.
        let missing = match input.get("place") {
            Some(_) => "stock.no_such_location",
            None => "stock.no_such_count",
        };
        assert_eq!(refused.code, missing, "{action} {input}");
    }
    let opened = registry
        .call(
            &only_the,
            "stock.open_count",
            json!({ "place": "SOUTH-STOCK" }),
        )
        .await
        .expect_err("a stocktake of another company's shelf");
    assert_eq!(opened.code, "stock.no_such_location");
    let own = registry
        .call(&only_the, "stock.open_count", json!({ "place": "STOCK" }))
        .await?;
    let own_company: Vec<String> = handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM type::record('stock_count', $id)")
        .bind(("id", own["id"].as_str().expect("an id").to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(own_company, vec!["the".to_string()]);
    let reading = only_the.handle().company_read();
    let seen: Vec<String> = reading
        .conn()
        .query("SELECT VALUE code FROM stock_count")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(
        !seen.contains(&code),
        "a query on the company session still showed the other company's stocktake"
    );

    let kept = counts::count(&handle, &id).await?;
    assert_eq!(kept.state, "open");
    assert_eq!(kept.lines.len(), 1);
    assert_eq!(kept.lines[0].counted, Some(d("4")));
    assert_eq!(kept.lines[0].request, None);
    assert_eq!(counts::count(&handle, &quiet).await?.state, "open");

    let listed = registry
        .call(&south, "stock.counts", json!({ "limit": 200 }))
        .await?;
    assert!(
        listed["rows"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|row| row["id"] == json!(id))),
        "south's own person lost the stocktake: {listed}"
    );
    let read = registry
        .call(&south, "stock.count", json!({ "id": id }))
        .await?;
    assert_eq!(read["code"], json!(code));
    assert_eq!(read["company"], json!("south"));
    registry
        .call(
            &south,
            "stock.count_line",
            json!({ "id": id, "sku": "ACID-1", "place": "SOUTH-STOCK", "counted": "3" }),
        )
        .await?;
    let closed = registry
        .call(&south, "stock.close_count", json!({ "id": id }))
        .await?;
    assert_eq!(closed["state"], json!("closed"));
    assert!(
        closed["lines"][0]["request"].is_string(),
        "the difference was not asked for: {closed}"
    );
    let cancelled = registry
        .call(&south, "stock.cancel_count", json!({ "id": quiet }))
        .await?;
    assert_eq!(cancelled["state"], json!("cancelled"));
    Ok(())
}

/// A stocktake written before the company field is given the company of its
/// shelf when the module is brought forward, closed and cancelled ones too,
/// which otherwise never change.
#[tokio::test]
async fn an_old_stocktake_takes_its_shelfs_company() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let home = open_as(&db, &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &grant.token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS company ON stock_count;
             LET $south_stock = (SELECT VALUE id FROM stock_location WHERE code = 'SOUTH-STOCK')[0];
             LET $stock = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0];
             CREATE stock_count:old_open SET code = 'SAY-OLD-O', location = $south_stock,
                 state = 'open', opened_on = '2026-01-05', by = type::record('app_user', $by);
             CREATE stock_count:old_closed SET code = 'SAY-OLD-C', location = $south_stock,
                 state = 'closed', opened_on = '2026-01-05', closed_on = '2026-01-06',
                 by = type::record('app_user', $by);
             CREATE stock_count:old_cancelled SET code = 'SAY-OLD-X', location = $stock,
                 state = 'cancelled', opened_on = '2026-01-05', by = type::record('app_user', $by);
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .bind(("by", owner))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&handle).await?;

    let stored: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE IF company = NONE THEN 'none' ELSE record::id(company) END
             FROM [stock_count:old_open, stock_count:old_closed, stock_count:old_cancelled]",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        stored,
        vec!["south".to_string(), "south".to_string(), "the".to_string()]
    );
    let states: Vec<String> = handle
        .conn()
        .query(
            "SELECT VALUE state
             FROM [stock_count:old_open, stock_count:old_closed, stock_count:old_cancelled]",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(states, vec!["open", "closed", "cancelled"]);
    let reopened = handle
        .conn()
        .query("UPDATE stock_count:old_closed SET state = 'open'")
        .await
        .map_err(AppError::from)?
        .check();
    assert!(reopened.is_err(), "a closed stocktake opened again");

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk-old-count@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant = identity::sign_in(
        &handle,
        "clerk-old-count@acme.test",
        "a long enough password",
    )
    .await?;
    let only_the = open_as(&db, &clerk_grant.token).await?;
    for id in ["old_open", "old_closed"] {
        let hidden = registry
            .call(&only_the, "stock.count", json!({ "id": id }))
            .await
            .expect_err("the other company's old stocktake");
        assert_eq!(hidden.code, "stock.no_such_count", "{id}");
    }
    let own = registry
        .call(&only_the, "stock.count", json!({ "id": "old_cancelled" }))
        .await?;
    assert_eq!(own["code"], json!("SAY-OLD-X"));
    let theirs = registry
        .call(&south, "stock.count", json!({ "id": "old_closed" }))
        .await?;
    assert_eq!(theirs["company"], json!("south"));
    Ok(())
}

async fn place_qty(handle: &Handle, place: &str, product: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE qty FROM stock_on_hand
             WHERE location.code = $place AND product = type::record('product', $product)",
        )
        .bind(("place", place.to_string()))
        .bind(("product", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().sum())
}

/// What an order needs, beside the stock's own tables.
async fn can_sell(handle: &Handle) -> Result<()> {
    xlarge_module_partners::migrate(handle).await?;
    xlarge_module_tax::migrate(handle).await?;
    xlarge_module_tax::actions::seed(handle).await?;
    xlarge_module_currency::migrate(handle).await?;
    xlarge_module_currency::actions::seed(handle).await?;
    xlarge_module_sales::migrate(handle).await?;
    xlarge_module_sales::extend(handle).await?;
    Ok(())
}

async fn order_for(
    ctx: &Ctx,
    partner: &str,
    sku: &str,
    qty: &str,
) -> Result<xlarge_module_sales::orders::Order> {
    let order = orders::create(
        ctx,
        NewOrder {
            partner: partner.to_string(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some(sku.to_string()),
            variant: None,
            description: None,
            qty: d(qty),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(ctx, &order.row.id).await?;
    orders::confirm(
        ctx,
        xlarge_module_sales::model::At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await
}

/// Company A's shelves are not company B's to count, promise or ship (spec 189).
/// Three on STOCK and ten on SOUTH-STOCK: a person in the first company sees
/// three, may hold three, and a note the second company wrote is not theirs.
#[tokio::test]
async fn a_person_in_one_company_does_not_count_or_ship_the_other() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    xlarge_platform::entitlement::grant(&db, "acme", "sales", None, None).await?;
    can_sell(&handle).await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "WALL".into(),
            name: "Wall drum".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&handle, "WALL")
        .await?
        .expect("the drum")
        .id;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;

    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    actions::move_stock(
        home.handle(),
        home.actor(),
        "receipt",
        Moving {
            sku: "WALL".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("3"),
            unit: None,
            value: Some(d("10")),
            reference: Some("R-HOME".into()),
        },
        "2026-11-18",
    )
    .await?;
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    actions::move_stock(
        south.handle(),
        south.actor(),
        "receipt",
        Moving {
            sku: "WALL".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "SOUTH-STOCK".into(),
            qty: d("10"),
            unit: None,
            value: Some(d("10")),
            reference: Some("R-SOUTH-WALL".into()),
        },
        "2026-11-18",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "the").await?;
    let home = open_as(&db, &token).await?;
    assert!(home.companies().iter().any(|company| company == "the"));
    assert!(home.companies().iter().any(|company| company == "south"));

    let order = order_for(&home, &customer, "WALL", "8").await?;
    let line = order.lines[0].row.id.clone();
    let line_product = order.lines[0]
        .row
        .product_id
        .clone()
        .expect("the line names the drum");
    let err = delivery::hold(&handle, &order.row.id, &line, &line_product, None, d("4"))
        .await
        .expect_err("four is more than this company's three");
    assert_eq!(err.code, "stock.over_reserved");

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "clerk@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "clerk@acme.test", "a long enough password").await?;
    let only_the = open_as(&db, &clerk_grant.token).await?;
    assert_eq!(only_the.companies(), vec!["the".to_string()]);
    assert_eq!(only_the.current_company().as_deref(), Some("the"));

    let clerk_rows = actions::on_hand(only_the.handle(), page(), Some("WALL")).await?;
    assert!(
        clerk_rows
            .rows
            .iter()
            .all(|row| row.location != "SOUTH-STOCK"),
        "the other company's shelf was on the list"
    );
    assert_eq!(
        clerk_rows
            .rows
            .iter()
            .find(|row| row.location == "STOCK")
            .map(|row| row.qty),
        Some(d("3"))
    );
    let owner_rows = actions::on_hand(home.handle(), page(), Some("WALL")).await?;
    assert!(
        owner_rows
            .rows
            .iter()
            .any(|row| row.location == "SOUTH-STOCK")
    );
    assert_eq!(
        levels::levels(only_the.handle(), Some(&product), "2026-10-02")
            .await?
            .iter()
            .map(|level| level.on_hand)
            .sum::<Decimal>(),
        d("3")
    );
    assert_eq!(
        published::on_hand(only_the.handle(), &product).await?,
        d("3")
    );
    let defaults = xlarge_module_products::variants::live(&handle, &product, false).await?;
    let default = defaults
        .iter()
        .find(|row| row.is_default)
        .expect("a default");
    assert_eq!(
        published::on_hand_of(only_the.handle(), &product, &default.id, true).await?,
        d("3")
    );
    assert_eq!(
        levels::levels(home.handle(), Some(&product), "2026-10-02")
            .await?
            .iter()
            .map(|level| level.on_hand)
            .sum::<Decimal>(),
        d("13")
    );

    reorder::set_rule(
        &handle,
        NewRule {
            sku: "WALL".into(),
            min_qty: d("5"),
            max_qty: d("8"),
        },
    )
    .await?;
    let short = reorder::report(only_the.handle()).await?;
    let wall = short
        .iter()
        .find(|row| row.sku == "WALL")
        .expect("three on the shelf is under the minimum");
    assert_eq!(wall.on_hand, d("3"));

    let held = delivery::reserve_order(
        only_the.handle(),
        &order.row.id,
        &only_the.today().to_string(),
    )
    .await?;
    assert_eq!(held.lines[0].reserved, d("3"));
    assert_eq!(
        published::first_shelf(only_the.handle()).await?,
        Some("STOCK".into())
    );

    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    assert_eq!(
        published::first_shelf(south.handle()).await?,
        Some("SOUTH-STOCK".into())
    );
    let buyer = xlarge_module_partners::actions::create(
        south.handle(),
        serde_json::from_value(serde_json::json!({ "name": "Guney Al", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    let south_order = order_for(&south, &buyer, "WALL", "1").await?;
    let note = delivery::ship_order(&south, &south_order.row.id).await?;
    let told = told_of(&handle, &format!("delivery:{}", note.id)).await?;
    assert_eq!(told, ["south"], "the cost of what south shipped");
    let list = delivery::deliveries(only_the.handle(), page()).await?;
    assert!(
        list.rows.iter().all(|row| row.code != note.code),
        "the other company's note was listed"
    );
    let hidden = delivery::delivery(only_the.handle(), &note.id)
        .await
        .expect_err("another company's note");
    assert_eq!(hidden.code, "stock.no_such_delivery");
    let shown = serde_json::to_string(&hidden).unwrap_or_default();
    assert!(
        !shown.contains("Guney"),
        "the customer name leaked: {shown}"
    );
    assert_eq!(place_qty(&handle, "SOUTH-STOCK", &product).await?, d("9"));
    let refused = delivery::ship_line(
        &only_the,
        ShipLine {
            line: line.clone(),
            lot: None,
            from: "SOUTH-STOCK".into(),
            qty: d("1"),
        },
    )
    .await
    .expect_err("a shelf of the other company");
    assert!(
        refused.code == "stock.not_on_that_shelf" || refused.code == "identity.not_in_company",
        "unexpected refusal {}",
        refused.code
    );
    assert_eq!(place_qty(&handle, "SOUTH-STOCK", &product).await?, d("9"));
    assert_eq!(place_qty(&handle, "STOCK", &product).await?, d("3"));
    Ok(())
}

pub(super) struct CostWorld {
    pub(super) handle: Handle,
    pub(super) a: Ctx,
    pub(super) b: Ctx,
    multi: Ctx,
}

pub(super) async fn two_company_costs() -> Result<CostWorld> {
    let (db, handle, _owner) = workspace().await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    shelf(&home, "STOCK", "4", "40", "COST-A").await?;
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    shelf(&south, "SOUTH-STOCK", "10", "300", "COST-B").await?;
    identity::set_current_company(&handle, &session, &user, "the").await?;
    let multi = open_as(&db, &token).await?;

    let a_user = identity::create_user(
        &handle,
        NewUser {
            email: "cost-a@acme.test".into(),
            name: "Cost A".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let b_user = identity::create_user(
        &handle,
        NewUser {
            email: "cost-b@acme.test".into(),
            name: "Cost B".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &a_user.id).await?;
    identity::add_company_member(&handle, "south", &b_user.id).await?;
    let a_grant = identity::sign_in(&handle, "cost-a@acme.test", "a long enough password").await?;
    let b_grant = identity::sign_in(&handle, "cost-b@acme.test", "a long enough password").await?;
    let a = open_as(&db, &a_grant.token).await?;
    let b = open_as(&db, &b_grant.token).await?;
    Ok(CostWorld {
        handle,
        a,
        b,
        multi,
    })
}

#[derive(Debug, Deserialize, SurrealValue)]
struct CostRow {
    company: String,
    qty: Decimal,
    value: Decimal,
}

async fn visible_costs(handle: &Handle) -> Result<Vec<CostRow>> {
    let mut response = handle
        .company_read()
        .conn()
        .query(
            "SELECT record::id(company ?? type::record('company', 'the')) AS company,
                    qty, value FROM stock_cost ORDER BY company",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[tokio::test]
async fn each_company_keeps_its_own_cost_quantity_fifo_and_sales_cost() -> Result<()> {
    let world = two_company_costs().await?;
    let day = NaiveDate::from_ymd_opt(2026, 11, 17).expect("a day");
    let a_cost = actions::cost(world.a.handle(), "ACID-1").await?;
    assert_eq!(a_cost.received_qty, d("4"));
    assert_eq!(a_cost.received_value, d("40"));
    assert_eq!(a_cost.on_hand_qty, d("4"));
    assert_eq!(a_cost.on_hand_value, d("40"));
    assert_eq!(a_cost.average, Some(d("10")));
    assert_eq!(a_cost.moving, Some(d("10")));
    let b_cost = actions::cost(world.b.handle(), "ACID-1").await?;
    assert_eq!(b_cost.received_qty, d("10"));
    assert_eq!(b_cost.received_value, d("300"));
    assert_eq!(b_cost.on_hand_qty, d("10"));
    assert_eq!(b_cost.on_hand_value, d("300"));
    assert_eq!(b_cost.average, Some(d("30")));
    assert_eq!(b_cost.moving, Some(d("30")));

    let a_worth =
        acid_worth(&worth::on_day(world.a.handle(), day, "UTC").await?).expect("A's value");
    assert_eq!(a_worth.company, "the");
    assert_eq!(a_worth.qty, d("4"));
    assert_eq!(a_worth.average, Some(d("10")));
    assert_eq!(a_worth.value, d("40"));
    assert_eq!(a_worth.fifo, d("40"));
    let b_worth =
        acid_worth(&worth::on_day(world.b.handle(), day, "UTC").await?).expect("B's value");
    assert_eq!(b_worth.company, "south");
    assert_eq!(b_worth.qty, d("10"));
    assert_eq!(b_worth.average, Some(d("30")));
    assert_eq!(b_worth.value, d("300"));
    assert_eq!(b_worth.fifo, d("300"));
    let both = worth::on_day(world.multi.handle(), day, "UTC").await?;
    assert_eq!(both.len(), 2);
    assert!(
        both.iter()
            .any(|row| row.company == "the" && row.qty == d("4"))
    );
    assert!(
        both.iter()
            .any(|row| row.company == "south" && row.qty == d("10"))
    );

    let product = xlarge_module_products::published::by_sku(&world.handle, "ACID-1")
        .await?
        .expect("the product")
        .id;
    assert_eq!(
        unit_cost::moving_kurus(world.a.handle(), &product, 2).await?,
        Some(1000)
    );
    assert_eq!(
        unit_cost::moving_kurus(world.b.handle(), &product, 2).await?,
        Some(3000)
    );

    let a_rows = visible_costs(world.a.handle()).await?;
    assert_eq!(a_rows.len(), 1);
    assert_eq!(a_rows[0].company, "the");
    let both_rows = visible_costs(world.multi.handle()).await?;
    assert_eq!(both_rows.len(), 2);
    let south_id = format!("{product}:south");
    let reading = world.a.handle().company_read();
    let mut hidden = reading
        .conn()
        .query("SELECT id FROM type::record('stock_cost', $id)")
        .bind(("id", south_id.clone()))
        .await
        .map_err(AppError::from)?;
    let hidden: Vec<serde_json::Value> = hidden.take(0).map_err(AppError::from)?;
    assert!(hidden.is_empty());
    reading
        .conn()
        .query("UPDATE type::record('stock_cost', $id) SET value = 999dec")
        .bind(("id", south_id.clone()))
        .await
        .ok();
    reading
        .conn()
        .query("DELETE type::record('stock_cost', $id)")
        .bind(("id", south_id))
        .await
        .ok();
    let unchanged = visible_costs(world.multi.handle()).await?;
    assert!(
        unchanged
            .iter()
            .any(|row| row.company == "south" && row.qty == d("10") && row.value == d("300"))
    );
    Ok(())
}

#[tokio::test]
async fn the_company_cost_migration_rebuilds_the_old_workspace_totals() -> Result<()> {
    let world = two_company_costs().await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, "ACID-1")
        .await?
        .expect("the product")
        .id;
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT stock_move_cost_is_written_once ON TABLE stock_move_cost;
             REMOVE EVENT stock_cost_is_the_moves_to_write ON TABLE stock_cost;
             DELETE stock_cost;
             REMOVE FIELD IF EXISTS company ON stock_cost;
             CREATE type::record('stock_cost', $product) SET
                 product = type::record('product', $product), variant = NONE,
                 qty = 14dec, value = 340dec, unvalued = 0dec;
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .bind(("product", product))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&world.handle).await?;

    let rows = visible_costs(world.multi.handle()).await?;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| { row.company == "the" && row.qty == d("4") && row.value == d("40") })
    );
    assert!(
        rows.iter()
            .any(|row| { row.company == "south" && row.qty == d("10") && row.value == d("300") })
    );
    let a_cost = actions::cost(world.a.handle(), "ACID-1").await?;
    let b_cost = actions::cost(world.b.handle(), "ACID-1").await?;
    assert_eq!(a_cost.moving, Some(d("10")));
    assert_eq!(b_cost.moving, Some(d("30")));

    let refused = world
        .handle
        .conn()
        .query("DELETE stock_cost")
        .await
        .map_err(AppError::from)?
        .check();
    assert!(
        refused.is_err(),
        "the migration restored the derived-row guard"
    );
    Ok(())
}

/// The valuation lines an old build wrote cannot be changed field by field:
/// every column below `company` is READONLY. The company pass replaces them,
/// and the old running row is zeroed in the same transaction, so a rebuild
/// that stops leaves the old value to be tried again instead of a zero.
#[tokio::test]
async fn the_company_cost_migration_replaces_the_old_valuation_lines() -> Result<()> {
    let world = two_company_costs().await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, "ACID-1")
        .await?
        .expect("the product")
        .id;
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT stock_move_cost_is_written_once ON TABLE stock_move_cost;
             REMOVE EVENT stock_cost_is_the_moves_to_write ON TABLE stock_cost;
             DELETE stock_cost;
             REMOVE FIELD IF EXISTS company ON stock_cost;
             REMOVE FIELD IF EXISTS company ON stock_move_cost;
             CREATE type::record('stock_cost', $product) SET
                 product = type::record('product', $product), variant = NONE,
                 qty = 14dec, value = 340dec, unvalued = 0dec;
             DELETE stock_move_cost;
             LET $m = (SELECT * FROM stock_move ORDER BY at, id LIMIT 1)[0];
             CREATE stock_move_cost SET
                 move = $m.id, product = $m.product, variant = $m.variant,
                 location = $m.location, reason = $m.reason, reference = $m.reference,
                 qty = $m.qty, value = 999dec, on_hand_qty = 999dec,
                 on_hand_value = 999dec, average = 999dec, unvalued = 0dec,
                 at = $m.at, moved_on = $m.moved_on;
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .bind(("product", product))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&world.handle).await?;

    let rows = visible_costs(world.multi.handle()).await?;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| { row.company == "the" && row.qty == d("4") && row.value == d("40") })
    );
    assert!(
        rows.iter()
            .any(|row| { row.company == "south" && row.qty == d("10") && row.value == d("300") })
    );
    let mut lines: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE <string> math::fixed(value, 4) FROM stock_move_cost")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    lines.sort();
    assert_eq!(lines, ["300", "40"], "the old line was replaced");

    // Offered again, as the next boot offers a file whose apply stopped: the
    // pass finds nothing to replace and the totals stay where they were.
    xlarge_platform::schema::carried_before(&world.handle, &["stock".to_string()]).await?;
    xlarge_module_stock::migrate(&world.handle).await?;
    let again = visible_costs(world.multi.handle()).await?;
    assert_eq!(again.len(), 2);
    assert!(
        again
            .iter()
            .any(|row| { row.company == "the" && row.qty == d("4") && row.value == d("40") })
    );
    assert!(
        again
            .iter()
            .any(|row| { row.company == "south" && row.qty == d("10") && row.value == d("300") })
    );
    let mut lines_again: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE <string> math::fixed(value, 4) FROM stock_move_cost")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    lines_again.sort();
    assert_eq!(lines_again, lines);
    Ok(())
}

/// The cost pass is one transaction. A refusal after it leaves the old running
/// totals and the old line, not the zero it writes first, so the file can be
/// offered again and do the work.
#[tokio::test]
async fn a_stopped_cost_rebuild_leaves_the_old_totals_to_run_again() -> Result<()> {
    let world = two_company_costs().await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, "ACID-1")
        .await?
        .expect("the product")
        .id;
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT stock_move_cost_is_written_once ON TABLE stock_move_cost;
             REMOVE EVENT stock_cost_is_the_moves_to_write ON TABLE stock_cost;
             REMOVE EVENT stock_location_nests_among_shelves ON TABLE stock_location;
             DELETE stock_cost;
             REMOVE FIELD IF EXISTS company ON stock_cost;
             REMOVE FIELD IF EXISTS company ON stock_move_cost;
             CREATE type::record('stock_cost', $product) SET
                 product = type::record('product', $product), variant = NONE,
                 qty = 14dec, value = 340dec, unvalued = 0dec;
             DELETE stock_move_cost;
             LET $m = (SELECT * FROM stock_move ORDER BY at, id LIMIT 1)[0];
             CREATE stock_move_cost SET
                 move = $m.id, product = $m.product, variant = $m.variant,
                 location = $m.location, reason = $m.reason, reference = $m.reference,
                 qty = $m.qty, value = 999dec, on_hand_qty = 999dec,
                 on_hand_value = 999dec, average = 999dec, unvalued = 0dec,
                 at = $m.at, moved_on = $m.moved_on;
             CREATE stock_location SET code = 'BROKEN', name = 'Broken',
                 kind = 'supplier',
                 parent = (SELECT VALUE id FROM stock_location WHERE kind = 'internal' LIMIT 1)[0];
             UPDATE _schema_version:stock SET fingerprint = NONE;",
        )
        .bind(("product", product))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let stopped = xlarge_module_stock::migrate(&world.handle).await;
    assert!(
        stopped.is_err(),
        "a broken place refuses the warehouse pass"
    );

    let held: Vec<Decimal> = world
        .handle
        .conn()
        .query("SELECT VALUE value FROM stock_cost")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(held, [d("340")], "the zero was rolled back with the pass");
    let line: Vec<Decimal> = world
        .handle
        .conn()
        .query("SELECT VALUE value FROM stock_move_cost")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(line, [d("999")], "the old valuation line is still there");

    // The place is put right and the next boot runs the pass from the old
    // rows: the file was never recorded after the refusal. A supplier hung
    // under a shelf is a refusal the recompute does not repair, so it stops
    // the pass where an old customer place no longer would.
    world
        .handle
        .conn()
        .query(
            "UPDATE stock_location SET parent = NONE, version = version + 1
             WHERE code = 'BROKEN';",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&world.handle).await?;

    let rows = visible_costs(world.multi.handle()).await?;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| { row.company == "the" && row.qty == d("4") && row.value == d("40") })
    );
    assert!(
        rows.iter()
            .any(|row| { row.company == "south" && row.qty == d("10") && row.value == d("300") })
    );
    let mut lines: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE <string> math::fixed(value, 4) FROM stock_move_cost")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    lines.sort();
    assert_eq!(lines, ["300", "40"], "the old line was replaced");
    Ok(())
}

/// The company a stock request waits in, by its id.
async fn waits_in(handle: &Handle, request: &str) -> Result<Vec<String>> {
    handle
        .conn()
        .query("SELECT VALUE record::id(company) FROM type::record('approval_request', $id)")
        .bind(("id", request.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// A difference and an issue wait in the company of the shelf they change,
/// whichever company the asker works in: a product belongs to every company.
/// One asked before requests had a company is given it when the module starts.
#[tokio::test]
async fn a_stock_request_waits_in_the_company_of_its_shelf() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let home = open_as(&db, &grant.token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let manager = identity::create_user(
        &handle,
        NewUser {
            email: "south@acme.test".into(),
            name: "South".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &manager.id).await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &grant.token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    handle
        .conn()
        .query("CREATE approval_policy SET subject = 'stock.issuing', steps = ['manager']")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    identity::set_current_company(&handle, &session, &user, "the").await?;
    let back = open_as(&db, &grant.token).await?;
    let moving = |from: &str, to: &str| Moving {
        sku: "ACID-1".into(),
        lot: None,
        from: from.into(),
        to: to.into(),
        qty: d("1"),
        unit: None,
        value: None,
        reference: None,
    };
    let found = actions::ask_to_adjust(&back, moving("COUNT", "SOUTH-STOCK")).await?;
    let issued = actions::issue(&back, moving("SOUTH-STOCK", "SCRAP")).await?;
    let issued = issued["request"].as_str().expect("a request").to_string();
    for request in [&found, &issued] {
        assert_eq!(waits_in(&handle, request).await?, ["south"]);
    }

    handle
        .conn()
        .query("UPDATE approval_request SET company = company:the")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::seed(&handle).await?;
    for request in [&found, &issued] {
        assert_eq!(waits_in(&handle, request).await?, ["south"]);
    }
    Ok(())
}

fn qty_of(value: &serde_json::Value) -> Decimal {
    match value {
        serde_json::Value::String(text) => d(text),
        serde_json::Value::Number(number) => d(&number.to_string()),
        other => panic!("not a quantity: {other}"),
    }
}

/// What one person sees on one shelf through `stock.on_hand`, if any.
async fn on_hand_at(registry: &Registry, ctx: &Ctx, place: &str) -> Result<Option<Decimal>> {
    let listed = registry
        .call(
            ctx,
            "stock.on_hand",
            json!({ "limit": 200, "sku": "ACID-1" }),
        )
        .await?;
    Ok(listed["rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .find(|row| row["location"] == json!(place))
        .map(|row| qty_of(&row["qty"])))
}

/// A package, a batch about to expire, a shelf's own settings and what a sale
/// asked a warehouse for are of the company whose shelf or warehouse it is.
/// BIN is south's.
async fn what_lies_on_a_shelf_is_its_company_s(
    handle: &Handle,
    only_south: &Ctx,
    only_the: &Ctx,
) -> Result<()> {
    let (south, the) = (only_south.handle(), only_the.handle());
    let on_bin = |code: &str| NewPackage {
        code: code.into(),
        package_type: None,
        location: "BIN".into(),
        lines: vec![PackLine {
            sku: "ACID-1".into(),
            lot: None,
            qty: d("1"),
        }],
    };
    packages::pack(south, on_bin("BOX-S")).await?;
    assert_eq!(packages::package(south, "BOX-S").await?.location, "BIN");
    let err = packages::package(the, "BOX-S")
        .await
        .expect_err("a package");
    assert_eq!(err.code, "stock.no_such_package");
    let err = packages::move_package(the, "nobody", "BOX-S", "SPARE", "2026-10-02")
        .await
        .expect_err("a package to move");
    assert_eq!(err.code, "stock.no_such_package");
    let err = packages::pack(the, on_bin("BOX-T"))
        .await
        .expect_err("a shelf to pack on");
    assert_eq!(err.code, "stock.no_such_location");

    let err = removal::set_on_location(the, "BIN", Some("fifo".into()))
        .await
        .expect_err("a shelf to pick from");
    assert_eq!(err.code, "stock.no_such_location");
    let bins = putaway::add_storage_category(
        the,
        NewStorageCategory {
            name: "Bins".into(),
            max_qty: None,
        },
    )
    .await?;
    putaway::add_putaway_rule(
        south,
        NewPutaway {
            product: Some("ACID-1".into()),
            category: None,
            location: "BIN".into(),
            sequence: None,
        },
    )
    .await?;
    let acid = xlarge_module_products::published::by_sku(handle, "ACID-1")
        .await?
        .expect("the stocked product");
    assert_eq!(
        putaway::land(south, &acid.id, "SOUTH-STOCK", d("1")).await?,
        "BIN"
    );
    assert_eq!(
        putaway::land(the, &acid.id, "SOUTH-STOCK", d("1")).await?,
        "SOUTH-STOCK"
    );
    let err = putaway::set_storage(the, "BIN", &bins.id)
        .await
        .expect_err("a shelf to size");
    assert_eq!(err.code, "stock.no_such_location");
    let err = putaway::add_putaway_rule(
        the,
        NewPutaway {
            product: Some("ACID-1".into()),
            category: None,
            location: "BIN".into(),
            sequence: None,
        },
    )
    .await
    .expect_err("a shelf to put away on");
    assert_eq!(err.code, "stock.no_such_location");

    xlarge_module_products::actions::create(
        handle,
        xlarge_module_products::model::NewRecord {
            sku: "BATCHED".into(),
            name: "Buffer".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    actions::find_or_create_lot(
        handle,
        NewLot {
            sku: "BATCHED".into(),
            code: "B-1".into(),
            produced_on: None,
            expires_on: Some("2026-10-20".into()),
        },
    )
    .await?;
    actions::move_stock(
        south,
        only_south.principal().user.as_str(),
        "receipt",
        Moving {
            sku: "BATCHED".into(),
            lot: Some("B-1".into()),
            from: "SUPPLIER".into(),
            to: "BIN".into(),
            qty: d("3"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-01",
    )
    .await?;
    assert_eq!(batches::expiring(south, "2026-10-02").await?.len(), 1);
    assert!(batches::expiring(the, "2026-10-02").await?.is_empty());

    // No sale asked for it: this workspace has no sales module.
    handle
        .conn()
        .query(
            "CREATE stock_procurement SET qty = 1dec, kind = 'purchase', origin = '',
                 product = (SELECT VALUE id FROM ONLY product WHERE sku = 'ACID-1' LIMIT 1),
                 warehouse = (SELECT VALUE id FROM ONLY stock_warehouse
                              WHERE code = 'SOUTH' LIMIT 1)",
        )
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let asked = routes::procurements(south, None).await?;
    assert_eq!(asked.len(), 1);
    assert_eq!(routes::procurements_of(south, "").await?.len(), 1);
    assert!(routes::procurements(the, None).await?.is_empty());
    assert!(routes::procurements_of(the, "").await?.is_empty());
    let err = routes::procurement_of(the, &asked[0].id)
        .await
        .expect_err("a request of the other company's warehouse");
    assert_eq!(err.code, "stock.no_such_procurement");
    Ok(())
}

/// A new shelf belongs to a company. Added under
/// another shelf it is in that shelf's warehouse; added with no parent it is in
/// a warehouse of the company its maker works in. A shelf with no warehouse
/// read as the first company's, so a person of another company could take\
/// stock off a shelf a southern person had just made inside SOUTH.
#[tokio::test]
async fn a_new_shelf_belongs_to_its_parents_or_its_makers_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;

    let southerner = identity::create_user(
        &handle,
        NewUser {
            email: "south-clerk@acme.test".into(),
            name: "South clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &southerner.id).await?;
    let southern_grant =
        identity::sign_in(&handle, "south-clerk@acme.test", "a long enough password").await?;
    let only_south = open_as(&db, &southern_grant.token).await?;
    assert_eq!(only_south.companies(), vec!["south".to_string()]);
    assert_eq!(only_south.current_company().as_deref(), Some("south"));

    let clerk = identity::create_user(
        &handle,
        NewUser {
            email: "the-clerk@acme.test".into(),
            name: "Clerk".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "the", &clerk.id).await?;
    let clerk_grant =
        identity::sign_in(&handle, "the-clerk@acme.test", "a long enough password").await?;
    let only_the = open_as(&db, &clerk_grant.token).await?;
    assert_eq!(only_the.companies(), vec!["the".to_string()]);

    // Under SOUTH-STOCK: SOUTH's shelf.
    let bin = registry
        .call(
            &only_south,
            "stock.add_location",
            json!({ "code": "BIN", "name": "Bin", "kind": "internal", "parent": "SOUTH-STOCK" }),
        )
        .await?;
    assert_eq!(bin["warehouse"], json!("SOUTH"), "{bin}");
    registry
        .call(
            &only_south,
            "stock.receive",
            json!({
                "sku": "ACID-1", "from": "SUPPLIER", "to": "BIN",
                "qty": "2", "value": "10", "reference": "R-BIN",
            }),
        )
        .await?;
    assert_eq!(
        on_hand_at(&registry, &only_south, "BIN").await?,
        Some(d("2"))
    );
    assert_eq!(on_hand_at(&registry, &only_the, "BIN").await?, None);
    let refused = registry
        .call(
            &only_the,
            "stock.issue",
            json!({ "sku": "ACID-1", "from": "BIN", "to": "PRODUCTION", "qty": "1" }),
        )
        .await
        .expect_err("a shelf of the other company");
    assert_eq!(refused.code, "stock.no_such_location");
    let product = xlarge_module_products::published::by_sku(&handle, "ACID-1")
        .await?
        .expect("a product")
        .id;
    assert_eq!(place_qty(&handle, "BIN", &product).await?, d("2"));

    // No parent, working in south: SOUTH's shelf. Working in the first
    // company: Ana depo's.
    let loose = registry
        .call(
            &only_south,
            "stock.add_location",
            json!({ "code": "LOOSE", "name": "Loose", "kind": "internal" }),
        )
        .await?;
    assert_eq!(loose["warehouse"], json!("SOUTH"), "{loose}");
    let spare = registry
        .call(
            &only_the,
            "stock.add_location",
            json!({ "code": "SPARE", "name": "Spare", "kind": "internal" }),
        )
        .await?;
    assert_eq!(spare["warehouse"], json!("ANA"), "{spare}");

    what_lies_on_a_shelf_is_its_company_s(&handle, &only_south, &only_the).await?;

    // Not under the first company's shelf, by adding or by moving one there.
    let sneaked = registry
        .call(
            &only_south,
            "stock.add_location",
            json!({ "code": "SNEAK", "name": "Sneak", "kind": "internal", "parent": "STOCK" }),
        )
        .await
        .expect_err("a shelf under another company's");
    assert_eq!(sneaked.code, "stock.no_such_location");
    let made: Vec<String> = handle
        .conn()
        .query("SELECT VALUE code FROM stock_location WHERE code = 'SNEAK'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert!(made.is_empty(), "the refused shelf was made");
    let change = json!({
        "id": bin["id"], "version": bin["version"], "parent": "STOCK",
    });
    let moved = registry
        .call(&only_south, "stock.update_location", change.clone())
        .await
        .expect_err("a southern shelf under the first company's");
    assert_eq!(moved.code, "stock.no_such_location");
    let moved = registry
        .call(&south, "stock.update_location", change)
        .await
        .expect_err("a person in both companies still keeps a shelf in its own");
    assert_eq!(moved.code, "stock.parent_other_company");
    assert_eq!(moved.field.as_deref(), Some("parent"));
    let kept = registry
        .call(&only_south, "stock.location", json!({ "id": bin["id"] }))
        .await?;
    assert_eq!(kept["parent"], json!("SOUTH-STOCK"));
    assert_eq!(kept["warehouse"], json!("SOUTH"));
    let under_the = registry
        .call(
            &only_the,
            "stock.update_location",
            json!({ "id": spare["id"], "version": spare["version"], "parent": "SOUTH-STOCK" }),
        )
        .await
        .expect_err("a first-company shelf under a southern one");
    assert_eq!(under_the.code, "stock.no_such_location");

    // A company with no warehouse has nowhere to put a shelf.
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string(), "south".to_string()],
        Some("south"),
        "north",
        "North",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "north").await?;
    let north = open_as(&db, &token).await?;
    assert_eq!(north.current_company().as_deref(), Some("north"));
    let nowhere = registry
        .call(
            &north,
            "stock.add_location",
            json!({ "code": "NORTH-BIN", "name": "North bin", "kind": "internal" }),
        )
        .await
        .expect_err("a company with no warehouse");
    assert_eq!(nowhere.code, "stock.company_has_no_warehouse");
    Ok(())
}

/// A shelf written before shelves took a company is filled on upgrade from
/// its parent's warehouse, and only a shelf that hangs on nothing with one
/// goes to Ana depo.
#[tokio::test]
async fn an_old_shelf_takes_its_parents_warehouse_before_ana() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let token = grant.token;
    let home = open_as(&db, &token).await?;
    let user = home.principal().user.clone();
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = open_as(&db, &token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    let old = "CREATE stock_location SET code = $bin, name = 'Old bin', kind = 'internal',
                   parent = (SELECT VALUE id FROM stock_location WHERE code = 'SOUTH-STOCK')[0];
               CREATE stock_location SET code = $box, name = 'Old box', kind = 'internal',
                   parent = (SELECT VALUE id FROM stock_location WHERE code = $bin)[0];
               CREATE stock_location SET code = $loose, name = 'Old loose', kind = 'internal';";
    let houses = "SELECT code, warehouse.code AS warehouse FROM stock_location
                  WHERE code IN [$bin, $box, $loose] ORDER BY code";
    #[derive(Debug, PartialEq, Deserialize, SurrealValue)]
    struct Placed {
        code: String,
        warehouse: Option<String>,
    }
    let placed = |code: &str, warehouse: &str| Placed {
        code: code.to_string(),
        warehouse: Some(warehouse.to_string()),
    };

    handle
        .conn()
        .query(format!(
            "{old} UPDATE _schema_version:stock SET fingerprint = NONE;"
        ))
        .bind(("bin", "OLD-BIN"))
        .bind(("box", "OLD-BOX"))
        .bind(("loose", "OLD-LOOSE"))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_stock::migrate(&handle).await?;
    let found: Vec<Placed> = handle
        .conn()
        .query(houses)
        .bind(("bin", "OLD-BIN"))
        .bind(("box", "OLD-BOX"))
        .bind(("loose", "OLD-LOOSE"))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        found,
        vec![
            placed("OLD-BIN", "SOUTH"),
            placed("OLD-BOX", "SOUTH"),
            placed("OLD-LOOSE", "ANA"),
        ]
    );

    // The seed's own pass reads the same way.
    handle
        .conn()
        .query(old)
        .bind(("bin", "SEED-BIN"))
        .bind(("box", "SEED-BOX"))
        .bind(("loose", "SEED-LOOSE"))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    warehouses::ensure_default(&handle).await?;
    let found: Vec<Placed> = handle
        .conn()
        .query(houses)
        .bind(("bin", "SEED-BIN"))
        .bind(("box", "SEED-BOX"))
        .bind(("loose", "SEED-LOOSE"))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(
        found,
        vec![
            placed("SEED-BIN", "SOUTH"),
            placed("SEED-BOX", "SOUTH"),
            placed("SEED-LOOSE", "ANA"),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn translated_stock_name_survives_a_parent_edit_and_can_still_be_renamed() -> Result<()> {
    let (db, handle, _) = workspace().await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let owner = open_as(&db, &grant.token).await?;
    let tr = owner.clone().with_language("tr");
    let de = owner.with_language("de");
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let stock = actions::locations(&handle, page())
        .await?
        .rows
        .into_iter()
        .find(|r| r.code == "STOCK")
        .unwrap();
    let id = json!({"id": stock.id});
    registry
        .call(
            &tr,
            "stock.add_location",
            json!({"code":"HALL","name":"Hall","kind":"internal"}),
        )
        .await?;
    let shown = registry.call(&tr, "stock.location", id.clone()).await?;
    assert_eq!(shown["name"], "Depo");
    registry.call(&tr, "stock.update_location", json!({"id":stock.id, "version":shown["version"], "name":shown["name"], "parent":"HALL"})).await?;
    let german = registry.call(&de, "stock.location", id.clone()).await?;
    assert_eq!(german["parent"], "HALL");
    assert_eq!(german["name"], "Lager");
    assert_eq!(
        actions::location(&handle, &stock.id).await?.name,
        "Warehouse"
    );
    registry
        .call(
            &tr,
            "stock.update_location",
            json!({"id":stock.id, "version":german["version"], "name":"East wing"}),
        )
        .await?;
    assert_eq!(
        registry.call(&de, "stock.location", id).await?["name"],
        "East wing"
    );
    Ok(())
}

#[tokio::test]
async fn routing_transfer_counts_only_internal_shelves() -> Result<()> {
    use xlarge_platform::approval;
    let (db, handle, owner) = workspace().await?;
    handle
        .conn()
        .query("CREATE company:south SET name = 'South'")
        .await?
        .check()?;
    identity::add_company_member(&handle, "south", &owner).await?;
    let user = identity::create_user(
        &handle,
        NewUser {
            email: "south@acme.test".into(),
            name: "South".into(),
            role: Role::Operator,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &user.id).await?;
    let grant = identity::sign_in(&handle, "south@acme.test", "a long enough password").await?;
    let south = open_as(&db, &grant.token).await?;
    warehouses::add_warehouse(
        south.handle(),
        NewWarehouse {
            code: "SOUTH".into(),
            name: "South depot".into(),
            address: None,
            receipt_steps: None,
            delivery_steps: None,
            quality_on_receipt: None,
        },
    )
    .await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    registry.declare_write_companies(actions::WRITE_COMPANIES)?;
    for action in ["stock.transfer", "stock.new_transfer"] {
        let subject = format!("action:{action}");
        approval::ensure_default_policy(&handle, &subject, &["manager"]).await?;
        for outside in ["PRODUCTION", "CUSTOMER", "SUPPLIER"] {
            for (from, to) in [("SOUTH-STOCK", outside), (outside, "SOUTH-STOCK")] {
                let input = json!({"from":from,"to":to});
                if action == "stock.new_transfer" {
                    // Draft documents require two internal shelves even without a policy.
                    let err = registry
                        .call(&south, action, input)
                        .await
                        .expect_err("outside a warehouse");
                    assert_eq!(err.code, "stock.transfer_between_shelves");
                } else {
                    registry
                        .call(
                            &south,
                            action,
                            json!({"from":from,"to":to,"sku":"ACID-1","qty":"1"}),
                        )
                        .await?;
                }
            }
        }
        let refused = registry
            .call(&south, action, json!({"from":"SOUTH-STOCK","to":"STOCK"}))
            .await
            .expect_err("two companies");
        assert_eq!(refused.code, "stock.no_such_location");
        let rows = approval::waiting_under_with_company(&handle, &subject).await?;
        assert_eq!(rows.len(), if action == "stock.transfer" { 6 } else { 0 });
        assert!(rows.iter().all(|row| row.company == "south"));
    }
    Ok(())
}

/// Somebody of these companies and of no other, working in the last named.
async fn person_of(db: &Db, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@acme.test", companies.join("-"));
    let person = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(handle, company, &person.id).await?;
    }
    let grant = identity::sign_in(handle, &email, "a long enough password").await?;
    open_as(db, &grant.token).await
}

/// What is wrong with a refusal, if anything. `asked` names another company's
/// record where it says THEIRS; the answer has to be `refusal`, and word for
/// word what the same question about a record that is not there is answered.
async fn wrongly_refused(
    registry: &Registry,
    who: &Ctx,
    (action, asked, theirs, refusal): (&str, serde_json::Value, &str, &str),
) -> Option<String> {
    let mut told = Vec::new();
    for about in [theirs, "not-there"] {
        let asked = asked.to_string().replace("THEIRS", about);
        let asked = serde_json::from_str(&asked).expect("an input");
        told.push(match registry.call(who, action, asked).await {
            Ok(answer) => format!("answered {answer}"),
            Err(err) => format!(
                "{} {} {:?} {:?}",
                err.code, err.status, err.field, err.params
            )
            .replace(about, "it"),
        });
    }
    let refused = told[0].starts_with(&format!("{refusal} "));
    (!refused || told[0] != told[1]).then(|| format!("{action} of {theirs}: {told:?}"))
}

/// What one company has: a shelf, a batch and two packages on it, and a
/// request for goods. BATCHED's batch SHARED lies in both companies.
struct Shelved {
    warehouse: &'static str,
    shelf: String,
    batch: String,
    package: String,
    package_id: String,
    second: String,
    request: String,
    /// How much of SHARED is on this company's shelf.
    qty: &'static str,
}

async fn shelved(
    registry: &Registry,
    handle: &Handle,
    ctx: &Ctx,
    (warehouse, parent, qty): (&'static str, &str, &'static str),
) -> Result<Shelved> {
    let shelf = format!("{warehouse}-BIN");
    let batch = format!("LOT-{warehouse}");
    let expires = (ctx.today().date + chrono::Duration::days(9)).to_string();
    registry
        .call(
            ctx,
            "stock.add_location",
            json!({ "code": shelf, "name": shelf, "kind": "internal", "parent": parent }),
        )
        .await?;
    for (lot, qty) in [(batch.as_str(), "4"), ("SHARED", qty)] {
        registry
            .call(
                ctx,
                "stock.find_or_create_lot",
                json!({ "sku": "BATCHED", "code": lot, "expiresOn": expires }),
            )
            .await?;
        registry
            .call(
                ctx,
                "stock.receive",
                json!({ "sku": "BATCHED", "lot": lot, "from": "SUPPLIER", "to": shelf, "qty": qty }),
            )
            .await?;
    }
    let (package, second) = (format!("BOX-{warehouse}"), format!("CRATE-{warehouse}"));
    let mut ids = Vec::new();
    for code in [&package, &second] {
        let packed = registry
            .call(
                ctx,
                "stock.pack",
                json!({ "code": code, "location": shelf,
                        "lines": [{ "sku": "BATCHED", "lot": batch, "qty": "1" }] }),
            )
            .await?;
        ids.push(packed["id"].as_str().expect("an id").to_string());
    }
    let requests: Vec<String> = handle
        .conn()
        .query(
            "CREATE stock_procurement SET qty = 1dec, kind = 'purchase', origin = '',
                 product = (SELECT VALUE id FROM ONLY product WHERE sku = 'BATCHED' LIMIT 1),
                 warehouse = (SELECT VALUE id FROM ONLY stock_warehouse
                              WHERE code = $warehouse LIMIT 1)
             RETURN VALUE record::id(id)",
        )
        .bind(("warehouse", warehouse))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(Shelved {
        warehouse,
        shelf,
        batch,
        package,
        package_id: ids[0].clone(),
        second,
        request: requests[0].clone(),
        qty,
    })
}

/// Everything a refused write could have touched.
async fn on_the_shelves(handle: &Handle) -> Result<Option<String>> {
    handle
        .conn()
        .query(
            "RETURN <string> [(SELECT * FROM stock_package ORDER BY id),
                 (SELECT * FROM stock_package_line ORDER BY id),
                 (SELECT * FROM stock_location ORDER BY id),
                 (SELECT * FROM stock_on_hand ORDER BY id),
                 (SELECT * FROM stock_putaway_rule ORDER BY id),
                 (SELECT * FROM stock_route ORDER BY id),
                 (SELECT * FROM stock_procurement ORDER BY id)]",
        )
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// Every door on packages, expiring batches, a shelf's settings and requests
/// for goods, asked by a person of one company about the other's, both ways.
#[tokio::test]
async fn a_shelf_and_what_is_on_it_are_not_there_for_the_other_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(json!({ "sku": "BATCHED", "name": "Buffer", "unit": "KG" }))
            .expect("a product"),
    )
    .await?;
    let first = person_of(&db, &handle, &["the"]).await?;
    let south = person_of(&db, &handle, &["south"]).await?;
    let both = person_of(&db, &handle, &["the", "south"]).await?;
    registry
        .call(
            &south,
            "stock.add_warehouse",
            json!({ "code": "SOUTH", "name": "South depot" }),
        )
        .await?;
    let category = registry
        .call(
            &both,
            "stock.add_storage_category",
            json!({ "name": "Bins" }),
        )
        .await?;
    let of_first = shelved(&registry, &handle, &first, ("ANA", "STOCK", "3")).await?;
    let of_south = shelved(&registry, &handle, &south, ("SOUTH", "SOUTH-STOCK", "5")).await?;

    let before = on_the_shelves(&handle).await?;
    let mut wrong = Vec::new();
    for (who, own, other) in [
        (&first, &of_first, &of_south),
        (&south, &of_south, &of_first),
    ] {
        let (shelf, package) = (other.shelf.as_str(), other.package.as_str());
        let line = json!([{ "sku": "BATCHED", "lot": own.batch, "qty": "1" }]);
        for row in [
            (
                "stock.package",
                json!({ "code": "THEIRS" }),
                package,
                "stock.no_such_package",
            ),
            (
                "stock.package_label",
                json!({ "code": "THEIRS" }),
                package,
                "stock.no_such_package",
            ),
            (
                "stock.pack",
                json!({ "code": "NEW", "location": "THEIRS", "lines": line }),
                shelf,
                "stock.no_such_location",
            ),
            (
                "stock.nest",
                json!({ "code": own.package, "parent": "THEIRS" }),
                package,
                "stock.no_such_package",
            ),
            (
                "stock.nest",
                json!({ "code": "THEIRS", "parent": own.package }),
                package,
                "stock.no_such_package",
            ),
            (
                "stock.move_package",
                json!({ "code": "THEIRS", "to": own.shelf }),
                package,
                "stock.no_such_package",
            ),
            (
                "stock.move_package",
                json!({ "code": own.package, "to": "THEIRS" }),
                shelf,
                "stock.no_such_location",
            ),
            (
                "stock.set_storage",
                json!({ "location": "THEIRS", "category": category["id"] }),
                shelf,
                "stock.no_such_location",
            ),
            (
                "stock.add_putaway_rule",
                json!({ "location": "THEIRS", "product": "BATCHED" }),
                shelf,
                "stock.no_such_location",
            ),
            (
                "stock.set_removal",
                json!({ "location": "THEIRS", "removal": "fifo" }),
                shelf,
                "stock.no_such_location",
            ),
            (
                "stock.procurement",
                json!({ "id": "THEIRS" }),
                other.request.as_str(),
                "stock.no_such_procurement",
            ),
            (
                "stock.fulfil_procurement",
                json!({ "id": "THEIRS" }),
                other.request.as_str(),
                "stock.no_such_procurement",
            ),
            (
                "stock.set_warehouse_flow",
                json!({ "code": "THEIRS", "receiptSteps": 2, "deliverySteps": 2 }),
                other.warehouse,
                "stock.no_such_warehouse",
            ),
        ] {
            wrong.extend(wrongly_refused(&registry, who, row).await);
        }
        for (action, asked) in [
            ("stock.expiring", json!({})),
            ("stock.procurements", json!({})),
            ("stock.procurements", json!({ "state": "open" })),
            ("stock.package", json!({ "code": own.package })),
        ] {
            let told = registry.call(who, action, asked).await?.to_string();
            for word in [
                shelf,
                package,
                &other.package_id,
                &other.batch,
                &other.request,
            ] {
                if told.contains(word) {
                    wrong.push(format!("{action} shows {word}: {told}"));
                }
            }
        }
        // A batch both companies hold is counted on one's own shelf.
        let expiring = registry.call(who, "stock.expiring", json!({})).await?;
        let shared = expiring
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["code"] == json!("SHARED")))
            .expect("the shared batch");
        assert_eq!(qty_of(&shared["onHand"]), d(own.qty), "{expiring}");
        assert_eq!(routes::procurements_of(who.handle(), "").await?.len(), 1);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(
        on_the_shelves(&handle).await?,
        before,
        "a refused write wrote"
    );

    // Somebody of both and the server's own handle have all of it.
    for (who, seen) in [(both.handle(), 2), (&handle, 2), (first.handle(), 1)] {
        assert_eq!(routes::procurements(who, None).await?.len(), seen);
        let expiring = batches::expiring(who, &both.today().to_string()).await?;
        assert_eq!(expiring.len(), seen + 1, "{expiring:?}");
        assert!(packages::package(who, &of_first.package).await.is_ok());
        assert_eq!(
            packages::package(who, &of_south.package).await.is_ok(),
            seen == 2
        );
    }
    // And each company still works on its own.
    for (who, own) in [
        (&first, &of_first),
        (&south, &of_south),
        (&both, &of_first),
        (&both, &of_south),
    ] {
        for (action, asked) in [
            (
                "stock.nest",
                json!({ "code": own.second, "parent": own.package }),
            ),
            (
                "stock.move_package",
                json!({ "code": own.package, "to": own.shelf }),
            ),
            ("stock.package_label", json!({ "code": own.second })),
            (
                "stock.set_storage",
                json!({ "location": own.shelf, "category": category["id"] }),
            ),
            (
                "stock.add_putaway_rule",
                json!({ "location": own.shelf, "product": "BATCHED" }),
            ),
            (
                "stock.set_removal",
                json!({ "location": own.shelf, "removal": "fifo" }),
            ),
            ("stock.procurement", json!({ "id": own.request })),
        ] {
            registry.call(who, action, asked).await?;
        }
    }
    Ok(())
}

/// A place, a warehouse's routes and its kinds of work, asked by a person of
/// one company about the other's.
#[tokio::test]
async fn a_place_and_a_warehouse_s_routes_are_not_there_for_the_other_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let first = person_of(&db, &handle, &["the"]).await?;
    let south = person_of(&db, &handle, &["south"]).await?;
    registry
        .call(
            &south,
            "stock.add_warehouse",
            json!({ "code": "SOUTH", "name": "South depot" }),
        )
        .await?;
    for (who, code) in [(&first, "ANA"), (&south, "SOUTH")] {
        let asked = json!({ "code": code, "receiptSteps": 2, "deliverySteps": 2 });
        registry
            .call(who, "stock.set_warehouse_flow", asked)
            .await?;
    }
    let place = async |code: &str| -> Result<(String, i64)> {
        let mut found = handle
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM stock_location WHERE code = $code;
                 SELECT VALUE version FROM stock_location WHERE code = $code;",
            )
            .bind(("code", code.to_string()))
            .await
            .map_err(AppError::from)?;
        let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
        let versions: Vec<i64> = found.take(1).map_err(AppError::from)?;
        Ok((ids[0].clone(), versions[0]))
    };
    let mut wrong = Vec::new();
    for (who, warehouse, shelf) in [(&first, "SOUTH", "SOUTH-STOCK"), (&south, "ANA", "STOCK")] {
        let (id, version) = place(shelf).await?;
        for row in [
            (
                "stock.location",
                json!({ "id": "THEIRS" }),
                id.as_str(),
                "stock.no_such_location",
            ),
            (
                "stock.update_location",
                json!({ "id": "THEIRS", "version": version, "name": "Renamed" }),
                id.as_str(),
                "stock.no_such_location",
            ),
        ] {
            wrong.extend(wrongly_refused(&registry, who, row).await);
        }
        for (action, asked) in [
            ("stock.locations", json!({})),
            ("stock.shelves", json!({})),
            ("stock.move_locations", json!({})),
        ] {
            let told = registry.call(who, action, asked).await?.to_string();
            if told.contains(&id) {
                wrong.push(format!("{action} shows {shelf}"));
            }
        }
        for action in ["stock.routes", "stock.operation_types"] {
            let asked = json!({ "warehouse": warehouse });
            let told = registry.call(who, action, asked).await?;
            let rows = told.as_array().or_else(|| told["rows"].as_array());
            let rows = rows.map_or(0, Vec::len);
            if rows > 0 {
                wrong.push(format!("{action} shows {rows} rows of {warehouse}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A workspace of schema version 54: a place outside the stock stands on no
/// warehouse, or on the first company's, whoever made it. The upgrade gives it
/// to the one company whose moves, transfers in steps or kinds of work name it,
/// once.
#[tokio::test]
async fn an_outside_place_from_before_is_the_company_s_that_uses_it() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let run = async |sql: &str| -> Result<()> {
        handle
            .conn()
            .query(sql.to_string())
            .await
            .and_then(|response| response.check())
            .map(|_| ())
            .map_err(AppError::from)
    };
    run("CREATE type::record('company', 'south') SET name = 'South'").await?;
    let first = person_of(&db, &handle, &["the"]).await?;
    let south = person_of(&db, &handle, &["south"]).await?;
    registry
        .call(
            &south,
            "stock.add_warehouse",
            json!({ "code": "SOUTH", "name": "South depot" }),
        )
        .await?;
    run(
        "FOR $one IN [['S-USED', 'supplier'], ['S-HOUSED', 'supplier'], ['S-WORK', 'customer'],
                     ['S-PICK', 'supplier'], ['F-USED', 'supplier'], ['BOTH', 'supplier'],
                     ['BOTH-PICK', 'supplier'], ['UNUSED', 'supplier']] {
             CREATE stock_location SET code = $one[0], name = $one[0], kind = $one[1],
                 issues_to_work = $one[1] = 'customer';
         };
         UPDATE stock_location SET warehouse = stock_warehouse:ana, version += 1
             WHERE code = 'S-HOUSED';
         UPDATE stock_operation_type SET
                 destination = (SELECT VALUE id FROM stock_location WHERE code = 'S-WORK')[0]
             WHERE warehouse.code = 'SOUTH' AND code = 'OUT';
         FOR $one IN [['S-PICK', 'south'], ['BOTH-PICK', 'south'], ['BOTH-PICK', 'the']] {
             CREATE stock_picking SET code = string::concat($one[0], $one[1]), origin = 'R-1',
                 operation = 'receipt', source = $one[0], destination = 'SOUTH-STOCK',
                 company = type::record('company', $one[1]);
         };",
    )
    .await?;
    for (from, to) in [
        ("S-USED", "SOUTH-STOCK"),
        ("S-HOUSED", "SOUTH-STOCK"),
        ("SUPPLIER", "SOUTH-STOCK"),
        ("F-USED", "STOCK"),
        ("BOTH", "STOCK"),
        ("BOTH", "SOUTH-STOCK"),
    ] {
        let who = if to == "STOCK" { &first } else { &south };
        actions::move_stock(
            &handle,
            who.actor(),
            "receipt",
            serde_json::from_value(json!({ "sku": "ACID-1", "from": from, "to": to, "qty": "1" }))
                .expect("a move"),
            "2026-12-01",
        )
        .await?;
    }
    let placed = async || -> Result<Vec<String>> {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE string::concat(code, ' ', warehouse.code ?? '-', ' ', <string> version)
                 FROM stock_location WHERE kind != 'internal'",
            )
            .await
            .map_err(AppError::from)?;
        let mut found: Vec<String> = response.take(0).map_err(AppError::from)?;
        found.sort();
        Ok(found)
    };
    // The same file again gives nobody anything: the pass is the upgrade's.
    run("UPDATE _schema_version:stock SET version = 54, fingerprint = NONE").await?;
    xlarge_module_stock::migrate(&handle).await?;
    let given = placed().await?;
    for (code, warehouse) in [
        ("S-USED", "SOUTH"),
        ("S-HOUSED", "SOUTH"),
        ("S-WORK", "SOUTH"),
        ("S-PICK", "SOUTH"),
        ("F-USED", "ANA"),
        ("BOTH", "ANA"),
        ("BOTH-PICK", "ANA"),
        ("UNUSED", "ANA"),
        ("SUPPLIER", "ANA"),
        ("CUSTOMER", "ANA"),
        ("PRODUCTION", "ANA"),
        ("COUNT", "ANA"),
        ("SCRAP", "ANA"),
    ] {
        let there = format!("{code} {warehouse} ");
        assert!(
            given.iter().any(|row| row.starts_with(&there)),
            "{there}: {given:?}"
        );
    }
    run("UPDATE _schema_version:stock SET fingerprint = NONE").await?;
    xlarge_module_stock::migrate(&handle).await?;
    assert_eq!(placed().await?, given);
    // South receives from its own, and the first company is not shown it.
    let receive =
        |from: &str, to: &str| json!({ "sku": "ACID-1", "from": from, "to": to, "qty": "1" });
    registry
        .call(&south, "stock.receive", receive("S-USED", "SOUTH-STOCK"))
        .await?;
    let refused = registry
        .call(&first, "stock.receive", receive("S-USED", "STOCK"))
        .await
        .expect_err("South's");
    assert_eq!(refused.code, "stock.no_such_location");
    Ok(())
}

/// Every action that takes a place by its code or its id, asked about the other
/// company's: answered as for a place that is not there, and nothing written.
/// The places every company uses stay in reach, told without the warehouse
/// they stand on, and are changed by the company they stand in alone. Somebody
/// of both and the server's own handle lose nothing.
#[tokio::test]
async fn a_place_is_asked_for_in_its_warehouse_s_company() -> Result<()> {
    let (db, handle, _owner) = workspace().await?;
    transfers::ensure_transit_place(&handle).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let first = person_of(&db, &handle, &["the"]).await?;
    let south = person_of(&db, &handle, &["south"]).await?;
    let both = person_of(&db, &handle, &["the", "south"]).await?;
    registry
        .call(
            &south,
            "stock.add_warehouse",
            json!({ "code": "SOUTH", "name": "South depot" }),
        )
        .await?;
    for (who, code) in [(&first, "ANA"), (&south, "SOUTH")] {
        let asked = json!({ "code": code, "receiptSteps": 1, "deliverySteps": 1 });
        registry
            .call(who, "stock.set_warehouse_flow", asked)
            .await?;
    }
    let all = async || -> Result<Option<String>> {
        let mut response = handle
            .conn()
            .query(
                "RETURN <string>[(SELECT * FROM stock_location ORDER BY id),
                    (SELECT * FROM stock_move ORDER BY id), (SELECT * FROM stock_count ORDER BY id),
                    (SELECT * FROM stock_count_line ORDER BY id), (SELECT * FROM stock_transfer ORDER BY id)]",
            )
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    };

    // Each company's own goods, received from the suppliers' place and given
    // out to production.
    let mut counts_of = Vec::new();
    for (who, own) in [(&first, "STOCK"), (&south, "SOUTH-STOCK")] {
        for (action, asked) in [
            (
                "stock.receive",
                json!({ "sku": "ACID-1", "from": "SUPPLIER", "to": own, "qty": "5", "value": "10" }),
            ),
            (
                "stock.issue",
                json!({ "sku": "ACID-1", "from": own, "to": "PRODUCTION", "qty": "1" }),
            ),
        ] {
            registry.call(who, action, asked).await?;
        }
        let count = registry
            .call(who, "stock.open_count", json!({ "place": own }))
            .await?;
        counts_of.push(count["id"].clone());
    }

    let before = all().await?;
    let mut wrong = Vec::new();
    for (who, own, theirs, count) in [
        (&first, "STOCK", "SOUTH-STOCK", &counts_of[0]),
        (&south, "SOUTH-STOCK", "STOCK", &counts_of[1]),
    ] {
        let goods =
            |from: &str, to: &str| json!({ "sku": "ACID-1", "from": from, "to": to, "qty": "1" });
        for (action, asked) in [
            ("stock.receive", goods("SUPPLIER", "THEIRS")),
            ("stock.issue", goods("THEIRS", "PRODUCTION")),
            ("stock.scrap", goods("THEIRS", "SCRAP")),
            ("stock.transfer", goods("THEIRS", own)),
            ("stock.transfer", goods(own, "THEIRS")),
            ("stock.ask_to_adjust", goods("COUNT", "THEIRS")),
            ("stock.ask_to_adjust", goods("THEIRS", "COUNT")),
            ("stock.new_transfer", json!({ "from": own, "to": "THEIRS" })),
            ("stock.new_transfer", json!({ "from": "THEIRS", "to": own })),
            ("stock.open_count", json!({ "place": "THEIRS" })),
            (
                "stock.count_line",
                json!({ "id": count, "sku": "ACID-1", "place": "THEIRS", "counted": "1" }),
            ),
            (
                "stock.add_location",
                json!({ "code": "UNDER", "name": "Under", "kind": "internal", "parent": "THEIRS" }),
            ),
        ] {
            let row = (action, asked, theirs, "stock.no_such_location");
            wrong.extend(wrongly_refused(&registry, who, row).await);
        }
        for named in [json!({}), json!({ "query": "STOCK" })] {
            for (action, reaches) in [
                ("stock.locations", 6),
                ("stock.move_locations", 4),
                ("stock.shelves", 0),
            ] {
                let told = registry.call(who, action, named.clone()).await?;
                let rows = told["rows"].as_array().cloned().unwrap_or_default();
                let codes: Vec<&str> = rows.iter().filter_map(|row| row["code"].as_str()).collect();
                assert!(codes.contains(&own), "{action}: {codes:?}");
                if codes.contains(&theirs) {
                    wrong.push(format!("{action} shows {theirs}"));
                }
                let outside = rows.iter().filter(|row| row["kind"] != "internal").count();
                if named == json!({}) && outside != reaches {
                    wrong.push(format!(
                        "{action} reaches {outside} places outside: {codes:?}"
                    ));
                }
            }
        }
        // Nobody named a warehouse: one's own.
        let routes = registry.call(who, "stock.routes", json!({})).await?;
        assert!(
            routes.as_array().is_some_and(|rows| !rows.is_empty()),
            "{routes}"
        );
        assert!(
            !routes.to_string().contains(&format!("\"{theirs}\"")),
            "{routes}"
        );
        let types = registry
            .call(who, "stock.operation_types", json!({}))
            .await?;
        assert_eq!(types["rows"].as_array().map(Vec::len), Some(4), "{types}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(all().await?, before, "a refused write wrote");

    // The suppliers' place: South reads it, not where it stands, and does not
    // rename it. The first company does.
    let supplier = actions::locations(&handle, page())
        .await?
        .rows
        .into_iter()
        .find(|row| row.code == "SUPPLIER")
        .expect("the suppliers' place");
    assert_eq!(supplier.warehouse.as_deref(), Some("ANA"));
    let seen = actions::location(south.handle(), &supplier.id).await?;
    assert_eq!((seen.warehouse, seen.path.as_str()), (None, "SUPPLIER"));
    let seen = actions::location(first.handle(), &supplier.id).await?;
    assert_eq!(seen.warehouse.as_deref(), Some("ANA"));
    let rename = json!({ "id": supplier.id, "version": supplier.version, "name": "Sources" });
    let refused = registry
        .call(&south, "stock.update_location", rename.clone())
        .await
        .expect_err("a place that stands in the first company");
    assert_eq!(refused.code, "stock.place_is_shared");
    registry
        .call(&first, "stock.update_location", rename)
        .await?;

    // A place of South's outside the stock is South's, and goods come from it.
    let made = registry
        .call(
            &south,
            "stock.add_location",
            json!({ "code": "AAA", "name": "A supplier", "kind": "supplier" }),
        )
        .await?;
    assert_eq!(made["warehouse"], json!("SOUTH"), "{made}");
    for (who, there) in [(&south, true), (&both, true), (&first, false)] {
        let id = made["id"].as_str().expect("an id");
        assert_eq!(actions::location(who.handle(), id).await.is_ok(), there);
    }
    // It is the first by code, and not where the first company's goods come from.
    // Somebody of both names no place either, and the goods of each company
    // come from where every company's do.
    for (who, own, of) in [
        (&first, "STOCK", "the"),
        (&south, "SOUTH-STOCK", "south"),
        (&both, "STOCK", "the"),
        (&both, "SOUTH-STOCK", "south"),
    ] {
        published::receive(
            &who.handle().working_in(of)?,
            who.actor(),
            xlarge_module_stock::published::Receiving {
                sku: "ACID-1".into(),
                lot: None,
                produced_on: None,
                expires_on: None,
                to: own.into(),
                qty: d("1"),
                unit: None,
                value: d("2"),
                reference: "R".into(),
                rate: None,
                variant: None,
            },
            "2026-12-01",
        )
        .await?;
    }

    let product = levels::levels(&handle, None, "2026-10-02")
        .await?
        .remove(0)
        .id;
    assert_eq!(place_qty(&handle, "AAA", &product).await?, d("-1"));
    // Naming it by hand does not put the first company's goods in it.
    let from_it = async |of: &str, to: &str| {
        let goods = json!({ "sku": "ACID-1", "from": "AAA", "to": to, "qty": "1" });
        let goods = serde_json::from_value(goods).expect("a move");
        let working = both.handle().working_in(of)?;
        actions::move_stock(&working, both.actor(), "receipt", goods, "2026-12-01").await
    };
    let refused = from_it("the", "STOCK").await;
    let refused = refused.expect_err("another company's own place");
    assert_eq!(refused.code, "stock.shelf_of_another_company");
    assert_eq!(refused.field.as_deref(), Some("from"));
    from_it("south", "SOUTH-STOCK").await?;
    assert_eq!(place_qty(&handle, "AAA", &product).await?, d("-2"));

    // Somebody of both and the server have every place, route and kind of work.
    for who in [both.handle(), &handle] {
        let codes: Vec<String> = actions::locations(who, page())
            .await?
            .rows
            .into_iter()
            .map(|row| row.code)
            .collect();
        for code in ["STOCK", "SOUTH-STOCK", "SUPPLIER", "TRANSIT", "AAA"] {
            assert!(codes.iter().any(|have| have == code), "{code}: {codes:?}");
        }
        for code in ["ANA", "SOUTH"] {
            assert!(!routes::rules_of(who, code).await?.is_empty());
            let types = warehouses::operation_types(who, page(), Some(code)).await?;
            assert_eq!(types.rows.len(), 4);
        }
        assert_eq!(
            warehouses::operation_types(who, page(), None)
                .await?
                .rows
                .len(),
            8
        );
    }
    // And between the two companies' shelves they are told why goods do not
    // move, by both doors, as before.
    for (action, asked) in [
        (
            "stock.transfer",
            json!({ "sku": "ACID-1", "from": "STOCK", "to": "SOUTH-STOCK", "qty": "1" }),
        ),
        (
            "stock.new_transfer",
            json!({ "from": "STOCK", "to": "SOUTH-STOCK" }),
        ),
    ] {
        let refused = registry
            .call(&both, action, asked)
            .await
            .expect_err("two companies");
        assert_eq!(refused.code, "stock.other_company", "{action}");
    }
    Ok(())
}

/// Two companies with their own shelves of one product: five on the first's,
/// twenty on south's. Somebody of the first, of south, and of both.
async fn two_with_shelves() -> Result<(Handle, Ctx, Ctx, Ctx)> {
    let (_db, handle, first, south, both) = two_with_shelves_in().await?;
    Ok((handle, first, south, both))
}

/// The same, with the database a further person signs in to.
async fn two_with_shelves_in() -> Result<(Db, Handle, Ctx, Ctx, Ctx)> {
    let (db, handle, _owner) = workspace().await?;
    handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let first = person_of(&db, &handle, &["the"]).await?;
    let south = person_of(&db, &handle, &["south"]).await?;
    let both = person_of(&db, &handle, &["the", "south"]).await?;
    let depot = json!({ "code": "SOUTH", "name": "South depot" });
    let depot: NewWarehouse = serde_json::from_value(depot).expect("a warehouse");
    warehouses::add_warehouse(south.handle(), depot).await?;
    for (who, to, qty) in [(&first, "STOCK", "5"), (&south, "SOUTH-STOCK", "20")] {
        let goods = json!({ "sku": "ACID-1", "from": "SUPPLIER", "to": to, "qty": qty });
        actions::move_stock(
            who.handle(),
            who.actor(),
            "receipt",
            serde_json::from_value(goods).expect("a move"),
            "2026-12-01",
        )
        .await?;
    }
    Ok((db, handle, first, south, both))
}

/// What one company holds of a batch that has passed its day takes nothing from
/// what another has free: each company's order takes its own goods.
#[tokio::test]
async fn what_is_free_is_counted_for_each_company() -> Result<()> {
    let (db, handle, first, south, both) = two_with_shelves_in().await?;
    let day = |day: &str| {
        db.set_clock(
            xlarge_platform::clock::Clock::fixed(&format!("{day}T09:00:00Z")).expect("an instant"),
        );
    };
    day("2026-12-02");
    can_sell(&handle).await?;
    actions::find_or_create_lot(
        first.handle(),
        serde_json::from_value(
            json!({ "sku": "ACID-1", "code": "OLD", "expiresOn": "2026-12-05" }),
        )
        .expect("a batch"),
    )
    .await?;
    actions::move_stock(
        first.handle(),
        first.actor(),
        "receipt",
        serde_json::from_value(json!({
            "sku": "ACID-1", "lot": "OLD", "from": "SUPPLIER", "to": "STOCK", "qty": "4"
        }))
        .expect("a move"),
        "2026-12-02",
    )
    .await?;
    let buyer = xlarge_module_partners::actions::create(
        first.handle(),
        serde_json::from_value(json!({ "name": "A buyer", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    let order = order_for(&first, &buyer, "ACID-1", "7").await?;
    delivery::reserve_order(first.handle(), &order.row.id, "2026-12-02").await?;
    let mut registry = Registry::new();
    registry.add(levels::definitions())?;
    for (today, free) in [
        ("2026-12-05", ["2", "20", "22"]),
        ("2026-12-06", ["0", "20", "20"]),
    ] {
        day(today);
        for ((who, on_hand), free) in [(&first, "9"), (&south, "20"), (&both, "29")]
            .into_iter()
            .zip(free)
        {
            let rows = registry.call(who, "stock.levels", json!({})).await?;
            assert_eq!(
                (&rows[0]["onHand"], &rows[0]["free"]),
                (&json!(on_hand), &json!(free)),
                "{today}: {rows}"
            );
        }
    }
    Ok(())
}

/// What is asked for of the product: how many, or nothing.
async fn asked_for(who: &Ctx) -> Result<Vec<Decimal>> {
    Ok(reorder::report(who.handle())
        .await?
        .iter()
        .map(|row| row.suggested)
        .collect())
}

/// A later company has a customers' and a production place of its own, first by
/// code. Somebody of both companies still ships and uses up the first company's
/// goods, whichever place is found when nobody names one.
#[tokio::test]
async fn a_later_company_s_own_places_do_not_stop_the_first_one_s_work() -> Result<()> {
    let (db, handle, first, south, _both) = two_with_shelves_in().await?;
    // They have the first company open.
    let grant = identity::sign_in(&handle, "the-south@acme.test", "a long enough password").await?;
    let both = open_as(&db, &grant.token).await?;
    let session = both.principal().session.clone().expect("a session");
    identity::set_current_company(&handle, &session, &both.principal().user, "the").await?;
    let both = open_as(&db, &grant.token).await?;
    assert_eq!(both.current_company().as_deref(), Some("the"));
    can_sell(&handle).await?;
    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    for kind in ["customer", "production"] {
        let made = registry
            .call(
                &south,
                "stock.add_location",
                json!({ "code": format!("AAA-{kind}"), "name": "Ours", "kind": kind }),
            )
            .await?;
        assert_eq!(made["warehouse"], json!("SOUTH"), "{made}");
    }
    let product = levels::levels(&handle, None, "2026-10-02")
        .await?
        .remove(0)
        .id;
    let buyer = xlarge_module_partners::actions::create(
        first.handle(),
        serde_json::from_value(json!({ "name": "A buyer", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    let order = order_for(&first, &buyer, "ACID-1", "2").await?;
    delivery::ship_order(&both, &order.row.id).await?;
    assert_eq!(place_qty(&handle, "STOCK", &product).await?, d("3"));
    assert_eq!(place_qty(&handle, "CUSTOMER", &product).await?, d("2"));

    let using = || xlarge_module_stock::model::Selling {
        sku: "ACID-1".into(),
        lot: None,
        shelf: "STOCK".into(),
        qty: d("1"),
        reference: "R-1".into(),
    };
    let cost = published::consume(both.handle(), both.actor(), using(), "2026-12-02").await?;
    assert_eq!(place_qty(&handle, "PRODUCTION", &product).await?, d("1"));
    published::put_back_from_production(both.handle(), both.actor(), using(), cost, "2026-12-02")
        .await?;
    assert_eq!(place_qty(&handle, "PRODUCTION", &product).await?, d("0"));
    assert_eq!(place_qty(&handle, "STOCK", &product).await?, d("3"));
    Ok(())
}

/// A minimum is the company's that set it, against its own shelves: another
/// company neither has it nor writes over it.
#[tokio::test]
async fn a_minimum_is_kept_against_its_own_company_s_shelves() -> Result<()> {
    let (_handle, first, south, both) = two_with_shelves().await?;
    let rule = |min: &str, max: &str| NewRule {
        sku: "ACID-1".into(),
        min_qty: d(min),
        max_qty: d(max),
    };
    reorder::set_rule(south.handle(), rule("30", "40")).await?;
    assert!(asked_for(&first).await?.is_empty(), "south's number");
    assert_eq!(asked_for(&south).await?, [d("20")]);
    reorder::set_rule(first.handle(), rule("8", "10")).await?;
    assert_eq!(asked_for(&first).await?, [d("5")]);
    assert_eq!(asked_for(&south).await?, [d("20")], "written over");
    // Somebody of both is answered for the company they have open.
    for (open, asked) in [("the", "5"), ("south", "20")] {
        let rows = reorder::report(&both.handle().working_in(open)?).await?;
        let rows: Vec<Decimal> = rows.iter().map(|row| row.suggested).collect();
        assert_eq!(rows, [d(asked)], "{open}");
    }
    let product = xlarge_module_products::published::by_sku(first.handle(), "ACID-1")
        .await?
        .expect("a product")
        .id;
    assert_eq!(
        reorder::rule_of(first.handle(), &product).await?,
        Some((d("8"), d("10")))
    );
    assert_eq!(
        reorder::rule_of(south.handle(), &product).await?,
        Some((d("30"), d("40")))
    );
    Ok(())
}

/// A workspace of schema version 55: one rule a product, measured against every
/// company's shelves. Each company keeps the numbers as its own, once.
#[tokio::test]
async fn a_minimum_from_before_is_kept_by_each_company_with_a_warehouse() -> Result<()> {
    let (handle, first, south, _both) = two_with_shelves().await?;
    let run = async |sql: &str| -> Result<()> {
        handle
            .conn()
            .query(sql.to_string())
            .await
            .and_then(|response| response.check())
            .map(|_| ())
            .map_err(AppError::from)
    };
    run("CREATE type::record('company', 'west') SET name = 'West';
         REMOVE FIELD company ON stock_reorder_rule;
         DEFINE INDEX OVERWRITE stock_reorder_rule_product ON stock_reorder_rule
             FIELDS product UNIQUE;
         LET $acid = (SELECT VALUE id FROM product WHERE sku = 'ACID-1')[0];
         CREATE type::record('stock_reorder_rule', record::id($acid)) SET
             product = $acid, min_qty = 25dec, max_qty = 30dec;
         UPDATE _schema_version:stock SET version = 55, fingerprint = NONE, backfill = NONE;")
    .await?;
    xlarge_module_stock::migrate(&handle).await?;
    assert_eq!(asked_for(&first).await?, [d("25")]);
    assert_eq!(asked_for(&south).await?, [d("10")]);
    let kept = async || -> Result<Vec<String>> {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE string::concat(record::id(company), ' ', <string> version)
                 FROM stock_reorder_rule ORDER BY id",
            )
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    };
    let given = kept().await?;
    assert_eq!(given, ["the 2", "south 1"]);
    // A second start gives nothing again: south's own is gone for good.
    run("DELETE stock_reorder_rule WHERE company = type::record('company', 'south')").await?;
    run("UPDATE _schema_version:stock SET fingerprint = NONE").await?;
    xlarge_module_stock::migrate(&handle).await?;
    assert_eq!(kept().await?, ["the 2"]);
    Ok(())
}

/// An upgrade from schema version 55 that is stopped after the tables changed
/// loses no rule and doubles none when it starts again.
#[tokio::test]
async fn a_minimum_survives_an_upgrade_that_was_stopped() -> Result<()> {
    let (handle, _first, _south, _both) = two_with_shelves().await?;
    let run = async |sql: &str| -> Result<()> {
        handle
            .conn()
            .query(sql.to_string())
            .await
            .and_then(|response| response.check())
            .map(|_| ())
            .map_err(AppError::from)
    };
    let kept = async || -> Result<Vec<String>> {
        let mut response = handle
            .conn()
            .query(
                "SELECT VALUE string::concat(record::id(company ?? company:none), ' ',
                     <string> <int> min_qty, ' ', <string> <int> max_qty)
                 FROM stock_reorder_rule ORDER BY id",
            )
            .await
            .map_err(AppError::from)?;
        response.take(0).map_err(AppError::from)
    };
    run("REMOVE FIELD company ON stock_reorder_rule;
         DEFINE INDEX OVERWRITE stock_reorder_rule_product ON stock_reorder_rule
             FIELDS product UNIQUE;
         LET $acid = (SELECT VALUE id FROM product WHERE sku = 'ACID-1')[0];
         CREATE type::record('stock_reorder_rule', record::id($acid)) SET
             product = $acid, min_qty = 25dec, max_qty = 30dec;
         UPDATE _schema_version:stock SET version = 55, fingerprint = NONE, backfill = NONE;
         DEFINE EVENT stopped ON TABLE stock_reorder_rule WHEN $event = 'UPDATE'
             THEN { THROW 'stopped' };")
    .await?;
    let stopped = xlarge_module_stock::migrate(&handle).await;
    assert!(stopped.is_err(), "it was stopped");
    assert_eq!(kept().await?, ["none 25 30"]);
    run("REMOVE EVENT stopped ON TABLE stock_reorder_rule").await?;
    for _ in 0..2 {
        xlarge_module_stock::migrate(&handle).await?;
        assert_eq!(kept().await?, ["the 25 30", "south 25 30"]);
    }
    Ok(())
}

/// The company the books were told for one document.
async fn told_of(handle: &Handle, document: &str) -> Result<Vec<String>> {
    handle
        .conn()
        .query(
            "SELECT VALUE payload.company ?? 'nobody' FROM _outbox
             WHERE name = 'books.entry_due' AND payload.document = $document",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// Goods sold by hand, brought back, thrown away and counted tell the books the
/// company of the shelf, whoever says yes to the count.
#[tokio::test]
async fn the_books_are_told_the_company_of_the_shelf() -> Result<()> {
    let (handle, first, south, both) = two_with_shelves().await?;
    let goods = |from: &str, to: &str| -> Moving {
        let goods = json!({ "sku": "ACID-1", "from": from, "to": to, "qty": "1" });
        serde_json::from_value(goods).expect("a move")
    };
    for (who, at) in [(&first, "STOCK"), (&south, "SOUTH-STOCK")] {
        shelf(who, at, "10", "100", &format!("PAID-{at}")).await?;
        for (reason, from, to) in [
            ("issue", at, "CUSTOMER"),
            ("return", "CUSTOMER", at),
            ("scrap", at, "SCRAP"),
        ] {
            let (hand, by) = (who.handle(), who.actor());
            actions::move_stock(hand, by, reason, goods(from, to), "2026-12-02").await?;
        }
        for (from, to) in [("COUNT", at), (at, "COUNT")] {
            let request = actions::ask_to_adjust(who, goods(from, to)).await?;
            let mut steps = handle
                .conn()
                .query(
                    "SELECT VALUE record::id(id) FROM approval_step
                     WHERE request = type::record('approval_request', $request)",
                )
                .bind(("request", request))
                .await
                .map_err(AppError::from)?;
            let steps: Vec<String> = steps.take(0).map_err(AppError::from)?;
            let effects = xlarge_module_stock::approvals::definitions();
            xlarge_platform::approval::decide(&both, &effects, &steps[0], "approved").await?;
        }
    }
    let mut told = handle
        .conn()
        .query(
            "SELECT VALUE string::concat(payload.company ?? 'nobody', ' ', payload.kind)
             FROM _outbox WHERE name = 'books.entry_due'",
        )
        .await
        .map_err(AppError::from)?;
    let mut told: Vec<String> = told.take(0).map_err(AppError::from)?;
    told.sort();
    let mut due = Vec::new();
    for company in ["south", "the"] {
        for kind in [
            "delivery.cost",
            "return.cost",
            "stock.scrap",
            "stocktake.shortage",
            "stocktake.surplus",
        ] {
            due.push(format!("{company} {kind}"));
        }
    }
    assert_eq!(told, due);
    Ok(())
}

/// A second company, South, with a depot of its own.
async fn south_depot(db: &Db, handle: &Handle, owner: &str) -> Result<()> {
    let grant = identity::sign_in(handle, "owner@acme.test", "a long enough password").await?;
    let home = open_as(db, &grant.token).await?;
    let session = home.principal().session.clone().expect("a session");
    identity::add_company(
        handle,
        Some(&session),
        owner,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(handle, &session, owner, "south").await?;
    let south = open_as(db, &grant.token).await?;
    warehouses::add_warehouse(
        south.handle(),
        serde_json::from_value(json!({ "code": "SOUTH", "name": "South depot" }))
            .expect("a warehouse"),
    )
    .await?;
    Ok(())
}

/// Bought onto a shelf, or sold off it when `qty` is below nought.
async fn traded(handle: &Handle, owner: &str, shelf: &str, qty: &str) -> Result<()> {
    let (reason, from, to) = match qty.strip_prefix('-') {
        None => ("receipt", "SUPPLIER", shelf),
        Some(_) => ("issue", shelf, "CUSTOMER"),
    };
    actions::move_stock(
        handle,
        owner,
        reason,
        serde_json::from_value(json!({
            "sku": "ACID-1", "from": from, "to": to, "qty": qty.trim_start_matches('-'),
            "value": (reason == "receipt").then_some("10"),
        }))
        .expect("a move"),
        "2026-11-17",
    )
    .await?;
    Ok(())
}

/// Who was told of low stock and how much they had, a company and a figure.
async fn told_low(handle: &Handle) -> Result<Vec<Vec<String>>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE [company ?? 'everybody', params.have] FROM notification
             WHERE code = 'stock.alert.below_reorder_point'",
        )
        .await?;
    let mut told: Vec<Vec<String>> = found.take(0)?;
    told.sort();
    Ok(told)
}

async fn reorder_at(handle: &Handle, point: &str) -> Result<()> {
    let product = &levels::levels(handle, None, "2026-10-02").await?[0].id;
    levels::set_item(
        handle,
        serde_json::from_value(json!({ "id": product, "reorderPoint": point })).expect("a setting"),
        "2026-10-02",
    )
    .await?;
    Ok(())
}

/// Each company's shelves are counted for themselves against the reorder
/// point, and the managers of the one that is short are told what it has.
#[tokio::test]
async fn a_company_short_of_a_product_is_told_whatever_another_company_has() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    south_depot(&db, &handle, &owner).await?;
    traded(&handle, &owner, "STOCK", "50").await?;
    traded(&handle, &owner, "SOUTH-STOCK", "2").await?;
    reorder_at(&handle, "5").await?;
    // Twice, as the job does: once a fall.
    assert_eq!(levels::tell_low(&handle, "2026-11-17").await?, 1);
    assert_eq!(levels::tell_low(&handle, "2026-11-18").await?, 1);
    assert_eq!(told_low(&handle).await?, [["south", "2"]]);

    // Both short: each hears of its own shelves.
    reorder_at(&handle, "60").await?;
    levels::tell_low(&handle, "2026-11-19").await?;
    assert_eq!(told_low(&handle).await?, [["south", "2"], ["the", "50"]]);
    Ok(())
}

/// The day a product fell low is each company's own: one that is filled again
/// and falls again is told again, while another stays short all along.
#[tokio::test]
async fn a_company_filled_and_short_again_is_told_again() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    south_depot(&db, &handle, &owner).await?;
    traded(&handle, &owner, "STOCK", "10").await?;
    traded(&handle, &owner, "STOCK", "-10").await?;
    traded(&handle, &owner, "SOUTH-STOCK", "100").await?;
    reorder_at(&handle, "5").await?;
    levels::tell_low(&handle, "2026-11-17").await?;
    assert_eq!(told_low(&handle).await?, [["the", "0"]]);

    traded(&handle, &owner, "SOUTH-STOCK", "-97").await?;
    levels::tell_low(&handle, "2026-11-18").await?;
    assert_eq!(told_low(&handle).await?, [["south", "3"], ["the", "0"]]);
    traded(&handle, &owner, "SOUTH-STOCK", "97").await?;
    levels::tell_low(&handle, "2026-11-19").await?;
    traded(&handle, &owner, "SOUTH-STOCK", "-96").await?;
    for day in ["2026-11-20", "2026-11-21"] {
        levels::tell_low(&handle, day).await?;
        assert_eq!(
            told_low(&handle).await?,
            [["south", "3"], ["south", "4"], ["the", "0"]]
        );
    }

    // Somebody of the first company alone asks: South's day stays kept.
    let first = person_of(&db, &handle, &["the"]).await?;
    levels::tell_low(first.handle(), "2026-11-22").await?;
    levels::tell_low(&handle, "2026-11-23").await?;
    assert_eq!(told_low(&handle).await?.len(), 3);
    Ok(())
}

/// A shelf row that says none is not a shortage by itself: a company that
/// never bought or sold the product does not wait for it.
#[tokio::test]
async fn an_old_empty_shelf_is_not_a_shortage() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    south_depot(&db, &handle, &owner).await?;
    handle
        .conn()
        .query(
            "LET $product = (SELECT VALUE id FROM product WHERE sku = 'ACID-1')[0];
             LET $shelf = (SELECT VALUE id FROM stock_location WHERE code = 'SOUTH-STOCK')[0];
             CREATE type::record('stock_on_hand', [$product, NONE, NONE, $shelf]) SET
                 product = $product, location = $shelf, qty = 0dec;",
        )
        .await?
        .check()?;
    traded(&handle, &owner, "STOCK", "50").await?;
    reorder_at(&handle, "5").await?;
    assert_eq!(levels::tell_low(&handle, "2026-11-17").await?, 0);
    assert!(told_low(&handle).await?.is_empty());

    // Bought and sold out, it is short of it.
    traded(&handle, &owner, "SOUTH-STOCK", "8").await?;
    traded(&handle, &owner, "SOUTH-STOCK", "-8").await?;
    assert_eq!(levels::tell_low(&handle, "2026-11-18").await?, 1);
    assert_eq!(told_low(&handle).await?, [["south", "0"]]);
    Ok(())
}

/// A workspace of schema version 56 kept one day a product: it is read as the
/// first company's, which is not told of that fall again.
#[tokio::test]
async fn the_day_kept_before_the_upgrade_is_the_first_company_s() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    south_depot(&db, &handle, &owner).await?;
    traded(&handle, &owner, "STOCK", "3").await?;
    traded(&handle, &owner, "SOUTH-STOCK", "2").await?;
    reorder_at(&handle, "5").await?;
    handle
        .conn()
        .query(
            "REMOVE FIELD IF EXISTS low_since_in ON stock_item;
             UPDATE stock_item SET low_since = '2026-11-10';
             LET $product = (SELECT VALUE record::id(id) FROM product WHERE sku = 'ACID-1')[0];
             CREATE notification SET code = 'stock.alert.below_reorder_point', role = 'manager',
                 params = { have: '5' }, rule = 'stock.low@2026-11-10', about = $product;
             UPDATE _schema_version:stock SET version = 56, fingerprint = NONE;",
        )
        .await?
        .check()?;
    xlarge_module_stock::migrate(&handle).await?;
    levels::tell_low(&handle, "2026-11-17").await?;
    assert_eq!(
        told_low(&handle).await?,
        [["everybody", "5"], ["south", "2"]]
    );
    Ok(())
}

/// A batch past its day, or near it, is told to the company whose shelf it is
/// on; one on the shelves of two companies to each of them, once.
#[tokio::test]
async fn a_batch_s_expiry_is_told_to_the_company_whose_shelf_it_is_on() -> Result<()> {
    let (db, handle, owner) = workspace().await?;
    south_depot(&db, &handle, &owner).await?;
    actions::declare_rules(&handle).await?;
    let server = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    let near = server.today().date + chrono::Days::new(3);
    let past = server.today().date - chrono::Days::new(3);
    for (code, day, shelves) in [
        ("NEAR", near, &["SOUTH-STOCK"][..]),
        ("PAST", past, &["STOCK", "SOUTH-STOCK"][..]),
    ] {
        actions::find_or_create_lot(
            &handle,
            serde_json::from_value(json!({
                "sku": "ACID-1", "code": code, "expiresOn": day.to_string(),
            }))
            .expect("a batch"),
        )
        .await?;
        for shelf in shelves {
            actions::move_stock(
                &handle,
                &owner,
                "receipt",
                serde_json::from_value(json!({
                    "sku": "ACID-1", "lot": code, "from": "SUPPLIER", "to": shelf, "qty": "1",
                }))
                .expect("a move"),
                &past.to_string(),
            )
            .await?;
        }
    }
    for _ in 0..2 {
        assert_eq!(xlarge_platform::notify::evaluate(&server).await?.broken, 0);
        let mut found = handle
            .conn()
            .query("SELECT VALUE [params.code, company ?? 'everybody'] FROM notification")
            .await?;
        let mut told: Vec<Vec<String>> = found.take(0)?;
        told.sort();
        assert_eq!(
            told,
            [["NEAR", "south"], ["PAST", "south"], ["PAST", "the"]]
        );
    }
    Ok(())
}
