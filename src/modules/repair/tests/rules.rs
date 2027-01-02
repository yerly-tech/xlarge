//! Repairs (spec 094): every rule with a test that tries to break it. The
//! invoice, through the registry's workspace, is walked in the server
//! (`repair_walks.rs`).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_repair::model::{At, OrderRow};
use xlarge_module_repair::orders;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

pub(crate) struct World {
    pub(crate) db: Db,
    pub(crate) handle: Handle,
    owner: Ctx,
    pub(crate) partner: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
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

#[tokio::test]
async fn opening_a_repair_waits_for_a_shelf() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = before_shelves(&db, "repairs").await?;
    let owner = person(&db, "repairs", "owner@example.com", Role::Owner).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/orders.toml"))
        .expect("valid screen");
    let open = screen
        .components
        .iter()
        .find(|c| c.id == "open")
        .expect("matching component");
    let key = open.properties["when"]
        .as_str()
        .expect("text value")
        .trim_start_matches('/');
    let gate = screen
        .reads
        .iter()
        .find(|r| r.key() == key)
        .expect("text value");
    let read = xlarge_module_repair::actions::definitions()
        .into_iter()
        .find(|a| a.name == gate.action)
        .expect("registered action");
    for ready in [false, true] {
        if ready {
            xlarge_module_stock::actions::seed(&handle).await?;
        }
        let page = (read.handler)(owner.clone(), json!(gate.with)).await?;
        assert_eq!(page, ready);
    }
    Ok(())
}

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    let handle = before_shelves(db, key).await?;
    xlarge_module_stock::actions::seed(&handle).await?;
    Ok(handle)
}

async fn before_shelves(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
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

    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::ledger::seed(&handle).await?;
    xlarge_module_accounting::posting::seed(&handle).await?;
    xlarge_module_repair::migrate(&handle).await?;
    xlarge_module_repair::extend(&handle).await?;
    Ok(handle)
}

async fn product(handle: &Handle, sku: &str) -> Result<String> {
    Ok(xlarge_module_products::actions::create(
        handle,
        serde_json::from_value(json!({ "sku": sku, "name": format!("{sku} part"), "unit": "PCS" }))
            .expect("a product"),
    )
    .await?
    .id)
}

async fn receive(handle: &Handle, by: &str, sku: &str, qty: &str, value: &str) -> Result<()> {
    xlarge_module_stock::published::receive(
        handle,
        by,
        xlarge_module_stock::published::Receiving {
            sku: sku.into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d(qty),
            unit: None,
            value: d(value),
            reference: "R-1".into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await
}

/// A pump kept by serial, SN-1 delivered to the customer on 2026-05-13; two
/// spare parts on the shelf, a seal at 10.00 and a filter at 30.00.
pub(crate) async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    for module in ["sales", "invoice"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Aegean Hotels", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    product(&handle, "PUMP").await?;
    for (sku, value) in [("SEAL", "20"), ("FILTER", "60")] {
        product(&handle, sku).await?;
        receive(&handle, &owner.principal().user, sku, "2", value).await?;
    }
    orders::set_warranty_months(
        &handle,
        serde_json::from_value(json!({ "product": "PUMP", "months": 12 })).expect("months"),
    )
    .await?;
    // The pump's serial, and the note that delivered it: stock's own rows,
    // written here as a delivery would have left them.
    xlarge_module_stock::actions::keep_by_serial(
        &handle,
        xlarge_module_stock::model::KeepingBySerial {
            sku: "PUMP".into(),
            serials: true,
        },
    )
    .await?;
    handle
        .conn()
        .query(
            "LET $pump = (SELECT VALUE id FROM product WHERE sku = 'PUMP')[0];
             CREATE stock_lot:sn1 SET product = $pump, code = 'SN-1';
             OPTION IMPORT;
             CREATE sales_order:so1 SET partner = type::record('partner', $partner), code = 'SIP-1', state = 'confirmed';
             CREATE stock_delivery:d1 SET code = 'IRS-1', sales_order = sales_order:so1, partner_name = 'Aegean Hotels', shipped_on = '2026-05-13';
             CREATE stock_delivery_line:l1 SET delivery = stock_delivery:d1, order_line = 'x', position = 1,
                 product = $pump, lot = stock_lot:sn1, location = stock_location:CUSTOMER, qty = 1dec, description = 'Pump';",
        )
        .bind(("partner", partner.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(World {
        db,
        handle,
        owner,
        partner,
    })
}

async fn an_order(world: &World) -> Result<OrderRow> {
    orders::open(
        &world.owner,
        serde_json::from_value(json!({
            "product": "PUMP", "lot": "SN-1", "partner": world.partner, "description": "Leaks"
        }))
        .expect("an order"),
    )
    .await
}

fn at(order: &OrderRow) -> At {
    At {
        id: order.id.clone(),
        version: order.version,
    }
}

async fn under_repair(world: &World) -> Result<OrderRow> {
    let order = an_order(world).await?;
    let order = orders::step(&world.owner, at(&order), &["draft"], "confirmed", None).await?;
    orders::step(
        &world.owner,
        at(&order),
        &["confirmed"],
        "under_repair",
        None,
    )
    .await
}

async fn on_the_shelf(handle: &Handle, sku: &str) -> Result<Decimal> {
    Ok(xlarge_module_stock::actions::cost(handle, sku)
        .await?
        .on_hand_qty)
}

/// Each account's debit and credit after the posting run.
async fn posted(world: &World) -> Result<Vec<(String, Decimal, Decimal)>> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'")
        .await
        .map_err(AppError::from)?;
    let payloads: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    for payload in payloads {
        xlarge_module_accounting::intake::keep(&world.owner, &payload).await?;
    }
    xlarge_module_accounting::posting::run(&world.owner).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE string::starts_with(document, 'repair_order:') AND (ledger ?? 'VUK') = 'VUK'")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut lines: Vec<(String, Decimal, Decimal)> = Vec::new();
    for id in ids {
        for line in xlarge_module_accounting::ledger::entry(&world.handle, &id)
            .await?
            .lines
        {
            match lines
                .iter_mut()
                .find(|(account, _, _)| *account == line.account)
            {
                Some(found) => {
                    found.1 += line.debit;
                    found.2 += line.credit;
                }
                None => lines.push((line.account, line.debit, line.credit)),
            }
        }
    }
    lines.sort();
    Ok(lines)
}

#[tokio::test]
async fn a_new_repair_is_a_draft_and_moves_one_step_at_a_time() -> Result<()> {
    // invariant 1095
    let world = ready().await?;
    let order = an_order(&world).await?;
    assert_eq!(
        (order.state.as_str(), order.code.as_str()),
        ("draft", "TMR-2026-0001")
    );
    let refused = orders::step(
        &world.owner,
        at(&order),
        &["confirmed"],
        "under_repair",
        None,
    )
    .await
    .expect_err("a draft is not started");
    assert_eq!(code(&refused), "repair.not_now");
    let refused = orders::repair(&world.owner, at(&order))
        .await
        .expect_err("not under repair");
    assert_eq!(code(&refused), "repair.not_now");
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('repair_order', $id) SET state = 'repaired', version = version + 1")
        .bind(("id", order.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(written.is_err(), "draft to repaired: {written:?}");
    Ok(())
}

#[tokio::test]
async fn a_delivered_serial_is_under_warranty_and_its_first_line_is_not_charged() -> Result<()> {
    let world = ready().await?;
    let order = an_order(&world).await?;
    let shown = orders::order(&world.owner, &order.id).await?;
    let warranty = shown.warranty.expect("known");
    assert_eq!(
        (warranty.delivered_on.as_str(), warranty.until.as_str()),
        ("2026-05-13", "2027-05-13")
    );
    assert!(warranty.under, "seven months left");
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version, "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    assert!(!with.row.used[0].chargeable, "under warranty, not charged");
    // A unit of another product is refused.
    let refused = orders::open(
        &world.owner,
        serde_json::from_value(json!({ "product": "SEAL", "lot": "SN-1", "description": "x" }))
            .expect("an order"),
    )
    .await
    .expect_err("another product's serial");
    assert_eq!(code(&refused), "repair.lot_of_another_product");
    Ok(())
}

#[tokio::test]
async fn an_open_repair_shows_what_its_parts_are_expected_to_cost_today() -> Result<()> {
    let screen =
        xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/order.toml")).expect("order");
    let field = |id: &str| {
        let c = screen
            .components
            .iter()
            .find(|c| c.id == id)
            .expect("part field");
        assert_eq!(c.parent.as_deref(), Some("add_part"));
        assert!(!c.properties.contains_key("checks"));
        c.properties["field"].as_str().expect("field")
    };
    let price = field("part_price");
    let vat = field("part_vat");
    let picker = &screen
        .components
        .iter()
        .find(|c| c.id == "part_vat")
        .expect("vat")
        .properties;
    assert_eq!(picker["from"].as_str(), Some("tax.for_sale"));
    assert_eq!(picker["value"].as_str(), Some("code"));
    let world = ready().await?;
    let order = an_order(&world).await?;
    let rate = xlarge_module_tax::actions::by_code(&world.handle, "KDV10")
        .await?
        .expect("sale rate");
    xlarge_module_tax::actions::archive(&world.handle, &rate.id, rate.version).await?;
    let list = xlarge_module_tax::actions::definitions()
        .into_iter()
        .find(|a| Some(a.name) == picker["from"].as_str())
        .expect("rate list");
    let rates = (list.handler)(world.owner.clone(), json!({})).await?;
    let rates = rates["rows"].as_array().expect("selling rates");
    assert!(
        rates
            .iter()
            .all(|r| r["code"] != "KDV20A" && r["code"] != rate.code)
    );
    let selling = rates
        .iter()
        .find(|r| r["code"] == "KDV20")
        .expect("sale VAT");
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version, "product": "SEAL", "qty": "1", (price): "15", (vat): selling["code"]
        }))
        .expect("a part"),
    )
    .await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": with.row.version, "product": "FILTER", "qty": "1", "price": "45", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    // 10.00 and 30.00 at today's average.
    assert_eq!(with.expected_cost, Some(d("40.00")));
    // Two more seals at 16.00 each: the seal's average is 13.00.
    receive(
        &world.handle,
        &world.owner.principal().user,
        "SEAL",
        "2",
        "32",
    )
    .await?;
    let now = orders::order(&world.owner, &order.id).await?;
    assert_eq!(now.expected_cost, Some(d("43.00")));
    Ok(())
}

/// Spec 094 decision 5: an open order's expected cost is on the list as well
/// as on the order.
#[tokio::test]
async fn the_list_shows_an_open_orders_expected_cost() -> Result<()> {
    let surface = xlarge_module_repair::SURFACES
        .iter()
        .find(|(name, _)| *name == "repair.orders")
        .map(|(_, text)| *text)
        .unwrap_or("");
    assert!(
        surface.contains("field = \"expected_cost\""),
        "the orders list has no expected cost column"
    );
    let world = ready().await?;
    let order = an_order(&world).await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version, "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": with.row.version, "product": "FILTER", "qty": "1", "price": "45", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    let listed = orders::orders(&world.owner, Page::default(), Default::default()).await?;
    let value = serde_json::to_value(&listed).expect("the list");
    let cost = value["rows"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["id"] == order.id))
        .and_then(|row| row.get("expectedCost"));
    assert_eq!(cost, Some(&json!("40.00")), "{value}");
    Ok(())
}

/// A lot's repairs come back a page at a time. Fifty was the whole answer,
/// so the fifty-first never had a way to be asked for.
#[tokio::test]
async fn a_lots_repairs_come_back_a_page_at_a_time() -> Result<()> {
    let world = ready().await?;
    let first = an_order(&world).await?;
    let second = an_order(&world).await?;
    let listed = orders::of_lot(
        &world.handle,
        "sn1",
        Page {
            limit: Some(1),
            ..Default::default()
        },
    )
    .await?;
    let items = listed["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{listed}");
    let cursor = listed["nextCursor"].as_str().expect("a further page");
    let rest = orders::of_lot(
        &world.handle,
        "sn1",
        Page {
            limit: Some(1),
            cursor: Some(cursor.to_string()),
            ..Default::default()
        },
    )
    .await?;
    let more = rest["items"].as_array().expect("items");
    assert_eq!(more.len(), 1, "{rest}");
    assert!(rest.get("nextCursor").is_none(), "{rest}");
    let seen = [
        items[0]["id"].as_str().unwrap_or(""),
        more[0]["id"].as_str().unwrap_or(""),
    ];
    assert!(
        seen.contains(&first.id.as_str()) && seen.contains(&second.id.as_str()),
        "{seen:?}"
    );
    Ok(())
}

/// A yen workspace writes the expected cost and the parts cost to no places.
/// Both were rounded to two whatever the currency said.
#[tokio::test]
async fn costs_follow_the_currency_places() -> Result<()> {
    let world = ready().await?;
    world
        .db
        .platform()
        .await?
        .conn()
        .query("UPDATE type::record('tenant', 'acme') SET base_currency = 'JPY', version = version + 1")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let order = an_order(&world).await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version, "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": with.row.version, "product": "FILTER", "qty": "1", "price": "45", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    assert_eq!(
        serde_json::to_value(with.expected_cost).expect("a cost"),
        json!("40")
    );
    let started = orders::step(&world.owner, at(&with.row), &["draft"], "confirmed", None).await?;
    let started = orders::step(
        &world.owner,
        at(&started),
        &["confirmed"],
        "under_repair",
        None,
    )
    .await?;
    let done = orders::repair(&world.owner, at(&started)).await?;
    assert_eq!(
        serde_json::to_value(done.row.parts_cost).expect("a cost"),
        json!("40")
    );
    Ok(())
}

#[tokio::test]
async fn repaired_takes_the_parts_into_production_and_tells_the_books_their_cost() -> Result<()> {
    // invariant 215
    // invariant 417
    // invariant 1120
    // invariant 1076
    let world = ready().await?;
    let order = under_repair(&world).await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version, "product": "SEAL", "qty": "1",
            "price": "15", "vat": "KDV20", "chargeable": false
        }))
        .expect("a part"),
    )
    .await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": with.row.version, "product": "FILTER", "qty": "1",
            "price": "45", "vat": "KDV20", "chargeable": true
        }))
        .expect("a part"),
    )
    .await?;
    let done = orders::repair(&world.owner, at(&with.row)).await?;
    assert_eq!(done.row.state, "repaired");
    assert!(done.row.repaired_at.is_some(), "its moment");
    let screen =
        xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/order.toml")).expect("order");
    let path = screen
        .components
        .iter()
        .find(|c| c.id == "invoice")
        .expect("invoice")
        .properties["when"]
        .as_str()
        .expect("path");
    let offered = |order| {
        json!({"order":order})
            .pointer(path)
            .and_then(|v| v.as_bool())
    };
    assert_eq!(offered(&done), Some(true));
    xlarge_platform::entitlement::revoke(&world.db, "acme", "invoice").await?;
    let without = person(&world.db, "acme", "second@example.com", Role::Owner).await?;
    let hidden = orders::order(&without, &order.id).await?;
    assert_eq!(offered(&hidden), Some(false));
    assert_eq!(done.row.parts_cost, Some(d("40.00")));
    assert_eq!(on_the_shelf(&world.handle, "SEAL").await?, d("1"));
    assert_eq!(on_the_shelf(&world.handle, "FILTER").await?, d("1"));
    // The seal under warranty to 770, the filter charged to 621, both out of
    // 153.
    assert_eq!(
        posted(&world).await?,
        vec![
            ("153".to_string(), d("0"), d("40.00")),
            ("621".to_string(), d("30.00"), d("0")),
            ("770".to_string(), d("10.00"), d("0")),
        ]
    );
    // Once: a second repair and an edit after it are refused.
    let refused = orders::repair(&world.owner, at(&done.row))
        .await
        .expect_err("repaired");
    assert_eq!(code(&refused), "repair.repaired");
    let refused = orders::add_labour(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": done.row.version, "description": "More", "hours": "1",
            "rate": "600", "vat": "KDV20"
        }))
        .expect("labour"),
    )
    .await
    .expect_err("repaired");
    assert_eq!(code(&refused), "repair.repaired");
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('repair_order', $id) SET description = 'Else', version = version + 1")
        .bind(("id", order.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(written.is_err(), "an edit after: {written:?}");
    Ok(())
}

#[tokio::test]
async fn a_part_the_shelf_has_not_got_refuses_the_repair_and_moves_nothing() -> Result<()> {
    let world = ready().await?;
    let order = under_repair(&world).await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version, "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": with.row.version, "product": "FILTER", "qty": "5", "price": "45", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    // A refusal must not need a second delivery to restore the first part.
    world
        .handle
        .conn()
        .query(
            "CREATE stock_storage_category:strict SET name='Strict',allow_new='empty';
        UPDATE stock_location SET version += 1, storage_category=stock_storage_category:strict
        WHERE code='STOCK' AND (warehouse.company ?? company:the)=company:the",
        )
        .await?
        .check()?;
    let refused = orders::repair(&world.owner, at(&with.row))
        .await
        .expect_err("short");
    assert!(refused.code.starts_with("stock."), "{refused:?}");
    assert_eq!(
        on_the_shelf(&world.handle, "SEAL").await?,
        d("2"),
        "put back"
    );
    let now = orders::order_row(&world.owner, &order.id).await?;
    assert_eq!(now.state, "under_repair");
    assert_eq!(now.version, with.row.version);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_repairs_at_once_leave_one() -> Result<()> {
    let world = ready().await?;
    let order = under_repair(&world).await?;
    let with = orders::add_part(
        &world.owner,
        serde_json::from_value(json!({
            "id": order.id, "version": order.version, "product": "SEAL", "qty": "1", "price": "15", "vat": "KDV20"
        }))
        .expect("a part"),
    )
    .await?;
    let mut writers = Vec::new();
    for _ in 0..8 {
        let owner = world.owner.clone();
        let row = with.row.clone();
        writers.push(tokio::spawn(async move {
            orders::repair(&owner, at(&row)).await
        }));
    }
    let mut done = 0;
    for writer in writers {
        if writer.await.expect("a writer").is_ok() {
            done += 1;
        }
    }
    assert_eq!(done, 1);
    assert_eq!(on_the_shelf(&world.handle, "SEAL").await?, d("1"));
    Ok(())
}

#[tokio::test]
async fn one_workspace_never_reads_another_s_repairs() -> Result<()> {
    // invariant 1108
    let world = ready().await?;
    let order = an_order(&world).await?;
    workspace(&world.db, "beta").await?;
    let theirs = person(&world.db, "beta", "owner@beta.example", Role::Owner).await?;
    assert!(
        orders::orders(&theirs, Page::default(), Default::default())
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(
        code(
            &orders::order_row(&theirs, &order.id)
                .await
                .expect_err("not theirs")
        ),
        "repair.no_such_order"
    );
    Ok(())
}

// spec 178: a printable label whose QR carries the order's number, and the
// order's way through the workshop.
#[tokio::test]
async fn a_label_carries_the_order_number_and_the_stages_say_where_it_is() -> Result<()> {
    let world = ready().await?;
    let order = under_repair(&world).await?;
    let label = orders::label(&world.owner, &order.id).await?;
    assert_eq!(
        label.code, order.code,
        "the QR code carries the order's number"
    );
    assert_eq!(label.sku, order.sku);
    assert_eq!(label.state, "under_repair");

    let shown = orders::order(&world.owner, &order.id).await?;
    assert_eq!(shown.stages.len(), 4);
    assert_eq!(
        shown
            .stages
            .iter()
            .find(|stage| stage.current)
            .map(|stage| stage.key.as_str()),
        Some("under_repair")
    );
    assert!(shown.stages.iter().filter(|stage| stage.reached).count() == 3);
    Ok(())
}

#[test]
fn partner_choices_match_the_form() {
    let source = include_str!("../surfaces/orders.toml");
    let screen = xlarge_catalog::SurfaceDef::parse(source).expect("valid screen");
    let pickers = screen.pickers();
    let picker = pickers
        .iter()
        .find(|p| p.from == "partners.list")
        .expect("partner picker");
    assert!(
        !screen
            .reads
            .iter()
            .any(|r| r.key() == picker.key && r.with.is_some()),
        "all partner kinds are eligible"
    );
}

#[tokio::test]
async fn late_documents_date_repairs() -> Result<()> {
    let world = ready().await?;
    let input = serde_json::from_value(json!({
        "product": "PUMP",
        "lot": "SN-1",
        "partner": world.partner,
        "description": "Leaks",
        "plannedAt": "2025-12-31T14:00"
    }))
    .expect("order");
    assert_eq!(
        orders::open(&world.owner, input).await?.code,
        "TMR-2025-0001"
    );
    Ok(())
}

/// Seven seals were sold late off two, and the six that covered them were
/// cheaper: the one left is worth its own 8. A supplier who takes another back
/// for more than it cost leaves the last one at two less than nothing. A
/// repair that uses it up posts that the other way round, and the stock
/// account ends at nothing.
#[tokio::test]
async fn the_last_part_of_a_shelf_worth_less_than_nothing_is_posted_with_its_sign() -> Result<()> {
    use xlarge_module_stock::published::{Selling, recorded_sale};
    let world = ready().await?;
    let day = world.owner.today().date;
    let by = world.owner.principal().user.clone();
    let sold = Selling {
        sku: "SEAL".into(),
        lot: None,
        shelf: "STOCK".into(),
        qty: d("7"),
        reference: "LATE".into(),
    };
    recorded_sale(
        &world.handle,
        &by,
        "late",
        vec![sold],
        chrono::Utc::now(),
        day,
        day,
    )
    .await?
    .append_to(world.handle.guarded("LET $other_work = true;"))
    .run()
    .await?;
    receive(&world.handle, &by, "SEAL", "6", "48").await?;
    let left = xlarge_module_stock::actions::cost(&world.handle, "SEAL").await?;
    assert_eq!((left.on_hand_qty, left.on_hand_value), (d("1"), d("8")));
    receive(&world.handle, &by, "SEAL", "1", "8").await?;
    let credited = xlarge_module_stock::model::Moving {
        sku: "SEAL".into(),
        lot: None,
        from: "STOCK".into(),
        to: "SUPPLIER".into(),
        qty: d("1"),
        unit: None,
        value: Some(d("-18")),
        reference: None,
    };
    let (handle, on) = (&world.handle, day.to_string());
    xlarge_module_stock::actions::move_stock(handle, &by, "transfer", credited, &on).await?;
    let left = xlarge_module_stock::actions::cost(&world.handle, "SEAL").await?;
    assert_eq!((left.on_hand_qty, left.on_hand_value), (d("1"), d("-2")));

    let order = under_repair(&world).await?;
    let part = serde_json::from_value(json!({
        "id": order.id, "version": order.version, "product": "SEAL", "qty": "1",
        "price": "15", "vat": "KDV20", "chargeable": true
    }))
    .expect("a part");
    let with = orders::add_part(&world.owner, part).await?;
    let done = orders::repair(&world.owner, at(&with.row)).await?;
    assert_eq!(done.row.parts_cost, Some(d("-2.00")));
    let left = xlarge_module_stock::actions::cost(&world.handle, "SEAL").await?;
    assert_eq!(left.on_hand_value, d("0"));
    assert_eq!(
        posted(&world).await?,
        vec![
            ("153".to_string(), d("2.00"), d("0")),
            ("621".to_string(), d("0"), d("2.00")),
        ]
    );
    Ok(())
}
