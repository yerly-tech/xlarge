//! Landed costs (spec 178, gap list C, task 15): freight, customs and
//! insurance spread over the receipt lines a document names, whole minor units with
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
        "2026-10-02",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn goods_day_freight_belongs_to_the_day_it_reaches_the_books() -> Result<()> {
    let world = ready().await?;
    let acid = receipt(&world, "ACID", "10", "1000").await?;
    let draft = landed::add(
        &world.handle,
        &world.keeper,
        "2026-10-01",
        NewLanded {
            code: "F1".into(),
            kind: "freight".into(),
            method: "qty".into(),
            amount: 2000,
            moves: vec![acid],
            note: None,
        },
    )
    .await?;
    landed::post(
        &world.ctx,
        At {
            id: draft.id,
            version: draft.version,
        },
    )
    .await?;
    super::rules::conserved(&world.handle, "2026-10-01", 1000, 0, 0).await?;
    super::rules::conserved(&world.handle, "2026-10-02", 1020, 0, 0).await
}

#[tokio::test]
async fn valuation_updates_the_average_before_the_next_move() -> Result<()> {
    let world = ready().await?;
    let acid = receipt(&world, "ACID", "10", "1000").await?;
    let freight = landed::add(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        NewLanded {
            code: "NAV-1".into(),
            kind: "freight".into(),
            method: "qty".into(),
            amount: 2_000,
            moves: vec![acid],
            note: None,
        },
    )
    .await?;
    landed::post(
        &world.ctx,
        At {
            id: freight.id,
            version: freight.version,
        },
    )
    .await?;
    let worth = xlarge_module_stock::worth::on_day(
        &world.handle,
        chrono::NaiveDate::from_ymd_opt(2026, 10, 2).expect("a day"),
        world.ctx.timezone(),
    )
    .await?;
    assert_eq!(worth[0].value, d("1020"));
    assert_eq!(worth[0].average, Some(d("102")));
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

async fn check_landed(
    currency: &str,
    acid_value: &str,
    base_value: &str,
    books: &str,
) -> Result<()> {
    let world = ready_in(currency).await?;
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

    Ok(())
}

async fn check_margin_price(currency: &str, expected: &str) -> Result<()> {
    use xlarge_module_sales::prices::{self, PriceRuleChange};
    xlarge_module_sales::cost::wire(&xlarge_module_stock::unit_cost::MOVING_AVERAGE);
    let world = ready_in(currency).await?;
    receipt(&world, "ACID", "2", "5.011").await?;
    let id = acid_product(&world, "ACID").await;
    // The moving cost rounds half up, then the rule adds at least 150 hundredths.
    prices::set(
        &world.ctx,
        PriceRuleChange {
            id: None,
            version: None,
            sequence: 1,
            product: None,
            partner: None,
            partner_tag: None,
            price_list: None,
            min_qty: None,
            valid_from: None,
            valid_to: None,
            basis: "cost".into(),
            amount: d("100"),
            min_margin_kurus: Some(150),
            archived: false,
        },
    )
    .await?;
    let price = prices::for_sale(&world.ctx, &id, None, Decimal::ONE, None).await?;
    assert_eq!(price, Some(d(expected)));
    Ok(())
}

#[tokio::test]
async fn currency_places_landed_kwd() -> Result<()> {
    check_landed("KWD", "1002", "501", "3").await
}

#[tokio::test]
async fn currency_places_margin_price_kwd() -> Result<()> {
    check_margin_price("KWD", "4.006").await
}

#[tokio::test]
async fn currency_places_landed_jpy() -> Result<()> {
    check_landed("JPY", "3000", "1500", "3000").await
}

#[tokio::test]
async fn currency_places_margin_price_jpy() -> Result<()> {
    check_margin_price("JPY", "5").await
}

#[tokio::test]
async fn currency_places_landed_try() -> Result<()> {
    check_landed("TRY", "1020", "510", "30").await
}

#[tokio::test]
async fn currency_places_margin_price_try() -> Result<()> {
    check_margin_price("TRY", "4.01").await
}

#[tokio::test]
async fn currency_places_historical_kwd_posting_keeps_two_places() -> Result<()> {
    let world = ready_in("KWD").await?;
    let acid = receipt(&world, "ACID", "1", "100").await?;
    let made = landed::add(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        NewLanded {
            code: "OLD".into(),
            kind: "freight".into(),
            method: "equal".into(),
            amount: 1500,
            moves: vec![acid],
            note: None,
        },
    )
    .await?;
    // Reproduce a posting from before the document recorded its scale.
    world.handle.guarded(
        "UPDATE stock_landed_cost_line SET amount = 1500 WHERE landed = type::record('stock_landed_cost', $id);
         UPDATE type::record('stock_landed_cost', $id) SET state = 'posted', posted_at = time::now(), version += 1;"
    ).bind("id", made.id).run().await?;
    let worth = xlarge_module_stock::worth::on_day(
        &world.handle,
        chrono::NaiveDate::from_ymd_opt(2026, 10, 2).expect("a day"),
        world.ctx.timezone(),
    )
    .await?;
    let acid = worth.iter().find(|row| row.sku == "ACID").expect("ACID");
    assert_eq!(acid.value, d("115.00"));
    Ok(())
}

/// Ten of the one sold and five of the other there: the share of the sold ones
/// goes on to cost of sales under the document's own number, and no value stays
/// on goods that are gone.
#[tokio::test]
async fn a_share_of_goods_that_are_sold_goes_on_to_cost_of_sales() -> Result<()> {
    let world = ready().await?;
    let acid = receipt(&world, "ACID", "10", "1000").await?;
    let base = receipt(&world, "BASE", "5", "500").await?;
    world
        .handle
        .guarded(
            "CREATE stock_move SET product = (SELECT VALUE id FROM product WHERE sku = 'ACID')[0],
                 location = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0],
                 qty = -10dec, reason = 'issue', moved_on = '2026-10-02',
                 by = type::record('app_user', $by)",
        )
        .bind("by", &world.keeper)
        .run()
        .await?;
    let input = NewLanded {
        code: "NAV-1".into(),
        kind: "freight".into(),
        method: "qty".into(),
        amount: 3_000,
        moves: vec![acid, base],
        note: None,
    };
    let made = landed::add(&world.handle, &world.keeper, "2026-10-02", input).await?;
    let at = At {
        id: made.id.clone(),
        version: made.version,
    };
    landed::post(&world.ctx, at).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE value FROM stock_cost ORDER BY value;
             SELECT VALUE payload FROM _outbox ORDER BY payload.document;",
        )
        .await?;
    let running: Vec<Decimal> = response.take(0)?;
    assert_eq!(running, [d("0"), d("510")]);
    let told: Vec<serde_json::Value> = response.take(1)?;
    assert_eq!(told.len(), 2, "{told:?}");
    let amount = |at: usize| d(told[at]["amount"].as_str().expect("an amount"));
    let whole = format!("stock_landed_cost:{}", made.id);
    assert_eq!(told[0]["document"], whole);
    assert_eq!(
        (amount(0), told[0]["kind"].as_str()),
        (d("30"), Some("receipt.stock"))
    );
    assert_eq!(told[1]["document"], format!("{whole}:left"));
    assert_eq!(
        (amount(1), told[1]["kind"].as_str()),
        (d("20"), Some("delivery.cost"))
    );
    assert_eq!(told[1]["lines"].as_array().map(Vec::len), Some(1));
    assert_eq!(told[1]["lines"][0]["sku"], "ACID");
    let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).expect("a day");
    let worth =
        xlarge_module_stock::worth::on_day(&world.handle, day, world.ctx.timezone()).await?;
    assert_eq!(worth.len(), 1, "no value on no goods: {worth:?}");
    assert_eq!((worth[0].value, worth[0].fifo), (d("510"), d("510")));
    Ok(())
}

/// A size has a value of its own, and its freight goes onto that one.
#[tokio::test]
async fn the_freight_of_a_size_is_carried_by_that_size() -> Result<()> {
    let world = ready().await?;
    let moves = async |qty: &str, value: Option<&str>| -> Result<Vec<String>> {
        world
            .handle
            .guarded(
                "LET $size = (SELECT VALUE id FROM product_variant WHERE product.sku = 'ACID')[0];
                 CREATE stock_move SET product = $size.product, variant = $size,
                     location = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0],
                     qty = type::decimal($qty), reason = IF ($value ?? NONE) = NONE THEN 'issue' ELSE 'receipt' END,
                     value = IF ($value ?? NONE) = NONE THEN NONE ELSE type::decimal($value) END,
                     moved_on = '2026-10-02', by = type::record('app_user', $by);
                 RETURN (SELECT VALUE record::id(id) FROM stock_move WHERE qty > 0dec);",
            )
            .bind("qty", qty)
            .bind("value", value)
            .bind("by", &world.keeper)
            .run()
            .await?
            .answer()
    };
    let input = NewLanded {
        code: "NAV-1".into(),
        kind: "freight".into(),
        method: "qty".into(),
        amount: 3_000,
        moves: moves("10", Some("1000")).await?,
        note: None,
    };
    let made = landed::add(&world.handle, &world.keeper, "2026-10-02", input).await?;
    let at = At {
        id: made.id,
        version: made.version,
    };
    landed::post(&world.ctx, at).await?;
    let worth = async || {
        let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).expect("a day");
        xlarge_module_stock::worth::on_day(&world.handle, day, world.ctx.timezone()).await
    };
    assert_eq!(worth().await?[0].value, d("1030"));
    moves("-10", None).await?;
    assert!(worth().await?.is_empty(), "sold out with its freight");
    Ok(())
}

/// The version before put the freight of a size on the product and said nothing
/// of what had left already. Ten of a size for 100 with a freight of 6, sold out
/// at 100 after the upgrade: the 6 stays in the account, and in the list.
#[tokio::test]
async fn freight_posted_on_a_size_before_the_upgrade_stays_where_it_was_put() -> Result<()> {
    let world = ready().await?;
    let mut entered = world
        .handle
        .guarded(
            "LET $size = (SELECT VALUE id FROM product_variant WHERE product.sku = 'ACID')[0];
             RETURN (CREATE stock_move SET product = $size.product, variant = $size,
                 location = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0],
                 qty = 10dec, reason = 'receipt', value = 100dec,
                 moved_on = '2026-10-02', by = type::record('app_user', $by)
                 RETURN VALUE record::id(id));",
        )
        .bind("by", &world.keeper)
        .run()
        .await?;
    let input = NewLanded {
        code: "NAV-1".into(),
        kind: "freight".into(),
        method: "qty".into(),
        amount: 600,
        moves: entered.answer()?,
        note: None,
    };
    let made = landed::add(&world.handle, &world.keeper, "2026-10-02", input).await?;
    // As the version before posted it.
    world
        .handle
        .guarded(
            "UPDATE stock_landed_cost_line SET amount = 600
                 WHERE landed = type::record('stock_landed_cost', $id);
             LET $item = (SELECT VALUE id FROM product WHERE sku = 'ACID')[0];
             UPSERT type::record('stock_cost', record::id($item)) SET product = $item,
                 company = type::record('company', 'the'), qty = qty ?? 0dec,
                 value = (value ?? 0dec) + 6dec;
             UPDATE type::record('stock_landed_cost', $id) SET state = 'posted',
                 day = '2026-10-02', places = 2, posted_at = time::now(), version += 1;",
        )
        .bind("id", made.id)
        .run()
        .await?;
    // The account took the 100 and the 6, and gives up what the sale cost.
    let stands = async || -> Result<(Decimal, Decimal)> {
        let sold: Vec<Decimal> = world
            .handle
            .conn()
            .query("SELECT VALUE value FROM stock_move_cost WHERE reason = 'issue'")
            .await?
            .take(0)?;
        let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 2).expect("a day");
        let rows =
            xlarge_module_stock::worth::on_day(&world.handle, day, world.ctx.timezone()).await?;
        let list = rows.iter().map(|row| row.value).sum();
        Ok((d("106") + sold.iter().sum::<Decimal>(), list))
    };
    assert_eq!(stands().await?, (d("106"), d("106")), "upgraded");
    world
        .handle
        .guarded(
            "LET $size = (SELECT VALUE id FROM product_variant WHERE product.sku = 'ACID')[0];
             CREATE stock_move SET product = $size.product, variant = $size,
                 location = (SELECT VALUE id FROM stock_location WHERE code = 'STOCK')[0],
                 qty = -10dec, reason = 'issue', moved_on = '2026-10-02',
                 by = type::record('app_user', $by);",
        )
        .bind("by", &world.keeper)
        .run()
        .await?;
    assert_eq!(stands().await?, (d("6"), d("6")), "sold out");
    Ok(())
}
