//! E-mailing an approved order and an open request for quotation (spec 178).
//! The platform's outbox carries the PDF, a mark records the address, and the
//! same document to the same address is queued once. A supplier with no
//! e-mail is refused. The test mailer stands in for the server, so nothing
//! is sent.

use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;
use xlarge_module_purchase::model::{At, NewLine, NewOrder, NewRfq, ToSupplier};
use xlarge_module_purchase::{mailing, orders, rfqs};
use xlarge_platform::approval::{self, Outcome};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::mail::{Answer, Letter};
use xlarge_platform::outgoing::{self, Limits, Post};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    buyer: Ctx,
    manager: Ctx,
    supplier: String,
    silent: String,
    customer: String,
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
    xlarge_module_sales::migrate(&handle).await?;
    xlarge_module_sales::extend(&handle).await?;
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
    let partner = |body: serde_json::Value| {
        let handle = handle.clone();
        async move {
            Ok::<String, AppError>(
                xlarge_module_partners::actions::create(
                    &handle,
                    serde_json::from_value(body).expect("a partner"),
                )
                .await?
                .id,
            )
        }
    };
    let supplier = partner(serde_json::json!({
        "name": "Reagent Post", "kind": "supplier", "email": "buy@example.com",
    }))
    .await?;
    let silent = partner(serde_json::json!({
        "name": "Reagent Co", "kind": "supplier",
    }))
    .await?;
    let customer = partner(serde_json::json!({
        "name": "Ada Kaya", "kind": "customer", "email": "ada@example.com",
    }))
    .await?;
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
    let buyer = acting_as(&db, &handle, "buyer@example.com").await?;
    let manager = acting_as(&db, &handle, "manager@example.com").await?;
    Ok(World {
        handle,
        buyer,
        manager,
        supplier,
        silent,
        customer,
    })
}

async fn acting_as(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn order_for(world: &World, partner: &str) -> Result<xlarge_module_purchase::model::Order> {
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: partner.into(),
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
            qty: d("10"),
            unit: Some("KG".into()),
            unit_price: d("5"),
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await?;
    orders::get(&world.handle, &order.row.id).await
}

async fn approve(world: &World, order: &str) -> Result<()> {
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
        .await
        .map_err(AppError::from)?
        .take(1)
        .map_err(AppError::from)?;
    let step = steps
        .into_iter()
        .next()
        .ok_or_else(|| AppError::internal("no step waiting"))?;
    let outcome = approval::decide(
        &world.manager,
        &xlarge_module_purchase::approvals::definitions(),
        &step,
        "approved",
    )
    .await?;
    assert_eq!(outcome, Outcome::Approved);
    Ok(())
}

fn stand_in() -> (Post, Arc<Mutex<Vec<Letter>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    (
        Post::stand_in(move |letter| {
            kept.lock().expect("letters").push(letter.clone());
            Answer::Taken
        }),
        seen,
    )
}

async fn waiting(world: &World) -> Result<usize> {
    Ok(
        outgoing::page(&world.handle, &xlarge_platform::page::Page::default())
            .await?
            .rows
            .len(),
    )
}

#[tokio::test]
async fn an_order_and_a_request_are_mailed_once_as_a_pdf() -> Result<()> {
    let world = ready().await?;
    let draft = order_for(&world, &world.supplier).await?;
    super::rules::offered(&world.buyer, &draft.row.id, "mail", false).await?;
    let early = mailing::send_order(&world.buyer, &draft.row.id)
        .await
        .expect_err("a draft is not mailed");
    assert_eq!(early.code, "purchase.order_not_sendable");
    assert_eq!(waiting(&world).await?, 0);

    let sent = orders::submit(
        &world.buyer,
        At {
            id: draft.row.id.clone(),
            version: draft.row.version,
        },
    )
    .await?;
    approve(&world, &sent.row.id).await?;
    let approved = orders::get(&world.handle, &sent.row.id).await?;
    assert!(approved.sendable);
    super::rules::offered(&world.buyer, &approved.row.id, "mail", true).await?;
    let mailed = mailing::send_order(&world.buyer, &approved.row.id).await?;
    assert_eq!(mailed.document, approved.row.id);
    assert_eq!(mailed.partner, world.supplier);
    assert_eq!(mailed.address, "buy@example.com");
    assert_eq!(mailed.kind, "order");
    let again = mailing::send_order(&world.buyer, &approved.row.id).await?;
    assert_eq!(again.id, mailed.id);
    assert_eq!(waiting(&world).await?, 1, "the same address is queued once");

    let quiet = order_for(&world, &world.silent).await?;
    let quiet = orders::submit(
        &world.buyer,
        At {
            id: quiet.row.id.clone(),
            version: quiet.row.version,
        },
    )
    .await?;
    approve(&world, &quiet.row.id).await?;
    super::rules::offered(&world.buyer, &quiet.row.id, "mail", false).await?;
    let missing = mailing::send_order(&world.buyer, &quiet.row.id)
        .await
        .expect_err("Reagent Co has no e-mail");
    assert_eq!(missing.code, "purchase.no_email");
    assert_eq!(waiting(&world).await?, 1);

    let ask = rfqs::add(
        &world.buyer,
        NewRfq {
            product: "ACID".into(),
            qty: d("2"),
            unit: Some("KG".into()),
            currency: None,
            needed_by: Some("2026-12-01".into()),
            note: None,
        },
    )
    .await?;
    let held = mailing::send_rfq(
        &world.buyer,
        ToSupplier {
            id: ask.row.id.clone(),
            partner: world.supplier.clone(),
        },
    )
    .await
    .expect_err("a draft request is not mailed");
    assert_eq!(held.code, "purchase.rfq_not_sendable");
    let open = rfqs::open(
        &world.buyer,
        At {
            id: ask.row.id.clone(),
            version: ask.row.version,
        },
    )
    .await?;
    assert!(open.mailable);
    let refused = mailing::send_rfq(
        &world.buyer,
        ToSupplier {
            id: open.row.id.clone(),
            partner: world.customer.clone(),
        },
    )
    .await
    .expect_err("a customer is not asked");
    assert_eq!(refused.code, "purchase.not_a_supplier");
    let asked = mailing::send_rfq(
        &world.buyer,
        ToSupplier {
            id: open.row.id.clone(),
            partner: world.supplier.clone(),
        },
    )
    .await?;
    assert_eq!(asked.kind, "rfq");
    assert_eq!(asked.address, "buy@example.com");
    let asked_again = mailing::send_rfq(
        &world.buyer,
        ToSupplier {
            id: open.row.id.clone(),
            partner: world.supplier.clone(),
        },
    )
    .await?;
    assert_eq!(asked_again.id, asked.id);
    assert_eq!(waiting(&world).await?, 2);

    let (post, seen) = stand_in();
    let drained = outgoing::drain(&world.buyer, &post, Limits::default()).await?;
    assert_eq!(drained.sent, 2, "{drained:?}");
    let letters = seen.lock().expect("letters").clone();
    assert_eq!(letters.len(), 2);
    assert!(letters.iter().all(|letter| letter.to == "buy@example.com"));
    let order_letter = letters
        .iter()
        .find(|letter| letter.subject.contains(&approved.row.code))
        .expect("the order");
    let rfq_letter = letters
        .iter()
        .find(|letter| letter.subject.contains(&open.row.code))
        .expect("the request");
    for letter in [order_letter, rfq_letter] {
        assert_eq!(letter.files.len(), 1, "{:?}", letter.files);
        assert_eq!(letter.files[0].content_type, "application/pdf");
        assert!(letter.files[0].bytes.starts_with(b"%PDF"), "a pdf");
    }
    Ok(())
}
