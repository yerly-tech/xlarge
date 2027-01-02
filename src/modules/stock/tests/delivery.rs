//! A sales order reserved for, picked and shipped (spec 015), with a test for
//! each thing that must not happen: a promise beyond the shelves, an expired
//! batch on the pick list, a line shipped twice, an order cancelled after its
//! goods have left.

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_module_sales::model::{At, NewLine};
use xlarge_module_sales::orders::{self, NewOrder, Order};
use xlarge_module_stock::delivery;
use xlarge_module_stock::despatch;
use xlarge_module_stock::model::{Moving, NewLocation, NewLot};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::ids;
use xlarge_platform::notify;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

struct World {
    _db: Db,
    ctx: Ctx,
    handle: Handle,
    customer: String,
    keeper: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

/// A laboratory on 2 October 2026 with acid on its shelves in three batches —
/// one expired — a sampling visit it sells as a service, and a customer.
async fn ready() -> Result<World> {
    with_lot_c("2026-09-01", "10").await
}

async fn with_lot_c(expiry: &str, units: &str) -> Result<World> {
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
    // Granted, as a real workspace's are: the rules a module ships run only
    // where it is.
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
        ("VISIT", "Sampling visit", "service"),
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
    for (code, expires, qty) in [
        ("A", "2026-12-31", "5"),
        ("B", "2026-11-01", "3"),
        ("C", expiry, units),
    ] {
        xlarge_module_stock::actions::find_or_create_lot(
            &handle,
            NewLot {
                sku: "ACID".into(),
                code: code.into(),
                produced_on: None,
                expires_on: Some(expires.into()),
            },
        )
        .await?;
        xlarge_module_stock::actions::move_stock(
            &handle,
            &keeper.id,
            "receipt",
            Moving {
                sku: "ACID".into(),
                lot: Some(code.into()),
                from: "SUPPLIER".into(),
                to: "STOCK".into(),
                qty: d(qty),
                unit: None,
                value: None,
                reference: None,
            },
            "2026-08-01",
        )
        .await?;
    }
    Ok(World {
        _db: db,
        ctx,
        handle,
        customer,
        keeper: keeper.id,
    })
}

/// A confirmed order for six of acid and a visit.
async fn an_order(world: &World, acid: &str) -> Result<Order> {
    order_with(world, acid, "VISIT").await
}

async fn order_with(world: &World, acid: &str, extra: &str) -> Result<Order> {
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    for (sku, qty) in [("ACID", acid), (extra, "1")] {
        orders::add_line(
            &world.ctx,
            NewLine {
                id: order.row.id.clone(),
                version: None,
                panel: None,
                product: Some(sku.into()),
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
    }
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

async fn reserve(world: &World, id: &str) -> Result<delivery::OrderDelivery> {
    delivery::reserve_order(&world.handle, id, &world.ctx.today().to_string()).await
}

#[tokio::test]
async fn a_confirmed_order_holds_what_is_free_and_never_more_than_the_shelves() -> Result<()> {
    // All eighteen may be shipped: an expired batch is not held for anybody.
    let world = with_lot_c("2026-12-01", "10").await?;
    let order = an_order(&world, "6").await?;
    let view = reserve(&world, &order.row.id).await?;
    let acid = &view.lines[0];
    assert_eq!(acid.reserved, d("6"));
    assert_eq!(acid.to_ship, d("6"));
    // A service is neither held nor shipped.
    assert_eq!(view.lines[1].kind.as_deref(), Some("service"));
    assert_eq!(view.lines[1].to_ship, Decimal::ZERO);
    assert_eq!(view.lines[1].reserved, Decimal::ZERO);

    // Running it again holds nothing more.
    let again = reserve(&world, &order.row.id).await?;
    assert_eq!(again.lines[0].reserved, d("6"));

    // A second order wants twenty: it gets what is left of the eighteen.
    let second = an_order(&world, "20").await?;
    let held = reserve(&world, &second.row.id).await?;
    assert_eq!(held.lines[0].reserved, d("12"));
    assert!(held.reservable, "eight still wait");

    // And a hold beyond the shelves is refused by the database itself.
    let product = order.lines[0].row.product.clone().expect("a product");
    let id = xlarge_module_products::published::by_sku(&world.handle, &product)
        .await?
        .expect("acid")
        .id;
    let err = delivery::hold(
        &world.handle,
        &second.row.id,
        &held.lines[0].line,
        &id,
        None,
        d("1"),
    )
    .await
    .expect_err("nothing is free");
    assert_eq!(err.code, "stock.over_reserved");

    // Cancelling gives it back.
    delivery::release_order(&world.handle, &second.row.id).await?;
    let back = delivery::view(&world.handle, &second.row.id, "2026-10-02").await?;
    assert_eq!(back.lines[0].reserved, Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn the_pick_list_takes_the_soonest_to_expire_and_never_an_expired_batch() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "6").await?;
    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    let picked: Vec<(Option<String>, Decimal)> = view
        .picks
        .iter()
        .map(|pick| (pick.lot.clone(), pick.qty))
        .collect();
    assert_eq!(
        picked,
        vec![(Some("B".into()), d("3")), (Some("A".into()), d("3"))],
        "B expires first; C has expired"
    );
    assert!(view.shippable);
    Ok(())
}

async fn removal_days(world: &World, days: i64) -> Result<()> {
    use xlarge_module_stock::{actions, levels};
    let acid = actions::scan(&world.handle, "ACID").await?;
    let product = acid.iter().find(|hit| hit.what == "product").expect("acid");
    levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "id": product.id, "removalDays": days
        }))
        .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn reserve_order_omits_removed_and_expired_batches() -> Result<()> {
    let world = ready().await?;
    // On 2 October A and B are past removal but unexpired, and C has expired.
    removal_days(&world, 100).await?;
    let order = an_order(&world, "18").await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let view = registry
        .call(
            &world.ctx,
            "stock.reserve_order",
            serde_json::json!({ "order": order.row.id }),
        )
        .await?;
    assert_eq!(view["picks"], serde_json::json!([]));
    assert_eq!(view["shippable"], false);
    Ok(())
}

#[tokio::test]
async fn the_pick_list_skips_b_on_its_removal_day_and_ships_a() -> Result<()> {
    let world = ready().await?;
    removal_days(&world, 30).await?;
    let order = an_order(&world, "2").await?;
    let before = delivery::view(&world.handle, &order.row.id, "2026-10-01").await?;
    assert_eq!(before.picks[0].lot.as_deref(), Some("B"));
    let today = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    assert_eq!(today.picks[0].lot.as_deref(), Some("A"));
    let note = delivery::ship_order(&world.ctx, &order.row.id).await?;
    assert_eq!(note.lines[0].lot.as_deref(), Some("A"));

    // With zero removal days, B leaves the list on its expiry day.
    removal_days(&world, 0).await?;
    let next = an_order(&world, "1").await?;
    let before = delivery::view(&world.handle, &next.row.id, "2026-10-31").await?;
    assert_eq!(before.picks[0].lot.as_deref(), Some("B"));
    let expiry = delivery::view(&world.handle, &next.row.id, "2026-11-01").await?;
    assert_eq!(expiry.picks[0].lot.as_deref(), Some("A"));
    Ok(())
}

#[tokio::test]
async fn a_batch_chosen_by_hand_is_checked_again_on_its_removal_day() -> Result<()> {
    let world = ready().await?;
    removal_days(&world, 30).await?;
    let order = an_order(&world, "2").await?;
    let before = delivery::view(&world.handle, &order.row.id, "2026-10-01").await?;
    let refused = delivery::ship_line(
        &world.ctx,
        delivery::ShipLine {
            line: before.picks[0].line.clone(),
            lot: before.picks[0].lot.clone(),
            from: before.picks[0].place.clone(),
            qty: d("2"),
        },
    )
    .await
    .expect_err("B left the pick list");
    assert_eq!(refused.code, "stock.batch_past_removal");
    Ok(())
}

#[tokio::test]
async fn shipping_names_the_batch_and_removal_day_when_no_pick_remains() -> Result<()> {
    let world = ready().await?;
    removal_days(&world, 45).await?;
    let order = an_order(&world, "6").await?;
    delivery::ship_order(&world.ctx, &order.row.id).await?;
    let refused = delivery::ship_order(&world.ctx, &order.row.id)
        .await
        .expect_err("only B and expired C remain");
    assert_eq!(refused.code, "stock.batch_past_removal");
    assert_eq!(refused.params["lot"], "B");
    assert_eq!(refused.params["removalOn"], "2026-09-17");
    Ok(())
}

#[tokio::test]
async fn shelf_offers_skip_batches_from_the_removal_day() -> Result<()> {
    let world = ready().await?;
    removal_days(&world, 30).await?;
    let batches =
        xlarge_module_stock::published::batches_on(&world.handle, "ACID", "STOCK", "2026-10-02")
            .await?;
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].code, "A");
    assert_eq!(
        xlarge_module_stock::published::qty_of(&world.handle, "ACID", "STOCK", Some("B")).await?,
        d("3")
    );
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "scrap",
        Moving {
            sku: "ACID".into(),
            lot: Some("B".into()),
            from: "STOCK".into(),
            to: "SCRAP".into(),
            qty: d("3"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-02",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn fefo_reserves_the_lot_that_expires_first_and_fifo_the_one_opened_first() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "6").await?;
    xlarge_module_stock::removal::set_on_location(&world.handle, "STOCK", Some("fefo".into()))
        .await?;
    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    let lots: Vec<Option<String>> = view.picks.iter().map(|pick| pick.lot.clone()).collect();
    assert_eq!(lots, vec![Some("B".into()), Some("A".into())]);

    xlarge_module_stock::removal::set_on_location(&world.handle, "STOCK", Some("fifo".into()))
        .await?;
    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    let lots: Vec<Option<String>> = view.picks.iter().map(|pick| pick.lot.clone()).collect();
    assert_eq!(
        lots,
        vec![Some("A".into()), Some("B".into())],
        "A was opened before B, and it expires later"
    );
    Ok(())
}

#[tokio::test]
async fn a_category_strategy_beats_the_shelf_and_closest_follows_the_path() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "6").await?;
    let acid = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("acid")
        .id;
    let product = xlarge_module_products::actions::get(&world.handle, &acid).await?;
    let category = xlarge_module_products::categories::add(
        &world.handle,
        xlarge_module_products::model::NewCategory {
            name: "Chemicals".into(),
            income_account: None,
            expense_account: None,
            tax: None,
        },
    )
    .await?;
    xlarge_module_products::actions::update(
        &world.handle,
        &product.id,
        xlarge_module_products::model::Change {
            version: product.version,
            category: Some(Some(category.id.clone())),
            ..Default::default()
        },
    )
    .await?;
    xlarge_module_stock::removal::set_on_location(&world.handle, "STOCK", Some("fifo".into()))
        .await?;
    xlarge_module_stock::removal::set_on_category(&world.handle, &category.id, Some("fefo".into()))
        .await?;
    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    assert_eq!(view.picks[0].lot.as_deref(), Some("B"));

    xlarge_module_stock::removal::set_on_category(&world.handle, &category.id, None).await?;
    xlarge_module_stock::actions::add_location(
        &world.handle,
        NewLocation {
            code: "FAR".into(),
            name: "Far".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: Some("STOCK".into()),
        },
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "transfer",
        Moving {
            sku: "ACID".into(),
            lot: Some("B".into()),
            from: "STOCK".into(),
            to: "FAR".into(),
            qty: d("3"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-02",
    )
    .await?;
    xlarge_module_stock::removal::set_on_location(&world.handle, "STOCK", Some("closest".into()))
        .await?;
    xlarge_module_stock::removal::set_on_location(&world.handle, "FAR", Some("closest".into()))
        .await?;
    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    assert_eq!(
        view.picks[0].lot.as_deref(),
        Some("A"),
        "STOCK is nearer than STOCK / FAR, and A expires later"
    );
    Ok(())
}

#[tokio::test]
async fn shipping_writes_one_note_moves_the_batches_and_ships_nothing_twice() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "6").await?;
    reserve(&world, &order.row.id).await?;

    let note = delivery::ship_order(&world.ctx, &order.row.id).await?;
    assert_eq!(note.code, "IRS-2026-0001");
    assert_eq!(note.shipped_on, "2026-10-02");
    assert_eq!(note.order_code, order.row.code);
    assert_eq!(note.lines.len(), 2);
    assert_eq!(note.lines[0].lot.as_deref(), Some("B"));

    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    assert_eq!(view.lines[0].shipped, d("6"));
    assert_eq!(view.lines[0].to_ship, Decimal::ZERO);
    assert_eq!(
        view.lines[0].reserved,
        Decimal::ZERO,
        "what left is no longer held"
    );
    assert!(!view.shippable);
    assert_eq!(view.deliveries.len(), 1);

    // Nothing more for that line, by hand or by the list.
    let err = delivery::ship_line(
        &world.ctx,
        delivery::ShipLine {
            line: view.lines[0].line.clone(),
            lot: Some("A".into()),
            from: "STOCK".into(),
            qty: d("1"),
        },
    )
    .await
    .expect_err("it has all it ordered");
    assert_eq!(err.code, "stock.ships_more_than_ordered");
    let err = delivery::ship_order(&world.ctx, &order.row.id)
        .await
        .expect_err("nothing left");
    assert_eq!(err.code, "stock.nothing_to_ship");

    // The goods have left: the order stays.
    let err = delivery::refuse_if_shipped(&world.handle, &order.row.id)
        .await
        .expect_err("shipped");
    assert_eq!(err.code, "stock.order_has_shipped");

    // The note prints with what identifies it.
    let sheet = delivery::sheet(&world.handle, &note.id).await?;
    let heading = sheet["printed"]["heading"].to_string();
    assert!(
        heading.contains("IRS-2026-0001") && heading.contains("Deniz Su"),
        "{heading}"
    );
    assert_eq!(sheet["rows"].as_array().map(Vec::len), Some(2));
    let _ = &world.keeper;
    Ok(())
}

/// A delivery note and its lines are written once: neither can be deleted or
/// changed, even straight on the table.
#[tokio::test]
async fn a_delivery_note_and_its_lines_cannot_be_deleted() -> Result<()> {
    let world = ready().await?;
    let note = a_note(&world).await?;
    let line: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM stock_delivery_line
             WHERE delivery = type::record('stock_delivery', $id)
             ORDER BY position LIMIT 1",
        )
        .bind(("id", note.id.clone()))
        .await?
        .take(0)?;
    let line = line[0].as_str().expect("a line of the note").to_string();

    for (what, statement, id, expected) in [
        (
            "deleting one line",
            "DELETE type::record('stock_delivery_line', $id)",
            line,
            "stock.delivery_immutable",
        ),
        (
            "deleting the note",
            "DELETE type::record('stock_delivery', $id)",
            note.id.clone(),
            "stock.delivery_immutable",
        ),
        (
            "changing the customer on the note",
            "UPDATE type::record('stock_delivery', $id) SET partner_name = 'Someone Else'",
            note.id.clone(),
            "db.readonly",
        ),
    ] {
        let refused = match world.handle.guarded(statement).bind("id", id).run().await {
            Ok(_) => panic!("{what} must be refused"),
            Err(err) => err,
        };
        assert_eq!(refused.code, expected, "{what}");
    }

    let sheet = delivery::sheet(&world.handle, &note.id).await?;
    assert_eq!(sheet["rows"].as_array().map(Vec::len), Some(2));
    Ok(())
}

/// Two people ship the same order at the same moment: one note is written, the
/// line ships what it ordered and no more, and the second is refused.
#[tokio::test]
async fn an_order_shipped_twice_at_once_ships_once() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "1").await?;
    reserve(&world, &order.row.id).await?;
    let (one, two) = tokio::join!(
        delivery::ship_order(&world.ctx, &order.row.id),
        delivery::ship_order(&world.ctx, &order.row.id)
    );
    let refused: Vec<String> = [one, two]
        .into_iter()
        .filter_map(Result::err)
        .map(|err| err.code.to_string())
        .collect();
    // Refused by the note's own transaction, or, when the first note was
    // written before the second read the order, by that read.
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(
        ["stock.ships_more_than_ordered", "stock.nothing_to_ship"].contains(&refused[0].as_str()),
        "{refused:?}"
    );
    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    assert_eq!(view.lines[0].shipped, d("1"));
    assert_eq!(view.deliveries.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_product_kept_without_batches_ships_too() -> Result<()> {
    let world = ready().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "KIT".into(),
            name: "Calibration kit".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "receipt",
        Moving {
            sku: "KIT".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("5"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-01",
    )
    .await?;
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
            qty: d("2"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    let order = orders::confirm(
        &world.ctx,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    let note = delivery::ship_order(&world.ctx, &order.row.id).await?;
    assert_eq!(note.lines.len(), 1);
    assert_eq!(note.lines[0].lot, None);
    assert_eq!(note.lines[0].qty, d("2"));
    Ok(())
}

#[tokio::test]
// spec 016
async fn a_product_s_level_counts_what_is_held_and_says_when_it_is_low() -> Result<()> {
    use xlarge_module_stock::levels;
    let world = ready().await?;
    let order = an_order(&world, "6").await?;
    reserve(&world, &order.row.id).await?;

    let all = levels::levels(&world.handle, None, "2026-10-02").await?;
    let acid = all.iter().find(|level| level.sku == "ACID").expect("acid");
    // Eighteen on the shelves, the expired batch included: it is still there.
    // Eight of them may be sold, and six of those are held.
    assert_eq!(acid.on_hand, d("18"));
    assert_eq!(acid.held, d("6"));
    assert_eq!(acid.free, d("2"));
    assert_eq!(acid.state, "none");
    assert!(
        all.iter().all(|level| level.sku != "VISIT"),
        "a service has no level"
    );

    let set = levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid.id, "reorderPoint": "20" }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    assert_eq!(set.reorder_point, Some(d("20")));
    assert!(set.low);
    assert_eq!(set.state, "low");

    // And the managers are told, once a fall however often the job runs
    // (spec 117); risen above and fallen again, told again.
    assert_eq!(levels::tell_low(&world.handle, "2026-10-01").await?, 1);
    assert_eq!(levels::tell_low(&world.handle, "2026-10-02").await?, 1);
    let told = || async {
        let found: Vec<serde_json::Value> = world
            .handle
            .conn()
            .query("SELECT params FROM notification WHERE code = 'stock.alert.below_reorder_point'")
            .await?
            .take(0)?;
        Ok::<_, xlarge_platform::error::AppError>(found)
    };
    let once = told().await?;
    assert_eq!(once.len(), 1, "{once:?}");
    assert_eq!(once[0]["params"]["sku"], "ACID");
    levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid.id, "reorderPoint": "0" }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    assert_eq!(levels::tell_low(&world.handle, "2026-10-03").await?, 0);
    levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid.id, "reorderPoint": "20" }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    assert_eq!(levels::tell_low(&world.handle, "2026-10-04").await?, 1);
    assert_eq!(told().await?.len(), 2);

    let err = levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid.id, "reorderPoint": "-1" }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await
    .expect_err("below nought");
    assert_eq!(err.code, "stock.reorder_point_negative");
    Ok(())
}

#[tokio::test]
// spec 016
async fn a_batch_reads_whole_prints_its_code_and_warns_before_it_expires() -> Result<()> {
    use xlarge_module_stock::{actions, batches};
    let world = ready().await?;

    // The scan answers with what the shelves hold.
    let hits = actions::scan(&world.handle, "b").await?;
    let b = hits.iter().find(|hit| hit.what == "lot").expect("batch B");
    assert_eq!(b.on_hand, d("3"));
    let acid = actions::scan(&world.handle, "ACID").await?;
    assert_eq!(
        acid.iter()
            .find(|hit| hit.what == "product")
            .expect("acid")
            .on_hand,
        d("18")
    );

    let batch = batches::batch(&world.handle, &b.id, "2026-10-02").await?;
    assert_eq!(batch.code, "B");
    assert_eq!(batch.sku, "ACID");
    assert_eq!(batch.status, "usable");
    assert_eq!(batch.on_hand, d("3"));
    assert_eq!(batch.places.len(), 1);
    assert_eq!(batch.places[0].place, "STOCK");
    assert_eq!(
        batch.moves.len(),
        2,
        "out of the supplier and onto the shelf"
    );

    let c = actions::scan(&world.handle, "C").await?;
    let expired = batches::batch(&world.handle, &c[0].id, "2026-10-02").await?;
    assert_eq!(expired.status, "expired");

    let label = batches::label(&world.handle, &b.id, "2026-10-02").await?;
    assert_eq!(
        label["rows"][0]["code"], "B",
        "the first column is the QR code"
    );

    // Within thirty days: B (1 November), not A (31 December), never C (gone by).
    let soon = batches::expiring(&world.handle, "2026-10-02").await?;
    let codes: Vec<&str> = soon.iter().map(|row| row.code.as_str()).collect();
    assert_eq!(codes, vec!["B"]);
    assert_eq!(soon[0].on_hand, d("3"));

    // And the managers are told, as of an expired one.
    actions::declare_rules(&world.handle).await?;
    assert_eq!(expiring_codes(&world).await?, ["B"]);
    Ok(())
}

async fn expiring_codes(world: &World) -> Result<Vec<String>> {
    assert_eq!(notify::evaluate(&world.ctx).await?.broken, 0);
    let mut codes: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE params.code FROM notification WHERE code = 'stock.alert.lot_expiring'")
        .await?
        .take(0)?;
    codes.sort();
    Ok(codes)
}

async fn expiring_with_alert(days: i64) -> Result<Vec<String>> {
    use xlarge_module_stock::{actions, levels};
    let world = ready().await?;
    actions::declare_rules(&world.handle).await?;
    let acid = actions::scan(&world.handle, "ACID")
        .await?
        .into_iter()
        .find(|hit| hit.what == "product")
        .expect("acid");
    levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid.id, "alertDays": days }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    expiring_codes(&world).await
}

#[tokio::test]
async fn expiring_bell_reaches_december_at_120_days() -> Result<()> {
    assert_eq!(expiring_with_alert(120).await?, ["A", "B"]);
    Ok(())
}

#[tokio::test]
async fn expiring_bell_at_zero_days_only_warns_on_the_expiry_date() -> Result<()> {
    assert!(expiring_with_alert(0).await?.is_empty());
    Ok(())
}

async fn expiring_rule(handle: &Handle) -> Result<notify::Rule> {
    Ok(notify::rules(handle)
        .await?
        .into_iter()
        .find(|rule| rule.key == "stock.lot_expiring")
        .expect("the expiring rule"))
}

#[tokio::test]
async fn expiring_bell_upgrades_only_the_enabled_shipped_rule() -> Result<()> {
    use xlarge_module_stock::actions;
    const OLD: &str = "SELECT record::id(id) AS id, code, expires_on AS expiresOn FROM stock_lot \
                       WHERE expires_on != NONE AND expires_on >= $today \
                       AND expires_on <= time::format(<datetime> ($today + 'T00:00:00Z') + 30d, '%Y-%m-%d') \
                       AND id IN (SELECT VALUE lot FROM stock_on_hand \
                                  WHERE qty > 0dec AND location.kind = 'internal')";
    let world = ready().await?;
    let handle = &world.handle;
    actions::declare_rules(handle).await?;
    let fresh = expiring_rule(handle).await?;
    let old_name = "A batch on a shelf expires within thirty days";
    for (query, enabled) in [
        ("SELECT code FROM stock_lot", true),
        (OLD, false),
        (OLD, true),
    ] {
        notify::put_rule(
            handle,
            notify::NewRule {
                key: fresh.key.clone(),
                name: old_name.into(),
                query: query.into(),
                code: fresh.code.clone(),
                level: Some(notify::Level::Warning),
                role: Some(Role::Manager),
                link: fresh.link.clone(),
            },
        )
        .await?;
        notify::set_rule_enabled(handle, &fresh.key, enabled).await?;
        actions::declare_rules(handle).await?;
        let rule = expiring_rule(handle).await?;
        assert_eq!(rule.enabled, enabled);
        if enabled && query == OLD {
            assert_ne!(rule.query, OLD);
            assert_eq!(rule.query, fresh.query);
            assert_eq!(rule.name, fresh.name);
        } else {
            assert_eq!(rule.query, query);
            assert_eq!(rule.name, old_name);
        }
    }
    Ok(())
}

#[tokio::test]
// spec 016. The rule is sown with the places. Lot C expired on 1 September and
// is still on the shelf. A expires in December and B in November, so neither
// rings, and a second pass does not say C again.
async fn an_expired_lot_still_on_a_shelf_rings_once() -> Result<()> {
    let world = ready().await?;
    let first = xlarge_platform::notify::evaluate(&world.ctx).await?;
    assert_eq!(first.broken, 0);
    let told = expired_codes(&world).await?;
    assert_eq!(told, vec![serde_json::json!("C")]);
    let second = xlarge_platform::notify::evaluate(&world.ctx).await?;
    assert_eq!(second.raised, 0);
    assert!(second.already_known >= 1);
    assert_eq!(expired_codes(&world).await?, vec![serde_json::json!("C")]);
    Ok(())
}

async fn expired_codes(world: &World) -> Result<Vec<serde_json::Value>> {
    let told = world
        .handle
        .conn()
        .query("SELECT VALUE params.code FROM notification WHERE code = 'stock.alert.lot_expired'")
        .await?
        .take(0)?;
    Ok(told)
}

#[tokio::test]
// spec 016
async fn a_product_carries_its_chemical_identity_and_its_shelf_life_dates_a_batch() -> Result<()> {
    use xlarge_module_stock::{actions, levels};
    let world = ready().await?;
    let acid = actions::scan(&world.handle, "ACID").await?;
    let acid = acid
        .iter()
        .find(|hit| hit.what == "product")
        .expect("acid")
        .id
        .clone();
    let set = |body: serde_json::Value| {
        let mut body = body;
        body["id"] = serde_json::json!(acid);
        serde_json::from_value::<levels::SettingItem>(body).expect("a setting")
    };

    // The check digit is checked.
    assert_eq!(levels::a_cas("7664-93-9")?, "7664-93-9");
    for wrong in ["7664-93-8", "7664939", "1-23-4", "76a4-93-9"] {
        assert_eq!(
            levels::a_cas(wrong).expect_err(wrong).code,
            "stock.not_a_cas_number"
        );
    }
    assert_eq!(
        levels::hazards_named("h290, H314 euh066;H314")?,
        vec!["H290", "H314", "EUH066"]
    );
    assert_eq!(
        levels::hazards_named("H290, X12").expect_err("X12").code,
        "stock.not_a_hazard_statement"
    );

    let item = levels::set_item(
        &world.handle,
        set(
            serde_json::json!({ "cas": "7664-93-9", "hazards": "H290, H314",
                                "storage": "Below 25 °C", "shelfLifeDays": 365 }),
        ),
        "2026-10-02",
    )
    .await?;
    assert_eq!(item.cas.as_deref(), Some("7664-93-9"));
    assert_eq!(item.hazards, vec!["H290", "H314"]);
    assert_eq!(item.hazards_text, "H290, H314");
    assert_eq!(item.storage.as_deref(), Some("Below 25 °C"));
    assert_eq!(item.shelf_life_days, Some(365));
    let err = levels::set_item(
        &world.handle,
        set(serde_json::json!({ "shelfLifeDays": 0 })),
        "2026-10-02",
    )
    .await
    .expect_err("no days");
    assert_eq!(err.code, "stock.shelf_life_out_of_range");

    // A batch with no last day takes its produced day plus the shelf life,
    // or the day it arrived when it says neither.
    let produced = actions::find_or_create_lot_on(
        &world.handle,
        NewLot {
            sku: "ACID".into(),
            code: "D".into(),
            produced_on: Some("2026-01-01".into()),
            expires_on: None,
        },
        Some("2026-10-02"),
    )
    .await?;
    assert_eq!(produced.expires_on.as_deref(), Some("2027-01-01"));
    let arrived = actions::find_or_create_lot_on(
        &world.handle,
        NewLot {
            sku: "ACID".into(),
            code: "E".into(),
            produced_on: None,
            expires_on: None,
        },
        Some("2026-10-02"),
    )
    .await?;
    assert_eq!(arrived.expires_on.as_deref(), Some("2027-10-02"));
    // One that says its own last day keeps it.
    let said = actions::find_or_create_lot_on(
        &world.handle,
        NewLot {
            sku: "ACID".into(),
            code: "F".into(),
            produced_on: None,
            expires_on: Some("2026-12-01".into()),
        },
        Some("2026-10-02"),
    )
    .await?;
    assert_eq!(said.expires_on.as_deref(), Some("2026-12-01"));
    Ok(())
}

/// Use, removal and alert are days before the expiry day. The expiring list
/// follows the alert: ninety days reaches December, nought reaches only today
/// (spec 178). With no alert the thirty-day window still stands.
#[tokio::test]
async fn a_product_warns_use_and_removal_days_before_its_expiry() -> Result<()> {
    use xlarge_module_stock::{actions, batches, levels};
    let world = ready().await?;
    let acid = actions::scan(&world.handle, "ACID").await?;
    let acid = acid
        .iter()
        .find(|hit| hit.what == "product")
        .expect("acid")
        .id
        .clone();
    let item = levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "id": acid, "useDays": 10, "removalDays": 5, "alertDays": 90
        }))
        .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    assert_eq!(item.use_days, Some(10));
    assert_eq!(item.removal_days, Some(5));
    assert_eq!(item.alert_days, Some(90));
    let soon = batches::expiring(&world.handle, "2026-10-02").await?;
    let codes: Vec<&str> = soon.iter().map(|row| row.code.as_str()).collect();
    assert_eq!(
        codes,
        vec!["B", "A"],
        "November and 31 December are inside ninety days"
    );
    assert_eq!(soon[0].alert_on, "2026-08-03");
    let err = levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid, "alertDays": -1 }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await
    .expect_err("before the expiry day");
    assert_eq!(err.code, "stock.expiry_days_out_of_range");
    levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid, "alertDays": 0 }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    let today_only = batches::expiring(&world.handle, "2026-10-02").await?;
    assert!(today_only.is_empty(), "nothing expires on 2 October");
    Ok(())
}

/// The books' entries waiting in the outbox, oldest first.
async fn entries_due(handle: &Handle) -> Result<Vec<xlarge_platform::books::Due>> {
    xlarge_platform::event::pending(handle)
        .await?
        .into_iter()
        .filter(|event| event.name == xlarge_platform::books::DUE)
        .map(|event| xlarge_platform::books::read(&event.payload))
        .collect()
}

#[tokio::test]
// spec 079
async fn what_goods_cost_as_they_go_to_a_customer_and_back_is_told_to_the_books() -> Result<()> {
    let world = ready().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "SALT".into(),
            name: "Sodium chloride".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let moving = |from: &str, to: &str, qty: &str, value: Option<&str>| Moving {
        sku: "SALT".into(),
        lot: None,
        from: from.into(),
        to: to.into(),
        qty: d(qty),
        unit: None,
        value: value.map(d),
        reference: None,
    };
    // Ten at 100 and ten at 140: twelve a kilogram on average.
    for value in ["100", "140"] {
        xlarge_module_stock::actions::move_stock(
            &world.handle,
            &world.keeper,
            "receipt",
            moving("SUPPLIER", "STOCK", "10", Some(value)),
            "2026-10-01",
        )
        .await?;
    }
    assert!(
        entries_due(&world.handle).await?.is_empty(),
        "a receipt by hand names no supplier: purchase's receipt is the one the books hear"
    );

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
            product: Some("SALT".into()),
            variant: None,
            description: None,
            qty: d("6"),
            unit: None,
            unit_price: Some(d("30")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    let order = orders::confirm(
        &world.ctx,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    reserve(&world, &order.row.id).await?;
    let note = delivery::ship_order(&world.ctx, &order.row.id).await?;

    let due = entries_due(&world.handle).await?;
    assert_eq!(due.len(), 1, "one entry for the note: {due:?}");
    assert_eq!(due[0].document, format!("delivery:{}", note.id));
    assert_eq!(due[0].kind, "delivery.cost");
    assert_eq!(due[0].reference, note.code);
    assert_eq!(due[0].day, "2026-10-02");
    assert_eq!(due[0].partner.as_deref(), Some(world.customer.as_str()));
    assert_eq!(due[0].amount, d("72"), "six at the average of twelve");
    let lines: Vec<(&str, Decimal, Decimal)> = due[0]
        .lines
        .iter()
        .map(|line| (line.sku.as_str(), line.qty, line.cost))
        .collect();
    assert_eq!(lines, vec![("SALT", d("6"), d("72"))]);

    // Two come back from the customer by hand, at the average; one goes out
    // by hand; a move between our own places tells nothing.
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "receipt",
        Moving {
            reference: Some("IRS-2026-0001".into()),
            ..moving("CUSTOMER", "STOCK", "2", None)
        },
        "2026-10-02",
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "issue",
        moving("STOCK", "CUSTOMER", "1", None),
        "2026-10-02",
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "issue",
        moving("STOCK", "PRODUCTION", "1", None),
        "2026-10-02",
    )
    .await?;
    let due = entries_due(&world.handle).await?;
    let told: Vec<(&str, Decimal, &str)> = due
        .iter()
        .map(|due| (due.kind.as_str(), due.amount, due.reference.as_str()))
        .collect();
    assert_eq!(
        told,
        vec![
            ("delivery.cost", d("72"), note.code.as_str()),
            ("return.cost", d("24"), "IRS-2026-0001"),
            ("delivery.cost", d("12"), "SALT"),
        ]
    );
    assert!(
        due[1].document.starts_with("stock_move:") && due[1].document != due[2].document,
        "{due:?}"
    );
    Ok(())
}

fn file_xml(value: &serde_json::Value) -> &str {
    value["printed"]["xml"].as_str().expect("the file")
}

fn marked<'a>(xml: &'a str, start: &str, end: &str) -> &'a str {
    let from = xml
        .find(start)
        .unwrap_or_else(|| panic!("missing {start} in {xml}"))
        + start.len();
    let rest = &xml[from..];
    let to = rest
        .find(end)
        .unwrap_or_else(|| panic!("missing {end} in {xml}"));
    &rest[..to]
}

/// The fiscal identity is on, so the file can read what is stored there.
async fn invoiced(world: &World) -> Result<Ctx> {
    xlarge_module_invoice::migrate(&world.handle).await?;
    xlarge_platform::entitlement::grant(&world._db, "acme", "invoice", None, None).await?;
    let grant = identity::sign_in(
        &world.handle,
        "keeper@example.com",
        "a long enough password",
    )
    .await?;
    Ctx::open(&world._db, &Store::in_memory(), "acme", &grant.token).await
}

async fn a_note(world: &World) -> Result<delivery::Delivery> {
    let order = an_order(world, "6").await?;
    reserve(world, &order.row.id).await?;
    delivery::ship_order(&world.ctx, &order.row.id).await
}

/// The file's UUID is the note's id and its number is the fiscal series.
/// Writing it twice yields the same bytes. The note's IRS number and its
/// PDF are unchanged, and a second note takes the next number.
#[tokio::test]
async fn writing_the_file_twice_gives_the_same_bytes() -> Result<()> {
    let world = ready().await?;
    let ctx = invoiced(&world).await?;
    let note = a_note(&world).await?;
    assert_eq!(note.code, "IRS-2026-0001");
    let before = delivery::sheet(&world.handle, &note.id).await?;
    let first = despatch::download(&ctx, &note.id).await?;
    let second = despatch::download(&ctx, &note.id).await?;
    let xml = file_xml(&first);
    assert_eq!(xml, file_xml(&second));
    assert_eq!(first["printed"]["filename"], "EIR2026000000001.xml");
    assert!(xml.contains(&format!("<uuid>{}</uuid>", despatch::uuid_of(&note.id))));
    assert!(xml.contains("<number>EIR2026000000001</number>"), "{xml}");
    assert!(xml.contains("<code>IRS-2026-0001</code>"), "{xml}");
    assert!(
        xml.contains("<batch>B</batch>") && xml.contains("<batch>A</batch>"),
        "{xml}"
    );
    let kept = delivery::delivery(&world.handle, &note.id).await?;
    assert_eq!(kept.code, "IRS-2026-0001");
    assert_eq!(delivery::sheet(&world.handle, &note.id).await?, before);

    let order = an_order(&world, "2").await?;
    reserve(&world, &order.row.id).await?;
    let other = delivery::ship_order(&world.ctx, &order.row.id).await?;
    let other_file = despatch::download(&ctx, &other.id).await?;
    let other_xml = file_xml(&other_file);
    assert!(
        other_xml.contains("<number>EIR2026000000002</number>"),
        "{other_xml}"
    );
    assert_eq!(file_xml(&despatch::download(&ctx, &note.id).await?), xml);
    Ok(())
}

/// The seller is the fiscal identity that is stored. The tenant's name and
/// the customer's name are not put in its place, and an ampersand is kept.
#[tokio::test]
async fn a_download_substitutes_no_seller() -> Result<()> {
    let world = ready().await?;
    let ctx = invoiced(&world).await?;
    let note = a_note(&world).await?;
    let bare = file_xml(&despatch::download(&ctx, &note.id).await?).to_string();
    let seller = marked(&bare, "<seller>", "</seller>");
    assert_eq!(marked(seller, "<legal-name>", "</legal-name>"), "");
    assert_eq!(marked(seller, "<tax-number>", "</tax-number>"), "");
    assert!(
        !seller.contains("Acme"),
        "the tenant name is not a seller: {seller}"
    );
    assert!(
        !seller.contains("Deniz Su"),
        "the customer is not a seller: {seller}"
    );
    assert!(
        bare.contains("<customer><name>Deniz Su</name></customer>"),
        "{bare}"
    );

    xlarge_module_invoice::identity::set(
        &ctx,
        serde_json::from_value(serde_json::json!({
            "legalName": "Measured & Lab",
            "taxNumber": "1234567890",
            "taxOffice": "Kadikoy",
            "address": "Ataturk Cad. 1",
            "city": "Istanbul",
        }))
        .expect("an identity"),
    )
    .await?;
    let named = file_xml(&despatch::download(&ctx, &note.id).await?).to_string();
    let seller = marked(&named, "<seller>", "</seller>");
    assert!(
        seller.contains("<legal-name>Measured &amp; Lab</legal-name>"),
        "{seller}"
    );
    assert!(
        seller.contains("<tax-number>1234567890</tax-number>"),
        "{seller}"
    );
    assert!(
        seller.contains("<tax-office>Kadikoy</tax-office>"),
        "{seller}"
    );
    assert!(
        seller.contains("<address>Ataturk Cad. 1</address>"),
        "{seller}"
    );
    assert!(seller.contains("<city>Istanbul</city>"), "{seller}");
    assert!(
        !seller.contains("Acme") && !seller.contains("Deniz Su"),
        "{seller}"
    );
    assert!(
        named.contains("<number>EIR2026000000001</number>"),
        "the number was taken once: {named}"
    );
    assert!(named.contains("<code>IRS-2026-0001</code>"), "{named}");
    let heading = delivery::sheet(&world.handle, &note.id).await?["printed"]["heading"].to_string();
    assert!(
        heading.contains("IRS-2026-0001") && !heading.contains("EIR2026"),
        "{heading}"
    );
    Ok(())
}

/// A note with no lines is refused, and the refusal takes no series number.
#[tokio::test]
async fn a_note_with_no_lines_is_refused() -> Result<()> {
    let world = ready().await?;
    let ctx = invoiced(&world).await?;
    let order = an_order(&world, "1").await?;
    let id = ids::new_id();
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('stock_delivery', $id) SET
                 code = 'IRS-2026-0099',
                 sales_order = type::record('sales_order', $order),
                 partner_name = 'Deniz Su',
                 shipped_on = '2026-10-02',
                 by = type::record('app_user', $by)",
        )
        .bind(("id", id.clone()))
        .bind(("order", order.row.id.clone()))
        .bind(("by", world.keeper.clone()))
        .await?
        .check()?;
    let err = despatch::download(&ctx, &id).await.expect_err("no lines");
    assert_eq!(err.code, "stock.despatch_needs_lines");

    let note = a_note(&world).await?;
    let file = despatch::download(&ctx, &note.id).await?;
    let xml = file_xml(&file);
    assert!(
        xml.contains("<number>EIR2026000000001</number>"),
        "a refused note took no number: {xml}"
    );
    Ok(())
}

/// What a customer may be told: nothing shipped, then all of a small order,
/// then part of one larger than the shelves (spec 178, B14).
#[tokio::test]
async fn a_customer_is_told_nothing_then_shipped_then_part_of_a_larger_order() -> Result<()> {
    let world = ready().await?;
    let missing = delivery::shipment_of(&world.handle, "no-such-order").await?;
    assert_eq!(missing.status, "none");
    assert!(missing.tracking.is_empty());

    let small = an_order(&world, "2").await?;
    let before = delivery::shipment_of(&world.handle, &small.row.id).await?;
    assert_eq!(before.status, "none");
    delivery::ship_order(&world.ctx, &small.row.id).await?;
    let after = delivery::shipment_of(&world.handle, &small.row.id).await?;
    assert_eq!(after.status, "shipped");

    let large = an_order(&world, "20").await?;
    delivery::ship_order(&world.ctx, &large.row.id).await?;
    let part = delivery::shipment_of(&world.handle, &large.row.id).await?;
    assert_eq!(part.status, "partial");
    Ok(())
}

/// Confirming holds what a stocked product has free, and a product that is
/// only its default variant — nothing received — does not make the after-hook
/// fail (spec 187). The hook is what `sales.confirm_order` runs afterwards.
async fn the_reserve_hook(world: &World, order: &str) -> Result<()> {
    let hook = xlarge_module_stock::hooks::definitions()
        .into_iter()
        .find(|hook| hook.name == "stock.reserves_a_confirmed_order")
        .expect("the hook");
    (hook.handler)(world.ctx.clone(), serde_json::json!({ "id": order }), None).await
}

#[tokio::test]
async fn confirming_reserves_stock_and_a_default_variant_with_none_on_the_shelf() -> Result<()> {
    let world = ready().await?;
    let stocked = an_order(&world, "2").await?;
    the_reserve_hook(&world, &stocked.row.id).await?;
    let held = delivery::view(&world.handle, &stocked.row.id, "2026-10-02").await?;
    assert_eq!(held.lines[0].reserved, d("2"));

    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "PLAIN".into(),
            name: "Plain bottle".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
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
            product: Some("PLAIN".into()),
            variant: None,
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, "PLAIN")
        .await?
        .expect("plain")
        .id;
    let defaults = xlarge_module_products::variants::live(&world.handle, &product, false).await?;
    assert_eq!(defaults.len(), 1, "only the default variant");
    assert!(defaults[0].is_default);
    let confirmed = orders::confirm(
        &world.ctx,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    the_reserve_hook(&world, &confirmed.row.id).await?;
    let bare = delivery::view(&world.handle, &confirmed.row.id, "2026-10-02").await?;
    assert_eq!(bare.lines[0].reserved, Decimal::ZERO);
    Ok(())
}

/// Somebody else's goods sit on the shelf and are not ours to promise
/// (spec 178). The pick list offers only what we own: two of ours beside five
/// of theirs is a list of two, and the order that asked for five is not filled
/// from the consignment.
#[tokio::test]
async fn the_pick_list_leaves_consignment_on_the_shelf() -> Result<()> {
    let world = ready().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "ONLY".into(),
            name: "Consigned drum".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, "ONLY")
        .await?
        .expect("only")
        .id;
    let owner = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "code": "CON-1",
            "name": "Consignor",
            "kind": "supplier"
        }))
        .expect("a partner"),
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "receipt",
        Moving {
            sku: "ONLY".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("2"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-02",
    )
    .await?;
    for (place, qty) in [("SUPPLIER", "-5"), ("STOCK", "5")] {
        world
            .handle
            .guarded(
                "CREATE stock_move SET
                     product = type::record('product', $product),
                     location = (SELECT VALUE id FROM stock_location WHERE code = $place LIMIT 1)[0],
                     qty = type::decimal($qty), reason = 'receipt',
                     owner = type::record('partner', $owner),
                     by = type::record('app_user', $by)",
            )
            .bind("product", &product)
            .bind("place", place)
            .bind("qty", qty)
            .bind("owner", &owner.id)
            .bind("by", &world.keeper)
            .run()
            .await?;
    }
    let held: Vec<serde_json::Value> = world
        .handle
        .conn()
        .query(
            "SELECT <string> qty AS qty,
                    IF owner = NONE THEN 'ours' ELSE 'theirs' END AS whose
             FROM stock_on_hand
             WHERE product = type::record('product', $product)
               AND location.kind = 'internal'",
        )
        .bind(("product", product))
        .await?
        .take(0)?;
    let mut whose: Vec<(String, String)> = held
        .iter()
        .map(|row| {
            (
                row["whose"].as_str().unwrap_or("").to_string(),
                row["qty"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    whose.sort();
    assert_eq!(
        whose,
        vec![("ours".into(), "2".into()), ("theirs".into(), "5".into())],
        "the shelf did not keep the two balances apart: {held:?}"
    );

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
            product: Some("ONLY".into()),
            variant: None,
            description: None,
            qty: d("5"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    let confirmed = orders::confirm(
        &world.ctx,
        At {
            id: order.row.id,
            version: order.row.version,
        },
    )
    .await?;
    let view = delivery::view(&world.handle, &confirmed.row.id, "2026-10-02").await?;
    let offered: Decimal = view.picks.iter().map(|pick| pick.qty).sum();
    assert_eq!(
        offered,
        d("2"),
        "the pick list counted consignment as ours: {:?}",
        view.picks
            .iter()
            .map(|pick| (pick.place.clone(), pick.qty))
            .collect::<Vec<_>>()
    );
    Ok(())
}

async fn internal_of(
    handle: &xlarge_platform::db::Handle,
    sku: &str,
    variant: Option<&str>,
) -> Result<Decimal> {
    let mut response = match variant {
        Some(variant) => {
            handle
                .conn()
                .query(
                    "RETURN <decimal>((SELECT math::sum(qty) AS q FROM stock_on_hand
                     WHERE product.sku = $sku AND location.kind = 'internal'
                       AND variant = type::record('product_variant', $variant)
                     GROUP ALL)[0].q ?? 0);",
                )
                .bind(("sku", sku.to_string()))
                .bind(("variant", variant.to_string()))
                .await?
        }
        None => {
            handle
                .conn()
                .query(
                    "RETURN <decimal>((SELECT math::sum(qty) AS q FROM stock_on_hand
                     WHERE product.sku = $sku AND location.kind = 'internal' AND variant = NONE
                     GROUP ALL)[0].q ?? 0);",
                )
                .bind(("sku", sku.to_string()))
                .await?
        }
    };
    let qty: Option<Decimal> = response.take(0)?;
    Ok(qty.unwrap_or_default())
}

/// A shipment of a named size takes that size off the shelf (spec 187).
/// Four of the default and two of the size: shipping the size leaves the
/// default where it was.
#[tokio::test]
async fn shipping_a_named_size_takes_that_size() -> Result<()> {
    let world = ready().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "SIZE".into(),
            name: "Sized drum".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, "SIZE")
        .await?
        .expect("the drum")
        .id;
    let size = xlarge_module_products::variants::add_attribute(
        &world.handle,
        xlarge_module_products::model::NewAttribute {
            name: "Size".into(),
            values: vec!["M".into()],
            sequence: None,
        },
    )
    .await?;
    let product_row = xlarge_module_products::actions::get(&world.handle, &product).await?;
    xlarge_module_products::variants::set_on_product(
        &world.handle,
        xlarge_module_products::model::ProductAttributes {
            id: product.clone(),
            version: product_row.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let medium = xlarge_module_products::variants::add_variant(
        &world.handle,
        xlarge_module_products::model::NewVariant {
            product: product.clone(),
            code: Some("SIZE-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: None,
            cost: None,
        },
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "receipt",
        Moving {
            sku: "SIZE".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("4"),
            unit: None,
            value: Some(d("8")),
            reference: Some("R-DEFAULT".into()),
        },
        "2026-08-01",
    )
    .await?;
    xlarge_module_stock::actions::receive_with_serials(
        &world.handle,
        &world.keeper,
        Moving {
            sku: "SIZE".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("2"),
            unit: None,
            value: Some(d("6")),
            reference: Some("R-MEDIUM".into()),
        },
        None,
        "2026-08-01",
        Some(medium.id.clone()),
    )
    .await?;
    assert_eq!(internal_of(&world.handle, "SIZE", None).await?, d("4"));
    assert_eq!(
        internal_of(&world.handle, "SIZE", Some(&medium.id)).await?,
        d("2")
    );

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
            product: Some("SIZE".into()),
            variant: Some(medium.id.clone()),
            description: None,
            qty: d("2"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    let confirmed = orders::confirm(
        &world.ctx,
        At {
            id: order.row.id,
            version: order.row.version,
        },
    )
    .await?;
    delivery::ship_order(&world.ctx, &confirmed.row.id).await?;

    #[derive(Debug, serde::Deserialize, SurrealValue)]
    struct Issued {
        variant: Option<String>,
    }
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant
             FROM stock_move
             WHERE reason = 'issue' AND qty < 0 AND product.sku = 'SIZE'",
        )
        .await?;
    let issued: Vec<Issued> = response.take(0)?;
    assert!(!issued.is_empty(), "the size never left");
    assert!(
        issued
            .iter()
            .all(|row| row.variant.as_deref() == Some(medium.id.as_str())),
        "the shipment dropped the size: {issued:?}"
    );
    assert_eq!(internal_of(&world.handle, "SIZE", None).await?, d("4"));
    assert_eq!(
        internal_of(&world.handle, "SIZE", Some(&medium.id)).await?,
        d("0")
    );
    Ok(())
}

/// A reservation is for the ordered size: stock of another size on the same
/// product is not held for it, and the schema refuses a hold that reaches it.
#[tokio::test]
async fn a_reservation_holds_only_the_ordered_size() -> Result<()> {
    let world = ready().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "SIZED".into(),
            name: "Sized drum".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, "SIZED")
        .await?
        .expect("the drum")
        .id;
    let size = xlarge_module_products::variants::add_attribute(
        &world.handle,
        xlarge_module_products::model::NewAttribute {
            name: "Size".into(),
            values: vec!["M".into()],
            sequence: None,
        },
    )
    .await?;
    let product_row = xlarge_module_products::actions::get(&world.handle, &product).await?;
    xlarge_module_products::variants::set_on_product(
        &world.handle,
        xlarge_module_products::model::ProductAttributes {
            id: product.clone(),
            version: product_row.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let medium = xlarge_module_products::variants::add_variant(
        &world.handle,
        xlarge_module_products::model::NewVariant {
            product: product.clone(),
            code: Some("SIZED-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: None,
            cost: None,
        },
    )
    .await?;
    // Only size M is on the shelf; its own default has nothing.
    xlarge_module_stock::actions::receive_with_serials(
        &world.handle,
        &world.keeper,
        Moving {
            sku: "SIZED".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("5"),
            unit: None,
            value: Some(d("10")),
            reference: Some("R-SIZED".into()),
        },
        None,
        "2026-08-01",
        Some(medium.id.clone()),
    )
    .await?;
    assert_eq!(
        internal_of(&world.handle, "SIZED", None).await?,
        Decimal::ZERO
    );
    assert_eq!(
        internal_of(&world.handle, "SIZED", Some(&medium.id)).await?,
        d("5")
    );

    // An order for the default asks for five, and its own shelf is empty.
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
            product: Some("SIZED".into()),
            variant: None,
            description: None,
            qty: d("5"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let order = orders::get(&world.ctx, &order.row.id).await?;
    let confirmed = orders::confirm(
        &world.ctx,
        At {
            id: order.row.id,
            version: order.row.version,
        },
    )
    .await?;
    let view = reserve(&world, &confirmed.row.id).await?;
    assert_eq!(
        view.lines[0].reserved,
        Decimal::ZERO,
        "the size stock was held for the default"
    );

    // A hold on the default may not reach the size shelf either.
    let err = delivery::hold(
        &world.handle,
        &confirmed.row.id,
        &view.lines[0].line,
        &product,
        None,
        d("1"),
    )
    .await
    .expect_err("the size shelf answered for the default");
    assert_eq!(err.code, "stock.over_reserved");

    // The order for the size gets it.
    let named = orders::create(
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
            id: named.row.id.clone(),
            version: None,
            panel: None,
            product: Some("SIZED".into()),
            variant: Some(medium.id.clone()),
            description: None,
            qty: d("5"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let named = orders::get(&world.ctx, &named.row.id).await?;
    let named = orders::confirm(
        &world.ctx,
        At {
            id: named.row.id,
            version: named.row.version,
        },
    )
    .await?;
    let held = reserve(&world, &named.row.id).await?;
    assert_eq!(held.lines[0].reserved, d("5"));
    Ok(())
}

/// A stocked line added after confirmation is held as soon as it is written.
#[tokio::test]
async fn a_line_added_to_a_confirmed_order_is_reserved() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "4").await?;
    the_reserve_hook(&world, &order.row.id).await?;

    let mut registry = Registry::new();
    registry.add(xlarge_module_products::actions::definitions())?;
    registry.add(xlarge_module_sales::actions::definitions())?;
    registry.add_hooks(xlarge_module_stock::hooks::definitions())?;
    registry
        .call(
            &world.ctx,
            "sales.add_order_line",
            serde_json::json!({
                "id": order.row.id,
                "product": "ACID",
                "qty": "2",
                "unitPrice": "10",
                "vatCode": "KDV20",
            }),
        )
        .await?;

    let view = delivery::view(&world.handle, &order.row.id, "2026-10-02").await?;
    let added = view
        .lines
        .iter()
        .find(|line| line.position == 3)
        .expect("the added line");
    assert_eq!(added.sku.as_deref(), Some("ACID"));
    assert_eq!(added.ordered, d("2"));
    assert_eq!(
        added.reserved,
        d("2"),
        "the line added after confirmation holds nothing"
    );
    Ok(())
}

/// A reservation row written before sizes existed carries no variant. It
/// still reads as the default size, ships its order, goes back when released
/// and goes back when the order is cancelled.
async fn a_reservation_written_before_sizes(world: &World, order: &Order, qty: &str) -> Result<()> {
    let line = order
        .lines
        .iter()
        .find(|line| line.row.product.is_some())
        .expect("a product line");
    let product = line.row.product_id.clone().expect("the product id");
    world
        .handle
        .conn()
        .query(
            "CREATE type::record(\x27stock_reservation\x27, $line) SET
                 sales_order = type::record(\x27sales_order\x27, $order),
                 product = type::record(\x27product\x27, $product),
                 qty = type::decimal($qty), at = time::now();",
        )
        .bind(("line", line.row.id.clone()))
        .bind(("order", order.row.id.clone()))
        .bind(("product", product))
        .bind(("qty", qty.to_string()))
        .await?
        .check()?;
    Ok(())
}

#[tokio::test]
async fn a_reservation_written_before_sizes_still_ships_releases_and_cancels() -> Result<()> {
    let world = ready().await?;

    // Upgrade a named size alongside the default so a missing fill is visible.
    let (_, medium) = sized_product(&world, "SIZED", "M").await?;
    receive_sized(&world, "SIZED", Some(&medium), "1", "R-M").await?;
    let named = sized_order(&world, "SIZED", Some(&medium), "1").await?;

    // It ships and lowers the shelf as a default-size hold.
    let shipped = an_order(&world, "2").await?;
    a_reservation_written_before_sizes(&world, &shipped, "2").await?;
    without_the_reservation_check(&world.handle).await?;
    a_reservation_written_before_sizes(&world, &named, "1").await?;
    apply_stock_schema_again(&world.handle).await?;
    assert_eq!(
        reserved_size(&world.handle, &named.lines[0].row.id).await?,
        Some(medium)
    );
    let view = delivery::view(&world.handle, &shipped.row.id, "2026-10-02").await?;
    assert_eq!(view.lines[0].reserved, d("2"));
    delivery::ship_order(&world.ctx, &shipped.row.id).await?;
    let after = delivery::view(&world.handle, &shipped.row.id, "2026-10-02").await?;
    assert_eq!(after.lines[0].shipped, d("2"));
    assert_eq!(after.lines[0].reserved, Decimal::ZERO);
    assert_eq!(internal_of(&world.handle, "ACID", None).await?, d("16"));

    // Releasing gives it back.
    let released = an_order(&world, "2").await?;
    a_reservation_written_before_sizes(&world, &released, "2").await?;
    delivery::release_order(&world.handle, &released.row.id).await?;
    let back = delivery::view(&world.handle, &released.row.id, "2026-10-02").await?;
    assert_eq!(back.lines[0].reserved, Decimal::ZERO);

    // Cancelling through the sales action runs the release hook.
    let cancelled = an_order(&world, "2").await?;
    a_reservation_written_before_sizes(&world, &cancelled, "2").await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_products::actions::definitions())?;
    registry.add(xlarge_module_sales::actions::definitions())?;
    registry.add_hooks(xlarge_module_stock::hooks::definitions())?;
    registry
        .call(
            &world.ctx,
            "sales.cancel_order",
            serde_json::json!({
                "id": cancelled.row.id,
                "version": cancelled.row.version,
            }),
        )
        .await?;
    let gone = delivery::view(&world.handle, &cancelled.row.id, "2026-10-02").await?;
    assert_eq!(gone.lines[0].reserved, Decimal::ZERO);
    Ok(())
}

/// A stocked product with one size, its default variant and the size id.
async fn sized_product(world: &World, sku: &str, size_code: &str) -> Result<(String, String)> {
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: sku.into(),
            name: format!("Sized {sku}"),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&world.handle, sku)
        .await?
        .expect("the sized product")
        .id;
    let size = xlarge_module_products::variants::add_attribute(
        &world.handle,
        xlarge_module_products::model::NewAttribute {
            name: format!("Size {sku}"),
            values: vec![size_code.into()],
            sequence: None,
        },
    )
    .await?;
    let row = xlarge_module_products::actions::get(&world.handle, &product).await?;
    xlarge_module_products::variants::set_on_product(
        &world.handle,
        xlarge_module_products::model::ProductAttributes {
            id: product.clone(),
            version: row.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let variant = xlarge_module_products::variants::add_variant(
        &world.handle,
        xlarge_module_products::model::NewVariant {
            product: product.clone(),
            code: Some(format!("{sku}-{size_code}")),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: None,
            cost: None,
        },
    )
    .await?;
    Ok((product, variant.id))
}

async fn receive_sized(
    world: &World,
    sku: &str,
    variant: Option<&str>,
    qty: &str,
    reference: &str,
) -> Result<()> {
    xlarge_module_stock::actions::receive_with_serials(
        &world.handle,
        &world.keeper,
        Moving {
            sku: sku.into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d(qty),
            unit: None,
            value: Some(d("10")),
            reference: Some(reference.into()),
        },
        None,
        "2026-08-01",
        variant.map(str::to_string),
    )
    .await?;
    Ok(())
}

/// A confirmed order for one stocked line, written by the sales actions as
/// the main path writes it.
async fn sized_order(world: &World, sku: &str, variant: Option<&str>, qty: &str) -> Result<Order> {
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
            product: Some(sku.into()),
            variant: variant.map(str::to_string),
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

/// Schema 49 had no variant in the shelf check, so a row as it stored it is
/// written with the check out of the way; applying this schema restores it.
async fn without_the_reservation_check(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query("REMOVE EVENT stock_reservation_within_the_shelves ON TABLE stock_reservation;")
        .await?
        .check()?;
    Ok(())
}

async fn a_reservation_without_a_size(
    handle: &Handle,
    line: &str,
    order: &str,
    product: &str,
    qty: &str,
) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE type::record('stock_reservation', $line) SET
                 sales_order = type::record('sales_order', $order),
                 product = type::record('product', $product),
                 qty = type::decimal($qty), at = time::now();",
        )
        .bind(("line", line.to_string()))
        .bind(("order", order.to_string()))
        .bind(("product", product.to_string()))
        .bind(("qty", qty.to_string()))
        .await?
        .check()?;
    Ok(())
}

async fn apply_stock_schema_again(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query("UPDATE _schema_version:stock SET fingerprint = NONE;")
        .await?
        .check()?;
    xlarge_module_stock::migrate(handle).await?;
    Ok(())
}

async fn reserved_size(handle: &Handle, line: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE IF variant = NONE THEN NONE ELSE record::id(variant) END
             FROM type::record('stock_reservation', $line)",
        )
        .bind(("line", line.to_string()))
        .await?;
    let sizes: Vec<Option<String>> = response.take(0)?;
    Ok(sizes.into_iter().next().expect("a reservation row"))
}

async fn reserved_qty(handle: &Handle, line: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE qty FROM type::record('stock_reservation', $line)")
        .bind(("line", line.to_string()))
        .await?;
    let qtys: Vec<Decimal> = response.take(0)?;
    Ok(qtys.into_iter().next().expect("a reservation row"))
}

#[derive(Debug, PartialEq, serde::Deserialize, SurrealValue)]
struct ReservationSnapshot {
    id: String,
    sales_order: String,
    product: String,
    variant: Option<String>,
    qty: Decimal,
    at: String,
}

async fn reservations(handle: &Handle) -> Result<Vec<ReservationSnapshot>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(sales_order) AS sales_order,
                    record::id(product) AS product,
                    IF variant = NONE THEN NONE ELSE record::id(variant) END AS variant,
                    qty, <string> at AS at
             FROM stock_reservation ORDER BY id",
        )
        .await?;
    response.take(0).map_err(Into::into)
}

/// A reservation row a workspace carried from schema 49: its order line names
/// a size and the row has none. Applying this schema gives it that size, so
/// another order cannot hold the same goods, a second hold on it succeeds,
/// and applying again changes nothing.
#[tokio::test]
async fn a_sized_reservation_written_before_sizes_is_given_its_size() -> Result<()> {
    let world = ready().await?;
    let (product, medium) = sized_product(&world, "SIZED", "M").await?;
    receive_sized(&world, "SIZED", Some(&medium), "5", "R-1").await?;
    let first = sized_order(&world, "SIZED", Some(&medium), "3").await?;
    let line = first.lines[0].row.id.clone();
    without_the_reservation_check(&world.handle).await?;
    a_reservation_without_a_size(&world.handle, &line, &first.row.id, &product, "3").await?;

    apply_stock_schema_again(&world.handle).await?;
    assert_eq!(
        reserved_size(&world.handle, &line).await?,
        Some(medium.clone()),
        "the reservation written before sizes did not take the size its line names"
    );

    // Another order asks for three of the same size: only two are free.
    let second = sized_order(&world, "SIZED", Some(&medium), "3").await?;
    let second_line = second.lines[0].row.id.clone();
    let err = delivery::hold(
        &world.handle,
        &second.row.id,
        &second_line,
        &product,
        Some(&medium),
        d("3"),
    )
    .await
    .expect_err("the same goods were promised twice");
    assert_eq!(err.code, "stock.over_reserved");

    // More arrives, and a second hold on the same line succeeds.
    receive_sized(&world, "SIZED", Some(&medium), "3", "R-2").await?;
    delivery::hold(
        &world.handle,
        &first.row.id,
        &line,
        &product,
        Some(&medium),
        d("3"),
    )
    .await?;
    assert_eq!(reserved_qty(&world.handle, &line).await?, d("6"));
    assert_eq!(
        reserved_size(&world.handle, &line).await?,
        Some(medium.clone())
    );

    // Applying the schema again changes nothing.
    let before = reservations(&world.handle).await?;
    apply_stock_schema_again(&world.handle).await?;
    assert_eq!(reservations(&world.handle).await?, before);
    Ok(())
}

/// A sized reservation row from schema 49 still ships, releases and cancels
/// after the schema gives it its size.
#[tokio::test]
async fn a_sized_reservation_written_before_sizes_still_ships_releases_and_cancels() -> Result<()> {
    let world = ready().await?;
    let (product, medium) = sized_product(&world, "SIZED", "M").await?;
    receive_sized(&world, "SIZED", Some(&medium), "5", "R-1").await?;
    let shipped = sized_order(&world, "SIZED", Some(&medium), "2").await?;
    let released = sized_order(&world, "SIZED", Some(&medium), "2").await?;
    let cancelled = sized_order(&world, "SIZED", Some(&medium), "2").await?;
    let shipped_line = shipped.lines[0].row.id.clone();
    let released_line = released.lines[0].row.id.clone();
    let cancelled_line = cancelled.lines[0].row.id.clone();
    without_the_reservation_check(&world.handle).await?;
    for (line, order) in [
        (&shipped_line, &shipped),
        (&released_line, &released),
        (&cancelled_line, &cancelled),
    ] {
        a_reservation_without_a_size(&world.handle, line, &order.row.id, &product, "2").await?;
    }

    apply_stock_schema_again(&world.handle).await?;
    for line in [&shipped_line, &released_line, &cancelled_line] {
        assert_eq!(
            reserved_size(&world.handle, line).await?,
            Some(medium.clone())
        );
    }

    delivery::ship_order(&world.ctx, &shipped.row.id).await?;
    let after = delivery::view(&world.handle, &shipped.row.id, "2026-10-02").await?;
    assert_eq!(after.lines[0].shipped, d("2"));
    assert_eq!(after.lines[0].reserved, Decimal::ZERO);
    assert_eq!(
        internal_of(&world.handle, "SIZED", None).await?,
        Decimal::ZERO
    );
    assert_eq!(
        internal_of(&world.handle, "SIZED", Some(&medium)).await?,
        d("3")
    );

    delivery::release_order(&world.handle, &released.row.id).await?;
    let back = delivery::view(&world.handle, &released.row.id, "2026-10-02").await?;
    assert_eq!(back.lines[0].reserved, Decimal::ZERO);
    assert_eq!(
        reserved_size(&world.handle, &released_line).await?,
        Some(medium.clone())
    );

    let mut registry = Registry::new();
    registry.add(xlarge_module_products::actions::definitions())?;
    registry.add(xlarge_module_sales::actions::definitions())?;
    registry.add_hooks(xlarge_module_stock::hooks::definitions())?;
    registry
        .call(
            &world.ctx,
            "sales.cancel_order",
            serde_json::json!({
                "id": cancelled.row.id,
                "version": cancelled.row.version,
            }),
        )
        .await?;
    let gone = delivery::view(&world.handle, &cancelled.row.id, "2026-10-02").await?;
    assert_eq!(gone.lines[0].reserved, Decimal::ZERO);
    assert_eq!(
        reserved_size(&world.handle, &cancelled_line).await?,
        Some(medium.clone())
    );
    Ok(())
}

/// A default-size row, a kit row, a row whose line is gone and a row whose
/// size is gone are left as they are, and applying twice changes nothing.
#[tokio::test]
async fn the_size_fill_leaves_default_kit_and_missing_rows_unchanged() -> Result<()> {
    let world = ready().await?;
    let (product, medium) = sized_product(&world, "SIZED", "M").await?;
    receive_sized(&world, "SIZED", Some(&medium), "5", "R-1").await?;
    let plain = sized_order(&world, "SIZED", None, "2").await?;
    let plain_line = plain.lines[0].row.id.clone();
    let sized = sized_order(&world, "SIZED", Some(&medium), "1").await?;
    let sized_line = sized.lines[0].row.id.clone();
    let acid = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("acid")
        .id;
    let (vanishing_product, vanishing_size) = sized_product(&world, "VANISH", "M").await?;
    let vanishing = sized_order(&world, "VANISH", Some(&vanishing_size), "1").await?;
    let vanishing_line = vanishing.lines[0].row.id.clone();
    // The size no longer exists, as an old workspace could have after a
    // variant was removed before variants were kept.
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT product_variant_is_kept ON product_variant;
             DELETE type::record('product_variant', $variant);",
        )
        .bind(("variant", vanishing_size.clone()))
        .await?
        .check()?;

    without_the_reservation_check(&world.handle).await?;
    a_reservation_without_a_size(&world.handle, &plain_line, &plain.row.id, &product, "1").await?;
    let kit_line = format!("{sized_line}-kit-{acid}");
    a_reservation_without_a_size(&world.handle, &kit_line, &plain.row.id, &acid, "1").await?;
    let gone_line = "01goneoldreservation000000";
    a_reservation_without_a_size(&world.handle, gone_line, &plain.row.id, &acid, "1").await?;
    a_reservation_without_a_size(
        &world.handle,
        &vanishing_line,
        &vanishing.row.id,
        &vanishing_product,
        "1",
    )
    .await?;

    // Only the real order line next to its kit component should change.
    a_reservation_without_a_size(&world.handle, &sized_line, &sized.row.id, &product, "1").await?;
    let mut before = reservations(&world.handle).await?;
    before
        .iter_mut()
        .find(|row| row.id == sized_line)
        .expect("the sized line")
        .variant = Some(medium);
    apply_stock_schema_again(&world.handle).await?;
    assert_eq!(reserved_size(&world.handle, &plain_line).await?, None);
    assert_eq!(reserved_size(&world.handle, &kit_line).await?, None);
    assert_eq!(reserved_size(&world.handle, gone_line).await?, None);
    assert_eq!(reserved_size(&world.handle, &vanishing_line).await?, None);
    assert_eq!(
        reservations(&world.handle).await?,
        before,
        "a default, kit, gone-line or gone-size row changed"
    );
    apply_stock_schema_again(&world.handle).await?;
    assert_eq!(reservations(&world.handle).await?, before);
    Ok(())
}

/// The fill moves the size on an old row without raising the quantity check,
/// even when that size has no shelf behind it.
#[tokio::test]
async fn the_size_fill_does_not_raise_the_quantity_check() -> Result<()> {
    let world = ready().await?;
    let (product, medium) = sized_product(&world, "SIZED", "M").await?;
    // Only the default shelf has goods; the order line names size M.
    receive_sized(&world, "SIZED", None, "5", "R-DEFAULT").await?;
    let order = sized_order(&world, "SIZED", Some(&medium), "5").await?;
    let line = order.lines[0].row.id.clone();
    without_the_reservation_check(&world.handle).await?;
    a_reservation_without_a_size(&world.handle, &line, &order.row.id, &product, "5").await?;

    apply_stock_schema_again(&world.handle).await?;
    assert_eq!(
        reserved_size(&world.handle, &line).await?,
        Some(medium.clone())
    );
    assert_eq!(reserved_qty(&world.handle, &line).await?, d("5"));
    assert_eq!(internal_of(&world.handle, "SIZED", None).await?, d("5"));
    assert_eq!(
        internal_of(&world.handle, "SIZED", Some(&medium)).await?,
        Decimal::ZERO
    );
    Ok(())
}

/// The order is cancelled while its goods are being shipped, after the last
/// look at it: no note is written for it, and no number is taken.
#[tokio::test]
async fn an_order_cancelled_while_it_ships_has_no_note() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "2").await?;
    delivery::reserve_order(&world.handle, &order.row.id, "2026-10-02").await?;
    let turn = xlarge_platform::series::hold(&world.handle).await;
    let (shipped, cancelled) =
        tokio::join!(delivery::ship_order(&world.ctx, &order.row.id), async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            let cancelled = orders::cancel(
                &world.ctx,
                At {
                    id: order.row.id.clone(),
                    version: order.row.version,
                },
            )
            .await;
            drop(turn);
            cancelled
        });
    cancelled?;
    let refused = shipped.expect_err("a cancelled order");
    assert_eq!(refused.code, "stock.order_not_confirmed");
    let next = an_order(&world, "1").await?;
    delivery::reserve_order(&world.handle, &next.row.id, "2026-10-02").await?;
    let note = delivery::ship_order(&world.ctx, &next.row.id).await?;
    assert!(note.code.ends_with("0001"), "{}", note.code);
    Ok(())
}

#[tokio::test]
async fn late_documents_keep_the_shipping_year() -> Result<()> {
    let world = ready().await?;
    let ctx = invoiced(&world).await?;
    let note = a_note(&world).await?;
    world
        ._db
        .set_clock(Clock::fixed("2026-12-31T21:30:00Z").expect("instant"));
    let first = despatch::download(&ctx, &note.id).await?;
    assert_eq!(first["printed"]["filename"], "EIR2026000000001.xml");
    Ok(())
}

#[tokio::test]
async fn goods_day_delivery_uses_the_requested_day() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "1").await?;
    world.ctx.db().advance_days(1);
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let result = registry
        .call(
            &world.ctx,
            "stock.ship_order",
            serde_json::json!({"order":order.row.id, "movedOn":"2026-10-02"}),
        )
        .await?;
    assert_eq!(result["shippedOn"], "2026-10-02");
    Ok(())
}

#[tokio::test]
async fn goods_day_delivery_cannot_spend_another_orders_reservation() -> Result<()> {
    let world = ready().await?;
    let first = an_order(&world, "18").await?;
    reserve(&world, &first.row.id).await?;
    let second = an_order(&world, "1").await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let err=registry.call(&world.ctx,"stock.ship_line",serde_json::json!({
        "line":second.lines[0].row.id,"lot":"A","from":"STOCK","qty":"1","movedOn":"2026-10-01"
    })).await.expect_err("the first order holds everything");
    assert_eq!(err.code, "stock.over_reserved");
    Ok(())
}

#[tokio::test]
async fn goods_day_shortage_today_names_the_day_and_product() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "6").await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let err = registry.call(&world.ctx, "stock.ship_line", serde_json::json!({
        "line":order.lines[0].row.id,"lot":"A","from":"STOCK","qty":"6","movedOn":"2026-10-01"
    })).await.expect_err("only five in this batch");
    assert_eq!(err.code, "stock.negative_on_day");
    assert!(format!("{err:?}").contains("ACID"));
    assert!(format!("{err:?}").contains("2026-10-02"));
    assert!(err.params["place"].contains("STOCK"));
    Ok(())
}

#[tokio::test]
async fn goods_day_removal_checks_expiry_on_the_shipping_day() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "1").await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    registry.call(&world.ctx, "stock.ship_line", serde_json::json!({
        "line":order.lines[0].row.id,"lot":"C","from":"STOCK","qty":"1","movedOn":"2026-08-31"
    })).await?;
    Ok(())
}

#[tokio::test]
async fn goods_day_own_hold_survives_scrap() -> Result<()> {
    let world = ready().await?;
    let first = an_order(&world, "9").await?;
    let second = an_order(&world, "9").await?;
    for order in [&first, &second] {
        reserve(&world, &order.row.id).await?;
    }
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "scrap",
        Moving {
            sku: "ACID".into(),
            lot: Some("B".into()),
            from: "STOCK".into(),
            to: "SCRAP".into(),
            qty: d("2"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-02",
    )
    .await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    registry
        .call(
            &world.ctx,
            "stock.ship_line",
            serde_json::json!({
                "line":first.lines[0].row.id,"lot":"A","from":"STOCK","qty":"5"
            }),
        )
        .await?;
    Ok(())
}

#[tokio::test]
async fn goods_day_partial_hold() -> Result<()> {
    let world = with_lot_c("2026-12-01", "2").await?;
    let a = an_order(&world, "6").await?;
    let b = an_order(&world, "8").await?;
    reserve(&world, &a.row.id).await?;
    let offer = reserve(&world, &b.row.id).await?;
    assert!(offer.partly_held);
    assert_eq!(offer.lines[0].reserved, d("4"));
    assert_eq!(offer.picks.iter().map(|p| p.qty).sum::<Decimal>(), d("4"));
    delivery::ship_order(&world.ctx, &b.row.id).await?;
    let left = delivery::view(&world.handle, &b.row.id, "2026-10-02").await?;
    assert_eq!(left.lines[0].to_ship, d("4"));
    assert!(left.all_held);
    assert!(!left.shippable);
    delivery::ship_order(&world.ctx, &a.row.id).await?;
    Ok(())
}

/// Eight that may be shipped, all held for one order, and four that may not:
/// the four are not free, so nobody else takes four of the eight.
async fn only_the_good_ones_are_free(world: &World) -> Result<()> {
    let a = an_order(world, "8").await?;
    let b = an_order(world, "4").await?;
    let held = reserve(world, &a.row.id).await?;
    assert_eq!(held.lines[0].reserved, d("8"));
    let offer = delivery::view(&world.handle, &b.row.id, "2026-10-02").await?;
    assert!(offer.picks.is_empty(), "{:?}", offer.picks);
    assert!(offer.all_held);
    let offer = reserve(world, &b.row.id).await?;
    assert_eq!(offer.lines[0].reserved, Decimal::ZERO);
    assert!(offer.picks.is_empty(), "{:?}", offer.picks);
    let err = delivery::ship_order(&world.ctx, &b.row.id)
        .await
        .expect_err("all of it is held");
    assert_eq!(err.code, "stock.all_held");
    // Nor by hand, from the batch the first order waits for.
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let by_hand =
        |line: &str, qty: &str| serde_json::json!({"line":line,"lot":"A","from":"STOCK","qty":qty});
    let err = registry
        .call(
            &world.ctx,
            "stock.ship_line",
            by_hand(&b.lines[0].row.id, "1"),
        )
        .await
        .expect_err("held for the first order");
    assert_eq!(err.code, "stock.over_reserved");
    assert_eq!(err.params["free"], "0");
    let note = delivery::ship_order(&world.ctx, &a.row.id).await?;
    assert_eq!(
        note.lines.iter().map(|line| line.qty).sum::<Decimal>(),
        d("8")
    );
    Ok(())
}

#[tokio::test]
async fn goods_day_expired_batches_are_not_free() -> Result<()> {
    only_the_good_ones_are_free(&with_lot_c("2026-09-01", "4").await?).await
}

/// What the list of goods on hand says of one product: on hand, held and free.
async fn on_the_list(world: &World, sku: &str) -> Result<[Decimal; 3]> {
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::levels::definitions())?;
    let rows = registry
        .call(
            &world.ctx,
            "stock.levels",
            serde_json::json!({ "sku": sku }),
        )
        .await?;
    Ok(["onHand", "held", "free"].map(|key| d(rows[0][key].as_str().expect("a number"))))
}

/// What a shop may tell a customer is there of one product.
async fn told_a_customer(world: &World, sku: &str) -> Result<Decimal> {
    let product = xlarge_module_products::published::by_sku(&world.handle, sku)
        .await?
        .expect("the product")
        .id;
    let there = xlarge_module_stock::published::for_sale(
        &world.handle,
        identity::DEFAULT_COMPANY,
        std::slice::from_ref(&product),
        &world.ctx.today().to_string(),
    )
    .await?;
    Ok(there.of(&product))
}

/// What the list calls free is what an order then holds: a batch past its last
/// day or its removal day is on hand and not free, and a batch is good on its
/// last day.
#[tokio::test]
async fn what_the_list_calls_free_is_what_an_order_can_hold() -> Result<()> {
    for (expiry, removal, free) in [
        ("2026-10-01", None, "8"),
        ("2026-10-02", None, "12"),
        ("2026-10-20", None, "12"),
        ("2026-10-20", Some(20), "8"),
    ] {
        let world = with_lot_c(expiry, "4").await?;
        if let Some(days) = removal {
            removal_days(&world, days).await?;
        }
        let case = format!("{expiry} {removal:?}");
        let listed = on_the_list(&world, "ACID").await?;
        assert_eq!(listed, [d("12"), d("0"), d(free)], "{case}");
        assert_eq!(told_a_customer(&world, "ACID").await?, d(free), "{case}");
        let order = an_order(&world, "100").await?;
        let held = reserve(&world, &order.row.id).await?;
        assert_eq!(held.lines[0].reserved, d(free), "{case}");
        let listed = on_the_list(&world, "ACID").await?;
        assert_eq!(listed, [d("12"), d(free), d("0")], "{case}");
    }
    Ok(())
}

/// The day is the workspace's own. An hour before midnight in Istanbul the
/// batch may still be sold; half an hour after it may not, and it is still the
/// day before in London. Goods held before that day leave nothing free, not
/// less than nothing.
#[tokio::test]
async fn a_batch_stops_being_free_at_the_workspace_s_own_midnight() -> Result<()> {
    let world = with_lot_c("2026-10-01", "4").await?;
    let at = |instant: &str| {
        world
            ._db
            .set_clock(Clock::fixed(instant).expect("an instant"))
    };
    at("2026-10-01T20:00:00Z");
    assert_eq!(on_the_list(&world, "ACID").await?[2], d("12"));
    let order = an_order(&world, "10").await?;
    reserve(&world, &order.row.id).await?;
    assert_eq!(on_the_list(&world, "ACID").await?[2], d("2"));
    at("2026-10-01T21:30:00Z");
    assert_eq!(
        on_the_list(&world, "ACID").await?,
        [d("12"), d("10"), d("0")]
    );
    Ok(())
}

/// A size is held for and sold as itself: one whose held batch has passed its
/// day takes nothing from what is free of another.
#[tokio::test]
async fn a_size_past_its_day_takes_nothing_from_what_is_free_of_another() -> Result<()> {
    let world = ready().await?;
    let (_, medium) = sized_product(&world, "SIZED", "M").await?;
    receive_sized(&world, "SIZED", None, "3", "R-DEFAULT").await?;
    xlarge_module_stock::actions::find_or_create_lot(
        &world.handle,
        NewLot {
            sku: "SIZED".into(),
            code: "M-1".into(),
            produced_on: None,
            expires_on: Some("2026-10-02".into()),
        },
    )
    .await?;
    xlarge_module_stock::actions::receive_with_serials(
        &world.handle,
        &world.keeper,
        Moving {
            sku: "SIZED".into(),
            lot: Some("M-1".into()),
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("5"),
            unit: None,
            value: Some(d("10")),
            reference: Some("R-M".into()),
        },
        None,
        "2026-08-01",
        Some(medium.clone()),
    )
    .await?;
    assert_eq!(
        on_the_list(&world, "SIZED").await?,
        [d("8"), d("0"), d("8")]
    );
    let order = sized_order(&world, "SIZED", Some(&medium), "9").await?;
    let held = reserve(&world, &order.row.id).await?;
    assert_eq!(held.lines[0].reserved, d("5"));
    assert_eq!(
        on_the_list(&world, "SIZED").await?,
        [d("8"), d("5"), d("3")]
    );
    world
        ._db
        .set_clock(Clock::fixed("2026-10-03T09:00:00Z").expect("an instant"));
    assert_eq!(
        on_the_list(&world, "SIZED").await?,
        [d("8"), d("5"), d("3")]
    );
    Ok(())
}

/// A batch past its removal day is not shipped either.
#[tokio::test]
async fn goods_day_batches_past_removal_are_not_free() -> Result<()> {
    let world = with_lot_c("2026-10-20", "4").await?;
    removal_days(&world, 20).await?;
    only_the_good_ones_are_free(&world).await
}

#[tokio::test]
async fn goods_day_two_shippers() -> Result<()> {
    let world = with_lot_c("2026-12-01", "2").await?;
    move_b_to_far(&world).await?;
    let a = an_order(&world, "6").await?;
    let b = an_order(&world, "8").await?;
    reserve(&world, &a.row.id).await?;
    reserve(&world, &b.row.id).await?;
    let (one, two) = tokio::join!(
        delivery::ship_order(&world.ctx, &a.row.id),
        delivery::ship_order(&world.ctx, &b.row.id)
    );
    one?;
    two?;
    for (id, qty) in [(&a.row.id, "6"), (&b.row.id, "4")] {
        assert_eq!(
            delivery::view(&world.handle, id, "2026-10-02").await?.lines[0].shipped,
            d(qty)
        );
    }
    Ok(())
}

#[tokio::test]
async fn goods_day_all_held_still_sends_serial() -> Result<()> {
    use xlarge_module_stock::{actions, model::KeepingBySerial};
    let world = with_lot_c("2026-12-01", "2").await?;
    let a = an_order(&world, "10").await?;
    reserve(&world, &a.row.id).await?;
    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "PUMP".into(),
            name: "Pump".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    actions::keep_by_serial(
        &world.handle,
        KeepingBySerial {
            sku: "PUMP".into(),
            serials: true,
        },
    )
    .await?;
    actions::receive_with_serials(
        &world.handle,
        &world.keeper,
        Moving {
            sku: "PUMP".into(),
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("1"),
            unit: None,
            lot: None,
            value: None,
            reference: None,
        },
        Some("S1".into()),
        "2026-10-02",
        None,
    )
    .await?;
    let b = order_with(&world, "8", "PUMP").await?;
    let view = reserve(&world, &b.row.id).await?;
    assert_eq!(view.picks.len(), 1);
    assert_eq!(view.picks[0].lot.as_deref(), Some("S1"));
    delivery::ship_order(&world.ctx, &b.row.id).await?;
    let left = delivery::view(&world.handle, &b.row.id, "2026-10-02").await?;
    assert_eq!(left.lines[1].shipped, d("1"));
    assert!(left.all_held);
    assert!(!left.shippable);
    Ok(())
}

#[tokio::test]
async fn goods_day_night_repairs_daily_totals() -> Result<()> {
    let world = ready().await?;
    let h = &world.handle;
    let day = world.ctx.today().date;
    let before = xlarge_module_stock::worth::on_day(h, day, "UTC").await?;
    assert_eq!(before[0].qty, d("18"));
    h.conn()
        .query(
            "UPDATE stock_day SET days = $bad WHERE company = company:the AND product.sku = 'ACID'",
        )
        .bind((
            "bad",
            r#"{"2026-08-01":{"qty":"2","value":"0","fifo":"0","unvalued":"0"}}"#,
        ))
        .await?
        .check()?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    for repaired in [1, 0] {
        let report = registry
            .call(&world.ctx, "stock.tell_low", serde_json::json!({}))
            .await?;
        assert_eq!(report["rebuilt"], repaired);
        assert_eq!(
            xlarge_module_stock::worth::on_day(h, day, "UTC").await?,
            before
        );
    }
    let logged:Vec<String>=h.conn().query("SELECT VALUE after.sku FROM audit WHERE action='stock.rebuilt_days' AND after.company='the'").await?.take(0)?;
    assert_eq!(logged, ["ACID"]);
    Ok(())
}

/// The comparison of the night fails on one product and says so. The others
/// are compared, and the managers are told what is low all the same.
#[tokio::test]
async fn goods_day_a_failed_comparison_still_tells_what_is_low() -> Result<()> {
    use xlarge_module_stock::levels;
    let world = ready().await?;
    let all = levels::levels(&world.handle, None, "2026-10-02").await?;
    let acid = all.iter().find(|level| level.sku == "ACID").expect("acid");
    levels::set_item(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "id": acid.id, "reorderPoint": "20" }))
            .expect("a setting"),
        "2026-10-02",
    )
    .await?;
    for sku in ["AAA", "ZZZ"] {
        xlarge_module_products::actions::create(
            &world.handle,
            xlarge_module_products::model::NewRecord {
                sku: sku.into(),
                name: sku.into(),
                barcode: None,
                customs_code: None,
                unit: "KG".into(),
                kind: None,
            },
        )
        .await?;
        xlarge_module_stock::actions::move_stock(
            &world.handle,
            &world.keeper,
            "receipt",
            Moving {
                sku: sku.into(),
                lot: None,
                from: "SUPPLIER".into(),
                to: "STOCK".into(),
                qty: d("5"),
                unit: None,
                value: None,
                reference: None,
            },
            "2026-10-01",
        )
        .await?;
    }
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT stopped_here ON TABLE stock_day WHEN $after.product.sku = 'ACID'
             THEN { THROW '{\"code\":\"stock.value_task_failed\"}' };",
        )
        .await?
        .check()?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let failed = registry
        .call(&world.ctx, "stock.tell_low", serde_json::json!({}))
        .await
        .expect_err("the comparison cannot be kept");
    assert_eq!(failed.code, "stock.value_task_failed");
    let compared: Vec<String> = world
        .handle
        .conn()
        .query(
            "RETURN array::sort(SELECT VALUE product.sku FROM stock_day
                 WHERE company = company:the);",
        )
        .await?
        .take(0)?;
    assert_eq!(compared, ["AAA", "ZZZ"]);
    let told: Vec<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE params.sku FROM notification
             WHERE code = 'stock.alert.below_reorder_point'",
        )
        .await?
        .take(0)?;
    assert_eq!(told, ["ACID"]);
    Ok(())
}

async fn move_b_to_far(world: &World) -> Result<()> {
    xlarge_module_stock::actions::add_location(
        &world.handle,
        NewLocation {
            code: "FAR".into(),
            name: "Far".into(),
            kind: "internal".into(),
            issues_to_work: false,
            parent: Some("STOCK".into()),
        },
    )
    .await?;
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "transfer",
        Moving {
            sku: "ACID".into(),
            lot: Some("B".into()),
            from: "STOCK".into(),
            to: "FAR".into(),
            qty: d("3"),
            unit: None,
            value: None,
            reference: None,
        },
        "2026-10-02",
    )
    .await?;

    Ok(())
}

#[tokio::test]
async fn goods_day_moved_batch_names_current_shelf() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world, "2").await?;
    move_b_to_far(&world).await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_stock::actions::definitions())?;
    let err=registry.call(&world.ctx,"stock.ship_line",serde_json::json!({
        "line":order.lines[0].row.id,"lot":"B","from":"STOCK","qty":"2","movedOn":"2026-10-01"
    })).await.expect_err("the batch moved to another shelf");
    assert_eq!(err.params["sku"], "ACID");
    assert!(err.params["place"].contains("FAR"));
    Ok(())
}
