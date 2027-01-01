//! A kit is its components (gap list C, task 21). A sale reserves and ships
//! the components, the delivery note lists them, and the order line counts
//! kits. The shelves cover only as many kits as the shortest component does.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_products::model::NewRecord;
use xlarge_module_sales::model::{At, NewLine};
use xlarge_module_sales::orders::{self, NewOrder, Order};
use xlarge_module_stock::delivery;
use xlarge_module_stock::kits::{self, KitPart};
use xlarge_module_stock::model::Moving;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    _db: Db,
    ctx: Ctx,
    handle: Handle,
    customer: String,
    keeper: String,
    bolt: String,
    nut: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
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
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    let mut ids = Vec::new();
    for (sku, name) in [("KIT", "Kit"), ("BOLT", "Bolt"), ("NUT", "Nut")] {
        let created = xlarge_module_products::actions::create(
            &handle,
            NewRecord {
                sku: sku.into(),
                name: name.into(),
                barcode: None,
                customs_code: None,
                unit: "PCS".into(),
                kind: Some("stocked".into()),
            },
        )
        .await?;
        ids.push(created.id);
    }
    let (kit, bolt, nut) = (ids[0].clone(), ids[1].clone(), ids[2].clone());
    kits::set_kit(
        &handle,
        &kit,
        &[
            KitPart {
                component: bolt.clone(),
                sku: "BOLT".into(),
                name: "Bolt".into(),
                qty: d("2"),
            },
            KitPart {
                component: nut.clone(),
                sku: "NUT".into(),
                name: "Nut".into(),
                qty: d("1"),
            },
        ],
    )
    .await?;
    Ok(World {
        _db: db,
        ctx,
        handle,
        customer,
        keeper: keeper.id,
        bolt,
        nut,
    })
}

async fn onto_shelf(world: &World, sku: &str, qty: &str) -> Result<()> {
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "receipt",
        Moving {
            sku: sku.into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d(qty),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-08-01",
    )
    .await
    .map(|_| ())
}

async fn sell(world: &World, qty: &str) -> Result<Order> {
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("KIT".into()),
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
    let order = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Held {
    id: String,
    qty: Decimal,
}

async fn held(world: &World, order: &str) -> Result<Vec<Held>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, qty FROM stock_reservation
             WHERE sales_order = type::record('sales_order', $order)",
        )
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

#[tokio::test]
async fn a_kit_reserves_ships_and_counts_components_as_kits() -> Result<()> {
    let world = ready().await?;
    onto_shelf(&world, "BOLT", "10").await?;
    onto_shelf(&world, "NUT", "10").await?;
    let order = sell(&world, "3").await?;
    let view =
        delivery::reserve_order(&world.handle, &order.row.id, &world.ctx.today().to_string())
            .await?;
    let line = &view.lines[0];
    assert_eq!(line.sku.as_deref(), Some("KIT"));
    assert_eq!(line.reserved, d("3"));
    assert_eq!(line.to_ship, d("3"));

    let rows = held(&world, &order.row.id).await?;
    let bolt = rows
        .iter()
        .find(|row| row.id == format!("{}-kit-{}", line.line, world.bolt))
        .expect("bolts held");
    let nut = rows
        .iter()
        .find(|row| row.id == format!("{}-kit-{}", line.line, world.nut))
        .expect("nuts held");
    assert_eq!(bolt.qty, d("6"));
    assert_eq!(nut.qty, d("3"));
    assert!(rows.iter().all(|row| row.id != line.line));

    let bolts: Decimal = view
        .picks
        .iter()
        .filter(|pick| pick.sku == "BOLT")
        .map(|pick| pick.qty)
        .sum();
    let nuts: Decimal = view
        .picks
        .iter()
        .filter(|pick| pick.sku == "NUT")
        .map(|pick| pick.qty)
        .sum();
    assert_eq!(bolts, d("6"));
    assert_eq!(nuts, d("3"));
    assert!(view.picks.iter().all(|pick| pick.sku != "KIT"));

    let note = delivery::ship_order(&world.ctx, &order.row.id).await?;
    assert_eq!(note.lines.len(), 2);
    assert_eq!(note.lines[0].sku, "BOLT");
    assert_eq!(note.lines[0].qty, d("6"));
    assert_eq!(note.lines[1].sku, "NUT");
    assert_eq!(note.lines[1].qty, d("3"));

    let after = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    assert_eq!(after.lines[0].shipped, d("3"));
    assert_eq!(after.lines[0].to_ship, Decimal::ZERO);
    assert_eq!(
        xlarge_module_stock::actions::cost(&world.handle, "KIT")
            .await?
            .on_hand_qty,
        Decimal::ZERO
    );
    assert_eq!(
        xlarge_module_stock::actions::cost(&world.handle, "BOLT")
            .await?
            .on_hand_qty,
        d("4")
    );
    assert_eq!(
        xlarge_module_stock::actions::cost(&world.handle, "NUT")
            .await?
            .on_hand_qty,
        d("7")
    );
    Ok(())
}

#[tokio::test]
async fn a_kit_is_available_only_for_as_many_as_its_components_cover() -> Result<()> {
    let world = ready().await?;
    onto_shelf(&world, "BOLT", "3").await?;
    onto_shelf(&world, "NUT", "10").await?;
    let order = sell(&world, "3").await?;
    let view =
        delivery::reserve_order(&world.handle, &order.row.id, &world.ctx.today().to_string())
            .await?;
    assert_eq!(view.lines[0].reserved, d("1"));
    let bolts: Decimal = view
        .picks
        .iter()
        .filter(|pick| pick.sku == "BOLT")
        .map(|pick| pick.qty)
        .sum();
    assert_eq!(bolts, d("2"));
    Ok(())
}

#[tokio::test]
async fn a_kit_holds_all_its_components_together() -> Result<()> {
    let world = ready().await?;
    onto_shelf(&world, "BOLT", "10").await?;
    onto_shelf(&world, "NUT", "10").await?;
    let order = sell(&world, "2").await?;
    let day = world.ctx.today().to_string();
    let reserve = || delivery::reserve_order(&world.handle, &order.row.id, &day);
    let stopped =
        xlarge_platform::db::stopped_after(|body| body.contains("stock_reservation"), reserve())
            .await;
    assert!(stopped.is_none());
    let view = reserve().await?;
    let rows = held(&world, &order.row.id).await?;
    assert_eq!(rows.len(), 2);
    for (component, wanted) in [(&world.bolt, "4"), (&world.nut, "2")] {
        let id = format!("{}-kit-{component}", view.lines[0].line);
        assert_eq!(
            rows.iter().find(|row| row.id == id).expect("held").qty,
            d(wanted)
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_delivery_between_the_read_and_the_hold_is_not_reserved_again() -> Result<()> {
    delivery_during_reservation("2", false, "0").await?;
    delivery_during_reservation("10", true, "3").await
}

async fn delivery_during_reservation(ordered: &str, partial: bool, expected: &str) -> Result<()> {
    let world = ready().await?;
    onto_shelf(&world, "BOLT", "10").await?;
    onto_shelf(&world, "NUT", "20").await?;
    let order = sell(&world, "2").await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("KIT".into()),
            variant: None,
            description: None,
            qty: d(ordered),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    if partial {
        // Two kits were held before the read. The delivery releases both holds.
        let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
        for (product, qty) in [(&world.bolt, "4"), (&world.nut, "2")] {
            let key = format!("{}-kit-{product}", view.lines[1].line);
            delivery::hold(&world.handle, &order.row.id, &key, product, None, d(qty)).await?;
        }
    }
    // Holding the first line commits a delivery of the second after both were read.
    world.handle.conn().query(
       "DEFINE EVENT send_second ON stock_reservation WHEN $event = 'CREATE' AND !record::exists(stock_delivery:second) THEN {
        LET $last = (SELECT VALUE record::id(id) FROM sales_order_line WHERE position=2)[0];
        LET $keys = SELECT VALUE id FROM stock_reservation WHERE string::starts_with(record::id(id), $last);
        FOR $key IN $keys { UPDATE $key SET qty=0dec; };
        CREATE stock_delivery:second SET code='SHIP',sales_order=$after.sales_order,
            partner_name='Customer',shipped_on='2026-10-02',by=app_user:keeper;
        CREATE stock_delivery_line SET delivery=stock_delivery:second,order_line=$last,position=1,
            product=$after.product,location=stock_location:shelf,qty=4dec,counts=2dec,description='Kits';
       }").await?.check()?;
    let view = delivery::reserve_order(&world.handle, &order.row.id, "2026-10-02").await?;
    assert_eq!(view.lines[1].shipped, d("2"));
    assert_eq!(view.lines[1].reserved, d(expected));
    Ok(())
}

#[tokio::test]
async fn a_kit_ships_every_component_when_the_shelf_holds_fewer_of_one() -> Result<()> {
    let world = ready().await?;
    onto_shelf(&world, "BOLT", "10").await?;
    onto_shelf(&world, "NUT", "3").await?;
    let order = sell(&world, "3").await?;
    delivery::reserve_order(&world.handle, &order.row.id, &world.ctx.today().to_string()).await?;
    let note = delivery::ship_order(&world.ctx, &order.row.id).await?;
    let shipped: Vec<_> = note
        .lines
        .iter()
        .map(|line| (line.sku.as_str(), line.qty))
        .collect();
    assert_eq!(shipped, [("BOLT", d("6")), ("NUT", d("3"))]);
    Ok(())
}

#[tokio::test]
async fn goods_day_kit_hold() -> Result<()> {
    let world = ready().await?;
    onto_shelf(&world, "BOLT", "6").await?;
    onto_shelf(&world, "NUT", "10").await?;
    let a = sell(&world, "2").await?;
    let b = sell(&world, "3").await?;
    delivery::reserve_order(&world.handle, &a.row.id, "2026-10-02").await?;
    let view = delivery::reserve_order(&world.handle, &b.row.id, "2026-10-02").await?;
    assert_eq!(view.lines[0].reserved, d("1"));
    assert_eq!(
        view.picks
            .iter()
            .filter(|p| p.sku == "BOLT")
            .map(|p| p.qty)
            .sum::<Decimal>(),
        d("2")
    );
    delivery::ship_order(&world.ctx, &b.row.id).await?;
    delivery::ship_order(&world.ctx, &a.row.id).await?;
    Ok(())
}
