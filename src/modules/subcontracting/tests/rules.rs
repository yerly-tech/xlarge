//! Every rule this module promises (spec 117), with a test that tries to break
//! it: a subcontractor a supplier registered once with a place it holds; an
//! order's components sent once to that place, the goods received once at the
//! components' cost and the fee, the fee due to the books; a component short
//! moving nothing; and another workspace seeing nothing.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_subcontracting::model::{
    At, ForSubcontractor, NewOrder, NewSubcontractor, Opening, Order, RecordingReturn,
    SubcontractorChange,
};
use xlarge_module_subcontracting::{orders, portal};
use xlarge_platform::books::{self, Due};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn workspace(db: &Db, key: &str, currency: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: Some(currency.into()),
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
    xlarge_module_stock::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_purchase::migrate(&handle).await?;
    xlarge_module_purchase::extend(&handle).await?;
    xlarge_module_manufacturing::migrate(&handle).await?;
    xlarge_module_subcontracting::migrate(&handle).await?;
    Ok(handle)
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

pub(crate) struct Shop {
    pub(crate) db: Db,
    pub(crate) handle: Handle,
    owner: Ctx,
    pub(crate) painter: String,
    pub(crate) bill: String,
}

/// A painter who is a supplier; 20 of A on the shelf at 10.00 each; a bill
/// making one KIT from 2 of A.
pub(crate) async fn shop() -> Result<Shop> {
    shop_in("TRY").await
}

async fn shop_in(currency: &str) -> Result<Shop> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", currency).await?;
    let owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    for sku in ["KIT", "A"] {
        xlarge_module_products::actions::create(
            &handle,
            serde_json::from_value(
                json!({ "sku": sku, "name": format!("{sku} goods"), "unit": "PCS" }),
            )
            .expect("a product"),
        )
        .await?;
    }
    receive_a(&handle, &owner, "20", "200", "R-1").await?;
    let painter = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Painter Ltd", "kind": "supplier" }))
            .expect("a partner"),
    )
    .await?;
    let bill = xlarge_module_manufacturing::making::add_bill(
        &handle,
        serde_json::from_value(json!({ "product": "KIT", "name": "Painted kit" })).expect("a bill"),
    )
    .await?;
    let bill = xlarge_module_manufacturing::making::add_part(
        &handle,
        serde_json::from_value(
            json!({ "id": bill.id, "version": bill.version, "product": "A", "qty": "2" }),
        )
        .expect("a part"),
    )
    .await?;
    Ok(Shop {
        db,
        handle,
        owner,
        painter: painter.id,
        bill: bill.row.id,
    })
}

async fn receive_a(
    handle: &Handle,
    owner: &Ctx,
    qty: &str,
    value: &str,
    reference: &str,
) -> Result<()> {
    xlarge_module_stock::published::receive(
        handle,
        &owner.principal().user,
        xlarge_module_stock::published::Receiving {
            sku: "A".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d(qty),
            unit: None,
            value: d(value),
            reference: reference.into(),
            rate: None,
            variant: None,
        },
        "2026-10-13",
    )
    .await
}

fn at(order: &Order) -> At {
    At {
        id: order.row.id.clone(),
        version: order.row.version,
    }
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

async fn on(handle: &Handle, sku: &str, place: &str) -> Result<Decimal> {
    let mut found = handle
        .conn()
        .query(
            "RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_on_hand
                 WHERE product.sku = $sku AND location.code = $place)",
        )
        .bind(("sku", sku.to_string()))
        .bind(("place", place.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let sum: Option<Decimal> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(sum.unwrap_or_default())
}

async fn books_due(handle: &Handle) -> Result<Vec<Due>> {
    xlarge_platform::event::pending(handle)
        .await?
        .into_iter()
        .filter(|event| event.name == books::DUE)
        .map(|event| books::read(&event.payload))
        .collect()
}

#[tokio::test]
async fn the_bill_picker_pages_through_search_matches_past_500() -> Result<()> {
    let shop = shop().await?;
    // The shop's Painted kit sorts last, with just one earlier search match.
    shop.handle
        .conn()
        .query(
            "LET $part = (SELECT VALUE id FROM product WHERE sku = 'A')[0];
             INSERT INTO mfg_bill (<array>0..499).map(|$n| {
                 product: $part, name: 'Base ' + <string>$n
             }) RETURN NONE;
             CREATE mfg_bill SET product = $part, name = 'A painted part';",
        )
        .await?
        .check()?;

    let mut page = Page {
        query: Some("painted".into()),
        limit: Some(1),
        cursor: None,
    };
    let first = orders::bills(&shop.handle, page.clone()).await?;
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].name, "A painted part");
    page.cursor = Some(first.next_cursor.expect("another painted bill"));
    let last = orders::bills(&shop.handle, page).await?;
    assert_eq!(last.rows.len(), 1);
    assert_eq!(last.rows[0].id, shop.bill);
    assert!(last.next_cursor.is_none());
    Ok(())
}

#[tokio::test]
async fn a_supplier_is_registered_once_with_a_place_it_holds() -> Result<()> {
    let shop = shop().await?;
    let painter = orders::register(
        &shop.owner,
        NewSubcontractor {
            partner: shop.painter.clone(),
            specialty: Some("Powder coating".into()),
            note: None,
        },
    )
    .await?;
    let place = painter.place.expect("a place");
    assert!(place.starts_with("SUB-"), "{place}");
    refused_with(
        orders::register(
            &shop.owner,
            NewSubcontractor {
                partner: shop.painter.clone(),
                specialty: None,
                note: None,
            },
        )
        .await,
        "subcontracting.registered_already",
    );
    let customer = xlarge_module_partners::actions::create(
        &shop.handle,
        serde_json::from_value(json!({ "name": "A customer", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?;
    refused_with(
        orders::register(
            &shop.owner,
            NewSubcontractor {
                partner: customer.id,
                specialty: None,
                note: None,
            },
        )
        .await,
        "subcontracting.not_a_supplier",
    );
    Ok(())
}

/// Specialty and note are edited, and the subcontractor archived, at the
/// version that was read. A stale write is refused, and a new order cannot
/// name an archived subcontractor.
#[tokio::test]
async fn a_subcontractor_is_revised_at_the_version_read() -> Result<()> {
    let shop = shop().await?;
    let painter = orders::register(
        &shop.owner,
        NewSubcontractor {
            partner: shop.painter.clone(),
            specialty: Some("Powder coating".into()),
            note: Some("First note".into()),
        },
    )
    .await?;
    let edited = orders::revise(
        &shop.owner,
        SubcontractorChange {
            id: painter.id.clone(),
            version: painter.version,
            specialty: Some(Some("Wet paint".into())),
            note: Some(Some("Second note".into())),
            archived: Some(true),
        },
    )
    .await?;
    assert_eq!(edited.specialty.as_deref(), Some("Wet paint"));
    assert_eq!(edited.note.as_deref(), Some("Second note"));
    assert!(edited.archived);
    assert_eq!(edited.version, painter.version + 1);
    refused_with(
        orders::revise(
            &shop.owner,
            SubcontractorChange {
                id: painter.id.clone(),
                version: painter.version,
                specialty: None,
                note: None,
                archived: Some(false),
            },
        )
        .await,
        "subcontracting.stale",
    );
    let cleared = orders::revise(
        &shop.owner,
        SubcontractorChange {
            id: painter.id.clone(),
            version: edited.version,
            specialty: None,
            note: Some(None),
            archived: None,
        },
    )
    .await?;
    assert_eq!(cleared.specialty.as_deref(), Some("Wet paint"));
    assert!(cleared.note.is_none());
    assert!(cleared.archived);
    refused_with(
        orders::create(
            &shop.owner,
            NewOrder {
                subcontractor: painter.id,
                bill: shop.bill,
                qty: d("1"),
                fee: d("5.00"),
                shelf: None,
                note: None,
            },
        )
        .await,
        "subcontracting.archived",
    );
    Ok(())
}

async fn an_order(shop: &Shop, qty: &str) -> Result<Order> {
    order_with_fee(shop, qty, "5.00").await
}

async fn order_with_fee(shop: &Shop, qty: &str, fee: &str) -> Result<Order> {
    let painter = orders::register(
        &shop.owner,
        NewSubcontractor {
            partner: shop.painter.clone(),
            specialty: None,
            note: None,
        },
    )
    .await
    .or(orders::subcontractor(&shop.handle, &shop.painter).await)?;
    orders::create(
        &shop.owner,
        NewOrder {
            subcontractor: painter.id,
            bill: shop.bill.clone(),
            qty: d(qty),
            fee: d(fee),
            shelf: None,
            note: None,
        },
    )
    .await
}

#[tokio::test]
async fn an_order_is_sent_and_received_once_at_the_components_cost_and_the_fee() -> Result<()> {
    let shop = shop().await?;
    let order = an_order(&shop, "10").await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/list.toml"))
        .expect("valid screen");
    let control = |id: &str| {
        serde_json::json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("screen control")
                .properties
        )
    };
    let field = control("shelf");
    assert_eq!(field["from"], "stock.shelves");
    assert_eq!(field["value"], "code");
    assert!(field["checks"].is_null());
    let picker = xlarge_module_stock::actions::definitions()
        .into_iter()
        .find(|a| a.name == "stock.shelves")
        .expect("shelves");
    xlarge_module_stock::actions::add_location(
        &shop.handle,
        serde_json::from_value(
            json!({"code":"WORK","name":"Workshop","kind":"internal","parent":"STOCK"}),
        )
        .expect("shelf"),
    )
    .await?;
    let shelves = (picker.handler)(shop.owner.clone(), json!({})).await?;
    let data = json!({"stock.shelves":shelves["rows"]});
    let path = control("create")["when"]
        .as_str()
        .expect("shelf available")
        .to_owned();
    assert!(data.pointer(&path).is_some());
    assert!(json!({"stock.shelves":[]}).pointer(&path).is_none());
    let choice = shelves["rows"]
        .as_array()
        .expect("choices")
        .iter()
        .find(|v| v["code"] == "WORK")
        .expect("workshop");
    let with_shelf = orders::create(
        &shop.owner,
        serde_json::from_value(json!({
        "subcontractor":order.row.subcontractor,"bill":shop.bill,"qty":"1","fee":"5",
        (field["field"].as_str().expect("field")):choice[field["value"].as_str().expect("code")]
        }))
        .expect("selected shelf"),
    )
    .await?;
    assert_eq!(with_shelf.row.shelf, "WORK");
    assert!(order.row.code.starts_with("URT-F-"), "{}", order.row.code);
    assert_eq!(order.components[0].qty, d("20"));
    let place = order.row.place.clone().expect("a place");
    refused_with(
        orders::receive(&shop.owner, at(&order)).await,
        "subcontracting.not_now",
    );
    let sent = orders::send(&shop.owner, at(&order)).await?;
    assert_eq!(sent.row.state, "sent");
    assert_eq!(on(&shop.handle, "A", &place).await?, d("20"));
    assert_eq!(on(&shop.handle, "A", "STOCK").await?, d("0"));
    let purchase_id = sent
        .row
        .purchase_order
        .clone()
        .expect("sending raises the fee's purchase order");
    let purchase = xlarge_module_purchase::orders::get(&shop.handle, &purchase_id).await?;
    assert!(purchase.row.service);
    assert!(!purchase.row.dropship);
    assert!(!purchase.receivable);
    assert_eq!(purchase.lines.len(), 1);
    assert_eq!(purchase.lines[0].product, orders::FEE_SKU);
    assert_eq!(purchase.lines[0].qty, d("10"));
    assert_eq!(purchase.lines[0].unit_price, d("5.00"));
    assert_eq!(purchase.lines[0].vat_rate, Decimal::ZERO);
    let fee_product = xlarge_module_products::published::by_sku(&shop.handle, orders::FEE_SKU)
        .await?
        .expect("the fee product");
    // turkish-on-purpose: the fee product's name as the module sows it in a
    // Turkish workspace is what this line checks.
    assert_eq!(fee_product.name, "Fason işçilik");
    assert_eq!(
        xlarge_module_products::published::kind_of(&shop.handle, &fee_product.id)
            .await?
            .as_deref(),
        Some("service")
    );
    // Sent once: the version read before is not the order's now.
    refused_with(
        orders::send(&shop.owner, at(&order)).await,
        "subcontracting.stale",
    );
    let received = orders::receive(&shop.owner, at(&sent)).await?;
    assert_eq!(received.row.state, "received");
    assert_eq!(received.row.materials, Some(d("200")));
    assert_eq!(received.row.worth, Some(d("250")));
    assert_eq!(on(&shop.handle, "A", &place).await?, d("0"));
    assert_eq!(on(&shop.handle, "KIT", "STOCK").await?, d("10"));
    // The fee is due to the books, owed to the painter.
    let due: Vec<Due> = books_due(&shop.handle)
        .await?
        .into_iter()
        .filter(|one| one.kind == books::kind::SUBCONTRACT_FEE)
        .collect();
    assert_eq!(due.len(), 1, "{due:?}");
    assert_eq!(due[0].amount, d("50.00"));
    assert_eq!(due[0].partner.as_deref(), Some(shop.painter.as_str()));
    let average = xlarge_module_stock::published::moving_average(&shop.handle, "KIT")
        .await?
        .expect("the goods have a cost");
    assert_eq!(average.round_dp(2), d("25.00"));
    let shelf = xlarge_module_purchase::orders::receive(
        &shop.owner,
        xlarge_module_purchase::model::Receiving {
            id: purchase.lines[0].id.clone(),
            qty: d("1"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await
    .expect_err("a service stays off the shelf");
    assert_eq!(shelf.code, "purchase.service_stays_off_the_shelf");
    let missing_vat = xlarge_module_purchase::supplier_invoices::enter(
        &shop.owner,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: purchase_id.clone(),
            number: "FASON-0".into(),
            day: "2026-10-14".into(),
            net: None,
            vat: None,
        },
    )
    .await
    .expect_err("the VAT comes from the invoice");
    assert_eq!(missing_vat.code, "purchase.vat_from_the_invoice");
    let invoice = xlarge_module_purchase::supplier_invoices::enter(
        &shop.owner,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: purchase_id.clone(),
            number: "FASON-1".into(),
            day: "2026-10-14".into(),
            net: None,
            vat: Some(Some(d("9.00"))),
        },
    )
    .await?;
    assert_eq!(invoice.net, d("50.00"));
    assert_eq!(invoice.vat, d("9.00"));
    let told = books_due(&shop.handle).await?;
    let vat: Vec<&Due> = told
        .iter()
        .filter(|one| one.kind == books::kind::SUPPLIER_VAT)
        .collect();
    assert_eq!(vat.len(), 1, "{told:?}");
    assert_eq!(vat[0].amount, d("9.00"));
    assert_eq!(vat[0].partner.as_deref(), Some(shop.painter.as_str()));
    assert_eq!(
        told.iter()
            .filter(|one| one.kind == books::kind::SUBCONTRACT_FEE)
            .count(),
        1,
        "the fee is posted once, at receive"
    );
    assert!(
        told.iter().all(|one| {
            one.kind != books::kind::DROPSHIP_COST
                && one.kind != books::kind::SUPPLIER_DEARER
                && one.kind != books::kind::SUPPLIER_CHEAPER
                && !one.kind.contains("withhold")
        }),
        "{told:?}"
    );
    let again = xlarge_module_purchase::supplier_invoices::enter(
        &shop.owner,
        xlarge_module_purchase::model::NewSupplierInvoice {
            id: purchase_id,
            number: "FASON-2".into(),
            day: "2026-10-14".into(),
            net: None,
            vat: Some(Some(d("9.00"))),
        },
    )
    .await
    .expect_err("billed once");
    assert_eq!(again.code, "purchase.nothing_to_bill");
    // Received once.
    refused_with(
        orders::receive(&shop.owner, at(&received)).await,
        "subcontracting.not_now",
    );
    Ok(())
}

#[tokio::test]
async fn a_component_short_sends_nothing_and_the_order_stays_a_draft() -> Result<()> {
    let shop = shop().await?;
    let order = an_order(&shop, "11").await?;
    assert_eq!(order.components[0].qty, d("22"));
    let refused = orders::send(&shop.owner, at(&order))
        .await
        .expect_err("the shelf is short");
    assert_eq!(refused.code, "subcontracting.resupply_raised");
    let still = orders::order(&shop.owner, &order.row.id).await?;
    assert_eq!(still.row.state, "draft");
    assert!(still.row.purchase_order.is_none());
    assert_eq!(on(&shop.handle, "A", "STOCK").await?, d("20"));
    let place = order.row.place.expect("a place");
    assert_eq!(on(&shop.handle, "A", &place).await?, d("0"));
    // What was short is a material request, at once, saying where it goes.
    let mut found = shop
        .handle
        .conn()
        .query(
            "SELECT VALUE qty FROM material_request
             WHERE product.sku = 'A' AND state = 'pending'",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let asked: Vec<Decimal> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(asked, vec![d("2")], "the missing 2 of A");
    let mut found = shop
        .handle
        .conn()
        .query("SELECT VALUE note FROM material_request WHERE product.sku = 'A'")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let note: Vec<Option<String>> = found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    let note = note.into_iter().flatten().next().unwrap_or_default();
    assert!(note.contains(&place), "{note}");
    let cancelled = orders::cancel(&shop.owner, at(&still)).await?;
    assert_eq!(cancelled.row.state, "cancelled");
    Ok(())
}

/// A lot-tracked component, received in the named batches, on a bill that
/// takes two of it for one kit. Batches are decided before the first move.
async fn tracked(shop: &Shop, sku: &str, lots: &[(&str, &str, Option<&str>)]) -> Result<String> {
    xlarge_module_products::actions::create(
        &shop.handle,
        serde_json::from_value(
            json!({ "sku": sku, "name": format!("{sku} goods"), "unit": "PCS" }),
        )
        .expect("a product"),
    )
    .await?;
    xlarge_module_stock::actions::keep_in_batches(
        &shop.handle,
        xlarge_module_stock::model::KeepingInBatches {
            sku: sku.into(),
            batches: true,
        },
    )
    .await?;
    for (code, qty, expiry) in lots {
        xlarge_module_stock::published::receive(
            &shop.handle,
            &shop.owner.principal().user,
            xlarge_module_stock::published::Receiving {
                sku: sku.into(),
                lot: Some((*code).into()),
                produced_on: None,
                expires_on: expiry.map(str::to_string),
                to: "STOCK".into(),
                qty: d(qty),
                unit: None,
                value: d(qty) * d("10"),
                reference: (*code).into(),
                rate: None,
                variant: None,
            },
            "2026-10-13",
        )
        .await?;
    }
    let bill = xlarge_module_manufacturing::making::add_bill(
        &shop.handle,
        serde_json::from_value(json!({ "product": "KIT", "name": format!("{sku} bill") }))
            .expect("a bill"),
    )
    .await?;
    let bill = xlarge_module_manufacturing::making::add_part(
        &shop.handle,
        serde_json::from_value(
            json!({ "id": bill.id, "version": bill.version, "product": sku, "qty": "2" }),
        )
        .expect("a part"),
    )
    .await?;
    Ok(bill.row.id)
}

async fn asked_for(handle: &Handle, sku: &str) -> Result<Vec<Decimal>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE qty FROM material_request
             WHERE product.sku = $sku AND state = 'pending'",
        )
        .bind(("sku", sku.to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    found
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

#[tokio::test]
async fn a_send_skips_a_batch_on_its_removal_day() -> Result<()> {
    let shop = shop().await?;
    let painter = orders::register(
        &shop.owner,
        NewSubcontractor {
            partner: shop.painter.clone(),
            specialty: None,
            note: None,
        },
    )
    .await?;
    let bill = tracked(
        &shop,
        "B",
        &[("EARLY", "20", Some("2026-10-21")), ("OPEN", "20", None)],
    )
    .await?;
    let product = xlarge_module_products::published::by_sku(&shop.handle, "B")
        .await?
        .expect("B");
    xlarge_module_stock::levels::set_item(
        &shop.handle,
        serde_json::from_value(json!({ "id": product.id, "removalDays": 7 })).expect("a setting"),
        "2026-10-02",
    )
    .await?;
    let order = orders::create(
        &shop.owner,
        NewOrder {
            subcontractor: painter.id,
            bill,
            qty: d("10"),
            fee: d("5.00"),
            shelf: None,
            note: None,
        },
    )
    .await?;
    let sent = orders::send(&shop.owner, at(&order)).await?;
    assert_eq!(sent.components[0].lot.as_deref(), Some("OPEN"));
    Ok(())
}

/// Stock split across batches, and short of the component, still raises a
/// resupply. Two batches that together cover it, and neither alone does,
/// stay `one_batch_short`.
#[tokio::test]
async fn a_short_shelf_split_across_batches_still_raises_a_resupply() -> Result<()> {
    let shop = shop().await?;
    let painter = orders::register(
        &shop.owner,
        NewSubcontractor {
            partner: shop.painter.clone(),
            specialty: None,
            note: None,
        },
    )
    .await?;
    let short_bill = tracked(&shop, "B", &[("L1", "10", None), ("L2", "5", None)]).await?;
    let short = orders::create(
        &shop.owner,
        NewOrder {
            subcontractor: painter.id.clone(),
            bill: short_bill,
            qty: d("10"),
            fee: d("5.00"),
            shelf: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(short.components[0].qty, d("20"));
    let refused = orders::send(&shop.owner, at(&short))
        .await
        .expect_err("the batches together are short");
    assert_eq!(refused.code, "subcontracting.resupply_raised");
    assert_eq!(
        orders::order(&shop.owner, &short.row.id).await?.row.state,
        "draft"
    );
    assert_eq!(asked_for(&shop.handle, "B").await?, vec![d("5")]);

    let covered_bill = tracked(&shop, "C", &[("C1", "12", None), ("C2", "12", None)]).await?;
    let covered = orders::create(
        &shop.owner,
        NewOrder {
            subcontractor: painter.id,
            bill: covered_bill,
            qty: d("10"),
            fee: d("5.00"),
            shelf: None,
            note: None,
        },
    )
    .await?;
    let refused = orders::send(&shop.owner, at(&covered))
        .await
        .expect_err("no one batch covers it");
    assert_eq!(refused.code, "subcontracting.one_batch_short");
    assert!(asked_for(&shop.handle, "C").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn a_subcontractor_opens_their_link_sees_their_orders_and_says_what_came_back() -> Result<()>
{
    let shop = shop().await?;
    let order = an_order(&shop, "10").await?;
    let sent = orders::send(&shop.owner, at(&order)).await?;
    assert_eq!(sent.row.state, "sent");

    let issued = portal::issue(
        &shop.owner,
        ForSubcontractor {
            subcontractor: shop.painter.clone(),
        },
    )
    .await?;
    let opened = portal::open(
        &shop.handle,
        Opening {
            link: issued.secret_link.clone(),
        },
    )
    .await?;
    let token = opened.session["token"].as_str().expect("a token");
    let theirs = Ctx::open(&shop.db, &Store::in_memory(), "acme", token).await?;

    let seen = portal::orders_for(&theirs, Page::default()).await?;
    assert_eq!(seen.rows.len(), 1);
    assert_eq!(seen.rows[0].row.id, sent.row.id);
    assert!(seen.rows[0].returned.is_none());

    let said = portal::record_return(
        &theirs,
        RecordingReturn {
            id: sent.row.id.clone(),
            qty: d("10"),
            lot: Some("URT-1".into()),
            note: Some("Ten painted".into()),
        },
    )
    .await?;
    assert_eq!(said.qty, d("10"));
    assert_eq!(said.lot.as_deref(), Some("URT-1"));
    assert_eq!(
        said.recorded_by,
        "portal:subcontractor:".to_string() + &shop.painter
    );
    let again = portal::orders_for(&theirs, Page::default()).await?;
    assert_eq!(
        again.rows[0].returned.as_ref().map(|one| one.qty),
        Some(d("10"))
    );

    // The workshop receives; the subcontractor can no longer answer for it.
    orders::receive(
        &shop.owner,
        At {
            id: sent.row.id.clone(),
            version: sent.row.version,
        },
    )
    .await?;
    refused_with(
        portal::record_return(
            &theirs,
            RecordingReturn {
                id: sent.row.id,
                qty: d("1"),
                lot: None,
                note: None,
            },
        )
        .await,
        "subcontracting.return_not_open",
    );

    // Another link issued replaces the first: the old session is gone.
    let _second = portal::issue(
        &shop.owner,
        ForSubcontractor {
            subcontractor: shop.painter.clone(),
        },
    )
    .await?;
    let old = Ctx::open(&shop.db, &Store::in_memory(), "acme", token).await;
    assert!(old.is_err(), "the replaced link opened a session still");
    Ok(())
}

// A customer's portal session is not a subcontractor's, however alike the
// two doors look: it holds the portal permission, and every action here asks
// for the subject a subcontractor's link opened.
#[tokio::test]
async fn a_customers_portal_session_never_sees_a_subcontractors_orders() -> Result<()> {
    let shop = shop().await?;
    let order = an_order(&shop, "10").await?;
    let sent = orders::send(&shop.owner, at(&order)).await?;
    let customer = xlarge_module_partners::actions::create(
        &shop.handle,
        serde_json::from_value(json!({ "name": "Buyer Ltd", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?;
    let (token, _) = identity::open_portal_session(&shop.handle, &customer.id).await?;
    let theirs = Ctx::open(&shop.db, &Store::in_memory(), "acme", &token).await?;

    refused_with(
        portal::orders_for(&theirs, Page::default()).await,
        "portal.only_for_a_customer",
    );
    refused_with(
        portal::order_for(&theirs, &sent.row.id).await,
        "portal.only_for_a_customer",
    );
    Ok(())
}

// invariant 996
#[tokio::test]
async fn one_workspaces_subcontractors_are_another_workspaces_never() -> Result<()> {
    let shop = shop().await?;
    let order = an_order(&shop, "10").await?;
    let other = workspace(&shop.db, "globex", "TRY").await?;
    let _ = other;
    let stranger = person(&shop.db, "globex", "sam@example.com", Role::Owner).await?;
    assert!(
        orders::subcontractors(stranger.handle(), Page::default())
            .await?
            .rows
            .is_empty()
    );
    refused_with(
        orders::subcontractor(stranger.handle(), &shop.painter).await,
        "subcontracting.no_such_subcontractor",
    );
    refused_with(
        orders::order(&stranger, &order.row.id).await,
        "subcontracting.no_such_order",
    );
    Ok(())
}

fn one_page(cursor: Option<String>, query: Option<&str>) -> Page {
    Page {
        cursor,
        limit: Some(1),
        query: query.map(str::to_string),
    }
}

/// Subcontractors, bills and the portal's orders each return a page and the
/// cursor, and a search still finds the row that is not first.
#[tokio::test]
async fn the_lists_turn_the_page_and_a_search_still_finds_the_later_row() -> Result<()> {
    let shop = shop().await?;
    let painter = orders::register(
        &shop.owner,
        NewSubcontractor {
            partner: shop.painter.clone(),
            specialty: None,
            note: None,
        },
    )
    .await?;
    let zinc = xlarge_module_partners::actions::create(
        &shop.handle,
        serde_json::from_value(json!({ "name": "Zinc Ltd", "kind": "supplier" }))
            .expect("a partner"),
    )
    .await?;
    orders::register(
        &shop.owner,
        NewSubcontractor {
            partner: zinc.id,
            specialty: Some("Rarecoat".into()),
            note: None,
        },
    )
    .await?;
    let first = orders::subcontractors(&shop.handle, one_page(None, None)).await?;
    assert_eq!(first.rows.len(), 1);
    let cursor = first.next_cursor.clone().expect("a second subcontractor");
    let second = orders::subcontractors(&shop.handle, one_page(Some(cursor), None)).await?;
    assert_eq!(second.rows.len(), 1);
    assert!(second.next_cursor.is_none());
    assert_ne!(first.rows[0].id, second.rows[0].id);
    let found = orders::subcontractors(&shop.handle, one_page(None, Some("rarecoat"))).await?;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].specialty.as_deref(), Some("Rarecoat"));
    assert!(found.next_cursor.is_none());

    xlarge_module_manufacturing::making::add_bill(
        &shop.handle,
        serde_json::from_value(json!({ "product": "KIT", "name": "Zebra coat" })).expect("a bill"),
    )
    .await?;
    let bills = orders::bills(&shop.handle, one_page(None, None)).await?;
    assert_eq!(bills.rows.len(), 1);
    let cursor = bills.next_cursor.clone().expect("a second bill");
    let bills_next = orders::bills(&shop.handle, one_page(Some(cursor), None)).await?;
    assert_eq!(bills_next.rows.len(), 1);
    assert!(bills_next.next_cursor.is_none());
    let zebra = orders::bills(&shop.handle, one_page(None, Some("zebra"))).await?;
    assert_eq!(zebra.rows.len(), 1);
    assert_eq!(zebra.rows[0].name, "Zebra coat");

    let _first_order = orders::create(
        &shop.owner,
        NewOrder {
            subcontractor: painter.id.clone(),
            bill: shop.bill.clone(),
            qty: d("1"),
            fee: d("5.00"),
            shelf: None,
            note: None,
        },
    )
    .await?;
    let _second_order = orders::create(
        &shop.owner,
        NewOrder {
            subcontractor: painter.id.clone(),
            bill: shop.bill,
            qty: d("2"),
            fee: d("5.00"),
            shelf: None,
            note: None,
        },
    )
    .await?;
    let issued = portal::issue(
        &shop.owner,
        ForSubcontractor {
            subcontractor: shop.painter.clone(),
        },
    )
    .await?;
    let opened = portal::open(
        &shop.handle,
        Opening {
            link: issued.secret_link,
        },
    )
    .await?;
    let token = opened.session["token"].as_str().expect("a token");
    let theirs = Ctx::open(&shop.db, &Store::in_memory(), "acme", token).await?;
    let portal_page = portal::orders_for(&theirs, one_page(None, None)).await?;
    assert_eq!(portal_page.rows.len(), 1);
    let cursor = portal_page.next_cursor.clone().expect("a second order");
    let portal_next = portal::orders_for(&theirs, one_page(Some(cursor), None)).await?;
    assert_eq!(portal_next.rows.len(), 1);
    assert_ne!(portal_page.rows[0].row.id, portal_next.rows[0].row.id);
    assert!(portal_next.next_cursor.is_none());
    Ok(())
}

/// Three fees of 1.5215 reach a half-unit tie at three places.
async fn fee_currency_places(currency: &str, fee: &str, worth: &str) -> Result<()> {
    let shop = shop_in(currency).await?;
    let order = order_with_fee(&shop, "3", "1.5215").await?;
    let sent = orders::send(&shop.owner, at(&order)).await?;
    let received = orders::receive(&shop.owner, at(&sent)).await?;
    assert_eq!(received.row.worth, Some(d(worth)), "{currency}");
    let due: Vec<Due> = books_due(&shop.handle)
        .await?
        .into_iter()
        .filter(|one| one.kind == books::kind::SUBCONTRACT_FEE)
        .collect();
    assert_eq!(due.len(), 1, "{currency}: {due:?}");
    assert_eq!(due[0].amount, d(fee), "{currency}");
    let stock = xlarge_module_stock::actions::cost(&shop.handle, "KIT").await?;
    assert_eq!(stock.on_hand_value, d("60") + due[0].amount);
    let draft = order_with_fee(&shop, "3", "1.5215").await?;
    let (changed, preview) = if currency == "JPY" {
        ("KWD", "4.565")
    } else {
        ("JPY", "5")
    };
    shop.db
        .platform()
        .await?
        .conn()
        .query("UPDATE tenant:acme SET base_currency = $currency, version += 1")
        .bind(("currency", changed))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let kept = orders::order(&shop.owner, &received.row.id).await?;
    assert_eq!(
        [
            order.fee_total,
            sent.fee_total,
            received.fee_total,
            kept.fee_total
        ],
        [due[0].amount; 4],
        "{currency}"
    );
    let draft = orders::order(&shop.owner, &draft.row.id).await?;
    assert_eq!(draft.fee_total, d(preview));
    Ok(())
}

#[tokio::test]
async fn fee_currency_places_jpy() -> Result<()> {
    fee_currency_places("JPY", "5", "65").await
}

#[tokio::test]
async fn fee_currency_places_kwd() -> Result<()> {
    fee_currency_places("KWD", "4.565", "64.565").await
}

#[tokio::test]
async fn fee_currency_places_try() -> Result<()> {
    fee_currency_places("TRY", "4.56", "64.56").await
}

fn check_order_page(order: &Order, currency: &str) {
    use xlarge_catalog::{ServerMessage, SurfaceDef};

    let page = SurfaceDef::parse(include_str!("../surfaces/order.toml")).expect("order screen");
    let messages = page.to_messages(json!({"order": order}));
    let ServerMessage::UpdateComponents { components, .. } = &messages[1] else {
        panic!("missing order components");
    };
    let details = components
        .iter()
        .find(|c| c.id == "details")
        .expect("order details");
    let rows = details.properties["rows"].as_array().expect("detail rows");
    let ServerMessage::UpdateDataModel { value, .. } = &messages[2] else {
        panic!("missing order data");
    };
    for (field, amount) in [
        ("materials", order.row.materials),
        ("worth", order.row.worth),
    ] {
        let amount = amount.expect("received cost");
        assert!(
            amount.scale() > 3,
            "{currency} {field} should retain the repeating average"
        );
        assert_eq!(
            value["order"][field],
            amount.to_string(),
            "{currency} {field}"
        );
        let row = rows.iter().find(|row| row["field"] == field).expect(field);
        assert_eq!(row["format"], "money", "{currency} {field}");
    }
}

/// Two units at 250 / 30 each leave a repeating material cost. Adding the
/// fee to that cost can discard a digit, so subtraction cannot recover it.
async fn repeating_average(currency: &str, fee: &str) -> Result<()> {
    let shop = shop_in(currency).await?;
    receive_a(&shop.handle, &shop.owner, "10", "50", "R-2").await?;
    let draft = order_with_fee(&shop, "1", fee).await?;
    let sent = orders::send(&shop.owner, at(&draft)).await?;
    let received = orders::receive(&shop.owner, at(&sent)).await?;
    let posted = books_due(&shop.handle)
        .await?
        .into_iter()
        .find(|entry| entry.kind == books::kind::SUBCONTRACT_FEE)
        .expect("posted fee")
        .amount;
    assert_eq!(posted, d(fee));
    let current = orders::order(&shop.owner, &received.row.id).await?;
    let mut response = shop
        .handle
        .conn()
        .query("SELECT VALUE posted_fee ?? 0dec FROM subcontract_order")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let stored: Vec<Decimal> = response.take(0).map_err(AppError::from)?;

    check_order_page(&current, currency);

    // Recreate a version 3 receipt with no recorded fee.
    shop.handle
        .conn()
        .query(
            "REMOVE EVENT subcontract_order_done_is_final ON TABLE subcontract_order;
             UPDATE subcontract_order SET posted_fee = NONE, version += 1 WHERE posted_fee != NONE;
             REMOVE FIELD IF EXISTS posted_fee ON subcontract_order;
             UPDATE _schema_version:subcontracting SET version = 3, fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(xlarge_module_subcontracting::migrate(&shop.handle).await?);
    let old = orders::order(&shop.owner, &received.row.id).await?;
    assert_eq!(
        [
            received.fee_total.to_string(),
            current.fee_total.to_string(),
            old.fee_total.to_string()
        ],
        [fee, fee, fee]
    );
    assert_eq!(stored, vec![posted]);
    assert_eq!(json!(current)["feeTotal"], fee);
    assert_eq!(json!(old)["feeTotal"], fee);
    Ok(())
}

#[tokio::test]
async fn repeating_average_jpy() -> Result<()> {
    repeating_average("JPY", "65").await
}

#[tokio::test]
async fn repeating_average_try() -> Result<()> {
    repeating_average("TRY", "65").await
}

#[tokio::test]
async fn repeating_average_kwd() -> Result<()> {
    repeating_average("KWD", "65.125").await
}

#[tokio::test]
async fn repeating_average_whole_fee_has_no_trailing_zeros() -> Result<()> {
    repeating_average("TRY", "5").await
}
