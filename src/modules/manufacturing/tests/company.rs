//! Manufacturing configuration and orders stay inside their company (spec 199).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_manufacturing::making;
use xlarge_module_manufacturing::model::{At, Completing, NewOrder, OrderFilter};
use xlarge_module_manufacturing::planning;
use xlarge_module_stock::reorder;
use xlarge_module_stock::warehouses::{self, NewWarehouse};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    _db: Db,
    handle: Handle,
    a: Ctx,
    b: Ctx,
    multi: Ctx,
}

struct Filled {
    centre: String,
    bill: String,
    order: String,
}

async fn open_again(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    open_again(db, handle, email).await
}

async fn ready() -> Result<World> {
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
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_manufacturing::migrate(&handle).await?;
    xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(json!({ "sku": "WIDGET", "name": "Widget", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    let owner = person(&db, &handle, "owner@example.com").await?;
    let owner_id = owner.principal().user.clone();
    let session = owner.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &owner_id,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &owner_id, "the").await?;
    let multi = open_again(&db, &handle, "owner@example.com").await?;
    let a = person(&db, &handle, "a@example.com").await?;
    let b = person(&db, &handle, "b@example.com").await?;
    identity::add_company_member(&handle, "the", &a.principal().user).await?;
    identity::add_company_member(&handle, "south", &b.principal().user).await?;
    let b = open_again(&db, &handle, "b@example.com").await?;
    warehouses::add_warehouse(
        b.handle(),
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
    let a = open_again(&db, &handle, "a@example.com").await?;
    Ok(World {
        _db: db,
        handle,
        a,
        b,
        multi,
    })
}

async fn fill(ctx: &Ctx, code: &str) -> Result<Filled> {
    let centre = making::add_centre(
        ctx.handle(),
        serde_json::from_value(
            json!({ "code": code, "name": format!("Centre {code}"), "rate": "10" }),
        )
        .expect("a centre"),
    )
    .await?;
    let bill = making::add_bill(
        ctx.handle(),
        serde_json::from_value(json!({ "product": "WIDGET", "name": format!("Bill {code}") }))
            .expect("a bill"),
    )
    .await?;
    let order = making::make(
        ctx,
        NewOrder {
            bill: bill.id.clone(),
            qty: Decimal::ONE,
            planned_on: None,
            shelf: None,
            note: None,
        },
    )
    .await?;
    Ok(Filled {
        centre: centre.id,
        bill: bill.id,
        order: order.id,
    })
}

#[tokio::test]
async fn shelves_bills_centres_and_orders_stop_at_the_company_wall() -> Result<()> {
    let world = ready().await?;
    let a = fill(&world.a, "SAME").await?;
    let b = fill(&world.b, "SAME").await?;
    assert_eq!(
        making::order_row(world.a.handle(), &a.order).await?.company,
        "the"
    );
    assert_eq!(
        making::order_row(world.b.handle(), &b.order).await?.company,
        "south"
    );
    assert_eq!(
        making::order_row(world.a.handle(), &a.order).await?.code,
        making::order_row(world.b.handle(), &b.order).await?.code
    );
    assert_eq!(
        making::orders(
            world.a.handle(),
            Page::default(),
            OrderFilter { state: None }
        )
        .await?
        .rows
        .len(),
        1
    );
    assert!(making::order_row(world.a.handle(), &b.order).await.is_err());
    assert!(making::bill_row(world.a.handle(), &b.bill).await.is_err());
    assert!(making::centre(world.a.handle(), &b.centre).await.is_err());
    assert!(
        making::confirm(
            &world.a,
            At {
                id: b.order.clone(),
                version: 1
            }
        )
        .await
        .is_err()
    );
    assert!(
        making::complete(
            &world.a,
            Completing {
                id: b.order.clone(),
                version: 1,
                scrap: None,
                operator: None,
                team: None,
                lot: None,
                expires_on: None,
                picks: None,
            },
        )
        .await
        .is_err()
    );
    assert!(
        making::unbuild(
            &world.a,
            At {
                id: b.order.clone(),
                version: 1
            }
        )
        .await
        .is_err()
    );
    assert!(
        making::make(
            &world.a,
            NewOrder {
                bill: b.bill.clone(),
                qty: Decimal::ONE,
                planned_on: None,
                shelf: Some("SOUTH-STOCK".into()),
                note: None
            },
        )
        .await
        .is_err()
    );
    assert_eq!(
        making::order_row(world.multi.handle(), &b.order)
            .await?
            .company,
        "south"
    );

    let reading = world.a.handle().company_read();
    reading
        .conn()
        .query("UPDATE type::record('mfg_order', $id) SET note = 'Raw', version = version + 1")
        .bind(("id", b.order.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let raw = reading
        .conn()
        .query("CREATE mfg_order SET company = company:south, code = 'RAW', bill = type::record('mfg_bill', $bill), product = type::record('product', $product), sku = 'WIDGET', qty = 1dec, shelf = 'SOUTH-STOCK', state = 'draft'")
        .bind(("bill", b.bill.clone()))
        .bind(("product", "WIDGET"))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map_err(AppError::from));
    match raw {
        Ok(mut response) => {
            let created: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
            assert!(created.is_empty());
        }
        Err(err) => assert_eq!(err.code, "db.invalid_value"),
    }
    let mut stored = world
        .handle
        .conn()
        .query("SELECT VALUE id FROM mfg_order WHERE code = 'RAW'")
        .await
        .map_err(AppError::from)?;
    let stored: Vec<serde_json::Value> = stored.take(0).map_err(AppError::from)?;
    assert!(stored.is_empty());
    assert!(
        making::order_row(world.b.handle(), &b.order)
            .await?
            .note
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn old_manufacturing_rows_migrate_to_the_first_company() -> Result<()> {
    let world = ready().await?;
    let made = fill(&world.a, "OLD").await?;
    for table in ["mfg_centre", "mfg_bill", "mfg_order"] {
        world
            .handle
            .conn()
            .query(format!("UPDATE {table} SET company = NONE, version = version + 1; REMOVE FIELD company ON {table};"))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:manufacturing SET fingerprint = NONE")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_manufacturing::migrate(&world.handle).await?;
    assert_eq!(
        making::order_row(world.a.handle(), &made.order)
            .await?
            .company,
        "the"
    );
    assert_eq!(
        making::bill_row(world.a.handle(), &made.bill)
            .await?
            .company,
        "the"
    );
    assert_eq!(
        making::centre(world.a.handle(), &made.centre)
            .await?
            .company,
        "the"
    );
    assert!(
        making::order_row(world.b.handle(), &made.order)
            .await
            .is_err()
    );
    Ok(())
}

/// The owner, who is in both companies, with this one open.
async fn owner_in(world: &World, company: &str) -> Result<Ctx> {
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let open = async || Ctx::open(&world._db, &Store::in_memory(), "acme", &grant.token).await;
    let owner = open().await?;
    let session = owner.principal().session.clone().expect("a session");
    identity::set_current_company(&world.handle, &session, &owner.principal().user, company)
        .await?;
    open().await
}

/// A workspace that plans what it buys as well: a product with a reorder point
/// of thirty, twenty on the first company's shelves and two on south's.
async fn two_that_plan() -> Result<(World, Ctx, Ctx)> {
    let world = ready().await?;
    xlarge_module_purchase::migrate(&world.handle).await?;
    for module in ["purchase", "manufacturing", "stock"] {
        xlarge_platform::entitlement::grant(&world._db, "acme", module, None, None).await?;
    }
    let first = owner_in(&world, "the").await?;
    let south = owner_in(&world, "south").await?;
    let glove = xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "GLOVE", "name": "Glove", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    let widget = xlarge_module_products::published::by_sku(&world.handle, "WIDGET")
        .await?
        .expect("a product");
    for id in [&glove.id, &widget.id] {
        xlarge_module_stock::levels::set_item(
            &world.handle,
            serde_json::from_value(json!({ "id": id, "reorderPoint": "30" })).expect("a setting"),
            "2026-10-02",
        )
        .await?;
    }
    for (who, to, qty) in [(&first, "STOCK", 20), (&south, "SOUTH-STOCK", 2)] {
        xlarge_module_stock::published::receive(
            who.handle(),
            who.actor(),
            xlarge_module_stock::published::Receiving {
                sku: "GLOVE".into(),
                lot: None,
                produced_on: None,
                expires_on: None,
                to: to.into(),
                qty: Decimal::from(qty),
                unit: None,
                value: Decimal::from(qty),
                reference: format!("R-{to}"),
                rate: None,
                variant: None,
            },
            "2026-12-01",
        )
        .await?;
    }
    Ok((world, first, south))
}

/// What the plan says of a product to somebody with this company open: on
/// hand, on order, needed and suggested. Nothing when it is not suggested.
async fn planned(who: &Ctx, sku: &str) -> Result<Option<[i64; 4]>> {
    use rust_decimal::prelude::ToPrimitive;
    Ok(planning::suggestions(who)
        .await?
        .into_iter()
        .find(|one| one.plan.sku == sku)
        .map(|one| {
            [one.plan.on_hand, one.on_order, one.need, one.suggested]
                .map(|qty| qty.to_i64().expect("a whole number"))
        }))
}

/// What the replenishment report of the company open asks for.
async fn reported(who: &Ctx) -> Result<Vec<(String, Decimal)>> {
    Ok(reorder::report(who.handle())
        .await?
        .into_iter()
        .map(|row| (row.sku, row.suggested))
        .collect())
}

/// Somebody of both companies plans the one they have open: its shelves
/// against its minimum, less what is on order for it.
#[tokio::test]
async fn a_company_s_need_is_weighed_against_its_own_shelves_and_orders() -> Result<()> {
    let (world, first, south) = two_that_plan().await?;
    reorder::set_rule(
        south.handle(),
        serde_json::from_value(json!({ "sku": "GLOVE", "minQty": "10", "maxQty": "40" }))
            .expect("a rule"),
    )
    .await?;
    assert_eq!(planned(&first, "GLOVE").await?, Some([20, 0, 10, 10]));
    assert!(reported(&first).await?.is_empty(), "the first has no rule");
    assert_eq!(planned(&south, "GLOVE").await?, Some([2, 0, 28, 38]));
    assert_eq!(
        reported(&south).await?,
        [("GLOVE".to_string(), Decimal::from(38))]
    );
    // Somebody of one company alone is told the same.
    let of_first = open_again(&world._db, &world.handle, "a@example.com").await?;
    let of_south = open_again(&world._db, &world.handle, "b@example.com").await?;
    assert_eq!(planned(&of_first, "GLOVE").await?, Some([20, 0, 10, 10]));
    assert_eq!(planned(&of_south, "GLOVE").await?, Some([2, 0, 28, 38]));

    // Five ordered for south are on order for south, and for nobody else.
    let maker = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "name": "Maker", "kind": "supplier" })).expect("a partner"),
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "CREATE purchase_order:one SET company = company:south, code = 'SAS-1',
                 partner = type::record('partner', $maker), currency = 'TRY',
                 created_by = type::record('app_user', $by);
             CREATE purchase_order_line SET purchase_order = purchase_order:one, position = 1,
                 product = (SELECT VALUE id FROM product WHERE sku = 'GLOVE')[0],
                 description = 'Glove', qty = 5dec, unit_price = 1dec, vat_code = 'KDV20A',
                 vat_rate = 20dec;",
        )
        .bind(("by", south.principal().user.clone()))
        .bind(("maker", maker.id))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    assert_eq!(planned(&first, "GLOVE").await?, Some([20, 0, 10, 10]));
    assert_eq!(planned(&south, "GLOVE").await?, Some([2, 5, 23, 33]));

    // Three asked for by the first wait for the first.
    let three = Decimal::from(3);
    xlarge_module_purchase::published::raise_request(&first, "GLOVE", three, None, None).await?;
    assert_eq!(planned(&first, "GLOVE").await?, Some([20, 3, 7, 7]));
    assert_eq!(planned(&south, "GLOVE").await?, Some([2, 5, 23, 33]));

    // South's safety stock and multiple are south's.
    let settings = json!({ "id": "GLOVE", "safety": "4", "multiple": "50" });
    planning::set_plan(&south, serde_json::from_value(settings).expect("settings")).await?;
    assert_eq!(planned(&first, "GLOVE").await?, Some([20, 3, 7, 7]));
    assert_eq!(planned(&south, "GLOVE").await?, Some([2, 5, 27, 50]));
    let kept = planning::plans(&first).await?;
    let glove = kept.iter().find(|plan| plan.sku == "GLOVE").expect("kept");
    assert_eq!((glove.safety, glove.version), (Decimal::ZERO, 0));
    Ok(())
}

/// Each company makes the product by its own bill, and what one is making is
/// not on order for the other.
#[tokio::test]
async fn a_suggestion_is_made_by_the_bill_of_the_company_open() -> Result<()> {
    let (_world, first, south) = two_that_plan().await?;
    let bill = async |who: &Ctx| {
        let input = json!({ "product": "WIDGET", "name": "Widget" });
        making::add_bill(who.handle(), serde_json::from_value(input).expect("a bill")).await
    };
    bill(&south).await?;
    let source = async |who: &Ctx| -> Result<String> {
        let kept = planning::plans(who).await?;
        let widget = kept.into_iter().find(|plan| plan.sku == "WIDGET");
        Ok(widget.expect("kept").source)
    };
    assert_eq!(source(&south).await?, "make");
    assert_eq!(source(&first).await?, "buy", "the first has no bill of it");
    bill(&first).await?;
    assert_eq!(planned(&first, "WIDGET").await?, Some([0, 0, 30, 30]));
    let converted = planning::convert(&south, "WIDGET").await?;
    assert_eq!(converted.kind, "order");
    assert_eq!(planned(&south, "WIDGET").await?, None);
    assert_eq!(planned(&first, "WIDGET").await?, Some([0, 0, 30, 30]));
    let made = making::orders(south.handle(), Page::default(), OrderFilter { state: None }).await?;
    assert_eq!(made.rows.len(), 1);
    assert_eq!(
        making::order_row(south.handle(), &made.rows[0].id)
            .await?
            .company,
        "south"
    );
    Ok(())
}

/// What the operations cost, and the same put back when the goods are taken
/// apart, are told to the books of the order's company.
#[tokio::test]
async fn the_books_are_told_the_order_s_company() -> Result<()> {
    let (world, first, south) = two_that_plan().await?;
    // Each order is ended by somebody who has the other company open.
    for (maker, ending, company) in [(&first, &south, "the"), (&south, &first, "south")] {
        let hand = maker.handle();
        making::add_centre(
            hand,
            serde_json::from_value(json!({ "code": "FILL", "name": "Filling", "rate": "60" }))
                .expect("a centre"),
        )
        .await?;
        let bill = making::add_bill(
            hand,
            serde_json::from_value(json!({ "product": "WIDGET", "name": "By hand" }))
                .expect("a bill"),
        )
        .await?;
        let part = json!({ "id": bill.id, "version": bill.version, "product": "GLOVE",
                           "qty": "1" });
        let bill = making::add_part(hand, serde_json::from_value(part).expect("a part")).await?;
        let step = json!({ "id": bill.row.id, "version": bill.row.version, "name": "Fill",
                           "centre": "FILL", "minutes": "30" });
        let bill = making::add_step(hand, serde_json::from_value(step).expect("a step")).await?;
        let order = json!({ "bill": bill.row.id, "qty": "1" });
        let order = making::make(maker, serde_json::from_value(order).expect("an order")).await?;
        let at = |version: i64| At {
            id: order.id.clone(),
            version,
        };
        let order = making::confirm(maker, at(order.version)).await?;
        let order = making::step(maker, at(order.version), &["confirmed"], "in_progress").await?;
        let done = json!({ "id": order.id, "version": order.version });
        let done =
            making::complete(ending, serde_json::from_value(done).expect("a completion")).await?;
        let apart = making::unbuild(ending, at(done.row.version)).await?;
        let mut told = world
            .handle
            .conn()
            .query(
                "SELECT VALUE string::concat(payload.company ?? 'nobody', ' ', payload.kind)
                 FROM _outbox WHERE name = 'books.entry_due'
                     AND payload.document IN $documents",
            )
            .bind((
                "documents",
                [
                    format!("mfg_order:{}", order.id),
                    format!("mfg_unbuild:{}", apart.id),
                ],
            ))
            .await
            .map_err(AppError::from)?;
        let mut told: Vec<String> = told.take(0).map_err(AppError::from)?;
        told.sort();
        assert_eq!(
            told,
            [
                format!("{company} production.conversion"),
                format!("{company} production.conversion_back"),
            ]
        );
    }
    Ok(())
}

/// The production place is one for both companies and their orders carry the
/// same number: each takes its own apart, with its own batch, and goods the
/// other has there do not stand in for its own.
#[tokio::test]
async fn an_order_comes_apart_into_what_its_own_company_used() -> Result<()> {
    let (world, first, south) = two_that_plan().await?;
    xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "DYE", "name": "Dye", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    let mut made = Vec::new();
    for (maker, shelf, lot) in [(&first, "STOCK", "L-1"), (&south, "SOUTH-STOCK", "L-2")] {
        let hand = maker.handle();
        let by = maker.actor();
        xlarge_module_stock::published::receive(
            hand,
            by,
            xlarge_module_stock::published::Receiving {
                sku: "DYE".into(),
                lot: Some(lot.into()),
                produced_on: None,
                expires_on: None,
                to: shelf.into(),
                qty: Decimal::ONE,
                unit: None,
                value: Decimal::ONE,
                reference: format!("R-{lot}"),
                rate: None,
                variant: None,
            },
            "2026-12-01",
        )
        .await?;
        let bill = json!({ "product": "WIDGET", "name": "By hand" });
        let bill = making::add_bill(hand, serde_json::from_value(bill).expect("a bill")).await?;
        let mut version = bill.version;
        for sku in ["GLOVE", "DYE"] {
            let part = json!({ "id": bill.id, "version": version, "product": sku, "qty": "1" });
            version = making::add_part(hand, serde_json::from_value(part).expect("a part"))
                .await?
                .row
                .version;
        }
        let order = json!({ "bill": bill.id, "qty": "1" });
        let order = making::make(maker, serde_json::from_value(order).expect("an order")).await?;
        let at = |version: i64| At {
            id: order.id.clone(),
            version,
        };
        let order = making::confirm(maker, at(order.version)).await?;
        let order = making::step(maker, at(order.version), &["confirmed"], "in_progress").await?;
        let done = json!({ "id": order.id, "version": order.version,
                           "picks": format!("DYE={lot}") });
        let done = serde_json::from_value(done).expect("a completion");
        made.push(making::complete(maker, done).await?.row);
    }
    assert_eq!(made[0].code, made[1].code, "each company numbers from one");

    // The first took its glove back by hand. South's is still there.
    xlarge_module_stock::actions::move_stock(
        first.handle(),
        first.actor(),
        "transfer",
        xlarge_module_stock::model::Moving {
            sku: "GLOVE".into(),
            lot: None,
            from: "PRODUCTION".into(),
            to: "STOCK".into(),
            qty: Decimal::ONE,
            unit: None,
            value: None,
            reference: None,
        },
        "2026-12-02",
    )
    .await?;
    let apart = |order: &xlarge_module_manufacturing::model::OrderRow| At {
        id: order.id.clone(),
        version: order.version,
    };
    let refused = making::unbuild(&first, apart(&made[0]))
        .await
        .expect_err("its glove is not in production");
    assert_eq!(refused.code, "manufacturing.unbuild_lots");
    let south_s = making::unbuild(&south, apart(&made[1])).await?;
    let lots: Vec<_> = south_s
        .returned
        .iter()
        .map(|line| (line.sku.as_str(), line.lot.as_deref()))
        .collect();
    assert_eq!(lots, [("GLOVE", None), ("DYE", Some("L-2"))]);
    let there =
        xlarge_module_stock::published::qty_of(&world.handle, "DYE", "SOUTH-STOCK", Some("L-2"));
    assert_eq!(there.await?, Decimal::ONE);

    // Somebody of the first company alone reads no quantity of south's on
    // the batch's card; the owner of both does.
    let mut lot = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM stock_lot WHERE code = 'L-2'")
        .await?;
    let lot: Vec<String> = lot.take(0)?;
    let card = async |who: &Ctx| {
        xlarge_module_stock::batches::batch(who.handle(), &lot[0], "2026-12-02").await
    };
    assert_eq!(card(&world.a).await?.on_hand, Decimal::ZERO);
    assert_eq!(card(&first).await?.on_hand, Decimal::ONE);
    Ok(())
}
