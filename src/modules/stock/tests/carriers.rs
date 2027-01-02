//! A carrier, the shipping line it puts on a draft order at the list price,
//! and the tracking number, weight and parcels on the delivery note
//! (gap list C, task 19). The price is the product's existing list price.
//! The tracking number comes from the domestic client, which does not connect.

use rust_decimal::Decimal;
use xlarge_module_sales::model::{At, LineChange, NewLine, SettingPrice};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_module_stock::carriers::{self, Band, Charge, Save};
use xlarge_module_stock::delivery;
use xlarge_module_stock::levels::{self, SettingItem};
use xlarge_module_stock::model::{Moving, NewLot};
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
    customer: String,
}

async fn ready() -> Result<World> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-02T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: Some(currency.into()),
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
    for (sku, name, kind) in [
        ("ACID", "Sulphuric acid", "stocked"),
        ("POST", "Postage", "service"),
        ("FREE", "Unpriced postage", "service"),
    ] {
        xlarge_module_products::actions::create(
            &handle,
            xlarge_module_products::model::NewRecord {
                sku: sku.into(),
                name: name.into(),
                barcode: None,
                customs_code: None,
                unit: "KG".into(),
                kind: Some(kind.into()),
            },
        )
        .await?;
    }
    let postage = xlarge_module_products::published::by_sku(&handle, "POST")
        .await?
        .expect("postage");
    xlarge_module_sales::actions::set_price(
        &ctx,
        SettingPrice {
            id: format!("product:{}", postage.id),
            version: None,
            price: Some(Some(d("2500"))),
            vat: Some(Some("KDV20".into())),
        },
    )
    .await?;
    xlarge_module_stock::actions::find_or_create_lot(
        &handle,
        NewLot {
            sku: "ACID".into(),
            code: "A".into(),
            produced_on: None,
            expires_on: Some("2026-12-31".into()),
        },
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &handle,
        &keeper.id,
        "receipt",
        Moving {
            sku: "ACID".into(),
            lot: Some("A".into()),
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("5"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-08-01",
    )
    .await?;
    Ok(World {
        ctx,
        handle,
        customer,
    })
}

async fn draft(world: &World) -> Result<String> {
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
            product: Some("ACID".into()),
            variant: None,
            description: None,
            qty: d("2"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    Ok(order.row.id)
}

async fn shipping_choices(world: &World, order: &str, expected: bool) -> Result<()> {
    use serde_json::json;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/order_delivery.toml"))
        .expect("delivery");
    let props = |id: &str| {
        json!(
            screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("control")
                .properties
        )
    };
    let read = delivery::definitions()
        .into_iter()
        .find(|a| a.name == screen.surface)
        .expect("read");
    let data = json!({"delivery":(read.handler)(world.ctx.clone(),json!({"order":order})).await?});
    assert_eq!(
        data.pointer(props("charge")["when"].as_str().expect("when")),
        Some(&json!(expected))
    );
    let picker = props("carrier");
    assert_eq!(picker["input"], "choice");
    let choices = data
        .pointer(picker["options_at"].as_str().expect("options"))
        .and_then(|v| v.as_array())
        .expect("carriers");
    assert_eq!(choices.len(), usize::from(expected));
    if expected {
        assert_eq!(choices[0][picker["value"].as_str().expect("code")], "YK");
        assert_eq!(
            choices[0][picker["show"].as_str().expect("label")],
            "Domestic carrier"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_carrier_adds_its_list_price_and_the_note_carries_the_tracking_number() -> Result<()> {
    let world = ready().await?;
    let carrier = carriers::save(
        &world.handle,
        Save {
            code: "YK".into(),
            name: "Domestic carrier".into(),
            product: "POST".into(),
        },
    )
    .await?;
    assert!(carrier.domestic);
    assert_eq!(carrier.product, "POST");
    let foreign = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: Some("USD".into()),
            note: None,
        },
    )
    .await?;
    shipping_choices(&world, &foreign.row.id, false).await?;

    let order = draft(&world).await?;
    shipping_choices(&world, &order, true).await?;
    let charged = carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await?;
    assert_eq!(charged.unit_price, d("2500"));
    assert_eq!(charged.carrier, "YK");
    shipping_choices(&world, &order, false).await?;
    let written = orders::get(&world.ctx, &order).await?;
    let line = written
        .lines
        .iter()
        .find(|line| line.row.product.as_deref() == Some("POST"))
        .expect("the shipping line");
    assert_eq!(line.row.unit_price, d("2500"));
    assert_eq!(line.row.qty, Decimal::ONE);

    let again = carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await
    .expect_err("one shipping line");
    assert_eq!(again.code, "stock.shipping_already");

    let stocked = carriers::save(
        &world.handle,
        Save {
            code: "BOX".into(),
            name: "A drum".into(),
            product: "ACID".into(),
        },
    )
    .await?;
    let other = draft(&world).await?;
    let refused = carriers::charge(
        &world.ctx,
        Charge {
            order: other.clone(),
            carrier: stocked.code,
        },
    )
    .await
    .expect_err("a service");
    assert_eq!(refused.code, "stock.shipping_is_a_service");

    carriers::save(
        &world.handle,
        Save {
            code: "FREE".into(),
            name: "No price".into(),
            product: "FREE".into(),
        },
    )
    .await?;
    shipping_choices(&world, &other, true).await?;
    let unpriced = carriers::charge(
        &world.ctx,
        Charge {
            order: other,
            carrier: "FREE".into(),
        },
    )
    .await
    .expect_err("no list price");
    assert_eq!(unpriced.code, "stock.no_shipping_price");

    let now = orders::get(&world.ctx, &order).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: now.row.id.clone(),
            version: now.row.version,
        },
    )
    .await?;
    let late = carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await
    .expect_err("the order is confirmed");
    assert_eq!(late.code, "stock.shipping_on_draft");
    delivery::reserve_order(&world.handle, &order, &world.ctx.today().to_string()).await?;
    let early = delivery::ship_order(&world.ctx, &order)
        .await
        .expect_err("weight and parcels");
    assert_eq!(early.code, "stock.consignment_needed");

    let note = delivery::ship_weighed(&world.ctx, &order, Some(d("4.5")), Some(2)).await?;
    assert_eq!(note.carrier.as_deref(), Some("YK"));
    assert_eq!(
        note.tracking.as_deref(),
        Some(format!("YK-{}", note.id).as_str())
    );
    assert_eq!(note.weight_kg, Some(d("4.5")));
    assert_eq!(note.parcels, Some(2));
    assert!(
        note.lines.iter().all(|line| line.sku == "ACID"),
        "the shipping line is not goods"
    );
    let sheet = delivery::sheet(&world.handle, &note.id).await?;
    let heading = sheet["printed"]["heading"].to_string();
    assert!(heading.contains("YK-"), "{heading}");
    assert!(heading.contains("4.5"), "{heading}");
    Ok(())
}

fn band(kind: &str, from_value: i64, fee_kurus: i64) -> Band {
    Band {
        kind: kind.into(),
        from_value,
        fee_kurus,
    }
}

fn shipping_price(order: &xlarge_module_sales::orders::Order) -> Decimal {
    let lines: Vec<_> = order
        .lines
        .iter()
        .filter(|line| line.row.product.as_deref() == Some("POST"))
        .collect();
    assert_eq!(lines.len(), 1, "one delivery line");
    lines[0].row.unit_price
}

async fn set_qty(world: &World, order: &str, sku: &str, qty: Decimal) -> Result<orders::Order> {
    let now = orders::get(&world.ctx, order).await?;
    let line = now
        .lines
        .iter()
        .find(|line| line.row.product.as_deref() == Some(sku))
        .expect(sku);
    orders::update_line(
        &world.ctx,
        LineChange {
            id: line.row.id.clone(),
            version: line.row.version,
            description: None,
            qty: Some(qty),
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
            dropship: None,
        },
    )
    .await
}

/// The carrier's rule is the delivery line, once, and it moves when the
/// goods change before the order is confirmed (spec 178, A35).
#[tokio::test]
async fn a_carriers_rule_is_one_delivery_line_and_it_moves_while_the_order_is_a_draft() -> Result<()>
{
    xlarge_module_sales::delivery_fee::wire(&xlarge_module_stock::carriers::RULE);
    let world = ready().await?;
    let acid = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("the goods");
    levels::set_item(
        &world.handle,
        SettingItem {
            id: acid.id,
            version: None,
            reorder_point: None,
            cas: None,
            hazards: None,
            storage: None,
            shelf_life_days: None,
            use_days: None,
            removal_days: None,
            alert_days: None,
            weight_kg: Some(Some(d("2"))),
        },
        "2026-10-02",
    )
    .await?;

    carriers::save(
        &world.handle,
        Save {
            code: "YK".into(),
            name: "Domestic carrier".into(),
            product: "POST".into(),
        },
    )
    .await?;
    let bad = carriers::set_rule(&world.handle, "YK", vec![band("weight", 10, 100)])
        .await
        .expect_err("a weight band that does not start at nothing");
    assert_eq!(bad.code, "stock.delivery_rule");
    let mixed = carriers::set_rule(
        &world.handle,
        "YK",
        vec![band("fixed", 0, 100), band("amount", 0, 50)],
    )
    .await
    .expect_err("two kinds");
    assert_eq!(mixed.code, "stock.delivery_rule");
    let missing = carriers::set_rule(&world.handle, "NO", vec![band("fixed", 0, 100)])
        .await
        .expect_err("no carrier");
    assert_eq!(missing.code, "stock.no_such_carrier");

    let fixed = carriers::set_rule(&world.handle, "YK", vec![band("fixed", 0, 1500)]).await?;
    assert_eq!(fixed[0].fee_kurus, 1500);
    let order = draft(&world).await?;
    let charged = carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await?;
    assert_eq!(charged.unit_price, d("15.00"));
    let written = orders::get(&world.ctx, &order).await?;
    assert_eq!(shipping_price(&written), d("15.00"));
    let again = carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await
    .expect_err("one shipping line");
    assert_eq!(again.code, "stock.shipping_already");
    let moved = set_qty(&world, &order, "ACID", d("9")).await?;
    assert_eq!(shipping_price(&moved), d("15.00"));

    let postage = written
        .lines
        .iter()
        .find(|line| line.row.product.as_deref() == Some("POST"))
        .expect("the delivery line");
    let cleared = orders::remove_line(&world.ctx, &postage.row.id).await?;
    assert!(
        cleared
            .lines
            .iter()
            .all(|line| line.row.product.as_deref() != Some("POST"))
    );
    let charged = carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await?;
    assert_eq!(charged.unit_price, d("15.00"));
    assert_eq!(
        shipping_price(&orders::get(&world.ctx, &order).await?),
        d("15.00")
    );

    carriers::save(
        &world.handle,
        Save {
            code: "KG".into(),
            name: "By weight".into(),
            product: "POST".into(),
        },
    )
    .await?;
    carriers::set_rule(
        &world.handle,
        "KG",
        vec![band("weight", 0, 1000), band("weight", 5000, 3500)],
    )
    .await?;
    let heavy = draft(&world).await?;
    carriers::charge(
        &world.ctx,
        Charge {
            order: heavy.clone(),
            carrier: "KG".into(),
        },
    )
    .await?;
    // 2 kg each, quantity 2: 4000 g, the band that starts at nothing.
    assert_eq!(
        shipping_price(&orders::get(&world.ctx, &heavy).await?),
        d("10.00")
    );
    let heavier = set_qty(&world, &heavy, "ACID", d("3")).await?;
    // Quantity 3: 6000 g, the band from 5000 g.
    assert_eq!(shipping_price(&heavier), d("35.00"));

    carriers::save(
        &world.handle,
        Save {
            code: "TL".into(),
            name: "By amount".into(),
            product: "POST".into(),
        },
    )
    .await?;
    carriers::set_rule(
        &world.handle,
        "TL",
        vec![band("amount", 0, 2000), band("amount", 5000, 500)],
    )
    .await?;
    let priced = draft(&world).await?;
    carriers::charge(
        &world.ctx,
        Charge {
            order: priced.clone(),
            carrier: "TL".into(),
        },
    )
    .await?;
    // Quantity 2 at 10.00 is 2000 kurus, under the 5000 band.
    assert_eq!(
        shipping_price(&orders::get(&world.ctx, &priced).await?),
        d("20.00")
    );
    let now = orders::get(&world.ctx, &priced).await?;
    let goods = now
        .lines
        .iter()
        .find(|line| line.row.product.as_deref() == Some("ACID"))
        .expect("the goods");
    let raised = orders::update_line(
        &world.ctx,
        LineChange {
            id: goods.row.id.clone(),
            version: goods.row.version,
            description: None,
            qty: None,
            unit: None,
            unit_price: Some(d("30")),
            discount: None,
            vat_code: None,
            dropship: None,
        },
    )
    .await?;
    // Quantity 2 at 30.00 is 6000 kurus, the band from 5000.
    assert_eq!(shipping_price(&raised), d("5.00"));

    carriers::save(
        &world.handle,
        Save {
            code: "FR".into(),
            name: "Free over".into(),
            product: "POST".into(),
        },
    )
    .await?;
    carriers::set_rule(&world.handle, "FR", vec![band("free", 3000, 4000)]).await?;
    let free = draft(&world).await?;
    carriers::charge(
        &world.ctx,
        Charge {
            order: free.clone(),
            carrier: "FR".into(),
        },
    )
    .await?;
    // Quantity 2 at 10.00 is 2000 kurus, under 3000.
    assert_eq!(
        shipping_price(&orders::get(&world.ctx, &free).await?),
        d("40.00")
    );
    let freed = set_qty(&world, &free, "ACID", d("4")).await?;
    // Quantity 4 at 10.00 is 4000 kurus, free.
    assert_eq!(shipping_price(&freed), d("0.00"));

    let now = orders::get(&world.ctx, &order).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: now.row.id.clone(),
            version: now.row.version,
        },
    )
    .await?;
    assert!(
        xlarge_module_sales::delivery_fee::ask(&world.ctx, &order)
            .await?
            .is_none()
    );
    assert_eq!(
        shipping_price(&orders::get(&world.ctx, &order).await?),
        d("15.00")
    );
    Ok(())
}

#[tokio::test]
async fn currency_places_jpy_carrier_fee_stays_in_hundredths() -> Result<()> {
    let world = ready_in("JPY").await?;
    carriers::save(
        &world.handle,
        Save {
            code: "YK".into(),
            name: "Domestic carrier".into(),
            product: "POST".into(),
        },
    )
    .await?;
    let fixed = carriers::set_rule(&world.handle, "YK", vec![band("fixed", 0, 1500)]).await?;
    assert_eq!(fixed[0].fee_kurus, 1500);
    let order = draft(&world).await?;
    let charged = carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await?;
    assert_eq!(charged.unit_price, d("15.00"));
    Ok(())
}

#[tokio::test]
async fn the_shipping_line_waits_for_its_carrier_record() -> Result<()> {
    let world = ready().await?;
    carriers::save(
        &world.handle,
        Save {
            code: "YK".into(),
            name: "Domestic carrier".into(),
            product: "POST".into(),
        },
    )
    .await?;
    let order = draft(&world).await?;
    let charge = || {
        carriers::charge(
            &world.ctx,
            Charge {
                order: order.clone(),
                carrier: "YK".into(),
            },
        )
    };
    world
        .handle
        .conn()
        .query("DEFINE EVENT pause_shipping ON stock_order_shipping THEN { THROW 'pause' };")
        .await
        .expect("event")
        .check()
        .expect("pause");
    assert!(charge().await.is_err());
    world
        .handle
        .conn()
        .query("REMOVE EVENT pause_shipping ON stock_order_shipping;")
        .await
        .expect("event")
        .check()
        .expect("resume");
    let stopped = xlarge_platform::db::stopped_after(
        |body| body.contains("CREATE type::record('sales_order_line'"),
        charge(),
    )
    .await;
    assert!(stopped.is_none());
    assert_eq!(
        charge().await.expect_err("already recorded").code,
        "stock.shipping_already"
    );
    let after = orders::get(&world.ctx, &order).await?;
    assert_eq!(
        after
            .lines
            .iter()
            .filter(|l| l.row.product.as_deref() == Some("POST"))
            .count(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn the_shipping_line_keeps_its_rule_when_stock_is_off() -> Result<()> {
    use xlarge_module_sales::delivery_fee;
    delivery_fee::wire(&carriers::RULE);
    let world = ready().await?;
    carriers::save(
        &world.handle,
        Save {
            code: "YK".into(),
            name: "Domestic carrier".into(),
            product: "POST".into(),
        },
    )
    .await?;
    carriers::set_rule(&world.handle, "YK", vec![band("fixed", 0, 1500)]).await?;
    let order = draft(&world).await?;
    carriers::charge(
        &world.ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await?;
    let before = delivery_fee::ask(&world.ctx, &order).await?.unwrap();
    assert_eq!(before.unit_price, d("15"));
    xlarge_platform::entitlement::revoke(world.ctx.db(), "acme", "stock").await?;
    let off = Ctx::system(world.ctx.db(), world.ctx.files(), "acme").await?;
    let after = delivery_fee::ask(&off, &order).await?.unwrap();
    assert_eq!(after.line, before.line);
    assert_eq!(after.unit_price, before.unit_price);
    Ok(())
}

/// Hears which orders were asked to put their advance right.
struct Advances(std::sync::Mutex<Vec<String>>);

impl xlarge_module_sales::prepay::Take for Advances {
    fn refresh<'a>(
        &'a self,
        _ctx: &'a Ctx,
        order: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
        self.0.lock().expect("the list").push(order.to_string());
        Box::pin(async { Ok(()) })
    }

    fn take<'a>(
        &'a self,
        _ctx: &'a Ctx,
        _order: &'a str,
        _amount_minor: i64,
        _currency: &'a str,
        _idempotency_key: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

static ADVANCES: Advances = Advances(std::sync::Mutex::new(Vec::new()));

#[tokio::test]
async fn a_shipping_line_puts_the_advance_of_its_order_right() -> Result<()> {
    xlarge_module_sales::prepay::wire(&ADVANCES);
    let world = ready().await?;
    carriers::save(
        &world.handle,
        Save {
            code: "YK".into(),
            name: "Domestic carrier".into(),
            product: "POST".into(),
        },
    )
    .await?;
    carriers::set_rule(&world.handle, "YK", vec![band("fixed", 0, 1500)]).await?;
    let order = draft(&world).await?;
    world
        .handle
        .conn()
        .query("UPDATE type::record('sales_order', $id) SET prepayment_state = 'due', version = version + 1")
        .bind(("id", order.clone()))
        .await
        .expect("the order")
        .check()
        .expect("its advance is asked for");
    xlarge_platform::entitlement::grant(world.ctx.db(), "acme", "payment", None, None).await?;
    let ctx = Ctx::system(world.ctx.db(), world.ctx.files(), "acme").await?;
    carriers::charge(
        &ctx,
        Charge {
            order: order.clone(),
            carrier: "YK".into(),
        },
    )
    .await?;
    assert!(ADVANCES.0.lock().expect("the list").contains(&order));
    Ok(())
}
