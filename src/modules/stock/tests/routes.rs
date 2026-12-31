//! Routes, procurement and backorders (spec 181). The plan itself is tested
//! without a database, beside the function. These prove the storage: a
//! three-step sale opens three linked transfers, a quality receipt walks the
//! goods onto the shelf, a make-to-order sale stores a request, and a short
//! validation either opens a backorder or cancels the rest.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_module_sales::model::{At, LineChange, NewLine};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_module_stock::fulfil::Fulfil;
use xlarge_module_stock::model::Moving;
use xlarge_module_stock::routes;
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
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn count_of(rows: &[serde_json::Value]) -> i64 {
    rows.first()
        .and_then(|row| row.get("count"))
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0)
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
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    for (sku, name, kind) in [
        ("ACID", "Sulphuric acid", "stocked"),
        ("BASE", "Caustic soda", "stocked"),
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
    Ok(World {
        _db: db,
        ctx,
        handle,
        customer,
        keeper: keeper.id,
    })
}

/// A confirmed order. A service line is included so a route that picked it
/// would show up as a second line.
async fn sell(world: &World, lines: &[(&str, &str)]) -> Result<String> {
    sold_by(world, &world.ctx, lines).await
}

async fn sold_by(world: &World, seller: &Ctx, lines: &[(&str, &str)]) -> Result<String> {
    let order = orders::create(
        seller,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    for (sku, qty) in lines {
        orders::add_line(
            seller,
            NewLine {
                id: order.row.id.clone(),
                version: None,
                panel: None,
                product: Some((*sku).to_string()),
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
    let order = orders::get(seller, &order.row.id).await?;
    let confirmed = orders::confirm(
        seller,
        At {
            id: order.row.id.clone(),
            version: order.row.version,
        },
    )
    .await?;
    Ok(confirmed.row.id)
}

async fn product_id(world: &World, sku: &str) -> Result<String> {
    Ok(
        xlarge_module_products::published::by_sku(&world.handle, sku)
            .await?
            .expect("the product")
            .id,
    )
}

async fn on_hand(world: &World, sku: &str, place: &str) -> Result<Decimal> {
    let id = product_id(world, sku).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE qty FROM stock_on_hand
             WHERE product = type::record('product', $product) AND location.code = $place",
        )
        .bind(("product", id))
        .bind(("place", place.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<Decimal> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(rows.into_iter().sum())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Hop {
    place: String,
    qty: Decimal,
    reason: String,
}

async fn hops(world: &World, sku: &str) -> Result<Vec<(String, String, Decimal)>> {
    let id = product_id(world, sku).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT location.code AS place, qty, reason FROM stock_move
             WHERE product = type::record('product', $product)",
        )
        .bind(("product", id))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<Hop> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let mut seen: Vec<_> = rows
        .into_iter()
        .map(|row| (row.place, row.reason, row.qty))
        .collect();
    seen.sort();
    Ok(seen)
}

#[tokio::test]
async fn a_three_step_sale_opens_pick_pack_and_ship() -> Result<()> {
    let world = world().await?;
    routes::set_flow(&world.handle, "ANA", 1, 3, false).await?;
    let rules = routes::rules_of(&world.handle, "ANA").await?;
    let delivery: Vec<_> = rules
        .iter()
        .filter(|rule| rule.route == "DELIVERY")
        .map(|rule| {
            (
                rule.sequence,
                rule.operation.as_str(),
                rule.source.as_str(),
                rule.destination.as_str(),
            )
        })
        .collect();
    assert_eq!(
        delivery,
        vec![
            (1, "pick", "STOCK", "ANA-PACK"),
            (2, "pack", "ANA-PACK", "ANA-OUT"),
            (3, "ship", "ANA-OUT", "CUSTOMER"),
        ]
    );
    let id = sell(&world, &[("ACID", "6"), ("VISIT", "1")]).await?;
    routes::after_confirm(&world.handle, &id).await?;
    let pickings = routes::pickings_of(&world.handle, &id).await?;
    assert_eq!(pickings.len(), 3);
    let acid = product_id(&world, "ACID").await?;
    for (picking, operation, source, destination) in [
        (&pickings[0], "pick", "STOCK", "ANA-PACK"),
        (&pickings[1], "pack", "ANA-PACK", "ANA-OUT"),
        (&pickings[2], "ship", "ANA-OUT", "CUSTOMER"),
    ] {
        assert_eq!(picking.operation, operation);
        assert_eq!(picking.source, source);
        assert_eq!(picking.destination, destination);
        assert_eq!(picking.state, "draft");
        assert_eq!(picking.origin, id);
        let lines = routes::lines_of(&world.handle, &picking.id).await?;
        assert_eq!(lines.len(), 1, "a service is not a line");
        assert_eq!(lines[0].product, acid);
        assert_eq!(lines[0].qty, d("6"));
        assert_eq!(lines[0].done, Decimal::ZERO);
    }
    assert!(
        routes::procurements_of(&world.handle, &id)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_one_step_sale_adds_no_picking() -> Result<()> {
    let world = world().await?;
    let id = sell(&world, &[("ACID", "6")]).await?;
    routes::after_confirm(&world.handle, &id).await?;
    assert!(routes::pickings_of(&world.handle, &id).await?.is_empty());
    assert!(
        routes::procurements_of(&world.handle, &id)
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_quality_receipt_moves_input_then_quality_then_stock() -> Result<()> {
    let world = world().await?;
    routes::set_flow(&world.handle, "ANA", 2, 1, true).await?;
    let rules = routes::rules_of(&world.handle, "ANA").await?;
    let receipt: Vec<_> = rules
        .iter()
        .filter(|rule| rule.route == "RECEIPT")
        .map(|rule| {
            (
                rule.operation.as_str(),
                rule.source.as_str(),
                rule.destination.as_str(),
            )
        })
        .collect();
    assert_eq!(
        receipt,
        vec![
            ("receive", "SUPPLIER", "ANA-INPUT"),
            ("quality", "ANA-INPUT", "ANA-QUALITY"),
            ("store", "ANA-QUALITY", "STOCK"),
        ]
    );
    routes::receive_in(&world.handle, &world.keeper, "ACID", d("10"), "2026-10-02").await?;
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("10"));
    assert_eq!(on_hand(&world, "ACID", "ANA-INPUT").await?, Decimal::ZERO);
    assert_eq!(on_hand(&world, "ACID", "ANA-QUALITY").await?, Decimal::ZERO);
    assert_eq!(
        hops(&world, "ACID").await?,
        vec![
            ("ANA-INPUT".into(), "receipt".into(), d("10")),
            ("ANA-INPUT".into(), "transfer".into(), d("-10")),
            ("ANA-QUALITY".into(), "transfer".into(), d("-10")),
            ("ANA-QUALITY".into(), "transfer".into(), d("10")),
            ("STOCK".into(), "transfer".into(), d("10")),
            ("SUPPLIER".into(), "receipt".into(), d("-10")),
        ]
    );
    Ok(())
}

#[tokio::test]
async fn a_make_to_order_sale_stores_a_request_and_no_picking() -> Result<()> {
    let world = world().await?;
    routes::set_flow(&world.handle, "ANA", 1, 3, false).await?;
    routes::set_supply(&world.handle, "ACID", "purchase").await?;
    routes::set_supply(&world.handle, "BASE", "manufacture").await?;
    let id = sell(&world, &[("ACID", "4"), ("BASE", "2"), ("VISIT", "1")]).await?;
    routes::after_confirm(&world.handle, &id).await?;
    assert!(
        routes::pickings_of(&world.handle, &id).await?.is_empty(),
        "make to order is not picked from the shelf"
    );
    let mut requests = routes::procurements_of(&world.handle, &id).await?;
    requests.sort_by(|left, right| left.kind.cmp(&right.kind));
    let acid = product_id(&world, "ACID").await?;
    let base = product_id(&world, "BASE").await?;
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].kind, "manufacture");
    assert_eq!(requests[0].product, base);
    assert_eq!(requests[0].qty, d("2"));
    assert_eq!(requests[0].state, "open");
    assert_eq!(requests[0].origin, id);
    assert_eq!(requests[1].kind, "purchase");
    assert_eq!(requests[1].product, acid);
    assert_eq!(requests[1].qty, d("4"));
    Ok(())
}

/// Answers a code for one kind and nothing for the other, and counts asks.
struct Script {
    purchase: Option<String>,
    manufacture: Option<String>,
    asked: AtomicUsize,
}

impl Fulfil for Script {
    fn fulfil<'a>(
        &'a self,
        _ctx: &'a Ctx,
        kind: &'a str,
        _product: &'a str,
        _qty: Decimal,
        _origin: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let kind = kind.to_string();
        let purchase = self.purchase.clone();
        let manufacture = self.manufacture.clone();
        Box::pin(async move {
            Ok(match kind.as_str() {
                "purchase" => purchase,
                "manufacture" => manufacture,
                _ => None,
            })
        })
    }
}

#[tokio::test]
async fn the_procurements_screen_lists_what_a_sale_asked_for_and_hands_one_on() -> Result<()> {
    let world = world().await?;
    routes::set_supply(&world.handle, "ACID", "purchase").await?;
    let id = sell(&world, &[("ACID", "4")]).await?;
    routes::after_confirm(&world.handle, &id).await?;

    let listed = routes::procurements(&world.handle, Some("open")).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(
        routes::procurements(&world.handle, None).await?.len(),
        1,
        "no filter lists it too"
    );
    assert_eq!(listed[0].sku, "ACID");
    assert_eq!(listed[0].product_name, "Sulphuric acid");
    assert_eq!(listed[0].qty, d("4"));
    assert_eq!(listed[0].state, "open");
    assert_eq!(listed[0].origin, id);
    assert!(
        !listed[0].origin_code.is_empty(),
        "the source order's code is shown"
    );
    assert!(listed[0].open);

    // A port that takes nothing leaves it open and says so.
    let none = Script {
        purchase: None,
        manufacture: None,
        asked: AtomicUsize::new(0),
    };
    let left = xlarge_module_stock::fulfil::one_with(&world.ctx, &listed[0].id, &none).await;
    assert!(left.is_err(), "a request nobody takes stays open");
    assert_eq!(
        routes::procurement_of(&world.handle, &listed[0].id)
            .await?
            .state,
        "open"
    );

    let taken = Script {
        purchase: Some("TALEP-1".into()),
        manufacture: None,
        asked: AtomicUsize::new(0),
    };
    let done = xlarge_module_stock::fulfil::one_with(&world.ctx, &listed[0].id, &taken).await?;
    assert_eq!(done.state, "done");
    assert!(!done.open);
    assert_eq!(taken.asked.load(Ordering::SeqCst), 1);

    // It is not asked a second time.
    let again = xlarge_module_stock::fulfil::one_with(&world.ctx, &listed[0].id, &taken).await;
    assert!(again.is_err(), "a done request is not handed on again");
    assert_eq!(taken.asked.load(Ordering::SeqCst), 1);
    assert!(
        routes::procurements(&world.handle, Some("open"))
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn an_open_request_closes_only_when_the_port_takes_it() -> Result<()> {
    let world = world().await?;
    routes::set_supply(&world.handle, "ACID", "purchase").await?;
    routes::set_supply(&world.handle, "BASE", "manufacture").await?;
    let id = sell(&world, &[("ACID", "4"), ("BASE", "2")]).await?;
    routes::after_confirm(&world.handle, &id).await?;
    // The host has not wired this test, so both requests stay open.
    xlarge_module_stock::fulfil::open(&world.ctx, &id).await?;
    let parked = routes::procurements_of(&world.handle, &id).await?;
    assert_eq!(parked.len(), 2);
    assert!(parked.iter().all(|row| row.state == "open"));

    let none = Script {
        purchase: None,
        manufacture: None,
        asked: AtomicUsize::new(0),
    };
    xlarge_module_stock::fulfil::open_with(&world.ctx, &id, &none).await?;
    assert_eq!(none.asked.load(Ordering::SeqCst), 2);
    assert!(
        routes::procurements_of(&world.handle, &id)
            .await?
            .iter()
            .all(|row| row.state == "open")
    );

    let purchase_only = Script {
        purchase: Some("TALEP-1".into()),
        manufacture: None,
        asked: AtomicUsize::new(0),
    };
    xlarge_module_stock::fulfil::open_with(&world.ctx, &id, &purchase_only).await?;
    assert_eq!(purchase_only.asked.load(Ordering::SeqCst), 2);
    let mid = routes::procurements_of(&world.handle, &id).await?;
    assert_eq!(mid.len(), 2, "taking a request does not write a second one");
    assert_eq!(state_of(&mid, "purchase"), "done");
    assert_eq!(state_of(&mid, "manufacture"), "open");

    // The closed purchase is not asked again.
    xlarge_module_stock::fulfil::open_with(&world.ctx, &id, &purchase_only).await?;
    assert_eq!(purchase_only.asked.load(Ordering::SeqCst), 3);
    assert_eq!(
        state_of(
            &routes::procurements_of(&world.handle, &id).await?,
            "manufacture"
        ),
        "open"
    );

    let both = Script {
        purchase: Some("TALEP-1".into()),
        manufacture: Some("URT-1".into()),
        asked: AtomicUsize::new(0),
    };
    xlarge_module_stock::fulfil::open_with(&world.ctx, &id, &both).await?;
    assert_eq!(both.asked.load(Ordering::SeqCst), 1);
    let done = routes::procurements_of(&world.handle, &id).await?;
    assert_eq!(done.len(), 2);
    assert!(done.iter().all(|row| row.state == "done"));
    xlarge_module_stock::fulfil::open_with(&world.ctx, &id, &both).await?;
    assert_eq!(
        both.asked.load(Ordering::SeqCst),
        1,
        "a done request is not asked again"
    );
    Ok(())
}

fn state_of(rows: &[xlarge_module_stock::routes::Procurement], kind: &str) -> String {
    rows.iter()
        .find(|row| row.kind == kind)
        .map(|row| row.state.clone())
        .unwrap_or_else(|| "missing".into())
}

async fn stocked(world: &World) -> Result<()> {
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "receipt",
        Moving {
            sku: "ACID".into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("10"),
            unit: None,
            value: Some(d("2500")),
            reference: None,
        },
        "2026-10-02",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_short_validation_opens_a_backorder_for_the_rest() -> Result<()> {
    let world = world().await?;
    stocked(&world).await?;
    let picking = routes::open_picking(
        &world.handle,
        "SHORT",
        "ship",
        "STOCK",
        "CUSTOMER",
        "ACID",
        d("10"),
    )
    .await?;
    let done = routes::validate(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        &picking.id,
        d("4"),
        Some("backorder"),
    )
    .await?;
    assert_eq!(done.state, "done");
    let lines = routes::lines_of(&world.handle, &picking.id).await?;
    assert_eq!(lines[0].qty, d("10"));
    assert_eq!(lines[0].done, d("4"));
    let mut opened = routes::pickings_of(&world.handle, "SHORT").await?;
    opened.retain(|row| row.id != picking.id);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].backorder_of.as_deref(), Some(picking.id.as_str()));
    assert_eq!(opened[0].state, "draft");
    assert_eq!(opened[0].source, "STOCK");
    assert_eq!(opened[0].destination, "CUSTOMER");
    let rest = routes::lines_of(&world.handle, &opened[0].id).await?;
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].qty, d("6"));
    assert_eq!(rest[0].done, Decimal::ZERO);
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("6"));
    Ok(())
}

#[tokio::test]
async fn cancelling_the_rest_finishes_the_transfer() -> Result<()> {
    let world = world().await?;
    stocked(&world).await?;
    let picking = routes::open_picking(
        &world.handle,
        "REST",
        "ship",
        "STOCK",
        "CUSTOMER",
        "ACID",
        d("10"),
    )
    .await?;
    let done = routes::validate(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        &picking.id,
        d("4"),
        Some("cancel"),
    )
    .await?;
    assert_eq!(done.state, "done");
    assert_eq!(routes::pickings_of(&world.handle, "REST").await?.len(), 1);
    let lines = routes::lines_of(&world.handle, &picking.id).await?;
    assert_eq!(lines[0].done, d("4"));
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("6"));
    Ok(())
}

#[tokio::test]
async fn a_short_validation_without_an_answer_writes_nothing() -> Result<()> {
    let world = world().await?;
    stocked(&world).await?;
    let picking = routes::open_picking(
        &world.handle,
        "ASK",
        "ship",
        "STOCK",
        "CUSTOMER",
        "ACID",
        d("10"),
    )
    .await?;
    let too_much = routes::validate(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        &picking.id,
        d("11"),
        None,
    )
    .await
    .expect_err("more than the line");
    assert_eq!(too_much.code, "stock.picking_too_much");
    let short = routes::validate(
        &world.handle,
        &world.keeper,
        "2026-10-02",
        &picking.id,
        d("4"),
        None,
    )
    .await
    .expect_err("the rest was not decided");
    assert_eq!(short.code, "stock.picking_short");
    assert_eq!(short.field.as_deref(), Some("rest"));
    let still = routes::pickings_of(&world.handle, "ASK").await?;
    assert_eq!(still.len(), 1);
    assert_eq!(still[0].state, "draft");
    let lines = routes::lines_of(&world.handle, &picking.id).await?;
    assert_eq!(lines[0].done, Decimal::ZERO);
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("10"));
    Ok(())
}

/// Two people validate the same picking at the same moment: its goods move
/// once, and the one who came second is told it is closed.
#[tokio::test]
async fn two_validations_at_once_move_the_goods_once() -> Result<()> {
    let world = world().await?;
    stocked(&world).await?;
    let picking = routes::open_picking(
        &world.handle,
        "TWICE",
        "ship",
        "STOCK",
        "CUSTOMER",
        "ACID",
        d("4"),
    )
    .await?;
    let validating = || {
        routes::validate(
            &world.handle,
            &world.keeper,
            "2026-10-02",
            &picking.id,
            d("4"),
            None,
        )
    };
    let (one, two) = tokio::join!(validating(), validating());
    let refused: Vec<AppError> = [one, two].into_iter().filter_map(Result::err).collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].code, "stock.picking_closed");
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("6"));
    let lines = routes::lines_of(&world.handle, &picking.id).await?;
    assert_eq!(lines[0].done, d("4"));
    Ok(())
}

/// A picking of two lines whose second line the shelf cannot give is refused
/// whole: the first line's goods stay where they were, and validating it again
/// once the shelf has both moves each line once.
#[tokio::test]
async fn a_validation_refused_half_way_moves_nothing_and_then_moves_once() -> Result<()> {
    let world = world().await?;
    routes::set_flow(&world.handle, "ANA", 1, 3, false).await?;
    let id = sell(&world, &[("ACID", "6"), ("BASE", "3")]).await?;
    routes::after_confirm(&world.handle, &id).await?;
    let pick = routes::pickings_of(&world.handle, &id).await?.remove(0);
    assert_eq!(pick.operation, "pick");
    let lines = routes::lines_of(&world.handle, &pick.id).await?;
    assert_eq!(lines.len(), 2);
    // The shelf has the goods of the line moved first and none of the other's.
    let (first, second) = if lines[0].product == product_id(&world, "ACID").await? {
        ("ACID", "BASE")
    } else {
        ("BASE", "ACID")
    };
    let validating = || {
        routes::validate(
            &world.handle,
            &world.keeper,
            "2026-10-02",
            &pick.id,
            d("9"),
            None,
        )
    };
    received(&world, first).await?;
    let refused = validating()
        .await
        .expect_err("the second line is not on the shelf");
    assert_eq!(refused.code, "stock.would_go_negative");
    assert_eq!(on_hand(&world, first, "STOCK").await?, d("10"));
    assert_eq!(on_hand(&world, first, "ANA-PACK").await?, Decimal::ZERO);
    assert_eq!(
        routes::pickings_of(&world.handle, &id).await?[0].state,
        "draft"
    );

    received(&world, second).await?;
    let done = validating().await?;
    assert_eq!(done.state, "done");
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, d("4"));
    assert_eq!(on_hand(&world, "ACID", "ANA-PACK").await?, d("6"));
    assert_eq!(on_hand(&world, "BASE", "STOCK").await?, d("7"));
    assert_eq!(on_hand(&world, "BASE", "ANA-PACK").await?, d("3"));
    let mut done: Vec<Decimal> = routes::lines_of(&world.handle, &pick.id)
        .await?
        .iter()
        .map(|line| line.done)
        .collect();
    done.sort();
    assert_eq!(done, vec![d("3"), d("6")]);
    Ok(())
}

/// Ten of a product received on the shelf.
async fn received(world: &World, sku: &str) -> Result<()> {
    xlarge_module_stock::actions::move_stock(
        &world.handle,
        &world.keeper,
        "receipt",
        Moving {
            sku: sku.into(),
            lot: None,
            from: "SUPPLIER".into(),
            to: "STOCK".into(),
            qty: d("10"),
            unit: None,
            value: Some(d("1000")),
            reference: None,
        },
        "2026-10-02",
    )
    .await?;
    Ok(())
}

/// Spec 178, C18: the supplier ships to the customer. The shelf is not held,
/// the move carries no value, and the books are not told.
#[tokio::test]
async fn a_dropship_line_moves_from_the_supplier_to_the_customer() -> Result<()> {
    let world = world().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let with_line = orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("ACID".into()),
            variant: None,
            description: None,
            qty: d("6"),
            unit: None,
            unit_price: Some(d("10")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let line = &with_line.line.row;
    let marked = orders::update_line(
        &world.ctx,
        LineChange {
            id: line.id.clone(),
            version: line.version,
            description: None,
            qty: None,
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
            dropship: Some(true),
        },
    )
    .await?;
    assert!(marked.lines[0].row.dropship);
    let confirmed = orders::confirm(
        &world.ctx,
        At {
            id: marked.row.id.clone(),
            version: marked.row.version,
        },
    )
    .await?;
    xlarge_module_stock::delivery::reserve_order(
        &world.handle,
        &confirmed.row.id,
        &world.ctx.today().to_string(),
    )
    .await?;
    routes::after_confirm(&world.handle, &confirmed.row.id).await?;
    routes::trace_dropship(&world.handle, "2026-10-02", &confirmed.row.id).await?;
    routes::trace_dropship(&world.handle, "2026-10-02", &confirmed.row.id).await?;
    let asks = routes::procurements_of(&world.handle, &confirmed.row.id).await?;
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].kind, "dropship");
    assert_eq!(asks[0].qty, d("6"));
    assert!(
        routes::pickings_of(&world.handle, &confirmed.row.id)
            .await?
            .is_empty()
    );
    assert_eq!(
        hops(&world, "ACID").await?,
        vec![
            ("CUSTOMER".into(), "dropship".into(), d("6")),
            ("SUPPLIER".into(), "dropship".into(), d("-6")),
        ]
    );
    assert_eq!(on_hand(&world, "ACID", "STOCK").await?, Decimal::ZERO);
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT count() FROM stock_move
                 WHERE reason = 'dropship' AND reference = $code AND value != NONE GROUP ALL;
             SELECT count() FROM stock_reservation
                 WHERE sales_order = type::record('sales_order', $id) GROUP ALL;
             SELECT count() FROM _outbox WHERE name = 'books.entry_due' GROUP ALL;",
        )
        .bind(("code", confirmed.row.code.clone()))
        .bind(("id", confirmed.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let valued: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    assert_eq!(count_of(&valued), 0);
    let held: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
    assert_eq!(count_of(&held), 0);
    let kinds: Vec<serde_json::Value> = response.take(2).map_err(AppError::from)?;
    assert_eq!(count_of(&kinds), 0, "a dropship move posts nothing");
    Ok(())
}

/// Somebody who sells for these companies, working in the first of them.
async fn seller_of(world: &World, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@example.com", companies.join("-"));
    let person = identity::create_user(
        &world.handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(&world.handle, company, &person.id).await?;
    }
    let grant = identity::sign_in(&world.handle, &email, "a long enough password").await?;
    let open = async || Ctx::open(&world._db, &Store::in_memory(), "acme", &grant.token).await;
    let session = open()
        .await?
        .principal()
        .session
        .clone()
        .expect("a session");
    identity::set_current_company(&world.handle, &session, &person.id, companies[0]).await?;
    open().await
}

async fn texts(world: &World, sql: &str) -> Result<Vec<String>> {
    let mut found = world.handle.conn().query(sql).await?;
    Ok(found.take(0)?)
}

/// What an order asks for hangs from a warehouse of its own company, and its
/// transfers follow that warehouse's steps: for a seller of south alone, and
/// for one of both who has the first company open.
#[tokio::test]
async fn an_order_s_demand_hangs_from_its_own_company_s_warehouse() -> Result<()> {
    let world = world().await?;
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let south = seller_of(&world, &["south"]).await?;
    let both = seller_of(&world, &["the", "south"]).await?;
    routes::set_supply(&world.handle, "BASE", "purchase").await?;

    let hung = "SELECT VALUE warehouse.code FROM stock_procurement";
    let depot = serde_json::json!({ "code": "SOUTH", "name": "South depot" });
    xlarge_module_stock::warehouses::add_warehouse(
        south.handle(),
        serde_json::from_value(depot).expect("a warehouse"),
    )
    .await?;
    // Ana depo ships in three steps, south in two.
    routes::set_flow(&world.handle, "ANA", 1, 3, false).await?;
    routes::set_flow(south.handle(), "SOUTH", 1, 2, false).await?;
    for (confirming, name) in [(&south, "south"), (&both, "both")] {
        let id = sold_by(&world, &south, &[("ACID", "3"), ("BASE", "2")]).await?;
        assert!(routes::after_confirm(confirming.handle(), &id).await?);
        let asked = routes::procurements_of(south.handle(), &id).await?;
        assert_eq!(asked.len(), 1, "{name}");
        let opened = routes::pickings_of(south.handle(), &id).await?;
        assert_eq!(opened.len(), 2, "{name}: {opened:?}");
    }
    assert_eq!(texts(&world, hung).await?, ["SOUTH", "SOUTH"]);
    // The first company's own order is as it was.
    let id = sold_by(&world, &both, &[("ACID", "1"), ("BASE", "1")]).await?;
    assert!(routes::after_confirm(both.handle(), &id).await?);
    assert_eq!(routes::pickings_of(both.handle(), &id).await?.len(), 3);
    let own = format!("{hung} WHERE origin = '{id}'");
    assert_eq!(texts(&world, &own).await?, ["ANA"]);
    // Both companies' first orders have one number, and their transfers do not.
    let codes = "SELECT VALUE code FROM stock_picking ORDER BY code";
    let codes = texts(&world, codes).await?;
    assert_eq!(
        codes
            .iter()
            .filter(|code| code.starts_with("SOUTH/"))
            .count(),
        4
    );
    assert_eq!(codes.len(), 7, "{codes:?}");
    Ok(())
}

/// A company with no warehouse has nowhere to hang a demand from, whoever
/// confirms: it is said, and nothing hangs from the first company's.
#[tokio::test]
async fn an_order_of_a_company_with_no_warehouse_says_so() -> Result<()> {
    let world = world().await?;
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let south = seller_of(&world, &["south"]).await?;
    let both = seller_of(&world, &["the", "south"]).await?;
    routes::set_supply(&world.handle, "BASE", "purchase").await?;
    for confirming in [&both, &south] {
        let id = sold_by(&world, &south, &[("BASE", "2")]).await?;
        assert!(!routes::after_confirm(confirming.handle(), &id).await?);
        let hung = "SELECT VALUE warehouse.code FROM stock_procurement";
        assert!(texts(&world, hung).await?.is_empty());
        // What asks for nothing has nothing to say.
        let id = sold_by(&world, &south, &[("ACID", "2")]).await?;
        assert!(routes::after_confirm(confirming.handle(), &id).await?);
    }
    Ok(())
}

/// What the supplier ships for south's order is traced as south's.
#[tokio::test]
async fn a_dropship_is_traced_in_its_order_s_company() -> Result<()> {
    let world = world().await?;
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let south = seller_of(&world, &["south"]).await?;
    let both = seller_of(&world, &["the", "south"]).await?;
    for confirming in [&south, &both] {
        // The supplier ships every line of a draft from here on.
        world
            .handle
            .conn()
            .query("DEFINE FIELD OVERWRITE dropship ON sales_order_line TYPE bool VALUE true")
            .await?
            .check()?;
        let id = sold_by(&world, &south, &[("ACID", "3")]).await?;
        routes::trace_dropship(confirming.handle(), "2026-10-02", &id).await?;
        routes::trace_dropship(confirming.handle(), "2026-10-02", &id).await?;
    }
    let traced = "SELECT VALUE record::id(company) FROM stock_move WHERE reason = 'dropship'";
    assert_eq!(texts(&world, traced).await?, ["south"; 4]);
    Ok(())
}
