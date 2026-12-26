//! Batch and wave picking (gap list C, task 16). Two transfers become one
//! list for one person. A wave folds the same product. A scan picks it.

use rust_decimal::Decimal;
use xlarge_module_products::model::NewRecord;
use xlarge_module_stock::picking_batch::{self, Opening, Plan, Scan};
use xlarge_module_stock::routes;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    ctx: Ctx,
    handle: Handle,
    keeper: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn world() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-02T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_tax::migrate(&handle).await?;
    xlarge_module_tax::actions::seed(&handle).await?;
    xlarge_module_currency::migrate(&handle).await?;
    xlarge_module_currency::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    let keeper = identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for module in ["sales", "stock"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let grant = identity::sign_in(&handle, "keeper@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: Some("8690001".into()),
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "BASE".into(),
            name: "Sodium hydroxide".into(),
            barcode: Some("8690002".into()),
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    Ok(World {
        ctx,
        handle,
        keeper: keeper.id,
    })
}

async fn picking(handle: &Handle, origin: &str, sku: &str, qty: &str) -> Result<String> {
    Ok(
        routes::open_picking(handle, origin, "pick", "STOCK", "CUSTOMER", sku, d(qty))
            .await?
            .id,
    )
}

#[tokio::test]
async fn a_batch_is_one_list_for_one_person_and_a_scan_picks_it() -> Result<()> {
    let world = world().await?;
    let acid = picking(&world.handle, "SO-1", "ACID", "2").await?;
    let base = picking(&world.handle, "SO-2", "BASE", "1").await?;
    let batch = picking_batch::open(
        &world.ctx,
        Opening {
            kind: "batch".into(),
            pickings: vec![acid.clone(), base],
            responsible: world.keeper.clone(),
        },
    )
    .await?;
    assert!(batch.code.starts_with("TOP-"));
    assert_eq!(batch.kind, "batch");
    assert_eq!(batch.responsible, world.keeper);
    assert_eq!(batch.responsible_name, "Keeper");
    assert_eq!(batch.lines.len(), 2);
    assert_eq!(batch.lines[0].qty, d("2"));
    assert_eq!(batch.lines[1].sku, "BASE");

    let again = picking_batch::open(
        &world.ctx,
        Opening {
            kind: "batch".into(),
            pickings: vec![acid],
            responsible: world.keeper.clone(),
        },
    )
    .await;
    assert_eq!(
        again.expect_err("already grouped").code,
        "stock.pick_grouped"
    );

    let once = picking_batch::scan(
        &world.ctx,
        Scan {
            id: batch.id.clone(),
            barcode: "8690001".into(),
        },
    )
    .await?;
    assert_eq!(once.state, "open");
    assert_eq!(once.lines[0].picked, d("1"));
    let done = picking_batch::scan(
        &world.ctx,
        Scan {
            id: batch.id.clone(),
            barcode: "8690001".into(),
        },
    )
    .await?;
    assert_eq!(done.lines[0].picked, d("2"));
    let finished = picking_batch::scan(
        &world.ctx,
        Scan {
            id: batch.id,
            barcode: "8690002".into(),
        },
    )
    .await?;
    assert_eq!(finished.state, "done");
    assert_eq!(finished.lines[1].picked, d("1"));
    Ok(())
}

#[tokio::test]
async fn a_wave_folds_the_same_product_and_a_closed_transfer_stays_out() -> Result<()> {
    let world = world().await?;
    let first = picking(&world.handle, "SO-1", "ACID", "1").await?;
    let second = picking(&world.handle, "SO-2", "ACID", "3").await?;
    let wave = picking_batch::open(
        &world.ctx,
        Opening {
            kind: "wave".into(),
            pickings: vec![first, second],
            responsible: world.keeper.clone(),
        },
    )
    .await?;
    assert_eq!(wave.lines.len(), 1);
    assert_eq!(wave.lines[0].qty, d("4"));
    assert_eq!(wave.lines[0].source, "STOCK");

    let closed = picking(&world.handle, "SO-3", "BASE", "1").await?;
    routes::validate(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        &closed,
        Decimal::ZERO,
        Some("cancel"),
    )
    .await?;
    let refused = picking_batch::open(
        &world.ctx,
        Opening {
            kind: "batch".into(),
            pickings: vec![closed],
            responsible: world.keeper,
        },
    )
    .await;
    assert_eq!(refused.expect_err("closed").code, "stock.pick_closed");
    let unknown = picking_batch::scan(
        &world.ctx,
        Scan {
            id: wave.id,
            barcode: "no-such".into(),
        },
    )
    .await;
    assert_eq!(
        unknown.expect_err("no product").code,
        "stock.unknown_barcode"
    );
    Ok(())
}

fn plan_of(id: &str, load_kg: &str, capacity_kg: &str) -> Plan {
    Plan {
        id: id.into(),
        vehicle: "van-1".into(),
        driver: "ada".into(),
        dock: "STOCK".into(),
        capacity_kg: d(capacity_kg),
        capacity_m3: d("8"),
        load_kg: d(load_kg),
        load_m3: d("4"),
    }
}

#[tokio::test]
async fn a_pick_list_names_its_vehicle_driver_and_dock_and_how_full_it_is() -> Result<()> {
    let world = world().await?;
    let acid = picking(&world.handle, "SO-9", "ACID", "1").await?;
    let batch = picking_batch::open(
        &world.ctx,
        Opening {
            kind: "batch".into(),
            pickings: vec![acid],
            responsible: world.keeper.clone(),
        },
    )
    .await?;
    assert!(batch.fill_weight.is_none());
    assert!(!batch.over);

    let empty = picking_batch::plan(
        &world.ctx,
        Plan {
            vehicle: "  ".into(),
            ..plan_of(&batch.id, "800", "1000")
        },
    )
    .await;
    assert_eq!(empty.expect_err("no vehicle").code, "stock.dispatch_needed");

    let nowhere = picking_batch::plan(
        &world.ctx,
        Plan {
            dock: "NOWHERE".into(),
            ..plan_of(&batch.id, "800", "1000")
        },
    )
    .await;
    assert_eq!(nowhere.expect_err("no dock").code, "stock.no_such_location");

    let none = picking_batch::plan(&world.ctx, plan_of(&batch.id, "800", "0")).await;
    assert_eq!(none.expect_err("no capacity").code, "stock.no_capacity");

    let planned = picking_batch::plan(&world.ctx, plan_of(&batch.id, "800", "1000")).await?;
    assert_eq!(planned.vehicle.as_deref(), Some("van-1"));
    assert_eq!(planned.driver.as_deref(), Some("ada"));
    assert_eq!(planned.dock.as_deref(), Some("STOCK"));
    assert_eq!(planned.fill_weight, Some(d("80.00")));
    assert_eq!(planned.fill_volume, Some(d("50.00")));
    assert!(!planned.over);

    let full = picking_batch::plan(&world.ctx, plan_of(&batch.id, "1200", "1000")).await?;
    assert_eq!(full.fill_weight, Some(d("120.00")));
    assert!(full.over);

    let done = picking_batch::scan(
        &world.ctx,
        Scan {
            id: batch.id.clone(),
            barcode: "8690001".into(),
        },
    )
    .await?;
    assert_eq!(done.state, "done");
    assert_eq!(done.fill_weight, Some(d("120.00")));
    let late = picking_batch::plan(&world.ctx, plan_of(&batch.id, "1", "1")).await;
    assert_eq!(late.expect_err("finished").code, "stock.pick_batch_closed");
    Ok(())
}

/// Two lists of the same transfer at once, both past their checks when the
/// first takes its number: the second is refused and spends none.
#[tokio::test]
async fn of_two_lists_of_one_transfer_at_once_one_is_written() -> Result<()> {
    let world = world().await?;
    let acid = picking(&world.handle, "SO-1", "ACID", "1").await?;
    let list = |picking: &str| Opening {
        kind: "batch".into(),
        pickings: vec![picking.to_string()],
        responsible: world.keeper.clone(),
    };
    let turn = xlarge_platform::series::hold(&world.handle).await;
    let (first, second, ()) = tokio::join!(
        picking_batch::open(&world.ctx, list(&acid)),
        picking_batch::open(&world.ctx, list(&acid)),
        async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            drop(turn);
        }
    );
    let (written, refused) = match (first, second) {
        (Ok(written), Err(refused)) | (Err(refused), Ok(written)) => (written, refused),
        other => panic!("one of the two: {other:?}"),
    };
    assert_eq!(refused.code, "stock.pick_grouped");
    let base = picking(&world.handle, "SO-2", "BASE", "1").await?;
    let next = picking_batch::open(&world.ctx, list(&base)).await?;
    assert!(written.code.ends_with("0001"), "{}", written.code);
    assert!(next.code.ends_with("0002"), "{}", next.code);
    Ok(())
}
