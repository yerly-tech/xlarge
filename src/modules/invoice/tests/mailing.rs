//! E-mailing an issued invoice (spec 178): the platform's outbox carries the
//! PDF and the UBL file, a mark records the time and the address, and a
//! customer with no e-mail is refused. The test mailer stands in for the
//! server, so nothing is sent.

use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{Invoice, Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::{invoices, mailing};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::mail::{Answer, Letter};
use xlarge_platform::outgoing::{self, Limits, Post};
use xlarge_platform::tenant;

struct World {
    ctx: Ctx,
    customer: String,
    silent: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    xlarge_module_sales::actions::seed(&handle).await?;
    xlarge_module_invoice::migrate(&handle).await?;
    xlarge_module_invoice::extend(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "manager@example.com".into(),
            name: "Manager".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "manager@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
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
    let customer = partner(json!({
        "name": "Ada Kaya", "kind": "customer", "taxNumber": "1234567890",
        "address": "Kordon 1", "city": "Izmir", "email": "billing@example.com",
    }))
    .await?;
    // Deniz Su is the customer the other invoice tests use, and has no e-mail.
    let silent = partner(json!({
        "name": "Deniz Su", "kind": "customer", "taxNumber": "1111111114",
        "address": "Kordon 2", "city": "Izmir",
    }))
    .await?;
    crate::filing::seller(&ctx).await?;
    Ok(World {
        ctx,
        customer,
        silent,
    })
}

async fn issued(world: &World, partner: &str) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: partner.into(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d("100"),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: None,
        },
    )
    .await?;
    let draft = invoices::get(world.ctx.handle(), &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: None,
        },
    )
    .await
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

#[tokio::test]
async fn an_issued_invoice_is_mailed_with_its_pdf_and_its_ubl() -> Result<()> {
    let world = ready().await?;
    let silent = issued(&world, &world.silent).await?;
    let missing = mailing::send(&world.ctx, &silent.row.id)
        .await
        .expect_err("Deniz Su has no e-mail");
    assert_eq!(missing.code, "invoice.no_email");
    assert!(
        outgoing::page(world.ctx.handle(), &xlarge_platform::page::Page::default())
            .await?
            .rows
            .is_empty()
    );

    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: None,
            payment_days: None,
            note: None,
        },
    )
    .await?;
    let early = mailing::send(&world.ctx, &draft.row.id)
        .await
        .expect_err("a draft is not mailed");
    assert_eq!(early.code, "invoice.not_issued");

    let invoice = issued(&world, &world.customer).await?;
    let number = invoice.row.number.clone().expect("a number");
    let sent = mailing::send(&world.ctx, &invoice.row.id).await?;
    assert_eq!(sent.invoice, invoice.row.id);
    assert_eq!(sent.address.as_deref(), Some("billing@example.com"));
    assert!(!sent.mail.is_empty());

    let (post, seen) = stand_in();
    let drained = outgoing::drain(&world.ctx, &post, Limits::default()).await?;
    assert_eq!(drained.sent, 1, "{drained:?}");
    let letters = seen.lock().expect("letters").clone();
    assert_eq!(letters.len(), 1);
    assert_eq!(letters[0].to, "billing@example.com");
    assert!(
        letters[0].subject.contains(&number),
        "{}",
        letters[0].subject
    );
    assert_eq!(letters[0].files.len(), 2, "{:?}", letters[0].files);
    let pdf = letters[0]
        .files
        .iter()
        .find(|file| file.name.ends_with(".pdf"))
        .expect("the pdf");
    let xml = letters[0]
        .files
        .iter()
        .find(|file| file.name.ends_with(".xml"))
        .expect("the ubl");
    assert_eq!(pdf.content_type, "application/pdf");
    assert!(pdf.bytes.starts_with(b"%PDF"), "a pdf");
    assert_eq!(xml.content_type, "application/xml");
    let xml = String::from_utf8(xml.bytes.clone()).expect("xml");
    assert!(xml.contains("<cbc:InvoiceTypeCode>"), "{xml}");
    assert!(xml.contains(&number), "{xml}");

    let again = mailing::send(&world.ctx, &invoice.row.id).await?;
    assert_eq!(again.id, sent.id);
    let waiting = outgoing::page(world.ctx.handle(), &xlarge_platform::page::Page::default())
        .await?
        .rows;
    assert_eq!(waiting.len(), 1, "the same address is queued once");
    assert_eq!(waiting[0].state, "sent");
    Ok(())
}
