//! The TR QR payment code (spec 191). The string is pinned. The checksum
//! primitive is pinned on its own, on the CCITT-FALSE vector for "123456789".
//! The invoice page and the PDF draw that string as the ticket QR.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::emv::{self, Fields};
use xlarge_module_invoice::model::{IdentityChange, Invoice, Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::{identity, invoices};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self as users, NewUser, Role};
use xlarge_platform::tenant;

#[test]
fn the_checksum_is_crc16_ccitt_false() {
    assert_eq!(emv::crc16(b"123456789"), 0x29B1);
}

#[test]
fn a_fixed_tr_invoice_matches_the_vector() {
    let text = emv::payload(&Fields {
        name: "ACME",
        city: "ANKARA",
        category: "5411",
        amount_kurus: 150,
        bill: "INV-1",
    })
    .expect("a payload");
    assert_eq!(
        text,
        "00020101021252045411530394954041.505802TR5904ACME6006ANKARA62090105INV-16304C770"
    );
    assert!(
        emv::payload(&Fields {
            name: "ACME",
            city: "ANKARA",
            category: "5411",
            amount_kurus: 0,
            bill: "INV-1",
        })
        .is_none()
    );
    assert!(
        emv::payload(&Fields {
            name: "ACME",
            city: "ANKARA",
            category: "54",
            amount_kurus: 150,
            bill: "INV-1",
        })
        .is_none()
    );
}

#[test]
fn the_page_draws_the_pinned_vector_as_the_ticket_qr() {
    let drawn = emv::picture(&Fields {
        name: "ACME",
        city: "ANKARA",
        category: emv::CATEGORY,
        amount_kurus: 150,
        bill: "INV-1",
    })
    .expect("a picture");
    assert_eq!(
        drawn.payload,
        "00020101021252045411530394954041.505802TR5904ACME6006ANKARA62090105INV-16304C770"
    );
    let svg =
        String::from_utf8(xlarge_platform::report::qr_svg(&drawn.payload).expect("the ticket qr"))
            .expect("svg text");
    assert_eq!(drawn.svg, svg);
    assert!(drawn.svg.contains("<svg"));
    let other = emv::try_invoice("TRY", "ACME", "ANKARA", 151, "INV-1").expect("another");
    assert_ne!(drawn.svg, other.svg);
    assert!(emv::try_invoice("EUR", "ACME", "ANKARA", 150, "INV-1").is_none());
    // turkish-on-purpose: a city with a dotted capital I, which the payload
    // cannot carry, is the case being refused.
    assert!(emv::try_invoice("TRY", "ACME", "İzmir", 150, "INV-1").is_none());
}

struct World {
    ctx: Ctx,
    handle: Handle,
    customer: String,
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
    users::migrate(&handle).await?;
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
    users::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = users::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Ada Kaya", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;
    Ok(World {
        ctx,
        handle,
        customer,
    })
}

async fn issued(world: &World, currency: Option<&str>, rate: Option<&str>) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: currency.map(str::to_string),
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
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: rate.map(d),
        },
    )
    .await
}

/// A TRY invoice's page carries the QR picture, and the printed page carries
/// the payload the PDF draws with that same picture. No seller, or a euro
/// invoice, draws nothing.
#[tokio::test]
async fn a_try_invoice_page_and_its_pdf_draw_the_emv_code() -> Result<()> {
    let world = ready().await?;
    let bare = issued(&world, None, None).await?;
    assert_eq!(bare.row.currency, "TRY");
    let unnamed_screen = invoices::presented(&world.handle, &bare.row.id).await?;
    assert!(
        unnamed_screen.get("emvQr").is_none(),
        "no seller, so no picture"
    );
    let unnamed = invoices::sheet(&world.handle, &bare.row.id, None).await?;
    assert!(unnamed["printed"].get("qr").is_none());

    identity::set(
        &world.ctx,
        serde_json::from_value::<IdentityChange>(json!({
            "legalName": "ACME",
            "city": "ANKARA",
        }))
        .expect("a change"),
    )
    .await?;
    let invoice = invoices::get(&world.handle, &bare.row.id).await?;
    let open_kurus = 12_000;
    let drawn = emv::try_invoice(
        "TRY",
        "ACME",
        "ANKARA",
        open_kurus,
        invoice.row.number.as_deref().expect("a number"),
    )
    .expect("a picture");
    assert_eq!(invoice.open, d("120.00"));
    let shown = invoices::presented(&world.handle, &invoice.row.id).await?;
    assert_eq!(shown["emvQr"].as_str(), Some(drawn.svg.as_str()));
    assert!(drawn.svg.contains("<svg"));
    let page = invoices::sheet(&world.handle, &invoice.row.id, None).await?;
    assert_eq!(page["printed"]["qr"].as_str(), Some(drawn.payload.as_str()));
    assert_eq!(page["printed"]["qrLabel"].as_str(), Some("invoice.qr.emv"));
    let table = xlarge_platform::report::Table::new("Invoice", vec![], vec![])
        .with_qr(drawn.payload.clone(), Some("Pay by QR code".into()));
    let pdf = xlarge_platform::report::to_pdf(&table)?;
    assert_eq!(&pdf[..5], b"%PDF-");

    let euro = issued(&world, Some("EUR"), Some("40")).await?;
    let euro_screen = invoices::presented(&world.handle, &euro.row.id).await?;
    assert!(
        euro_screen.get("emvQr").is_none(),
        "a euro invoice is not a TR code"
    );
    let euro_page = invoices::sheet(&world.handle, &euro.row.id, None).await?;
    assert_ne!(
        euro_page["printed"]
            .get("qrLabel")
            .and_then(|value| value.as_str()),
        Some("invoice.qr.emv")
    );
    Ok(())
}
