//! A product's margin over a period, and the letter it sends once when an
//! invoice names it (spec 178, A29).

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::invoices;
use xlarge_module_invoice::letters::{self, LetterDraft};
use xlarge_module_invoice::margins::{self, MarginQuery};
use xlarge_module_invoice::model::{Invoice, Issuing, NewInvoice, NewLine};
use xlarge_module_invoice::purchases::{self, Bought, Purchases, SentBack};
use xlarge_module_products::model::NewRecord;
use xlarge_module_sales::cost::{self, UnitCost};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::outgoing;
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
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<World> {
    // The workspace has purchase, so an issue asks purchase about the other
    // company's bill, as the server wires it.
    xlarge_module_invoice::intercompany::wire(&crate::issuing::SomebodyElse);
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: Some(currency.into()),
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
    xlarge_platform::entitlement::grant(&db, "acme", "purchase", None, None).await?;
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

async fn product(handle: &Handle, sku: &str) -> Result<String> {
    Ok(xlarge_module_products::actions::create(
        handle,
        NewRecord {
            sku: sku.into(),
            name: sku.into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: None,
        },
    )
    .await?
    .id)
}

async fn issue(world: &World, partner: &str, lines: &[(&str, &str, &str)]) -> Result<Invoice> {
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
    for (sku, qty, price) in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: Some((*sku).into()),
                description: None,
                qty: d(qty),
                unit: None,
                unit_price: d(price),
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    let draft = invoices::get(world.ctx.handle(), &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: None,
        },
    )
    .await
}

/// One product's unit cost, in whole minor units. Any other product is unknown.
struct OneCost;

impl UnitCost for OneCost {
    fn unit_cost<'a>(
        &'a self,
        ctx: &'a Ctx,
        product: &'a str,
        _places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>> {
        Box::pin(async move {
            let cola = xlarge_module_products::published::by_sku(ctx.handle(), "COLA").await?;
            Ok(cola.filter(|item| item.id == product).map(|_| 250))
        })
    }
}

#[tokio::test]
async fn a_product_margin_is_sold_less_its_cost_in_whole_kurus() -> Result<()> {
    let world = ready().await?;
    product(world.ctx.handle(), "COLA").await?;
    let _cake = product(world.ctx.handle(), "CAKE").await?;
    cost::wire(&OneCost);
    let invoice = issue(
        &world,
        &world.customer,
        &[("COLA", "2", "100"), ("CAKE", "1", "50")],
    )
    .await?;
    assert!(invoice.row.number.is_some());
    let rows = margins::product_margins(
        &world.ctx,
        MarginQuery {
            start: "2026-09-30".into(),
            end: "2026-09-30".into(),
        },
    )
    .await?;
    let cola = rows.iter().find(|row| row.product == "COLA").expect("cola");
    // 2 × 100.00 lira is 20000 kurus. Unit cost 250 kurus × 2 is 500.
    assert_eq!(cola.sold, 20000);
    assert_eq!(cola.cost, Some(500));
    assert_eq!(cola.margin, Some(19500));
    let cake = rows.iter().find(|row| row.product == "CAKE").expect("cake");
    assert_eq!(cake.sold, 5000);
    assert_eq!(cake.cost, None);
    assert_eq!(cake.margin, None);
    let august = margins::product_margins(
        &world.ctx,
        MarginQuery {
            start: "2026-08-01".into(),
            end: "2026-08-31".into(),
        },
    )
    .await?;
    assert!(august.is_empty());
    let backwards = margins::product_margins(
        &world.ctx,
        MarginQuery {
            start: "2026-10-01".into(),
            end: "2026-09-01".into(),
        },
    )
    .await
    .expect_err("the last day is first");
    assert_eq!(backwards.code, "invoice.margin_range");
    let bad = margins::product_margins(
        &world.ctx,
        MarginQuery {
            start: "yesterday".into(),
            end: "2026-09-30".into(),
        },
    )
    .await
    .expect_err("not a day");
    assert_eq!(bad.code, "invoice.not_a_day");
    Ok(())
}

/// Purchases for 30 September only. Any other period bought nothing, so a
/// test that shares this process still sees an empty August.
struct DayPurchases;

impl Purchases for DayPurchases {
    fn bought<'a>(
        &'a self,
        handle: &'a Handle,
        start: &'a str,
        end: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Bought>>> + Send + 'a>> {
        let _ = handle;
        let start = start.to_string();
        let end = end.to_string();
        Box::pin(async move {
            if start == "2026-09-30" && end == "2026-09-30" {
                Ok(vec![
                    Bought {
                        product: "COLA".into(),
                        qty: d("1"),
                        total: d("3.00"),
                    },
                    Bought {
                        product: "INK".into(),
                        qty: d("4"),
                        total: d("10"),
                    },
                    Bought {
                        product: "HALF".into(),
                        qty: d("2"),
                        total: d("10.01"),
                    },
                ])
            } else {
                Ok(vec![])
            }
        })
    }

    fn sent_back<'a>(
        &'a self,
        _handle: &'a Handle,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SentBack>>> + Send + 'a>> {
        Box::pin(async { Ok(vec![]) })
    }
}

#[tokio::test]
async fn a_purchase_sits_beside_the_sales_margin_in_whole_kurus() -> Result<()> {
    let world = ready().await?;
    let _cola = product(world.ctx.handle(), "COLA").await?;
    let _cake = product(world.ctx.handle(), "CAKE").await?;
    let port = Box::leak(Box::new(DayPurchases));
    purchases::wire(port);
    let _invoice = issue(
        &world,
        &world.customer,
        &[("COLA", "2", "100"), ("CAKE", "1", "50")],
    )
    .await?;
    let rows = margins::product_margins(
        &world.ctx,
        MarginQuery {
            start: "2026-09-30".into(),
            end: "2026-09-30".into(),
        },
    )
    .await?;
    let cola = rows.iter().find(|row| row.product == "COLA").expect("cola");
    assert_eq!(cola.sold, 20000);
    assert_eq!(cola.bought_qty, Some(d("1")));
    assert_eq!(cola.purchase_total, Some(300));
    assert_eq!(cola.average_purchase, Some(300));
    let cake = rows.iter().find(|row| row.product == "CAKE").expect("cake");
    assert_eq!(cake.sold, 5000);
    assert_eq!(cake.bought_qty, Some(d("0")));
    assert_eq!(cake.purchase_total, Some(0));
    assert_eq!(cake.average_purchase, None);
    let ink = rows.iter().find(|row| row.product == "INK").expect("ink");
    assert_eq!(ink.sold, 0);
    assert_eq!(ink.cost, None);
    assert_eq!(ink.margin, None);
    assert_eq!(ink.bought_qty, Some(d("4")));
    assert_eq!(ink.purchase_total, Some(1000));
    assert_eq!(ink.average_purchase, Some(250));
    let half = rows.iter().find(|row| row.product == "HALF").expect("half");
    assert_eq!(half.bought_qty, Some(d("2")));
    assert_eq!(half.purchase_total, Some(1001));
    assert_eq!(half.average_purchase, Some(501));
    Ok(())
}

#[tokio::test]
async fn a_product_letter_is_sent_once_when_its_invoice_is_issued() -> Result<()> {
    let world = ready().await?;
    let _cola = product(world.ctx.handle(), "COLA").await?;
    let _cake = product(world.ctx.handle(), "CAKE").await?;
    let empty = letters::set(
        world.ctx.handle(),
        LetterDraft {
            product: "COLA".into(),
            subject: "  ".into(),
            body: "Hello".into(),
        },
    )
    .await
    .expect_err("a subject is needed");
    assert_eq!(empty.code, "invoice.letter_subject");
    letters::set(
        world.ctx.handle(),
        LetterDraft {
            product: "COLA".into(),
            subject: " Cola {number} ".into(),
            body: "Your {product} is invoiced.".into(),
        },
    )
    .await?;
    let quiet = issue(&world, &world.silent, &[("COLA", "1", "10")]).await?;
    assert!(quiet.row.number.is_some());
    assert!(
        outgoing::page(world.ctx.handle(), &xlarge_platform::page::Page::default())
            .await?
            .rows
            .is_empty(),
        "no address, no letter"
    );
    let invoice = issue(
        &world,
        &world.customer,
        &[("COLA", "1", "10"), ("CAKE", "1", "5")],
    )
    .await?;
    let number = invoice.row.number.clone().expect("a number");
    let waiting = outgoing::page(world.ctx.handle(), &xlarge_platform::page::Page::default())
        .await?
        .rows;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0].kind, letters::KIND);
    assert_eq!(waiting[0].subject, format!("Cola {number}"));
    assert_eq!(waiting[0].body, "Your COLA is invoiced.");
    letters::on_issued(&world.ctx, &invoice).await?;
    let again = outgoing::page(world.ctx.handle(), &xlarge_platform::page::Page::default())
        .await?
        .rows;
    assert_eq!(again.len(), 1, "the same invoice does not send it twice");
    let second = issue(&world, &world.customer, &[("COLA", "1", "10")]).await?;
    assert_ne!(second.row.id, invoice.row.id);
    let both = outgoing::page(world.ctx.handle(), &xlarge_platform::page::Page::default())
        .await?
        .rows;
    assert_eq!(both.len(), 2, "the next invoice sends the letter once more");
    Ok(())
}

async fn check_report(currency: &str, sold: i64) -> Result<()> {
    cost::wire(&OneCost);
    let world = ready_in(currency).await?;
    product(world.ctx.handle(), "COLA").await?;
    issue(&world, &world.customer, &[("COLA", "2", "100")]).await?;
    let rows = margins::product_margins(
        &world.ctx,
        MarginQuery {
            start: "2026-09-30".into(),
            end: "2026-09-30".into(),
        },
    )
    .await?;
    let cola = rows.iter().find(|row| row.product == "COLA").expect("cola");
    assert_eq!(cola.sold, sold);
    assert_eq!(cola.cost, Some(500));
    assert_eq!(cola.margin, Some(sold - 500));
    Ok(())
}

#[tokio::test]
async fn currency_places_margin_report_kwd() -> Result<()> {
    check_report("KWD", 200_000).await
}

#[tokio::test]
async fn currency_places_margin_report_jpy() -> Result<()> {
    check_report("JPY", 200).await
}

#[tokio::test]
async fn currency_places_margin_report_try() -> Result<()> {
    check_report("TRY", 20_000).await
}
