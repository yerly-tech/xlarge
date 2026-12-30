//! Post and print (spec 192, group E): a letter leaves once, and what the
//! provider answered is kept as a dispatch row. Without a key nothing is
//! called; a print forward asks for a real confirmed order first.

use std::future::Future;
use std::pin::Pin;
use std::sync::{LazyLock, Mutex};

use xlarge_module_documents::post::{self, Letter, Order, Sent};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{NewAttachment, Retention};

struct Fake;

static FAKE: Fake = Fake;

/// Every letter the fake was asked to send, by the reference the module gave it.
static SENT: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl post::Post for Fake {
    fn send<'a>(
        &'a self,
        letter: &'a Letter,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        Box::pin(async move {
            SENT.lock().expect("sent").push(letter.reference.clone());
            assert_eq!(letter.address.city, "Ankara");
            assert_eq!(letter.pdf, b"%PDF-1.7 invoice");
            Ok(Sent {
                reference: "P-42".into(),
                state: "accepted".into(),
            })
        })
    }
}

pub(crate) static WIRED: LazyLock<()> = LazyLock::new(|| post::wire_post(&FAKE));

struct Printer;

static PRINTER: Printer = Printer;

/// Every order the fake printer was asked to take, by the order's code.
static PRINTED: Mutex<Vec<String>> = Mutex::new(Vec::new());

impl post::Print for Printer {
    fn print<'a>(
        &'a self,
        order: &'a Order,
    ) -> Pin<Box<dyn Future<Output = Result<Sent>> + Send + 'a>> {
        Box::pin(async move {
            PRINTED
                .lock()
                .expect("printed")
                .push(order.reference.clone());
            Ok(Sent {
                reference: "G-1".into(),
                state: "created".into(),
            })
        })
    }
}

pub(crate) static PRINT_WIRED: LazyLock<()> = LazyLock::new(|| post::wire_print(&PRINTER));

#[tokio::test]
async fn a_letter_keeps_its_providers_reference_and_state() -> Result<()> {
    LazyLock::force(&WIRED);
    let world = crate::rules::ready().await?;
    let tenant = xlarge_platform::db::TenantId::parse("acme")?;
    let file = xlarge_platform::files::attach(
        &world.handle,
        &world.store,
        &tenant,
        "owner@example.com",
        NewAttachment {
            name: "INV-1.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.7 invoice".to_vec(),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    let row = post::post_letter(
        &world.owner,
        post::Posting {
            file: file.id,
            invoice: None,
            name: "Acme".into(),
            line1: "Atatürk Bulvarı 1".into(),
            line2: None,
            city: "Ankara".into(),
            postcode: Some("06000".into()),
            country: "tr".into(),
            phone: None,
            service: "registered".into(),
            subject: Some("invoice:INV-1".into()),
        },
    )
    .await?;
    assert_eq!(row.kind, "letter");
    assert_eq!(row.reference, "P-42");
    assert_eq!(row.state, "accepted");
    assert_eq!(row.subject.as_deref(), Some("invoice:INV-1"));
    assert_eq!(row.service.as_deref(), Some("registered"));
    // It is kept: the screen reads it back.
    let screen = post::screen(&world.handle).await?;
    assert!(screen.dispatches.iter().any(|one| one.reference == "P-42"));
    Ok(())
}

/// A second post of the same subject is the dispatch already stored. The
/// provider is not asked again.
#[tokio::test]
async fn a_second_letter_for_the_same_subject_is_not_sent_again() -> Result<()> {
    LazyLock::force(&WIRED);
    let world = crate::rules::ready().await?;
    let tenant = xlarge_platform::db::TenantId::parse("acme")?;
    let file = xlarge_platform::files::attach(
        &world.handle,
        &world.store,
        &tenant,
        "owner@example.com",
        NewAttachment {
            name: "INV-ONCE.pdf",
            content_type: "application/pdf",
            bytes: b"%PDF-1.7 invoice".to_vec(),
            about: None,
            retention: Retention::Ordinary,
        },
    )
    .await?;
    let posting = post::Posting {
        file: file.id,
        invoice: Some("ONCE".into()),
        name: "Acme".into(),
        line1: "Atatürk Bulvarı 1".into(),
        line2: None,
        city: "Ankara".into(),
        postcode: None,
        country: "TR".into(),
        phone: None,
        service: "standard".into(),
        subject: None,
    };
    let first = post::post_letter(&world.owner, posting.clone()).await?;
    let second = post::post_letter(&world.owner, posting).await?;
    assert_eq!(second.id, first.id);
    assert_eq!(second.reference, first.reference);
    let sent = SENT
        .lock()
        .expect("sent")
        .iter()
        .filter(|one| one.as_str() == "invoice:ONCE")
        .count();
    assert_eq!(sent, 1, "the provider was asked once");
    assert_eq!(
        post::screen_for(&world.handle, Some("invoice:ONCE"))
            .await?
            .dispatches
            .len(),
        1
    );
    Ok(())
}

/// A second print of the same order is the dispatch already stored. The
/// printer is not asked again.
#[tokio::test]
async fn a_second_print_of_the_same_order_is_not_sent_again() -> Result<()> {
    LazyLock::force(&PRINT_WIRED);
    let world = crate::rules::ready().await?;
    xlarge_module_sales::migrate(&world.handle).await?;
    let user = world.owner.principal().user.clone();
    world
        .handle
        .conn()
        .query(
            "DEFINE TABLE IF NOT EXISTS product SCHEMALESS;
             CREATE product:visit SET sku = 'VISIT';
             CREATE sales_order:once SET code = 'SIP-ONCE',
                 partner = type::record('partner', $partner), currency = 'TRY',
                 state = 'confirmed', created_by = type::record('app_user', $user);
             CREATE sales_order_line SET sales_order = sales_order:once, position = 1,
                 product = product:visit, description = 'Visit', qty = 2dec,
                 unit_price = 10dec, vat_code = 'KDV', vat_rate = 20dec;",
        )
        .bind(("partner", world.partner.clone()))
        .bind(("user", user))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let printing = post::Printing {
        order: "once".into(),
    };
    let first = post::print_order(&world.owner, printing.clone()).await?;
    let second = post::print_order(&world.owner, printing).await?;
    assert_eq!(second.id, first.id);
    assert_eq!(second.reference, "G-1");
    xlarge_platform::entitlement::revoke(world.owner.db(), "acme", "sales").await?;
    let off = xlarge_platform::context::Ctx::system(world.owner.db(), world.owner.files(), "acme")
        .await?;
    let refusal = post::print_order(
        &off,
        post::Printing {
            order: "once".into(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code, "documents.print_order_missing");
    let printed = PRINTED.lock().expect("printed");
    assert_eq!(
        printed
            .iter()
            .filter(|one| one.as_str() == "SIP-ONCE")
            .count(),
        1,
        "the printer was asked once"
    );
    Ok(())
}

/// A quantity that is not a whole number is refused. It is not sent as one.
#[tokio::test]
async fn a_fractional_print_quantity_is_refused() -> Result<()> {
    LazyLock::force(&PRINT_WIRED);
    let world = crate::rules::ready().await?;
    xlarge_module_sales::migrate(&world.handle).await?;
    let user = world.owner.principal().user.clone();
    world
        .handle
        .conn()
        .query(
            "DEFINE TABLE IF NOT EXISTS product SCHEMALESS;
             CREATE product:visit SET sku = 'VISIT';
             CREATE sales_order:fraction SET code = 'SIP-FRAC',
                 partner = type::record('partner', $partner), currency = 'TRY',
                 state = 'confirmed', created_by = type::record('app_user', $user);
             CREATE sales_order_line SET sales_order = sales_order:fraction, position = 1,
                 product = product:visit, description = 'Visit', qty = 2.5dec,
                 unit_price = 10dec, vat_code = 'KDV', vat_rate = 20dec;",
        )
        .bind(("partner", world.partner.clone()))
        .bind(("user", user))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let err = post::print_order(
        &world.owner,
        post::Printing {
            order: "fraction".into(),
        },
    )
    .await
    .expect_err("a fraction");
    assert_eq!(err.code, "documents.print_quantity_whole");
    assert_eq!(err.field.as_deref(), Some("qty"));
    let printed = PRINTED.lock().expect("printed");
    assert_eq!(
        printed
            .iter()
            .filter(|one| one.as_str() == "SIP-FRAC")
            .count(),
        0,
        "the printer was not asked"
    );
    Ok(())
}

#[tokio::test]
async fn an_invoices_dispatch_is_read_back_on_its_own_screen() -> Result<()> {
    LazyLock::force(&WIRED);
    let world = crate::rules::ready().await?;
    let tenant = xlarge_platform::db::TenantId::parse("acme")?;
    let attach = |name: &'static str| {
        xlarge_platform::files::attach(
            &world.handle,
            &world.store,
            &tenant,
            "owner@example.com",
            NewAttachment {
                name,
                content_type: "application/pdf",
                bytes: b"%PDF-1.7 invoice".to_vec(),
                about: None,
                retention: Retention::Ordinary,
            },
        )
    };
    let mine = attach("INV-1.pdf").await?;
    let other = attach("INV-2.pdf").await?;
    for (file, invoice) in [(mine, "INV-1"), (other, "INV-2")] {
        post::post_letter(
            &world.owner,
            post::Posting {
                file: file.id,
                invoice: Some(invoice.into()),
                name: "Acme".into(),
                line1: "Atatürk Bulvarı 1".into(),
                line2: None,
                city: "Ankara".into(),
                postcode: None,
                country: "TR".into(),
                phone: None,
                service: "standard".into(),
                subject: None,
            },
        )
        .await?;
    }
    let screen = post::screen_for(&world.handle, Some("invoice:INV-2")).await?;
    assert_eq!(screen.dispatches.len(), 1);
    assert_eq!(
        screen.dispatches[0].subject.as_deref(),
        Some("invoice:INV-2")
    );
    assert_eq!(
        post::screen_for(&world.handle, Some("invoice:INV-1"))
            .await?
            .dispatches
            .len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn an_unknown_service_level_is_refused() -> Result<()> {
    LazyLock::force(&WIRED);
    let world = crate::rules::ready().await?;
    assert_eq!(
        post::post_letter(
            &world.owner,
            post::Posting {
                file: "none".into(),
                invoice: None,
                name: "Acme".into(),
                line1: "One".into(),
                line2: None,
                city: "Ankara".into(),
                postcode: None,
                country: "TR".into(),
                phone: None,
                service: "drone".into(),
                subject: None,
            },
        )
        .await
        .expect_err("unknown service")
        .code,
        "documents.post_unknown_service"
    );
    Ok(())
}
