//! A purchase order, a request for quotation, a supplier invoice and a
//! blanket order belong to one company (spec 189). A person in one company
//! does not list, read or change another's. A new order takes the company
//! the session is working in. A supplier invoice takes its order's company.
//! A purchase line draws only a blanket of its own company. A row written
//! before the field still reads as `company:the`. The same supplier number
//! in another company does not lower what this invoice still has open, and
//! that company may hold the same number until its day.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_purchase::model::{
    At, NewBlanket, NewBlanketLine, NewLine, NewOrder, NewRequest, NewReturn, NewRfq,
    NewSupplierInvoice, NewSupplierPayment, NewSupplierPrice, OrderChange, OrderFilter, Ordering,
    Receiving, RequestFilter, StateFilter, VoidSupplierPayment,
};
use xlarge_module_purchase::{
    blankets, orders, payments, prices, published, requests, returns, rfqs, supplier_invoices,
};
use xlarge_platform::approval;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;

use crate::rules::ready;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn company_of(handle: &Handle, table: &str, id: &str) -> Result<Option<String>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company) FROM type::record('{table}', $id)"
        ))
        .bind(("id", id.to_string()))
        .await?;
    response.take(0).map_err(Into::into)
}

async fn south_of(world: &crate::rules::World) -> Result<Ctx> {
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let ada = identity::create_user(
        &world.handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &ada.id).await?;
    let grant =
        identity::sign_in(&world.handle, "ada@south.example", "a long enough password").await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await
}

#[tokio::test]
async fn a_person_in_one_company_does_not_touch_anothers_buying() -> Result<()> {
    let world = ready().await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let rfq = rfqs::add(
        &world.buyer,
        NewRfq {
            product: "ACID".into(),
            qty: d("1"),
            unit: None,
            currency: None,
            needed_by: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        company_of(&world.handle, "purchase_order", &order.row.id).await?,
        Some("the".to_string())
    );
    assert_eq!(
        company_of(&world.handle, "rfq", &rfq.row.id).await?,
        Some("the".to_string())
    );

    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('purchase_order', $id) SET
                 dropship = true, version = version + 1",
        )
        .bind(("id", order.row.id.clone()))
        .await?
        .check()?;
    let bill = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "SUP-189".into(),
            day: world.buyer.today().to_string(),
            net: Some(Some(d("10"))),
            vat: Some(Some(d("2"))),
        },
    )
    .await?;
    assert_eq!(
        company_of(&world.handle, "purchase_invoice", &bill.id).await?,
        Some("the".to_string())
    );

    let paid = payments::record(
        &world.buyer,
        NewSupplierPayment {
            id: bill.id.clone(),
            paid_on: world.buyer.today().to_string(),
            amount: d("1"),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;

    let south = south_of(&world).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));

    let hidden = payments::payment(south.handle(), &paid.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the payment").code,
        "purchase.no_such_payment"
    );
    assert_eq!(
        payments::payment(world.buyer.handle(), &paid.id).await?.id,
        paid.id
    );
    let hidden = orders::get(south.handle(), &order.row.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the order").code,
        "purchase.no_such_order"
    );
    let orders = orders::list(south.handle(), Page::default(), OrderFilter::default()).await?;
    assert!(orders.rows.iter().all(|row| row.id != order.row.id));
    let changed = orders::update(
        &south,
        OrderChange {
            id: order.row.id.clone(),
            version: order.row.version,
            partner: None,
            currency: None,
            note: Some(Some("stolen".into())),
            supplier_despatch: None,
        },
    )
    .await;
    assert_eq!(
        changed.expect_err("south does not change the order").code,
        "purchase.no_such_order"
    );

    let hidden = rfqs::get(south.handle(), &rfq.row.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the request").code,
        "purchase.no_such_rfq"
    );
    let rfqs = rfqs::list(
        south.handle(),
        Page::default(),
        StateFilter {
            state: Some("all".into()),
        },
    )
    .await?;
    assert!(rfqs.rows.iter().all(|row| row.id != rfq.row.id));
    let closed = rfqs::close(
        &south,
        At {
            id: rfq.row.id.clone(),
            version: rfq.row.version,
        },
    )
    .await;
    assert_eq!(
        closed.expect_err("south does not close the request").code,
        "purchase.no_such_rfq"
    );

    let hidden = payments::shown(south.handle(), &bill.id).await;
    assert_eq!(
        hidden
            .expect_err("south does not open the supplier invoice")
            .code,
        "purchase.no_such_invoice"
    );
    let open = xlarge_module_purchase::published::open_payables(&south).await?;
    assert!(open.iter().all(|row| row.id != bill.id));

    let reading = south.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT code FROM purchase_order")
        .await?;
    let seen: Vec<serde_json::Value> = response.take(0)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        !seen.contains(&order.row.code),
        "a query on the company session still hides the other company's order; saw {seen}"
    );
    reading
        .conn()
        .query(
            "UPDATE type::record('purchase_order', $id) SET note = 'stolen', version = version + 1",
        )
        .bind(("id", order.row.id.clone()))
        .await
        .ok();
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE note FROM type::record('purchase_order', $id)")
        .bind(("id", order.row.id.clone()))
        .await?;
    let note: Option<String> = response.take(0)?;
    assert_ne!(note.as_deref(), Some("stolen"));

    let own = orders::create(
        &south,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        company_of(&world.handle, "purchase_order", &own.row.id).await?,
        Some("south".to_string())
    );
    let own_rfq = rfqs::add(
        &south,
        NewRfq {
            product: "ACID".into(),
            qty: d("2"),
            unit: None,
            currency: None,
            needed_by: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        company_of(&world.handle, "rfq", &own_rfq.row.id).await?,
        Some("south".to_string())
    );
    Ok(())
}

/// An order written before the field reads as the workspace's first company,
/// and a migrate leaves it readable.
#[tokio::test]
async fn an_order_from_before_the_field_still_reads() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON purchase_order")
        .await?
        .check()?;
    let by = world.buyer.principal().user.clone();
    world
        .handle
        .conn()
        .query(
            "CREATE purchase_order:old SET code = 'SAS-OLD',
                 partner = type::record('partner', $partner), currency = 'TRY',
                 created_by = type::record('app_user', $by);",
        )
        .bind(("partner", world.supplier.clone()))
        .bind(("by", by))
        .await?
        .check()?;
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON purchase_order TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;
    let old = orders::get(&world.handle, "old").await?;
    assert_eq!(old.row.code, "SAS-OLD");
    xlarge_module_purchase::migrate(&world.handle).await?;
    let old = orders::get(world.buyer.handle(), "old").await?;
    assert_eq!(old.row.code, "SAS-OLD");
    Ok(())
}

/// A blanket is one company's commitment. Another company does not read it,
/// and a purchase line does not take its price.
#[tokio::test]
async fn a_person_in_one_company_does_not_touch_anothers_blanket() -> Result<()> {
    let world = ready().await?;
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
    assert_eq!(draft.company, "the");
    blankets::add_line(
        &world.buyer,
        NewBlanketLine {
            id: draft.id.clone(),
            product: "ACID".into(),
            qty: d("100"),
            unit_price: d("1"),
        },
    )
    .await?;

    let south = south_of(&world).await?;
    let hidden = blankets::get(south.handle(), &draft.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the blanket").code,
        "purchase.no_such_blanket"
    );
    let rows = blankets::list(south.handle()).await?;
    assert!(rows.iter().all(|row| row.id != draft.id));

    let reading = south.handle().company_read();
    let mut response = reading
        .conn()
        .query("SELECT code FROM purchase_blanket")
        .await?;
    let seen: Vec<serde_json::Value> = response.take(0)?;
    let seen = serde_json::to_string(&seen).unwrap_or_default();
    assert!(
        !seen.contains(&draft.code),
        "a query on the company session still hides the other company's blanket; saw {seen}"
    );
    reading
        .conn()
        .query("UPDATE type::record('purchase_blanket', $id) SET version = version + 1")
        .bind(("id", draft.id.clone()))
        .await
        .ok();
    let kept = blankets::get(&world.handle, &draft.id).await?;
    assert_eq!(kept.version, draft.version);

    let south_draft = blankets::add(
        &south,
        NewBlanket {
            partner: world.supplier.clone(),
            from_on: "2020-01-01".into(),
            to_on: "2099-12-31".into(),
            currency: None,
        },
    )
    .await?;
    assert_eq!(south_draft.company, "south");
    blankets::add_line(
        &south,
        NewBlanketLine {
            id: south_draft.id.clone(),
            product: "ACID".into(),
            qty: d("100"),
            unit_price: d("1"),
        },
    )
    .await?;
    blankets::open(
        &south,
        At {
            id: south_draft.id.clone(),
            version: south_draft.version,
        },
    )
    .await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let line = orders::add_line(
        &world.buyer,
        NewLine {
            id: order.row.id,
            product: "ACID".into(),
            variant: None,
            qty: d("1"),
            unit: Some("KG".into()),
            unit_price: d("8"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    // South's open blanket is not a price for this company's order. The typed
    // price stands, and south's quantity stays put. The buyer's own blanket
    // is still a draft, so it does not cover the line either.
    assert_eq!(line.line.unit_price, d("8"));
    let south_kept = blankets::get(&world.handle, &south_draft.id).await?;
    assert_eq!(south_kept.lines[0].taken, d("0"));

    let open = blankets::open(
        &world.buyer,
        At {
            id: draft.id.clone(),
            version: kept.version,
        },
    )
    .await?;
    let again = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let covered = orders::add_line(
        &world.buyer,
        NewLine {
            id: again.row.id,
            product: "ACID".into(),
            variant: None,
            qty: d("1"),
            unit: Some("KG".into()),
            unit_price: d("8"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    assert_eq!(covered.line.unit_price, d("1"));
    let own = blankets::get(&world.handle, &open.id).await?;
    assert_eq!(own.lines[0].taken, d("1"));
    let south_kept = blankets::get(&world.handle, &south_draft.id).await?;
    assert_eq!(south_kept.lines[0].taken, d("0"));
    Ok(())
}

/// A blanket written before the field reads as the workspace's first company,
/// and a migrate leaves it readable.
#[tokio::test]
async fn a_blanket_from_before_the_field_still_reads() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON purchase_blanket")
        .await?
        .check()?;
    let by = world.buyer.principal().user.clone();
    world
        .handle
        .conn()
        .query(
            "CREATE purchase_blanket:old SET code = 'CZV-OLD',
                 partner = type::record('partner', $partner), currency = 'TRY',
                 from_on = '2020-01-01', to_on = '2099-12-31',
                 created_by = type::record('app_user', $by);",
        )
        .bind(("partner", world.supplier.clone()))
        .bind(("by", by))
        .await?
        .check()?;
    world
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON purchase_blanket TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;
    let old = blankets::get(&world.handle, "old").await?;
    assert_eq!(old.code, "CZV-OLD");
    assert_eq!(old.company, "the");
    xlarge_module_purchase::migrate(&world.handle).await?;
    let old = blankets::get(world.buyer.handle(), "old").await?;
    assert_eq!(old.code, "CZV-OLD");
    assert_eq!(old.company, "the");
    Ok(())
}

/// A person in both companies, working in `company`. A fresh session, so the
/// membership is what this request reads.
async fn in_company(world: &crate::rules::World, email: &str, company: &str) -> Result<Ctx> {
    let grant = identity::sign_in(&world.handle, email, "a long enough password").await?;
    let opened = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let user = opened.principal().user.clone();
    for mine in ["the", "south"] {
        identity::add_company_member(&world.handle, mine, &user).await?;
    }
    let session = opened
        .principal()
        .session
        .clone()
        .ok_or_else(|| AppError::internal("no session"))?;
    identity::set_current_company(&world.handle, &session, &user, company).await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await
}

async fn approve(world: &crate::rules::World, manager: &Ctx, order: &str) -> Result<()> {
    let steps: Vec<String> = world
        .handle
        .conn()
        .query(
            "LET $request = (SELECT VALUE request FROM type::record('purchase_order', $id))[0];
             SELECT VALUE record::id(id) FROM approval_step
                 WHERE request = type::record('approval_request', $request) AND decision = NONE
                 ORDER BY position LIMIT 1;",
        )
        .bind(("id", order.to_string()))
        .await?
        .take(1)?;
    let step = steps
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("no step waiting"))?;
    approval::decide(
        manager,
        &xlarge_module_purchase::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    Ok(())
}

async fn order_id(handle: &Handle, code: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_order WHERE code = $code")
        .bind(("code", code.to_string()))
        .await?;
    let ids: Vec<String> = response.take(0)?;
    ids.into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("purchase.no_such_order"))
}

/// The company on each books payload this module wrote, by kind and reference.
async fn books_company(handle: &Handle) -> Result<Vec<(String, String, Option<String>)>> {
    let pending = xlarge_platform::event::pending(handle).await?;
    let mut rows = Vec::new();
    for event in pending {
        if event.name != xlarge_platform::books::DUE {
            continue;
        }
        let due = xlarge_platform::books::read(&event.payload)?;
        rows.push((due.kind, due.reference, due.company));
    }
    Ok(rows)
}

fn company_for<'a>(
    rows: &'a [(String, String, Option<String>)],
    kind: &str,
    reference: &str,
) -> Option<&'a str> {
    rows.iter()
        .find(|row| row.0 == kind && row.1 == reference)
        .and_then(|row| row.2.as_deref())
}

/// A receipt, a supplier invoice, a payment and its void name the order's
/// company. The person who posts them is working in another company, so an
/// unnamed payload would be journaled there (spec 189).
#[tokio::test]
async fn the_books_name_the_orders_company() -> Result<()> {
    let world = ready().await?;
    let south = south_of(&world).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));
    let poster = in_company(&world, "buyer@example.com", "the").await?;
    let manager = in_company(&world, "manager@example.com", "the").await?;
    assert_eq!(poster.current_company().as_deref(), Some("the"));
    assert_eq!(manager.current_company().as_deref(), Some("the"));
    let today = poster.today().to_string();

    let order = orders::create(
        &south,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        company_of(&world.handle, "purchase_order", &order.row.id).await?,
        Some("south".to_string())
    );
    orders::add_line(
        &south,
        NewLine {
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("1"),
            unit: Some("KG".into()),
            unit_price: d("100"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(south.handle(), &order.row.id).await?;
    orders::submit(&south, at_of(&order)).await?;
    approve(&world, &manager, &order.row.id).await?;
    south_depot(&south).await?;
    orders::receive(
        &poster,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("1"),
            place: "SOUTH-STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let invoice = supplier_invoices::enter(
        &poster,
        NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "SUP-SOUTH".into(),
            day: today.clone(),
            net: Some(Some(d("110"))),
            vat: Some(Some(d("20"))),
        },
    )
    .await?;
    let payment = payments::record(
        &poster,
        NewSupplierPayment {
            id: invoice.id.clone(),
            paid_on: today.clone(),
            amount: d("1"),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    payments::void(
        &manager,
        VoidSupplierPayment {
            id: payment.id,
            version: payment.version,
            void_reason: Some("Wrong company would post this".into()),
        },
    )
    .await?;

    prices::set(
        &south,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: world.supplier.clone(),
            currency: None,
            min_qty: d("1"),
            unit_price: d("40"),
            lead_days: None,
            supplier_code: None,
            valid_from: None,
            valid_to: None,
        },
    )
    .await?;
    let drop_code = published::raise_dropship(&south, "ACID", d("1"), "sale-south", None)
        .await?
        .expect("one supplier price");
    let drop_id = order_id(&world.handle, &drop_code).await?;
    supplier_invoices::enter(
        &poster,
        NewSupplierInvoice {
            id: drop_id,
            number: "DS-SOUTH".into(),
            day: today.clone(),
            net: None,
            vat: None,
        },
    )
    .await?;

    xlarge_module_products::actions::create(
        &world.handle,
        xlarge_module_products::model::NewRecord {
            sku: "ADVICE".into(),
            name: "Advice".into(),
            barcode: None,
            customs_code: None,
            unit: "KG".into(),
            kind: Some("service".into()),
        },
    )
    .await?;
    let service = published::raise_service(
        &south,
        &world.supplier,
        "ADVICE",
        d("1"),
        d("50"),
        "job-south",
        "south",
    )
    .await?;
    supplier_invoices::enter(
        &poster,
        NewSupplierInvoice {
            id: service,
            number: "SV-SOUTH".into(),
            day: today,
            net: None,
            vat: Some(Some(d("8"))),
        },
    )
    .await?;

    let rows = books_company(&world.handle).await?;
    let code = order.row.code.as_str();
    for (kind, reference) in [
        ("receipt.stock", code),
        ("supplier.vat", "SUP-SOUTH"),
        ("supplier.dearer", "SUP-SOUTH"),
        ("supplier.payment.cash", "SUP-SOUTH"),
        ("supplier.payment.cash_back", "SUP-SOUTH"),
        ("dropship.cost", "DS-SOUTH"),
        ("supplier.vat", "DS-SOUTH"),
        ("supplier.vat", "SV-SOUTH"),
    ] {
        assert_eq!(
            company_for(&rows, kind, reference),
            Some("south"),
            "{kind} {reference} was posted without the order's company; saw {rows:?}"
        );
    }
    Ok(())
}

fn at_of(order: &xlarge_module_purchase::model::Order) -> At {
    At {
        id: order.row.id.clone(),
        version: order.row.version,
    }
}

async fn series_next(handle: &Handle, key: &str) -> Result<i64> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE next FROM type::record('number_series', $key)")
        .bind(("key", key.to_string()))
        .await?;
    let next: Option<i64> = response.take(0)?;
    Ok(next.unwrap_or(0))
}

/// A return and the receipt it comes from are reached through the order's
/// company. Another company does not list them, and a refused send-back
/// does not take the next TIA number (spec 189).
#[tokio::test]
async fn a_return_is_reached_through_the_orders_company() -> Result<()> {
    let world = ready().await?;
    let grant = identity::sign_in(
        &world.handle,
        "manager@example.com",
        "a long enough password",
    )
    .await?;
    let manager = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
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
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("2"),
            unit: Some("KG".into()),
            unit_price: d("10"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(world.buyer.handle(), &order.row.id).await?;
    orders::submit(&world.buyer, at_of(&order)).await?;
    approve(&world, &manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("2"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_receipt")
        .await?;
    let receipts: Vec<String> = response.take(0)?;
    let receipt = receipts
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("purchase.no_such_receipt"))?;
    let sent = returns::send_back(
        &world.buyer,
        NewReturn {
            receipt: receipt.clone(),
            qty: d("1"),
            reason: "Broken seal".into(),
            supplier_invoice_number: "SUP-RET".into(),
            supplier_invoice_date: "2026-10-01".into(),
        },
    )
    .await?;
    let taken = series_next(&world.handle, returns::SERIES).await?;

    let south = south_of(&world).await?;
    let listed = returns::list(south.handle(), Page::default()).await?;
    assert!(
        listed.rows.iter().all(|row| row.id != sent.id),
        "south lists the other company's return"
    );
    let hidden = returns::get(south.handle(), &sent.id).await;
    assert_eq!(
        hidden.expect_err("south does not open the return").code,
        "purchase.no_such_return"
    );
    let offered = returns::receipts(south.handle(), Page::default()).await?;
    assert!(
        offered.rows.iter().all(|row| row.id != receipt),
        "south lists the other company's receipt"
    );
    let still = returns::list(world.buyer.handle(), Page::default()).await?;
    assert!(still.rows.iter().any(|row| row.id == sent.id));

    let refused = returns::send_back(
        &south,
        NewReturn {
            receipt: receipt.clone(),
            qty: d("1"),
            reason: "Not ours".into(),
            supplier_invoice_number: "SUP-RET".into(),
            supplier_invoice_date: "2026-10-01".into(),
        },
    )
    .await
    .expect_err("south does not send the other company's goods back");
    assert_eq!(refused.code, "purchase.no_such_receipt");
    assert_eq!(
        series_next(&world.handle, returns::SERIES).await?,
        taken,
        "a refused return took the next TIA number"
    );
    Ok(())
}

/// Invoice's margin reads purchase through this port. Another company's
/// receipt and return of the same product stay out of it (spec 189).
#[tokio::test]
async fn bought_stays_inside_the_orders_company() -> Result<()> {
    let world = ready().await?;
    let grant = identity::sign_in(
        &world.handle,
        "manager@example.com",
        "a long enough password",
    )
    .await?;
    let manager = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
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
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("2"),
            unit: Some("KG".into()),
            unit_price: d("12"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(world.buyer.handle(), &order.row.id).await?;
    orders::submit(&world.buyer, at_of(&order)).await?;
    approve(&world, &manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("2"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_receipt")
        .await?;
    let receipts: Vec<String> = response.take(0)?;
    let receipt = receipts.into_iter().next().expect("a receipt");
    let back = returns::send_back(
        &world.buyer,
        NewReturn {
            receipt,
            qty: d("1"),
            reason: "Broken seal".into(),
            supplier_invoice_number: "SUP-BOUGHT".into(),
            supplier_invoice_date: "2026-10-01".into(),
        },
    )
    .await?;
    let day = world.buyer.today().to_string();
    let south = south_of(&world).await?;
    let hidden = xlarge_module_purchase::bought::between(south.handle(), &day, &day).await?;
    assert!(
        hidden.is_empty(),
        "south's margin includes the other company's goods; saw {hidden:?}"
    );
    let own = xlarge_module_purchase::bought::between(world.buyer.handle(), &day, &day).await?;
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(own[0].product, "ACID");
    assert_eq!(own[0].qty, d("1"));
    assert_eq!(own[0].total, d("12.00"));
    // What the return took off the stock, by the invoice it wrote.
    let hidden = xlarge_module_purchase::bought::sent_back(south.handle()).await?;
    assert!(
        hidden.is_empty(),
        "south reads the other company's return; saw {hidden:?}"
    );
    let own = xlarge_module_purchase::bought::sent_back(world.buyer.handle()).await?;
    assert_eq!(own.len(), 1, "{own:?}");
    assert_eq!(Some(&own[0].invoice), back.invoice.as_ref());
    assert_eq!(own[0].value, d("12.00"));
    Ok(())
}

/// The supplier's number is unique per company. A return that names it
/// lowers only that company's open amount, so the other company can still
/// pay the paper in full (spec 189).
#[tokio::test]
async fn the_same_supplier_number_does_not_lower_the_other_companys_open_amount() -> Result<()> {
    let world = ready().await?;
    let grant = identity::sign_in(
        &world.handle,
        "manager@example.com",
        "a long enough password",
    )
    .await?;
    let manager = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let today = world.buyer.today().to_string();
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
            id: order.row.id.clone(),
            product: "ACID".into(),
            variant: None,
            qty: d("2"),
            unit: Some("KG".into()),
            unit_price: d("10"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    let order = orders::get(world.buyer.handle(), &order.row.id).await?;
    orders::submit(&world.buyer, at_of(&order)).await?;
    approve(&world, &manager, &order.row.id).await?;
    orders::receive(
        &world.buyer,
        Receiving {
            id: order.lines[0].id.clone(),
            qty: d("2"),
            place: "STOCK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
        },
    )
    .await?;
    let ours = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: order.row.id.clone(),
            number: "F-1".into(),
            day: today.clone(),
            net: Some(Some(d("100"))),
            vat: Some(Some(d("20"))),
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM purchase_receipt")
        .await?;
    let receipts: Vec<String> = response.take(0)?;
    let receipt = receipts
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("purchase.no_such_receipt"))?;
    returns::send_back(
        &world.buyer,
        NewReturn {
            receipt,
            qty: d("1"),
            reason: "Broken seal".into(),
            supplier_invoice_number: "F-1".into(),
            supplier_invoice_date: "2026-10-01".into(),
        },
    )
    .await?;

    let south = south_of(&world).await?;
    let other = orders::create(
        &south,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('purchase_order', $id) SET
                 dropship = true, version = version + 1",
        )
        .bind(("id", other.row.id.clone()))
        .await?
        .check()?;
    let theirs = supplier_invoices::enter(
        &south,
        NewSupplierInvoice {
            id: other.row.id.clone(),
            number: "F-1".into(),
            day: today.clone(),
            net: Some(Some(d("100"))),
            vat: Some(Some(d("20"))),
        },
    )
    .await?;

    // One of the two kilograms the paper asks 120 for, VAT and all.
    let returned = d("60");
    let home = payments::settled(&world.handle, &ours.id).await?;
    assert_eq!(
        home.returned, returned,
        "the return still lowers its own invoice"
    );
    assert_eq!(home.open, d("120") - returned);
    let away = payments::settled(&world.handle, &theirs.id).await?;
    assert_eq!(
        away.returned,
        d("0"),
        "the other company's return lowered this paper; open {} gross {}",
        away.open,
        away.gross
    );
    assert_eq!(away.open, d("120"));
    payments::record(
        &south,
        NewSupplierPayment {
            id: theirs.id.clone(),
            paid_on: today,
            amount: d("120"),
            method: "cash".into(),
            reference: None,
        },
    )
    .await?;
    let paid = payments::settled(&world.handle, &theirs.id).await?;
    assert!(paid.open.is_zero());
    Ok(())
}

/// A held supplier number is unique per company, the same way the invoice
/// is. Company A holding `F-1` does not stop company B holding `F-1` for
/// that supplier. The same company still cannot hold it twice.
#[tokio::test]
async fn another_company_may_hold_the_same_supplier_number() -> Result<()> {
    use xlarge_module_purchase::bill_hold;
    use xlarge_platform::clock::Clock;
    let world = ready().await?;
    world
        .db
        .set_clock(Clock::fixed("2026-11-01T09:00:00Z").expect("a day"));
    let supplier = xlarge_module_partners::actions::get(&world.handle, &world.supplier).await?;
    xlarge_module_partners::actions::set_auto_post(
        &world.handle,
        &supplier.id,
        supplier.version,
        true,
    )
    .await?;
    let home = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let south = south_of(&world).await?;
    let away = orders::create(
        &south,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let holding = |order: &str| NewSupplierInvoice {
        id: order.to_string(),
        number: "F-1".into(),
        day: "2026-12-01".into(),
        net: Some(Some(d("100"))),
        vat: Some(Some(d("20"))),
    };
    let held = bill_hold::hold(&world.buyer, holding(&home.row.id)).await?;
    assert_eq!(held.day, "2026-12-01");
    assert_eq!(held.state, "draft");
    let again = bill_hold::hold(&world.buyer, holding(&home.row.id))
        .await
        .expect_err("the same company already holds this number");
    assert_eq!(again.code, "purchase.bill_already_held");
    let other = bill_hold::hold(&south, holding(&away.row.id)).await?;
    assert_eq!(other.state, "draft");
    assert_ne!(other.id, held.id);
    Ok(())
}

/// What is wrong with a refusal, if anything. `asked` names another company's
/// record where it says THEIRS; the answer has to be `refusal`, and word for
/// word what the same question about a record that is not there is answered.
async fn wrongly_refused(
    registry: &Registry,
    who: &Ctx,
    (action, asked, theirs, refusal): (&str, serde_json::Value, &str, &str),
) -> Option<String> {
    let mut told = Vec::new();
    for about in [theirs, "not-there"] {
        let asked = asked.to_string().replace("THEIRS", about);
        let asked = serde_json::from_str(&asked).expect("an input");
        told.push(match registry.call(who, action, asked).await {
            Ok(answer) => format!("answered {answer}"),
            Err(err) => format!(
                "{} {} {:?} {:?}",
                err.code, err.status, err.field, err.params
            )
            .replace(about, "it"),
        });
    }
    let refused = told[0].starts_with(&format!("{refusal} "));
    (!refused || told[0] != told[1]).then(|| format!("{action} of {theirs}: {told:?}"))
}

/// A person of these companies and of no other, working in the last named.
async fn person_of(world: &crate::rules::World, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@people.example", companies.join("-"));
    let person = identity::create_user(
        &world.handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(&world.handle, company, &person.id).await?;
    }
    let grant = identity::sign_in(&world.handle, &email, "a long enough password").await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await
}

/// What one company bought: a bill, a payment on it, a receipt and a return.
struct Bought {
    bill: String,
    payment: String,
    receipt: String,
    sent_back: String,
}

async fn bought(
    world: &crate::rules::World,
    registry: &Registry,
    who: &Ctx,
    (approver, shelf, number): (&Ctx, &str, &str),
) -> Result<Bought> {
    let text = |value: &serde_json::Value| value.as_str().expect("an id").to_string();
    let today = who.today().to_string();
    let order = registry
        .call(
            who,
            "purchase.create_order",
            json!({ "partner": world.supplier }),
        )
        .await?;
    registry
        .call(
            who,
            "purchase.add_line",
            json!({ "id": order["id"], "product": "ACID", "qty": "2", "unit": "KG",
                    "unitPrice": "10", "vatCode": "KDV20A" }),
        )
        .await?;
    let order = orders::get(who.handle(), &text(&order["id"])).await?;
    orders::submit(who, at_of(&order)).await?;
    approve(world, approver, &order.row.id).await?;
    registry
        .call(
            who,
            "purchase.receive",
            json!({ "id": order.lines[0].id, "qty": "2", "place": shelf }),
        )
        .await?;
    let bill = registry
        .call(
            who,
            "purchase.enter_invoice",
            json!({ "id": order.row.id, "number": number, "day": today }),
        )
        .await?;
    let payment = registry
        .call(
            who,
            "purchase.record_payment",
            json!({ "id": bill["id"], "paidOn": today, "amount": "1", "method": "cash" }),
        )
        .await?;
    let receipts = returns::receipts(who.handle(), Page::default()).await?;
    let receipt = receipts.rows[0].id.clone();
    let sent = registry
        .call(
            who,
            "purchase.return_to_supplier",
            json!({ "receipt": receipt, "qty": "1", "reason": "Broken seal",
                    "supplierInvoiceNumber": number, "supplierInvoiceDate": today }),
        )
        .await?;
    Ok(Bought {
        bill: text(&bill["id"]),
        payment: text(&payment["id"]),
        receipt,
        sent_back: text(&sent["id"]),
    })
}

/// Every door on a supplier payment, and those beside it on the bill, the
/// receipt and the return, asked by a person of one company about the
/// other's, both ways.
#[tokio::test]
async fn a_supplier_payment_is_not_there_for_the_other_company() -> Result<()> {
    let world = ready().await?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_purchase::actions::definitions())?;
    world
        .handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await?
        .check()?;
    let first = person_of(&world, &["the"]).await?;
    let south = person_of(&world, &["south"]).await?;
    let both = person_of(&world, &["the", "south"]).await?;
    xlarge_module_stock::warehouses::add_warehouse(
        south.handle(),
        serde_json::from_value(json!({ "code": "SOUTH", "name": "South depot" }))
            .expect("a warehouse"),
    )
    .await?;
    let of_first = bought(&world, &registry, &first, (&both, "STOCK", "SUP-FIRST")).await?;
    let of_south = bought(
        &world,
        &registry,
        &south,
        (&both, "SOUTH-STOCK", "SUP-SOUTH"),
    )
    .await?;

    let written = async || -> Result<Option<String>> {
        world
            .handle
            .conn()
            .query(
                "RETURN <string> [(SELECT * FROM purchase_payment ORDER BY id),
                     (SELECT * FROM purchase_invoice ORDER BY id),
                     (SELECT * FROM purchase_return ORDER BY id),
                     (SELECT * FROM purchase_debit_note ORDER BY id)]",
            )
            .await?
            .take(0)
            .map_err(Into::into)
    };
    let before = written().await?;
    let today = first.today().to_string();
    let mut wrong = Vec::new();
    for (who, other) in [(&first, &of_south), (&south, &of_first)] {
        let (bill, payment) = (other.bill.as_str(), other.payment.as_str());
        for row in [
            (
                "purchase.payment",
                json!({ "id": "THEIRS" }),
                payment,
                "purchase.no_such_payment",
            ),
            (
                "purchase.void_payment",
                json!({ "id": "THEIRS", "version": 1, "voidReason": "not theirs" }),
                payment,
                "purchase.no_such_payment",
            ),
            (
                "purchase.record_payment",
                json!({ "id": "THEIRS", "paidOn": today, "amount": "1", "method": "cash" }),
                bill,
                "purchase.no_such_invoice",
            ),
            (
                "purchase.supplier_invoice",
                json!({ "id": "THEIRS" }),
                bill,
                "purchase.no_such_invoice",
            ),
            (
                "purchase.debit_note",
                json!({ "id": "THEIRS", "day": today, "net": "1", "vat": "0" }),
                bill,
                "purchase.no_such_invoice",
            ),
            (
                "purchase.return_to_supplier",
                json!({ "receipt": "THEIRS", "qty": "1", "reason": "Not ours",
                        "supplierInvoiceNumber": "S-1", "supplierInvoiceDate": today }),
                other.receipt.as_str(),
                "purchase.no_such_receipt",
            ),
        ] {
            wrong.extend(wrongly_refused(&registry, who, row).await);
        }
        let hidden = returns::get(who.handle(), &other.sent_back).await;
        assert_eq!(
            hidden.expect_err("a return").code,
            "purchase.no_such_return"
        );
        for action in ["purchase.returns", "purchase.receipts", "purchase.orders"] {
            let told = registry.call(who, action, json!({})).await?.to_string();
            for word in [bill, payment, &other.receipt, &other.sent_back] {
                if told.contains(word) {
                    wrong.push(format!("{action} shows {word}: {told}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(written().await?, before, "a refused write wrote");

    // Each on their own, somebody of both, and the server's own handle.
    for (who, own) in [
        (&first, &of_first),
        (&south, &of_south),
        (&both, &of_first),
        (&both, &of_south),
    ] {
        let bill = registry
            .call(who, "purchase.supplier_invoice", json!({ "id": own.bill }))
            .await?;
        assert_eq!(bill["payments"][0]["id"], json!(own.payment));
        registry
            .call(who, "purchase.payment", json!({ "id": own.payment }))
            .await?;
        payments::payment(&world.handle, &own.payment).await?;
    }
    for own in [&of_first, &of_south] {
        registry
            .call(
                &both,
                "purchase.void_payment",
                json!({ "id": own.payment, "version": 1, "voidReason": "a typing mistake" }),
            )
            .await?;
    }
    Ok(())
}

fn asking(qty: &str) -> NewRequest {
    NewRequest {
        product: "ACID".into(),
        qty: d(qty),
        unit: None,
        note: None,
        needed_by: None,
    }
}

/// The numbers of the requests somebody reads, newest first.
async fn asked_by(who: &Ctx) -> Result<Vec<String>> {
    let page = requests::list(who.handle(), Page::default(), RequestFilter::default()).await?;
    Ok(page.rows.into_iter().map(|row| row.code).collect())
}

/// A material request is the company's it is asked for in: its people read it,
/// decide it and order it, and another company's plan does not count on it.
#[tokio::test]
async fn a_material_request_is_its_company_s() -> Result<()> {
    let world = ready().await?;
    let ada = south_of(&world).await?;
    let first = person_of(&world, &["the"]).await?;
    let south = person_of(&world, &["south"]).await?;
    let both = person_of(&world, &["the", "south"]).await?;
    let registry = {
        let mut registry = Registry::new();
        registry.add(xlarge_module_purchase::actions::definitions())?;
        registry.about(xlarge_module_purchase::actions::SUBJECTS)?;
        registry.say_write_companies(&xlarge_module_purchase::actions::COMPANIES)?;
        registry
    };
    let theirs = requests::raise(&ada, asking("38")).await?.request;
    let ours = requests::raise(&first, asking("3")).await?.request;
    for (id, company) in [(&theirs.id, "south"), (&ours.id, "the")] {
        let kept = company_of(&world.handle, "material_request", id).await?;
        assert_eq!(kept.as_deref(), Some(company));
    }
    assert_eq!(asked_by(&first).await?, [ours.code.as_str()]);
    assert_eq!(asked_by(&south).await?, [theirs.code.as_str()]);
    assert_eq!(
        asked_by(&both).await?,
        [ours.code.as_str(), theirs.code.as_str()]
    );
    let seen = requests::get(south.handle(), &theirs.id).await?;
    assert_eq!(seen.request.requester, "ada@south.example");

    let acid = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("a product")
        .id;
    for (who, waits_for) in [(&first, "3"), (&south, "38"), (&both, "41")] {
        let found = published::on_order(who.handle(), &acid).await?;
        assert_eq!(found, d(waits_for), "{}", who.principal().user);
    }

    let mut wrong = Vec::new();
    let supplier = world.supplier.clone();
    for (action, input) in [
        ("purchase.request", json!({ "id": "THEIRS" })),
        (
            "purchase.approve_request",
            json!({ "id": "THEIRS", "version": 1 }),
        ),
        (
            "purchase.reject_request",
            json!({ "id": "THEIRS", "version": 1 }),
        ),
        (
            "purchase.advance_request",
            json!({ "id": "THEIRS", "version": 1 }),
        ),
        (
            "purchase.order_from_request",
            json!({ "id": "THEIRS", "partner": supplier }),
        ),
    ] {
        let row = (
            action,
            input,
            theirs.id.as_str(),
            "purchase.no_such_request",
        );
        wrong.extend(wrongly_refused(&registry, &first, row).await);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    // What the first company paid prices its own order, and never south's.
    let bought = NewOrder {
        partner: world.supplier.clone(),
        currency: None,
        note: None,
    };
    let bought = orders::create(&first, bought).await?;
    let line = NewLine {
        id: bought.row.id.clone(),
        product: "ACID".into(),
        variant: None,
        qty: d("1"),
        unit: Some("KG".into()),
        unit_price: d("77"),
        discount: None,
        expected_on: None,
        vat_code: "KDV20A".into(),
        description: None,
    };
    orders::add_line(&first, line).await?;
    let bought = orders::get(first.handle(), &bought.row.id).await?;
    orders::submit(&first, at_of(&bought)).await?;
    approve(&world, &both, &bought.row.id).await?;

    // Somebody of both orders each for the company that asked, whichever is open.
    for (request, company, price) in [(&theirs, "south", "0"), (&ours, "the", "77")] {
        let at = At {
            id: request.id.clone(),
            version: request.version,
        };
        requests::approve(&both, at).await?;
        let ordering = Ordering {
            id: request.id.clone(),
            partner: world.supplier.clone(),
        };
        let order = requests::order(&both, ordering).await?;
        assert_eq!(order.lines.len(), 1);
        assert_eq!(order.lines[0].unit_price, d(price), "{company}");
        let kept = company_of(&world.handle, "purchase_order", &order.row.id).await?;
        assert_eq!(kept.as_deref(), Some(company));
    }
    Ok(())
}

/// Requests from schema version 31 kept no company. Each is given one once: its
/// order's, or one both who asked and who decided are in, or one of the asker's.
/// Of several it is the first company, and only where the person is in it.
#[tokio::test]
async fn a_material_request_from_before_is_given_its_company_once() -> Result<()> {
    let world = ready().await?;
    let ada = south_of(&world).await?;
    let first = person_of(&world, &["the"]).await?;
    let both = person_of(&world, &["the", "south"]).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'north') SET name = 'North', tax_number = '1234567891'",
        )
        .await?
        .check()?;
    let away = person_of(&world, &["north", "south"]).await?;
    let order = orders::create(
        &ada,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let run = async |sql: &str| -> Result<()> {
        world
            .handle
            .conn()
            .query(sql.to_string())
            .bind(("order", order.row.id.clone()))
            .bind(("ada", ada.principal().user.clone()))
            .bind(("first", first.principal().user.clone()))
            .bind(("both", both.principal().user.clone()))
            .bind(("away", away.principal().user.clone()))
            .await?
            .check()?;
        Ok(())
    };
    run("REMOVE FIELD company ON material_request;
         LET $acid = (SELECT VALUE id FROM product WHERE sku = 'ACID')[0];
         CREATE material_request:a SET code = 'TAL-A', product = $acid, qty = 1dec,
             requester = type::record('app_user', $ada);
         CREATE material_request:b SET code = 'TAL-B', product = $acid, qty = 1dec,
             requester = type::record('app_user', $first);
         CREATE material_request:c SET code = 'TAL-C', product = $acid, qty = 1dec,
             requester = type::record('app_user', $both);
         CREATE material_request:d SET code = 'TAL-D', product = $acid, qty = 1dec,
             requester = type::record('app_user', $both), state = 'approved',
             purchase_order = type::record('purchase_order', $order);
         CREATE material_request:e SET code = 'TAL-E', product = $acid, qty = 1dec,
             requester = type::record('app_user', $both), state = 'preparing',
             decided_by = type::record('app_user', $ada);
         CREATE material_request:f SET code = 'TAL-F', product = $acid, qty = 1dec,
             requester = type::record('app_user', $away);
         CREATE material_request:g SET code = 'TAL-G', product = $acid, qty = 1dec,
             requester = type::record('app_user', $away), state = 'approved',
             decided_by = type::record('app_user', $first);
         CREATE material_request:h SET code = 'TAL-H', product = $acid, qty = 1dec,
             requester = type::record('app_user', $away), state = 'approved',
             decided_by = type::record('app_user', $both);
         UPDATE _schema_version:purchase SET version = 31, fingerprint = NONE;")
    .await?;
    let kept = async || -> Result<Vec<String>> {
        world
            .handle
            .conn()
            .query(
                "SELECT VALUE string::concat(code, ' ', <string> (company ?? 'none'), ' ',
                     <string> version) FROM material_request ORDER BY code",
            )
            .await?
            .take(0)
            .map_err(Into::into)
    };
    assert_eq!(
        kept().await?,
        [
            "TAL-A none 1",
            "TAL-B none 1",
            "TAL-C none 1",
            "TAL-D none 1",
            "TAL-E none 1",
            "TAL-F none 1",
            "TAL-G none 1",
            "TAL-H none 1"
        ]
    );
    xlarge_module_purchase::migrate(&world.handle).await?;
    let given = [
        "TAL-A company:south 2",
        "TAL-B company:the 2",
        "TAL-C company:the 2",
        "TAL-D company:south 2",
        "TAL-E company:south 2",
        "TAL-F company:north 2",
        "TAL-G company:north 2",
        "TAL-H company:south 2",
    ];
    assert_eq!(kept().await?, given);
    run("UPDATE _schema_version:purchase SET fingerprint = NONE").await?;
    xlarge_module_purchase::migrate(&world.handle).await?;
    assert_eq!(kept().await?, given, "a second start gave them again");
    Ok(())
}

/// South's own warehouse: its shelf is SOUTH-STOCK.
async fn south_depot(south: &Ctx) -> Result<()> {
    let depot = json!({ "code": "SOUTH", "name": "South depot" });
    let depot = serde_json::from_value(depot).expect("a warehouse");
    xlarge_module_stock::warehouses::add_warehouse(south.handle(), depot)
        .await
        .map(|_| ())
}

async fn texts(handle: &Handle, sql: &str) -> Result<Vec<String>> {
    let mut found = handle.conn().query(sql).await?;
    Ok(found.take(0)?)
}

/// South's approved order for two kilograms of acid.
async fn south_order(
    world: &crate::rules::World,
    south: &Ctx,
    manager: &Ctx,
) -> Result<xlarge_module_purchase::model::Order> {
    let order = json!({ "partner": world.supplier });
    let order: NewOrder = serde_json::from_value(order).expect("an order");
    let order = orders::create(south, order).await?;
    let line = json!({ "id": order.row.id, "product": "ACID", "qty": "2", "unit": "KG",
                       "unitPrice": "10", "vatCode": "KDV20A" });
    orders::add_line(south, serde_json::from_value(line).expect("a line")).await?;
    let order = orders::get(south.handle(), &order.row.id).await?;
    orders::submit(south, at_of(&order)).await?;
    approve(world, manager, &order.row.id).await?;
    orders::get(south.handle(), &order.row.id).await
}

/// Goods arrive onto a shelf of their order's company and onto no other's,
/// whoever receives them: somebody of both companies, or the server.
#[tokio::test]
async fn goods_arrive_onto_a_shelf_of_their_order_s_company() -> Result<()> {
    let world = ready().await?;
    let south = south_of(&world).await?;
    south_depot(&south).await?;
    let poster = in_company(&world, "buyer@example.com", "the").await?;
    let manager = in_company(&world, "manager@example.com", "the").await?;
    let server = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let order = south_order(&world, &south, &manager).await?;
    let onto = |place: &str| -> Receiving {
        let goods = json!({ "id": order.lines[0].id, "qty": "1", "place": place });
        serde_json::from_value(goods).expect("goods")
    };
    for who in [&poster, &server] {
        let refused = orders::receive(who, onto("STOCK"))
            .await
            .expect_err("the first company's shelf");
        assert_eq!(refused.code, "stock.shelf_of_another_company");
        assert_eq!(refused.field.as_deref(), Some("place"));
    }
    let moved = "SELECT VALUE record::id(id) FROM stock_move";
    assert!(texts(&world.handle, moved).await?.is_empty());
    orders::receive(&poster, onto("SOUTH-STOCK")).await?;
    orders::receive(&server, onto("SOUTH-STOCK")).await?;
    let order = orders::get(south.handle(), &order.row.id).await?;
    assert_eq!(order.row.state, "received");
    // They go back from it the same way, with the first company open.
    let receipt = texts(
        &world.handle,
        "SELECT VALUE record::id(id) FROM purchase_receipt",
    )
    .await?;
    let back = json!({ "receipt": receipt[0], "qty": "1", "reason": "Broken seal",
                       "supplierInvoiceNumber": "SUP-1", "supplierInvoiceDate": "2026-10-01" });
    returns::send_back(&poster, serde_json::from_value(back).expect("a return")).await?;
    for table in ["stock_move", "invoice"] {
        let company = format!("SELECT VALUE record::id(company) FROM {table}");
        let company = texts(&world.handle, &company).await?;
        assert!(
            company.iter().all(|one| one == "south"),
            "{table}: {company:?}"
        );
    }
    Ok(())
}

/// The invoice of goods sent back is the order's company's, whichever one the
/// person has open: here for a receipt that lies on the first company's shelf.
#[tokio::test]
async fn a_return_s_invoice_is_the_order_s_company_s() -> Result<()> {
    let world = ready().await?;
    let south = south_of(&world).await?;
    let poster = in_company(&world, "buyer@example.com", "the").await?;
    let manager = in_company(&world, "manager@example.com", "the").await?;
    let order = south_order(&world, &south, &manager).await?;
    let goods = json!({ "sku": "ACID", "from": "SUPPLIER", "to": "STOCK", "qty": "2",
                        "value": "20" });
    xlarge_module_stock::actions::move_stock(
        poster.handle(),
        poster.actor(),
        "receipt",
        serde_json::from_value(goods).expect("a move"),
        "2026-10-01",
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "CREATE purchase_receipt:lies_there SET qty = 2dec, value = 20dec, place = 'STOCK',
                 order_line = type::record('purchase_order_line', $line),
                 received_on = '2026-10-01', by = type::record('app_user', $by);",
        )
        .bind(("line", order.lines[0].id.clone()))
        .bind(("by", poster.principal().user.clone()))
        .await?
        .check()?;
    let back = json!({ "receipt": "lies_there", "qty": "1", "reason": "Broken seal",
                       "supplierInvoiceNumber": "SUP-1", "supplierInvoiceDate": "2026-10-01" });
    returns::send_back(&poster, serde_json::from_value(back).expect("a return")).await?;
    let invoices = "SELECT VALUE record::id(company) FROM invoice";
    assert_eq!(texts(&world.handle, invoices).await?, ["south"]);
    Ok(())
}

/// A supplier's bill waits in its order's company, whoever holds it, so its
/// number is held there once.
#[tokio::test]
async fn a_held_bill_waits_in_its_order_s_company() -> Result<()> {
    use xlarge_module_purchase::bill_hold;
    let world = ready().await?;
    world
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-11-01T09:00:00Z").expect("a day"));
    let supplier = xlarge_module_partners::actions::get(&world.handle, &world.supplier).await?;
    let (id, version) = (&supplier.id, supplier.version);
    xlarge_module_partners::actions::set_auto_post(&world.handle, id, version, true).await?;
    let south = south_of(&world).await?;
    let poster = in_company(&world, "buyer@example.com", "the").await?;
    let order = json!({ "partner": world.supplier });
    let order: NewOrder = serde_json::from_value(order).expect("an order");
    let order = orders::create(&south, order).await?;
    let bill = || -> NewSupplierInvoice {
        let bill = json!({ "id": order.row.id, "number": "F-1", "day": "2026-12-01",
                           "net": "100", "vat": "20" });
        serde_json::from_value(bill).expect("a bill")
    };
    bill_hold::hold(&poster, bill()).await?;
    let held = "SELECT VALUE record::id(company) FROM supplier_bill_draft";
    assert_eq!(texts(&world.handle, held).await?, ["south"]);
    for who in [&south, &poster] {
        let again = bill_hold::hold(who, bill()).await.expect_err("held once");
        assert_eq!(again.code, "purchase.bill_already_held");
    }
    Ok(())
}
