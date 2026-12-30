//! A loyalty code on the shop cart (spec 178). The book here is the port's
//! test double: a discount, a balance, a free item, and a refusal that says
//! why. A single-use code is claimed in the same transaction as the order.

use std::future::Future;
use std::pin::Pin;

use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_module_products::model::NewRecord;
use xlarge_module_website::cart::{self, PayAsk, ShopSetup};
use xlarge_module_website::coupon::{self, CouponBook, Quoted};
use xlarge_module_website::delivery;
use xlarge_module_website::model::{
    DeliveryBand, DeliveryChange, ListingChange, NewDelivery, NewListing, NewPage, PageChange,
};
use xlarge_module_website::{actions, shop};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

struct Book;

fn quoted(code: &str, amount: i64, single: bool) -> Quoted {
    Quoted {
        code: code.to_string(),
        amount_kurus: amount,
        single,
        code_id: String::new(),
        card_id: String::new(),
        card_version: -1,
        program_id: String::new(),
    }
}

impl CouponBook for Book {
    fn quote<'a>(
        &'a self,
        _handle: &'a Handle,
        code: &'a str,
        goods_kurus: i64,
        _places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Quoted>> + Send + 'a>> {
        let code = code.trim().to_uppercase();
        Box::pin(async move {
            if goods_kurus <= 0 {
                return Err(AppError::new("website.coupon.nothing").on_field("code"));
            }
            let cap = |amount: i64| amount.min(goods_kurus);
            match code.as_str() {
                "SAVE10" => Ok(quoted("SAVE10", cap(goods_kurus * 10 / 100), false)),
                "TOGETHER" => {
                    if PAUSE.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        QUOTING.notify_one();
                        tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, CLEARED.notified())
                            .await
                            .expect("second browser cleared the code");
                    }
                    Ok(quoted("TOGETHER", cap(1000), false))
                }
                "ONCE" => Ok(quoted("ONCE", cap(1000), true)),
                "GIFT" => Ok(quoted("GIFT", cap(1500), false)),
                "BUYX" => Ok(quoted("BUYX", cap(2500), false)),
                "ALL" => Ok(quoted("ALL", goods_kurus, false)),
                "BREAK" => Ok(quoted("BREAK", cap(100), false)),
                "USED" => Err(AppError::new("website.coupon.used").on_field("code")),
                "DEAD" => Err(AppError::new("website.coupon.inactive").on_field("code")),
                "EMPTY" => Err(AppError::new("website.coupon.empty").on_field("code")),
                _ => Err(AppError::new("website.coupon.unknown").on_field("code")),
            }
        })
    }

    fn frozen<'a>(
        &'a self,
        _handle: &'a Handle,
        code: &'a str,
        discount: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Quoted>> + Send + 'a>> {
        Box::pin(async move { Ok(quoted(code, discount, code == "ONCE")) })
    }

    fn spend_extra(&self) -> &'static str {
        "IF $code_text = 'BREAK' { THROW '{\"code\":\"website.coupon.refused\",\"field\":\"code\"}' };"
    }
}

static BOOK: Book = Book;

fn install() {
    coupon::wire(&BOOK);
}

fn at() -> chrono::DateTime<chrono::Utc> {
    chrono::TimeZone::with_ymd_and_hms(&chrono::Utc, 2026, 11, 14, 12, 0, 0).unwrap()
}

fn trial() -> Draft {
    Draft {
        plan: "standart".into(),
        paid_until: None,
        kept_app: None,
        grandfathered: false,
        trial_started: Some("2026-01-01".into()),
        trial_ends: Some("2099-01-01".into()),
        language: Some("en".into()),
        readonly_until: None,
        warned_23: false,
        warned_28: false,
    }
}

async fn workspace(key: &str) -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, key, "loyalty", None, None).await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;
    Ok((db, handle))
}

async fn published_listing(handle: &Handle, price: i64) -> Result<String> {
    xlarge_module_products::actions::create(
        handle,
        NewRecord {
            sku: "FLASK".into(),
            name: "Glass flask".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let made = shop::create_listing(
        handle,
        NewListing {
            sku: "FLASK".into(),
            slug: "flask".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(price),
        },
    )
    .await?;
    let shown = shop::update_listing(
        handle,
        &made.id,
        ListingChange {
            version: made.version,
            published: Some(true),
            ..ListingChange::default()
        },
    )
    .await?;
    Ok(shown.id)
}

async fn method(handle: &Handle, fee: i64) -> Result<String> {
    let made = delivery::create(
        handle,
        NewDelivery {
            name: "Courier".into(),
            region: None,
            bands: vec![DeliveryBand {
                kind: "flat".into(),
                from_value: 0,
                fee_kurus: fee,
            }],
        },
    )
    .await?;
    let shown = delivery::update(
        handle,
        &made.id,
        DeliveryChange {
            version: made.version,
            published: Some(true),
            ..DeliveryChange::default()
        },
    )
    .await?;
    Ok(shown.id)
}

async fn pages(handle: &Handle) -> Result<()> {
    for (slug, title) in [
        ("distance-sales", "Distance"),
        ("preliminary-info", "Preliminary"),
    ] {
        let page = actions::create(
            handle,
            NewPage {
                slug: slug.into(),
                title: title.into(),
            },
        )
        .await?;
        actions::update(
            handle,
            &page.id,
            PageChange {
                version: page.version,
                published: Some(true),
                ..PageChange::default()
            },
        )
        .await?;
    }
    cart::save_settings(
        handle,
        ShopSetup {
            distance_slug: Some("distance-sales".into()),
            preliminary_slug: Some("preliminary-info".into()),
            remind_hours: Some(4),
            terms: None,
            version: 0,
        },
    )
    .await?;
    Ok(())
}

/// A transfer writes the order without the demo script. That script is one
/// queue for the whole test process, and the cart tests script it too.
const TRY_IBAN: &str = "TR330006100519786457841326";

fn ask() -> PayAsk {
    PayAsk {
        provider: "transfer".into(),
        distance: true,
        preliminary: true,
        terms: false,
        payer: None,
        callback: None,
    }
}

async fn ready(handle: &Handle, visitor: &str, listing: &str, method: &str) -> Result<String> {
    let cart_id = cart::for_visitor(handle, visitor, at()).await?;
    cart::add(handle, &cart_id, listing, 2, at()).await?;
    cart::set_address(
        handle,
        &cart_id,
        cart::Address {
            name: "Ada Glass",
            line: "1 Bench Street",
            city: "Ankara",
            country: "TR",
            zip: "06000",
        },
        at(),
    )
    .await?;
    cart::set_method(handle, &cart_id, method, at()).await?;
    cart::set_contact(handle, &cart_id, "ada@example.com", true, at()).await?;
    Ok(cart_id)
}

async fn pay_ready(key: &str) -> Result<(Db, Handle, Ctx, String, String)> {
    let (db, handle) = workspace(key).await?;
    let listing = published_listing(&handle, 2500).await?;
    let method = method(&handle, 1500).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, key, "payment", None, None).await?;
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Lira', bank = 'Demo Bank', iban = $iban,
                 currency = 'TRY', ledger_account = '102'",
        )
        .bind(("iban", TRY_IBAN))
        .await?
        .check()?;
    plan::keep(&db, key, trial()).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), key).await?;
    settings::save(
        &ctx,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: Some(TRY_IBAN.into()),
            currency: Some("TRY".into()),
            version: 0,
        },
    )
    .await?;
    Ok((db, handle, ctx, listing, method))
}

async fn locks(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE code FROM shop_coupon_lock")
        .await?;
    Ok(response.take(0)?)
}

#[tokio::test]
async fn a_code_comes_off_the_cart_and_a_refusal_says_why() -> Result<()> {
    install();
    let (db, handle) = workspace("acme").await?;
    let ctx = Ctx::stranger(&db, &Store::in_memory(), "acme").await?;
    let listing = published_listing(&handle, 2500).await?;
    let method = method(&handle, 1500).await?;
    let cart_id = ready(&handle, &xlarge_platform::ids::new_id(), &listing, &method).await?;

    let used = cart::set_code(&ctx, &cart_id, "used", 2, at())
        .await
        .expect_err("spent");
    assert_eq!(used.code, "website.coupon.used");
    let dead = cart::set_code(&ctx, &cart_id, "dead", 2, at())
        .await
        .expect_err("inactive");
    assert_eq!(dead.code, "website.coupon.inactive");
    let empty = cart::set_code(&ctx, &cart_id, "empty", 2, at())
        .await
        .expect_err("no balance");
    assert_eq!(empty.code, "website.coupon.empty");
    let unknown = cart::set_code(&ctx, &cart_id, "nope", 2, at())
        .await
        .expect_err("unknown");
    assert_eq!(unknown.code, "website.coupon.unknown");

    cart::set_code(&ctx, &cart_id, "save10", 2, at()).await?;
    let view = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(view.goods_kurus, 5000);
    assert_eq!(view.discount_kurus, 500, "ten per cent of the goods");
    assert_eq!(view.delivery_kurus, Some(1500));
    assert_eq!(view.total_kurus, 6000);
    assert_eq!(view.coupon.as_deref(), Some("SAVE10"));
    let html = cart::html("default", "en", &view, Some("website.coupon.used"), None);
    assert!(html.contains("That code has already been used."), "{html}");
    assert!(html.contains("Discount"), "{html}");
    assert!(html.contains("5.00 TRY"), "{html}");
    assert!(html.contains("name=\"coupon\""), "{html}");
    assert!(html.contains("value=\"SAVE10\""), "{html}");
    let tr = cart::html("default", "tr", &view, Some("website.coupon.used"), None);
    // turkish-on-purpose: the visitor sees the Turkish refusal for a used code.
    assert!(tr.contains("Bu kod daha önce kullanıldı."), "{tr}");
    let de = cart::html(
        "default",
        "de",
        &view,
        Some("website.coupon.inactive"),
        None,
    );
    assert!(de.contains("Dieser Code ist nicht aktiv."), "{de}");

    cart::set_code(&ctx, &cart_id, "gift", 2, at()).await?;
    let gift = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(gift.discount_kurus, 1500, "a gift card's balance");
    cart::set_code(&ctx, &cart_id, "buyx", 2, at()).await?;
    let free = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(free.discount_kurus, 2500, "the free item");
    cart::set_code(&ctx, &cart_id, "", 2, at()).await?;
    let cleared = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(cleared.discount_kurus, 0);
    assert!(cleared.coupon.is_none());
    Ok(())
}

#[tokio::test]
async fn a_single_use_code_is_spent_once_with_the_order() -> Result<()> {
    install();
    let (_db, handle, ctx, listing, method) = pay_ready("once").await?;
    let first = ready(&handle, &xlarge_platform::ids::new_id(), &listing, &method).await?;
    cart::set_code(&ctx, &first, "ONCE", 2, at()).await?;
    let paid = cart::pay(&ctx, &first, ask()).await?;
    let order = paid.order.expect("the order");
    let stored = cart::settle(&ctx, &first).await?;
    assert_eq!(stored.id, order);
    assert_eq!(stored.discount_kurus, 1000);
    assert_eq!(stored.total_kurus, 5500);
    assert_eq!(stored.coupon.as_deref(), Some("ONCE"));
    assert_eq!(locks(&handle).await?, vec!["ONCE".to_string()]);

    let second = ready(&handle, &xlarge_platform::ids::new_id(), &listing, &method).await?;
    cart::set_code(&ctx, &second, "once", 2, at()).await?;
    let again = cart::pay(&ctx, &second, ask())
        .await
        .expect_err("the code is spent");
    assert_eq!(again.code, "website.coupon.used");
    assert_eq!(
        locks(&handle).await?.len(),
        1,
        "the second order wrote nothing"
    );
    let mut orders = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM shop_order")
        .await?;
    let orders: Vec<String> = orders.take(0)?;
    assert_eq!(orders, vec![order]);
    Ok(())
}

#[tokio::test]
async fn a_refused_spend_writes_neither_the_order_nor_the_use() -> Result<()> {
    install();
    let (_db, handle, ctx, listing, method) = pay_ready("break").await?;
    let cart_id = ready(&handle, &xlarge_platform::ids::new_id(), &listing, &method).await?;
    cart::set_code(&ctx, &cart_id, "BREAK", 2, at()).await?;
    let refused = cart::pay(&ctx, &cart_id, ask())
        .await
        .expect_err("the spend is refused");
    assert_eq!(refused.code, "website.coupon.refused");
    assert!(locks(&handle).await?.is_empty(), "the use rolled back");
    let mut orders = handle
        .conn()
        .query("SELECT VALUE id FROM shop_order")
        .await?;
    let orders: Vec<String> = orders.take(0)?;
    assert!(orders.is_empty(), "the order rolled back");
    Ok(())
}

#[tokio::test]
async fn a_code_that_covers_the_cart_is_not_a_free_order() -> Result<()> {
    install();
    let (_db, handle, ctx, listing, _paid) = pay_ready("free").await?;
    let free = method(&handle, 0).await?;
    let cart_id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add(&handle, &cart_id, &listing, 1, at()).await?;
    cart::set_address(
        &handle,
        &cart_id,
        cart::Address {
            name: "Ada Glass",
            line: "1 Bench Street",
            city: "Ankara",
            country: "TR",
            zip: "06000",
        },
        at(),
    )
    .await?;
    cart::set_method(&handle, &cart_id, &free, at()).await?;
    cart::set_code(&ctx, &cart_id, "ALL", 2, at()).await?;
    let view = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(view.discount_kurus, 2500);
    assert_eq!(view.total_kurus, 0);
    let refused = cart::pay(&ctx, &cart_id, ask())
        .await
        .expect_err("nothing left to pay");
    assert_eq!(refused.code, "website.coupon.covers_the_cart");
    Ok(())
}

// Pause the quote after Pay read the cart so the other browser can clear it.
static PAUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static QUOTING: tokio::sync::Notify = tokio::sync::Notify::const_new();
static CLEARED: tokio::sync::Notify = tokio::sync::Notify::const_new();

#[tokio::test]
async fn clearing_a_code_while_opening_payment_keeps_one_price() -> Result<()> {
    install();
    let (_db, h, ctx, listing, method) = pay_ready("clearing").await?;
    let id = ready(&h, &xlarge_platform::ids::new_id(), &listing, &method).await?;
    cart::set_code(&ctx, &id, "TOGETHER", 2, at()).await?;
    let mut request = ask();
    request.provider = "iyzico".into();
    crate::cart::enable_card(&ctx).await?;
    PAUSE.store(true, std::sync::atomic::Ordering::SeqCst);
    let clear = async {
        tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, QUOTING.notified())
            .await
            .expect("Pay read the code");
        let cleared = cart::set_code(&ctx, &id, "", 2, at()).await;
        CLEARED.notify_one();
        cleared
    };
    let (opened, cleared) = tokio::join!(cart::pay(&ctx, &id, request), clear);
    let opened = xlarge_module_payment::published::opened(&ctx, &opened?.payment).await?;
    let view = cart::preview(&ctx, &id, "TRY").await?;
    if cleared.is_ok() {
        assert!(view.coupon.is_none());
        assert_eq!(opened.amount_kurus, 6500);
    } else {
        assert_eq!(view.coupon.as_deref(), Some("TOGETHER"));
        assert_eq!(opened.amount_kurus, 5500);
    }
    assert_eq!(
        cart::set_code(&ctx, &id, "", 2, at())
            .await
            .unwrap_err()
            .code,
        "website.cart.closed"
    );
    crate::cart::charge(&h).await?;
    let order = cart::settle(&ctx, &id).await?;
    assert_eq!(order.coupon, view.coupon);
    assert_eq!(order.total_kurus, opened.amount_kurus);
    Ok(())
}

#[tokio::test]
async fn resuming_a_discounted_payment_checks_read_only_loyalty() -> Result<()> {
    install();
    let (db, h, ctx, listing, method) = pay_ready("resuming").await?;
    let id = ready(&h, &xlarge_platform::ids::new_id(), &listing, &method).await?;
    cart::set_code(&ctx, &id, "SAVE10", 2, at()).await?;
    crate::cart::enable_card(&ctx).await?;
    let mut request = ask();
    request.provider = "iyzico".into();
    cart::pay(&ctx, &id, request).await?;
    xlarge_platform::entitlement::mark_read_only(
        &db.platform().await?,
        "resuming",
        &["loyalty".into()],
    )
    .await?;
    let limited = Ctx::system(&db, &Store::in_memory(), "resuming").await?;
    let mut retry = ask();
    retry.provider = "iyzico".into();
    let refused = cart::pay(&limited, &id, retry).await.unwrap_err();
    assert_eq!(refused.code, "website.coupon.unavailable");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clearing_a_failed_payment_and_retrying_agree_on_the_code() -> Result<()> {
    install();
    let (_db, h, ctx, listing, method) = pay_ready("retrying").await?;
    let id = ready(&h, &xlarge_platform::ids::new_id(), &listing, &method).await?;
    cart::set_code(&ctx, &id, "SAVE10", 2, at()).await?;
    crate::cart::enable_card(&ctx).await?;
    let card = || PayAsk {
        provider: "iyzico".into(),
        ..ask()
    };
    cart::pay(&ctx, &id, card()).await?;
    h.conn()
        .query("UPDATE payment_transaction SET state = 'failed', version += 1")
        .await?
        .check()?;
    let start = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let other = start.clone();
    let browser = ctx.clone();
    let cart = id.clone();
    let clear = tokio::spawn(async move {
        other.wait().await;
        cart::set_code(&browser, &cart, "", 2, at()).await
    });
    start.wait().await;
    let retry = cart::pay(&ctx, &id, card()).await;
    let clear = clear.await.expect("other browser");
    let attempt = xlarge_module_payment::published::opened(&ctx, &retry?.payment).await?;
    let view = cart::preview(&ctx, &id, "TRY").await?;
    assert_eq!(view.coupon.is_none(), clear.is_ok());
    assert_eq!(
        attempt.amount_kurus,
        if clear.is_ok() { 6500 } else { 6000 }
    );
    Ok(())
}
