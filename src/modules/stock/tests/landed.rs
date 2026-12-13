//! Landed costs (spec 178, gap list C, task 15): freight, customs and
//! insurance spread over the receipt lines a document names, whole kurus with
//! the remainder on the last line, added to the stock value once and posted to
//! the books once.

use rust_decimal::Decimal;
use xlarge_module_stock::landed::{self, At, NewLanded};
use xlarge_module_stock::levels::{self, SettingItem};
use xlarge_module_stock::model::Moving;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct World {
    ctx: Ctx,
    handle: Handle,
    keeper: String,
}

async fn ready() -> Result<World> {
    ready_in(None).await
}

/// The same workspace, its books in `currency`.
async fn ready_in(currency: Option<&str>) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-02T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: currency.map(str::to_string),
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
    for (sku, name) in [("ACID", "Sulphuric acid"), ("BASE", "Soda ash")] {
        xlarge_module_products::actions::create(
            &handle,
            xlarge_module_products::model::NewRecord {
                sku: sku.into(),
                name: name.into(),
                barcode: None,
                customs_code: None,
                unit: "KG".into(),
                kind: Some("stocked".into()),
            },
        )
        .await?;
    }
    Ok(World {
        ctx,
        handle,
        keeper: keeper.id,
    })
}

async fn receipt(world: &World, sku: &str, qty: &str, value: &str) -> Result<String> {
    let moved = xlarge_module_stock::actions::move_stock(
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
            value: Some(d(value)),
            reference: None,
        },
        "2026-08-01",
    )
    .await?;
    Ok(moved
        .iter()
        .find(|line| line.location == "STOCK")
        .expect("the shelf line")
        .id
        .clone())
}

async fn weight(world: &World, sku: &str, kg: &str) -> Result<()> {
    let product = xlarge_module_products::published::by_sku(&world.handle, sku)
        .await?
        .expect("a product");
    levels::set_item(
        &world.handle,
        SettingItem {
            id: product.id,
            version: None,
            reorder_point: None,
            cas: None,
            hazards: None,
            storage: None,
            shelf_life_days: None,
            use_days: None,
            removal_days: None,
            alert_days: None,
            weight_kg: Some(Some(d(kg))),
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_landed_cost_is_spread_by_quantity_and_added_once() -> Result<()> {
    let world = ready().await?;
    let acid = receipt(&world, "ACID", "10", "1000").await?;
    let base = receipt(&world, "BASE", "5", "500").await?;
    let made = landed::add(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        NewLanded {
            code: "NAV-1".into(),
            kind: "freight".into(),
            method: "qty".into(),
            amount: 3_000,
            moves: vec![acid.clone(), base.clone()],
            note: None,
        },
    )
    .await?;
    assert_eq!(made.state, "draft");
    assert_eq!(made.lines.len(), 2);

    let posted = landed::post(
        &world.ctx,
        At {
            id: made.id.clone(),
            version: made.version,
        },
    )
    .await?;
    assert_eq!(posted.state, "posted");
    assert_eq!(posted.lines[0].amount, 2_000);
    assert_eq!(posted.lines[1].amount, 1_000);
    assert_eq!(
        posted.lines.iter().map(|line| line.amount).sum::<i64>(),
        posted.amount
    );

    let acid_id = acid_product(&world, "ACID").await;
    let acid_cost = xlarge_module_stock::unit_cost::moving_kurus(&world.handle, &acid_id, 2)
        .await?
        .expect("a cost");
    assert_eq!(acid_cost, 10_200, "1000 + 20 over ten units is 102.00");

    let worth = xlarge_module_stock::worth::on_day(
        &world.handle,
        chrono::NaiveDate::from_ymd_opt(2026, 10, 2).expect("a day"),
        world.ctx.timezone(),
    )
    .await?;
    let acid_row = worth.iter().find(|row| row.sku == "ACID").expect("ACID");
    assert_eq!(acid_row.value, d("1020"));
    let base_row = worth.iter().find(|row| row.sku == "BASE").expect("BASE");
    assert_eq!(base_row.value, d("510"));

    let again = landed::post(
        &world.ctx,
        At {
            id: made.id.clone(),
            version: posted.version,
        },
    )
    .await
    .expect_err("posted once");
    assert_eq!(again.code, "stock.landed_cost_already_posted");

    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let payloads: Vec<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(payloads.len(), 1, "one entry for the document");
    assert_eq!(payloads[0]["kind"], "receipt.stock");
    assert_eq!(payloads[0]["amount"], "30");
    Ok(())
}

/// The amount is whole minor units of the workspace's own currency: a yen has
/// no smaller unit and a dinar has a thousand. The stock, the books and the
/// value screen all read it at those places.
#[tokio::test]
async fn a_landed_cost_is_posted_at_the_places_of_the_workspace_s_currency() -> Result<()> {
    for (currency, acid_value, base_value, books) in [
        ("JPY", "3000", "1500", "3000"),
        ("KWD", "1002", "501", "3"),
        ("TRY", "1020", "510", "30"),
    ] {
        let world = ready_in(Some(currency)).await?;
        let acid = receipt(&world, "ACID", "10", "1000").await?;
        let base = receipt(&world, "BASE", "5", "500").await?;
        let made = landed::add(
            &world.handle,
            &world.keeper,
            "2026-10-02",
            NewLanded {
                code: "NAV-1".into(),
                kind: "freight".into(),
                method: "qty".into(),
                amount: 3_000,
                moves: vec![acid, base],
                note: None,
            },
        )
        .await?;
        let posted = landed::post(
            &world.ctx,
            At {
                id: made.id,
                version: made.version,
            },
        )
        .await?;
        assert_eq!(posted.lines[0].amount, 2_000, "{currency}");
        assert_eq!(posted.lines[1].amount, 1_000, "{currency}");

        let mut response = world
            .handle
            .conn()
            .query(
                "SELECT VALUE value FROM stock_cost ORDER BY value DESC;
                 SELECT VALUE payload FROM _outbox;",
            )
            .await
            .map_err(xlarge_platform::error::AppError::from)?;
        let values: Vec<Decimal> = response
            .take(0)
            .map_err(xlarge_platform::error::AppError::from)?;
        assert_eq!(values, [d(acid_value), d(base_value)], "{currency}");
        let payloads: Vec<serde_json::Value> = response
            .take(1)
            .map_err(xlarge_platform::error::AppError::from)?;
        let amount = payloads[0]["amount"].as_str().expect("an amount");
        assert_eq!(d(amount), d(books), "{currency}");

        let worth = xlarge_module_stock::worth::on_day(
            &world.handle,
            chrono::NaiveDate::from_ymd_opt(2026, 10, 2).expect("a day"),
            world.ctx.timezone(),
        )
        .await?;
        let of = |sku: &str| {
            worth
                .iter()
                .find(|row| row.sku == sku)
                .expect("a row")
                .value
        };
        assert_eq!(of("ACID"), d(acid_value), "{currency}");
        assert_eq!(of("BASE"), d(base_value), "{currency}");
    }
    Ok(())
}

#[tokio::test]
async fn the_last_line_takes_the_remainder_and_weight_is_a_way_to_spread() -> Result<()> {
    let world = ready().await?;
    weight(&world, "ACID", "1").await?;
    weight(&world, "BASE", "2").await?;
    let acid = receipt(&world, "ACID", "1", "100").await?;
    let base = receipt(&world, "BASE", "1", "100").await?;
    let made = landed::add(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        NewLanded {
            code: "GUM-1".into(),
            kind: "customs".into(),
            method: "weight".into(),
            amount: 100,
            moves: vec![acid, base],
            note: Some("customs".into()),
        },
    )
    .await?;
    let posted = landed::post(
        &world.ctx,
        At {
            id: made.id.clone(),
            version: made.version,
        },
    )
    .await?;
    // One kilogram and two: a third and two thirds of 100 kurus.
    assert_eq!(posted.lines[0].amount, 33);
    assert_eq!(posted.lines[1].amount, 67);

    let empty = landed::add(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        NewLanded {
            code: "SIG-1".into(),
            kind: "insurance".into(),
            method: "equal".into(),
            amount: 1,
            moves: vec![
                receipt(&world, "ACID", "1", "100").await?,
                receipt(&world, "BASE", "1", "100").await?,
            ],
            note: None,
        },
    )
    .await?;
    let thin = landed::post(
        &world.ctx,
        At {
            id: empty.id.clone(),
            version: empty.version,
        },
    )
    .await?;
    assert_eq!(thin.lines[0].amount, 0);
    assert_eq!(thin.lines[1].amount, 1);
    Ok(())
}

async fn acid_product(world: &World, sku: &str) -> String {
    xlarge_module_products::published::by_sku(&world.handle, sku)
        .await
        .expect("read")
        .expect("a product")
        .id
}
