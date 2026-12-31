//! A blanket order lends its price to a purchase line and the quantity left
//! falls (spec 178). The soonest end that can still cover the line wins.

use rust_decimal::Decimal;
use xlarge_module_purchase::model::{
    At, LineChange, NewBlanket, NewBlanketLine, NewLine, NewOrder, NewSupplierPrice,
};
use xlarge_module_purchase::{blankets, orders, prices};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    buyer: Ctx,
    supplier: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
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
    for module in ["stock", "purchase"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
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
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed_locations(&handle).await?;
    xlarge_module_purchase::migrate(&handle).await?;
    xlarge_module_purchase::seed(&handle).await?;
    for (email, role) in [
        ("buyer@example.com", Role::Operator),
        ("manager@example.com", Role::Manager),
    ] {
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
    }
    let supplier = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(serde_json::json!({ "name": "Reagent Co", "kind": "supplier" }))
            .expect("a supplier"),
    )
    .await?
    .id;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "ACID".into(),
            name: "Sulphuric acid".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BASE".into(),
            name: "Sodium hydroxide".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: None,
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "buyer@example.com", "a long enough password").await?;
    let buyer = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok(World {
        handle,
        buyer,
        supplier,
    })
}

async fn agree(
    world: &World,
    ends: &str,
    qty: &str,
    price: &str,
) -> Result<xlarge_module_purchase::model::Blanket> {
    let draft = blankets::add(
        &world.buyer,
        NewBlanket {
            partner: world.supplier.clone(),
            from_on: "2020-01-01".into(),
            to_on: ends.into(),
            currency: None,
        },
    )
    .await?;
    blankets::add_line(
        &world.buyer,
        NewBlanketLine {
            id: draft.id.clone(),
            product: "ACID".into(),
            qty: d(qty),
            unit_price: d(price),
        },
    )
    .await?;
    let draft = blankets::get(&world.handle, &draft.id).await?;
    super::rules::offered(&world.buyer, &draft.id, "open", true).await?;
    blankets::open(
        &world.buyer,
        At {
            id: draft.id,
            version: draft.version,
        },
    )
    .await
}

async fn buy(
    world: &World,
    product: &str,
    qty: &str,
    price: &str,
) -> Result<xlarge_module_purchase::model::LineView> {
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id,
            product: product.into(),
            variant: None,
            qty: d(qty),
            unit: Some("KG".into()),
            unit_price: d(price),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await
}

fn code_of(err: AppError) -> String {
    err.code
}

#[tokio::test]
async fn blanket_sets_the_price_and_the_remaining_drops() -> Result<()> {
    let world = ready().await?;

    let empty = blankets::add(
        &world.buyer,
        NewBlanket {
            partner: world.supplier.clone(),
            from_on: "2020-01-01".into(),
            to_on: "2099-12-31".into(),
            currency: None,
        },
    )
    .await?;
    assert!(empty.code.starts_with("CZV-"), "{}", empty.code);
    super::rules::offered(&world.buyer, &empty.id, "open", false).await?;
    let err = blankets::open(
        &world.buyer,
        At {
            id: empty.id.clone(),
            version: empty.version,
        },
    )
    .await
    .expect_err("no lines");
    assert_eq!(code_of(err), "purchase.blanket_empty");
    let err = blankets::add(
        &world.buyer,
        NewBlanket {
            partner: world.supplier.clone(),
            from_on: "2099-12-31".into(),
            to_on: "2020-01-01".into(),
            currency: None,
        },
    )
    .await
    .expect_err("the period runs backwards");
    assert_eq!(code_of(err), "purchase.blanket_window");

    // A draft does not lend its price, and a typed price stays.
    let draft = blankets::add(
        &world.buyer,
        NewBlanket {
            partner: world.supplier.clone(),
            from_on: "2020-01-01".into(),
            to_on: "2099-12-31".into(),
            currency: None,
        },
    )
    .await?;
    blankets::add_line(
        &world.buyer,
        NewBlanketLine {
            id: draft.id.clone(),
            product: "ACID".into(),
            qty: d("10"),
            unit_price: d("7.5"),
        },
    )
    .await?;
    let err = blankets::add_line(
        &world.buyer,
        NewBlanketLine {
            id: draft.id.clone(),
            product: "ACID".into(),
            qty: d("1"),
            unit_price: d("1"),
        },
    )
    .await
    .expect_err("one line per product");
    assert_eq!(code_of(err), "purchase.blanket_has_product");
    let typed = buy(&world, "ACID", "4", "8").await?;
    assert_eq!(typed.line.unit_price, d("8"));
    assert_eq!(
        blankets::get(&world.handle, &draft.id).await?.lines[0].taken,
        d("0")
    );

    prices::set(
        &world.buyer,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: world.supplier.clone(),
            currency: None,
            min_qty: d("1"),
            unit_price: d("9"),
            lead_days: None,
            supplier_code: None,
            valid_from: None,
            valid_to: None,
        },
    )
    .await?;
    let listed = buy(&world, "ACID", "4", "8").await?;
    assert_eq!(listed.line.unit_price, d("9"));

    let first = blankets::open(
        &world.buyer,
        At {
            id: draft.id.clone(),
            version: blankets::get(&world.handle, &draft.id).await?.version,
        },
    )
    .await?;
    let err = blankets::add_line(
        &world.buyer,
        NewBlanketLine {
            id: first.id.clone(),
            product: "BASE".into(),
            qty: d("1"),
            unit_price: d("1"),
        },
    )
    .await
    .expect_err("open");
    assert_eq!(code_of(err), "purchase.blanket_not_draft");
    let drawn = buy(&world, "ACID", "4", "8").await?;
    assert_eq!(drawn.line.unit_price, d("7.50"));
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("4")
    );
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].remaining,
        d("6")
    );
    // A product the blanket does not name keeps the price it was given.
    let other = buy(&world, "BASE", "3", "4").await?;
    assert_eq!(other.line.unit_price, d("4"));

    // The soonest end that can cover the line wins over a later, cheaper one.
    let sooner = agree(&world, "2027-01-01", "100", "3").await?;
    let soon = buy(&world, "ACID", "2", "8").await?;
    assert_eq!(soon.line.unit_price, d("3.00"));
    assert_eq!(
        blankets::get(&world.handle, &sooner.id).await?.lines[0].taken,
        d("2")
    );
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("4")
    );

    let shortest = agree(&world, "2026-12-31", "1", "2").await?;
    let skipped = buy(&world, "ACID", "5", "8").await?;
    assert_eq!(skipped.line.unit_price, d("3.00"));
    assert_eq!(
        blankets::get(&world.handle, &shortest.id).await?.lines[0].taken,
        d("0")
    );
    assert_eq!(
        blankets::get(&world.handle, &sooner.id).await?.lines[0].taken,
        d("7")
    );

    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let err = orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("1000"),
            unit: Some("KG".into()),
            unit_price: d("8"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await
    .expect_err("nothing can cover a thousand");
    assert_eq!(code_of(err), "purchase.blanket_short");
    assert!(
        orders::get(&world.handle, &order.row.id)
            .await?
            .lines
            .is_empty()
    );

    let raised = orders::update_line(
        &world.buyer,
        LineChange {
            id: soon.line.id.clone(),
            version: soon.line.version,
            qty: Some(d("6")),
            unit_price: Some(d("1")),
            discount: None,
            expected_on: None,
        },
    )
    .await?;
    assert_eq!(raised.line.qty, d("6"));
    assert_eq!(raised.line.unit_price, d("3.00"));
    assert_eq!(
        blankets::get(&world.handle, &sooner.id).await?.lines[0].taken,
        d("11")
    );
    let err = orders::update_line(
        &world.buyer,
        LineChange {
            id: soon.line.id.clone(),
            version: raised.line.version,
            qty: Some(d("200")),
            unit_price: None,
            discount: None,
            expected_on: None,
        },
    )
    .await
    .expect_err("past what is left");
    assert_eq!(code_of(err), "purchase.blanket_short");
    let stayed = orders::line(&world.handle, &soon.line.id).await?;
    assert_eq!(stayed.line.qty, d("6"));
    assert_eq!(
        blankets::get(&world.handle, &sooner.id).await?.lines[0].taken,
        d("11")
    );

    // The shorter blankets would still cover one kilogram. Close them so the
    // next line has only the first blanket to draw.
    for blanket in [&sooner, &shortest] {
        let now = blankets::get(&world.handle, &blanket.id).await?;
        blankets::close(
            &world.buyer,
            At {
                id: now.id,
                version: now.version,
            },
        )
        .await?;
    }
    orders::remove_line(&world.buyer, &drawn.line.id).await?;
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("0")
    );

    let held = buy(&world, "ACID", "1", "8").await?;
    assert_eq!(held.line.unit_price, d("7.50"));
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("1")
    );
    let holding = orders::get(&world.handle, &held.order).await?;
    orders::cancel(
        &world.buyer,
        At {
            id: holding.row.id,
            version: holding.row.version,
        },
    )
    .await?;
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("0")
    );

    let waiting_line = buy(&world, "ACID", "1", "8").await?;
    let waiting = orders::submit(
        &world.buyer,
        At {
            id: waiting_line.order.clone(),
            version: orders::get(&world.handle, &waiting_line.order)
                .await?
                .row
                .version,
        },
    )
    .await?;
    assert_eq!(waiting.row.state, "waiting");
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("1")
    );
    let back = orders::withdraw(
        &world.buyer,
        At {
            id: waiting.row.id.clone(),
            version: waiting.row.version,
        },
    )
    .await?;
    assert_eq!(back.row.state, "draft");
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("1"),
        "taking an order back to draft keeps the quantity"
    );
    orders::cancel(
        &world.buyer,
        At {
            id: back.row.id,
            version: back.row.version,
        },
    )
    .await?;
    assert_eq!(
        blankets::get(&world.handle, &first.id).await?.lines[0].taken,
        d("0")
    );

    let now = blankets::get(&world.handle, &first.id).await?;
    blankets::close(
        &world.buyer,
        At {
            id: now.id,
            version: now.version,
        },
    )
    .await?;
    let closed = buy(&world, "ACID", "4", "8").await?;
    assert_eq!(closed.line.unit_price, d("9"));

    let later = blankets::add(
        &world.buyer,
        NewBlanket {
            partner: world.supplier.clone(),
            from_on: "2098-01-01".into(),
            to_on: "2099-12-31".into(),
            currency: None,
        },
    )
    .await?;
    blankets::add_line(
        &world.buyer,
        NewBlanketLine {
            id: later.id.clone(),
            product: "ACID".into(),
            qty: d("100"),
            unit_price: d("1"),
        },
    )
    .await?;
    let later = blankets::open(
        &world.buyer,
        At {
            id: later.id.clone(),
            version: blankets::get(&world.handle, &later.id).await?.version,
        },
    )
    .await?;
    let outside = buy(&world, "ACID", "4", "8").await?;
    assert_eq!(outside.line.unit_price, d("9"));
    assert_eq!(
        blankets::get(&world.handle, &later.id).await?.lines[0].taken,
        d("0")
    );

    let other_supplier = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({ "name": "Other Co", "kind": "supplier" }))
            .expect("a supplier"),
    )
    .await?
    .id;
    let foreign = blankets::add(
        &world.buyer,
        NewBlanket {
            partner: other_supplier,
            from_on: "2020-01-01".into(),
            to_on: "2099-12-31".into(),
            currency: None,
        },
    )
    .await?;
    blankets::add_line(
        &world.buyer,
        NewBlanketLine {
            id: foreign.id.clone(),
            product: "ACID".into(),
            qty: d("100"),
            unit_price: d("1"),
        },
    )
    .await?;
    blankets::open(
        &world.buyer,
        At {
            id: foreign.id.clone(),
            version: blankets::get(&world.handle, &foreign.id).await?.version,
        },
    )
    .await?;
    let ours = buy(&world, "ACID", "4", "8").await?;
    assert_eq!(ours.line.unit_price, d("9"));
    assert_eq!(
        blankets::get(&world.handle, &foreign.id).await?.lines[0].taken,
        d("0")
    );
    Ok(())
}

#[tokio::test]
async fn late_documents_date_blankets() -> Result<()> {
    let world = ready().await?;
    world
        .buyer
        .db()
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-01-01T09:00:00Z").expect("instant"));
    let draft = blankets::add(
        &world.buyer,
        NewBlanket {
            partner: world.supplier.clone(),
            from_on: "2025-12-31".into(),
            to_on: "2027-01-01".into(),
            currency: None,
        },
    )
    .await?;
    assert_eq!(draft.code, "CZV-2025-0001");
    Ok(())
}
