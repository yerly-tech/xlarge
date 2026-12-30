//! A quote for the customer, parts taken off, and the product's trip
//! (spec 178, C36).

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_repair::customer;
use xlarge_module_repair::model::{At, OrderRow};
use xlarge_module_repair::orders;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    owner: Ctx,
    partner: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

fn at(order: &OrderRow) -> At {
    At {
        id: order.id.clone(),
        version: order.version,
    }
}

async fn person(db: &Db, tenant: &str, email: &str, role: Role) -> Result<Ctx> {
    let handle = db.tenant(&TenantId::parse(tenant)?).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), tenant, &grant.token).await
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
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
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_accounting::posting::seed(&handle).await?;
    xlarge_module_repair::migrate(&handle).await?;
    xlarge_module_repair::extend(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "sales", None, None).await?;
    let owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Aegean Hotels", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    for sku in ["UNIT", "SEAL", "FILTER"] {
        xlarge_module_products::actions::create(
            &handle,
            serde_json::from_value(json!({
                "sku": sku, "name": format!("{sku} part"), "unit": "PCS"
            }))
            .expect("a product"),
        )
        .await?;
    }
    for (sku, value) in [("SEAL", "20"), ("FILTER", "60")] {
        xlarge_module_stock::published::receive(
            &handle,
            &owner.principal().user,
            xlarge_module_stock::published::Receiving {
                sku: sku.into(),
                lot: None,
                produced_on: None,
                expires_on: None,
                to: "STOCK".into(),
                qty: d("2"),
                unit: None,
                value: d(value),
                reference: "R-1".into(),
                rate: None,
                variant: None,
            },
            "2026-10-13",
        )
        .await?;
    }
    Ok(World {
        handle,
        owner,
        partner,
    })
}

async fn on_hand(handle: &Handle, sku: &str) -> Result<Decimal> {
    Ok(xlarge_module_stock::actions::cost(handle, sku)
        .await?
        .on_hand_qty)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Held {
    qty: Option<Decimal>,
}

async fn at_place(handle: &Handle, sku: &str, place: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            "SELECT math::sum(qty) AS qty FROM stock_move
             WHERE product.sku = $sku AND location.code = $place
             GROUP ALL",
        )
        .bind(("sku", sku.to_string()))
        .bind(("place", place.to_string()))
        .await
        .map_err(AppError::from)?;
    let row: Option<Held> = response.take(0).map_err(AppError::from)?;
    Ok(row.and_then(|row| row.qty).unwrap_or_default())
}

async fn an_order(world: &World) -> Result<OrderRow> {
    orders::open(
        &world.owner,
        serde_json::from_value(json!({
            "product": "UNIT", "partner": world.partner, "description": "Wobbles"
        }))
        .expect("an order"),
    )
    .await
}

#[tokio::test]
async fn a_quote_is_sent_and_accepted_and_the_product_moves() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    let with = orders::add_labour(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version,
            "description": "Reseated the unit", "hours": "1", "rate": "100",
            "vat": "KDV20", "chargeable": true
        }))
        .expect("labour"),
    )
    .await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": with.row.version,
            "product": "SEAL", "qty": "1", "price": "10", "vat": "KDV20",
            "chargeable": false
        }))
        .expect("a free part"),
    )
    .await?;
    let version = with.row.version;
    let quoted = customer::quote(&world.owner, at(&with.row)).await?;
    let again = customer::quote(
        &world.owner,
        At {
            id: order.id.clone(),
            version,
        },
    )
    .await?;
    assert_eq!(again.quote, quoted.quote, "a second quote is the same one");
    assert_eq!(quoted.state, "sent");
    assert!(!quoted.accepted);
    assert_eq!(quoted.lines, 1);
    assert_eq!(quoted.gross, d("120.00"));
    let sales = xlarge_module_sales::actions::get(&world.handle, &quoted.quote).await?;
    assert_eq!(sales.lines.len(), 1);
    assert_ne!(sales.lines[0].row.product.as_deref(), Some("SEAL"));
    assert_eq!(
        orders::order_row(&world.owner, &order.id).await?.version,
        version,
        "quoting does not move the repair"
    );

    let accepted = customer::accept_quote(
        &world.owner,
        At {
            id: order.id.clone(),
            version,
        },
    )
    .await?;
    assert!(accepted.accepted);
    assert_eq!(accepted.version, 2);
    let sales = xlarge_module_sales::actions::get(&world.handle, &accepted.quote).await?;
    assert_eq!(sales.row.state, "accepted");
    let accepted_again = customer::accept_quote(
        &world.owner,
        At {
            id: order.id.clone(),
            version,
        },
    )
    .await?;
    assert_eq!(accepted_again.version, 2, "a second yes changes nothing");

    customer::remove_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": version, "product": "SEAL",
            "qty": "1", "destination": "stock"
        }))
        .expect("back to stock"),
    )
    .await?;
    assert_eq!(on_hand(&world.handle, "SEAL").await?, d("3"));
    customer::remove_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": version, "product": "FILTER",
            "qty": "1", "destination": "scrap"
        }))
        .expect("to scrap"),
    )
    .await?;
    assert_eq!(on_hand(&world.handle, "FILTER").await?, d("1"));
    assert_eq!(at_place(&world.handle, "FILTER", "SCRAP").await?, d("1"));

    let started = orders::step(
        &world.owner,
        At {
            id: order.id.clone(),
            version,
        },
        &["draft"],
        "confirmed",
        None,
    )
    .await?;
    let started = orders::step(
        &world.owner,
        at(&started),
        &["confirmed"],
        "under_repair",
        None,
    )
    .await?;
    let repaired = orders::repair(&world.owner, at(&started)).await?;
    assert_eq!(repaired.row.state, "repaired");
    assert_eq!(on_hand(&world.handle, "SEAL").await?, d("2"));

    let goods = customer::receive(&world.owner, at(&repaired.row)).await?;
    assert!(goods.received);
    assert!(!goods.returned);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, d("1"));
    let goods_again = customer::receive(&world.owner, at(&repaired.row)).await?;
    assert_eq!(goods_again.version, goods.version);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, d("1"));

    let back = customer::return_product(&world.owner, at(&repaired.row)).await?;
    assert!(back.returned);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, d("0"));
    let back_again = customer::return_product(&world.owner, at(&repaired.row)).await?;
    assert_eq!(back_again.version, back.version);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, d("0"));
    assert_eq!(
        orders::order_row(&world.owner, &order.id).await?.version,
        repaired.row.version,
        "the trip does not move a repaired order"
    );
    Ok(())
}

#[tokio::test]
async fn a_quote_and_a_return_refuse_what_they_cannot_do() -> Result<()> {
    let world = ready().await?;
    let bare = an_order(&world).await?;
    let nothing = customer::quote(&world.owner, at(&bare))
        .await
        .expect_err("no charged line");
    assert_eq!(code(&nothing), "repair.nothing_to_quote");
    let early = customer::return_product(&world.owner, at(&bare))
        .await
        .expect_err("not received");
    assert_eq!(code(&early), "repair.not_received");
    let bad = customer::remove_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": bare.id, "version": bare.version, "product": "SEAL",
            "qty": "1", "destination": "bin"
        }))
        .expect("a bad destination"),
    )
    .await
    .expect_err("not stock or scrap");
    assert_eq!(code(&bad), "repair.bad_destination");

    let no_customer = orders::open(
        &world.owner,
        serde_json::from_value(json!({ "product": "UNIT", "description": "No name" }))
            .expect("an order"),
    )
    .await?;
    let with = orders::add_labour(
        &world.owner,
        serde_json::from_value(json!({
            "id": no_customer.id, "version": no_customer.version,
            "description": "Looked", "hours": "1", "rate": "100",
            "vat": "KDV20", "chargeable": true
        }))
        .expect("labour"),
    )
    .await?;
    let needs = customer::quote(&world.owner, at(&with.row))
        .await
        .expect_err("no customer");
    assert_eq!(code(&needs), "repair.needs_customer");

    let cancelled = orders::cancel(
        &world.owner,
        serde_json::from_value(json!({
            "id": bare.id, "version": bare.version, "reason": "They kept it"
        }))
        .expect("a cancel"),
    )
    .await?;
    let refused = customer::quote(&world.owner, at(&cancelled))
        .await
        .expect_err("cancelled");
    assert_eq!(code(&refused), "repair.cancelled");
    Ok(())
}

fn moves(body: &str) -> bool {
    body.contains("CREATE type::record('stock_move'")
}

#[tokio::test]
async fn receiving_keeps_the_trip_with_the_move() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    let receive = || customer::receive(&world.owner, at(&order));
    assert!(
        xlarge_platform::db::stopped_after(moves, receive())
            .await
            .is_none()
    );
    assert!(receive().await?.received);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, d("1"));
    Ok(())
}

#[tokio::test]
async fn returning_keeps_the_trip_with_the_move() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    let other = an_order(&world).await?;
    customer::receive(&world.owner, at(&order)).await?;
    customer::receive(&world.owner, at(&other)).await?;
    let give_back = || customer::return_product(&world.owner, at(&order));
    assert!(
        xlarge_platform::db::stopped_after(moves, give_back())
            .await
            .is_none()
    );
    assert!(give_back().await?.returned);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, d("1"));
    Ok(())
}

#[tokio::test]
async fn each_removed_part_is_recorded_with_its_move() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    for (destination, product, qty) in [("stock", "SEAL", "3"), ("scrap", "FILTER", "1")] {
        let remove = customer::remove_part(&world.owner, serde_json::from_value(json!({
            "id":order.id,"version":order.version,"product":product,"qty":"1","destination":destination
        })).expect("part"));
        assert!(
            xlarge_platform::db::stopped_after(moves, remove)
                .await
                .is_none()
        );
        assert_eq!(on_hand(&world.handle, product).await?, d(qty));
        let mut response = world
            .handle
            .conn()
            .query(
                "SELECT VALUE sku FROM repair_removed
                 WHERE order = $order AND destination = $destination AND posted",
            )
            .bind(("order", order.id.clone()))
            .bind(("destination", destination))
            .await
            .map_err(AppError::from)?;
        let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
        assert_eq!(rows, [product]);
    }
    Ok(())
}

#[tokio::test]
async fn two_people_record_the_same_trip_once() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    let receive = || customer::receive(&world.owner, at(&order));
    let (one, two) = tokio::join!(receive(), receive());
    assert_eq!(one?.version, two?.version);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, d("1"));
    let give_back = || customer::return_product(&world.owner, at(&order));
    let (one, two) = tokio::join!(give_back(), give_back());
    assert_eq!(one?.version, two?.version);
    assert_eq!(on_hand(&world.handle, "UNIT").await?, Decimal::ZERO);
    Ok(())
}
