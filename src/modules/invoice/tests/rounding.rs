//! Cash rounding and an incoterm (spec 178). The setting is off until a
//! manager names an account. A sale's total then rounds to the step, half
//! up, and the difference is its own posting. The eleven Incoterms 2020
//! codes are written to UBL DeliveryTerms.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::model::{Invoice, Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::rounding::{IncotermChange, RoundingChange};
use xlarge_module_invoice::{identity as fiscal, invoices, notes, posting, rounding, ubl};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    ctx: Ctx,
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
    let customer = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({
            "name": "Deniz Su", "kind": "customer", "taxNumber": "1234567890",
            "address": "Kordon 1", "city": "Izmir",
        }))
        .expect("a partner"),
    )
    .await?
    .id;
    crate::filing::seller(&ctx).await?;
    crate::filing::untaxed(&ctx, &customer).await?;
    Ok(World {
        handle,
        ctx,
        customer,
    })
}

async fn draft(world: &World, price: &str) -> Result<Invoice> {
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
    invoices::add_line(
        &world.ctx,
        NewLine {
            id: draft.row.id.clone(),
            product: None,
            description: Some("Analysis".into()),
            qty: d("1"),
            unit: None,
            unit_price: d(price),
            discount: None,
            vat_code: "KDV0".into(),
            withholding_code: None,
        },
    )
    .await?;
    invoices::get(&world.handle, &draft.row.id).await
}

async fn issue(world: &World, invoice: &Invoice) -> Result<Invoice> {
    invoices::issue(
        &world.ctx,
        Issuing {
            id: invoice.row.id.clone(),
            version: invoice.row.version,
            rate: None,
        },
    )
    .await
}

fn credit(invoice: &str, net: &str) -> notes::NewNote {
    notes::NewNote {
        invoice: invoice.into(),
        lines: vec![notes::NewNoteLine {
            position: 1,
            net: d(net),
        }],
        note: None,
        day: None,
        credit_note: None,
        id: None,
    }
}

async fn direct(handle: &Handle, statement: &str) -> Result<()> {
    handle
        .conn()
        .query(statement)
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

#[test]
fn half_up_to_the_step() {
    // 10.02 is nearer 10.00 than 10.05; 10.03 is nearer 10.05.
    assert_eq!(rounding::difference(d("10.02"), d("0.05"), 2), d("-0.02"));
    assert_eq!(rounding::difference(d("10.03"), d("0.05"), 2), d("0.02"));
    // A kurus step changes nothing at two places. A tie rounds away from zero.
    assert_eq!(rounding::difference(d("10.02"), d("0.01"), 2), d("0"));
    assert_eq!(rounding::difference(d("10.05"), d("0.10"), 2), d("0.05"));
    assert_eq!(rounding::difference(d("10.50"), d("1"), 2), d("0.50"));
}

#[tokio::test]
async fn cash_rounding_and_an_incoterm() -> Result<()> {
    let world = ready().await?;
    let off = rounding::get(&world.handle).await?;
    assert_eq!(
        (off.enabled, off.step.as_str(), off.account),
        (false, "0.01", None)
    );

    let plain = issue(&world, &draft(&world, "10.02").await?).await?;
    assert_eq!(plain.gross, d("10.02"));
    assert_eq!(plain.row.rounding, d("0"));
    assert!(
        posting::to_post(&world.handle, "Europe/Istanbul")
            .await?
            .iter()
            .all(|document| !document.document.starts_with("rounding:"))
    );

    let missing = rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.05".into(),
            account: None,
        },
    )
    .await
    .expect_err("on, without an account");
    assert_eq!(missing.code, "invoice.rounding_needs_an_account");
    let odd = rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.07".into(),
            account: Some("689".into()),
        },
    )
    .await
    .expect_err("the step is one of five");
    assert_eq!(odd.code, "invoice.no_such_rounding_step");
    let shaped = rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.05".into(),
            account: Some("nope".into()),
        },
    )
    .await
    .expect_err("the account is a chart code");
    assert_eq!(shaped.code, "invoice.rounding_needs_an_account");
    let forced = direct(
        &world.handle,
        "UPSERT type::record('invoice_rounding', 'current') SET
             enabled = true, step = '0.05', account = NONE",
    )
    .await;
    match forced {
        Ok(()) => panic!("cash rounding turned on with no account"),
        Err(err) => assert_eq!(err.code, "invoice.rounding_needs_an_account"),
    }
    let still = rounding::get(&world.handle).await?;
    assert!(!still.enabled, "a refused setting writes nothing");

    let on = rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.05".into(),
            account: Some("689".into()),
        },
    )
    .await?;
    assert_eq!((on.enabled, on.step.as_str()), (true, "0.05"));
    assert_eq!(on.account.as_deref(), Some("689"));

    let mut down_draft = draft(&world, "10.02").await?;
    let unknown = rounding::set_incoterm(
        &world.ctx,
        IncotermChange {
            id: down_draft.row.id.clone(),
            version: down_draft.row.version,
            incoterm: Some("FOBBER".into()),
            transport_mode: None,
        },
    )
    .await
    .expect_err("eleven codes");
    assert_eq!(unknown.code, "invoice.no_such_incoterm");
    down_draft = rounding::set_incoterm(
        &world.ctx,
        IncotermChange {
            id: down_draft.row.id.clone(),
            version: down_draft.row.version,
            incoterm: Some("exw".into()),
            transport_mode: None,
        },
    )
    .await?;
    assert_eq!(down_draft.row.incoterm.as_deref(), Some("EXW"));
    down_draft = rounding::set_incoterm(
        &world.ctx,
        IncotermChange {
            id: down_draft.row.id.clone(),
            version: down_draft.row.version,
            incoterm: Some("  ".into()),
            transport_mode: None,
        },
    )
    .await?;
    assert_eq!(down_draft.row.incoterm, None);
    down_draft = rounding::set_incoterm(
        &world.ctx,
        IncotermChange {
            id: down_draft.row.id.clone(),
            version: down_draft.row.version,
            incoterm: Some("EXW".into()),
            transport_mode: None,
        },
    )
    .await?;
    let down = issue(&world, &down_draft).await?;
    assert_eq!(down.net, d("10.02"));
    assert_eq!(down.vat, d("0"));
    assert_eq!(down.row.rounding, d("-0.02"));
    assert_eq!(down.row.rounding_account.as_deref(), Some("689"));
    assert_eq!(down.gross, d("10.00"));
    assert_eq!(down.open, d("10.00"));
    assert_eq!(down.row.incoterm.as_deref(), Some("EXW"));

    let posted = posting::to_post(&world.handle, "Europe/Istanbul").await?;
    let sale = posted
        .iter()
        .find(|document| document.document == format!("invoice:{}", down.row.id))
        .expect("the sale");
    assert_eq!(sale.profile, "sale.home");
    assert_eq!(
        (sale.net, sale.vat, sale.gross),
        (d("10.02"), d("0"), d("10.02"))
    );
    let plug = posted
        .iter()
        .find(|document| document.document == format!("rounding:{}", down.row.id))
        .expect("the rounding line");
    assert_eq!(plug.profile, "sale.rounding.down");
    assert_eq!(plug.gross, d("0.02"));
    assert_eq!(plug.account.as_deref(), Some("689"));

    let seller = fiscal::get(&world.handle).await?;
    let xml = ubl::document(&down, &seller);
    assert!(
        xml.contains(r#"<cbc:PayableAmount currencyID="TRY">10.00</cbc:PayableAmount>"#),
        "{xml}"
    );
    assert!(
        xml.contains(
            r#"<cbc:LineExtensionAmount currencyID="TRY">10.00</cbc:LineExtensionAmount>"#
        ),
        "{xml}"
    );
    assert!(
        xml.contains("<cbc:LineCountNumeric>2</cbc:LineCountNumeric>"),
        "{xml}"
    );
    assert!(xml.contains("<cbc:ID>Rounding</cbc:ID>"), "{xml}");
    assert!(
        xml.contains(
            r#"<cbc:LineExtensionAmount currencyID="TRY">-0.02</cbc:LineExtensionAmount>"#
        ),
        "{xml}"
    );
    assert!(
        xml.contains(
            "<cac:DeliveryTerms><cbc:ID schemeID=\"INCOTERMS\">EXW</cbc:ID></cac:DeliveryTerms>"
        ),
        "{xml}"
    );
    let sheet = invoices::sheet(&world.handle, &down.row.id, None).await?;
    assert!(
        sheet.to_string().contains("invoice.field.rounding"),
        "{sheet}"
    );

    let too_much = notes::credit_note(&world.ctx, credit(&down.row.id, "10.02"))
        .await
        .expect_err("the cap is the rounded total");
    assert_eq!(too_much.code, "invoice.credit_exceeds_invoice");
    let note = notes::credit_note(&world.ctx, credit(&down.row.id, "10")).await?;
    assert_eq!(note.gross, d("10.00"));
    assert_eq!(
        invoices::get(&world.handle, &down.row.id).await?.open,
        d("0")
    );
    let more = notes::credit_note(&world.ctx, credit(&down.row.id, "0.01"))
        .await
        .expect_err("nothing of the rounded total is left");
    assert_eq!(more.code, "invoice.credit_exceeds_invoice");

    // A price note moves the invoice's version (what it settles is worked
    // out against the invoice as it stands), so the change is asked at the
    // version the invoice has now.
    let now = invoices::get(&world.handle, &down.row.id).await?;
    let moved = rounding::set_incoterm(
        &world.ctx,
        IncotermChange {
            id: down.row.id.clone(),
            version: now.row.version,
            incoterm: Some("FOB".into()),
            transport_mode: None,
        },
    )
    .await
    .expect_err("an issued invoice keeps its incoterm");
    assert_eq!(moved.code, "invoice.frozen");

    rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.01".into(),
            account: Some("689".into()),
        },
    )
    .await?;
    let exact = issue(&world, &draft(&world, "10.02").await?).await?;
    assert_eq!(exact.row.rounding, d("0"));
    assert_eq!(exact.gross, d("10.02"));
    assert!(
        posting::to_post(&world.handle, "Europe/Istanbul")
            .await?
            .iter()
            .all(|document| document.document != format!("rounding:{}", exact.row.id))
    );

    rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.05".into(),
            account: Some("689".into()),
        },
    )
    .await?;
    let up = issue(&world, &draft(&world, "10.03").await?).await?;
    assert_eq!(up.row.rounding, d("0.02"));
    assert_eq!(up.gross, d("10.05"));
    assert_eq!(up.open, d("10.05"));
    let posted = posting::to_post(&world.handle, "Europe/Istanbul").await?;
    let plug = posted
        .iter()
        .find(|document| document.document == format!("rounding:{}", up.row.id))
        .expect("the rounding line");
    assert_eq!(plug.profile, "sale.rounding.up");
    assert_eq!(plug.gross, d("0.02"));
    assert_eq!(plug.account.as_deref(), Some("689"));
    Ok(())
}
