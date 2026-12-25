//! The shop cart and checkout (spec 179, gap B16). A visitor and a customer
//! each have one cart, joined at sign-in. The order is written once, when
//! Demo is done, a transfer is chosen, or iyzico reports the payment done.
//! The consent boxes link to published pages. No contract text is stored.

use std::sync::LazyLock;

use rust_decimal::Decimal;
use xlarge_module_payment::engine::{self, Payer, Step};
use xlarge_module_payment::model::{NoticeIn, Save};
use xlarge_module_payment::port::Door;
use xlarge_module_payment::settings;
use xlarge_module_products::model::NewRecord;
use xlarge_module_website::cart::{self, PayAsk, ShopSetup};
use xlarge_module_website::delivery;
use xlarge_module_website::model::{
    DeliveryBand, DeliveryChange, ListingChange, NewDelivery, NewListing, NewPage, PageChange,
};
use xlarge_module_website::{actions, shop};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::egress::Egress;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::iyzico::fake::Fake;
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant::{self, NewTenant};

const TRY_IBAN: &str = "TR330006100519786457841326";
const CALLBACK: &str = "https://pay.example.test/back";

static KEY: LazyLock<Key> = LazyLock::new(Key::generate);

struct StandIn {
    egress: Egress,
}

impl Door for StandIn {
    fn egress(&self) -> Egress {
        self.egress.clone()
    }
}

fn at() -> chrono::DateTime<chrono::Utc> {
    chrono::TimeZone::with_ymd_and_hms(&chrono::Utc, 2026, 11, 13, 12, 0, 0).unwrap()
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

fn band(kind: &str, from_value: i64, fee_kurus: i64) -> DeliveryBand {
    DeliveryBand {
        kind: kind.into(),
        from_value,
        fee_kurus,
    }
}

#[test]
fn one_band_is_the_fee_and_an_amount_band_wins() {
    let flat = [band("flat", 0, 1500)];
    assert_eq!(
        delivery::charge(&flat, 0, 1000).expect("flat").to_string(),
        "1500"
    );
    let mixed = [
        band("flat", 0, 1500),
        band("weight", 0, 2000),
        band("weight", 5000, 3500),
        band("amount", 50000, 0),
    ];
    assert_eq!(delivery::charge(&mixed, 0, 1000).expect("weight"), 2000);
    assert_eq!(delivery::charge(&mixed, 5000, 1000).expect("heavier"), 3500);
    assert_eq!(delivery::charge(&mixed, 0, 50000).expect("free"), 0);
    assert_eq!(delivery::charge(&mixed, 0, 49999).expect("under"), 2000);
    let heavy_only = [band("weight", 5000, 3500)];
    let missing = delivery::charge(&heavy_only, 0, 1000).expect_err("no band");
    assert_eq!(missing.code, "website.delivery.no_fee");
}

/// 6 kg is 6000 g, so the band that starts at 5000 g is the fee. 4.9994 kg is
/// 4999 g and stays on the lighter band. 5.0005 kg is 5001 g. A cart that
/// passes weight 0 picks the lighter band for all three.
#[tokio::test]
async fn a_weight_band_uses_the_product_kilograms() -> Result<()> {
    let (_db, handle) = workspace("acme").await?;
    let heavy = published_listing(&handle, "SHOT", "Shot", "shot", 2500).await?;
    let under = published_listing(&handle, "GRAM", "Gram", "gram", 2500).await?;
    let half = published_listing(&handle, "HALF", "Half", "half", 2500).await?;
    set_weight(&handle, "SHOT", Decimal::from(6)).await?;
    set_weight(&handle, "GRAM", Decimal::new(49994, 4)).await?;
    set_weight(&handle, "HALF", Decimal::new(50005, 4)).await?;
    let method = weight_method(&handle).await?;
    let heavy_fee = fee_of_one(&handle, &heavy, &method).await?;
    let under_fee = fee_of_one(&handle, &under, &method).await?;
    let half_fee = fee_of_one(&handle, &half, &method).await?;
    assert_eq!(heavy_fee, Some(3500), "6 kg is 6000 g");
    assert_eq!(under_fee, Some(2000), "4.9994 kg rounds to 4999 g");
    assert_eq!(half_fee, Some(3500), "5.0005 kg rounds to 5001 g");
    Ok(())
}

#[test]
fn kilograms_become_whole_grams_half_away_from_zero() {
    assert_eq!(delivery::grams_of(Decimal::from(6)).expect("6 kg"), 6000);
    assert_eq!(
        delivery::grams_of(Decimal::new(10004, 4)).expect("1.0004 kg"),
        1000
    );
    assert_eq!(
        delivery::grams_of(Decimal::new(10005, 4)).expect("1.0005 kg"),
        1001
    );
    assert_eq!(delivery::grams_of(Decimal::new(5, 4)).expect("0.5 g"), 1);
    assert_eq!(delivery::grams_of(Decimal::ZERO).expect("none"), 0);
}

#[test]
fn the_cookie_names_the_visitor() {
    let id = xlarge_platform::ids::new_id();
    let header = format!("theme=paper; xl_cart={id}; SameSite=Lax");
    assert_eq!(cart::visitor_from(&header).as_deref(), Some(id.as_str()));
    assert!(cart::visitor_from("session=secret").is_none());
}

async fn workspace(key: &str) -> Result<(Db, Handle)> {
    workspace_in(key, None).await
}

async fn workspace_in(key: &str, currency: Option<&str>) -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: currency.map(str::to_string),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;
    Ok((db, handle))
}

async fn published_listing(
    handle: &Handle,
    sku: &str,
    name: &str,
    slug: &str,
    price: i64,
) -> Result<String> {
    xlarge_module_products::actions::create(
        handle,
        NewRecord {
            sku: sku.into(),
            name: name.into(),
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
            sku: sku.into(),
            slug: slug.into(),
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

async fn courier(handle: &Handle) -> Result<String> {
    flat_method(handle, "Courier", 1500).await
}

async fn weight_method(handle: &Handle) -> Result<String> {
    let made = delivery::create(
        handle,
        NewDelivery {
            name: "By weight".into(),
            region: None,
            bands: vec![band("weight", 0, 2000), band("weight", 5000, 3500)],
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

async fn set_weight(handle: &Handle, sku: &str, kilograms: Decimal) -> Result<()> {
    let product = xlarge_module_products::published::by_sku(handle, sku)
        .await?
        .expect("product");
    let record = xlarge_module_products::actions::get(handle, &product.id).await?;
    xlarge_module_products::actions::update(
        handle,
        &product.id,
        xlarge_module_products::model::Change {
            version: record.version,
            weight: Some(Some(kilograms)),
            ..xlarge_module_products::model::Change::default()
        },
    )
    .await?;
    Ok(())
}

async fn fee_of_one(handle: &Handle, listing: &str, method: &str) -> Result<Option<i64>> {
    let cart_id = cart::for_visitor(handle, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add(handle, &cart_id, listing, 1, at()).await?;
    cart::set_method(handle, &cart_id, method, at()).await?;
    let view = cart::preview(handle, &cart_id, "TRY").await?;
    Ok(view.delivery_kurus)
}

async fn flat_method(handle: &Handle, name: &str, fee_kurus: i64) -> Result<String> {
    let made = delivery::create(
        handle,
        NewDelivery {
            name: name.into(),
            region: None,
            bands: vec![band("flat", 0, fee_kurus)],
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

async fn legal_page(handle: &Handle, slug: &str, title: &str) -> Result<()> {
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
    Ok(())
}

async fn pages(handle: &Handle) -> Result<()> {
    legal_page(handle, "distance-sales", "Distance").await?;
    legal_page(handle, "preliminary-info", "Preliminary").await?;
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

fn ask(provider: &str, payer: Option<Payer>) -> PayAsk {
    PayAsk {
        provider: provider.into(),
        distance: true,
        preliminary: true,
        terms: false,
        payer,
        callback: Some(CALLBACK.into()),
    }
}

async fn ready_cart(handle: &Handle, visitor: &str, listing: &str, method: &str) -> Result<String> {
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

async fn order_ids(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM shop_order")
        .await?;
    Ok(response.take(0)?)
}

async fn stored(handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT * FROM shop_cart; SELECT * FROM shop_order;")
        .await?;
    let carts: Vec<serde_json::Value> = response.take(0)?;
    let orders: Vec<serde_json::Value> = response.take(1)?;
    Ok(format!("{carts:?}{orders:?}"))
}

#[tokio::test]
async fn a_visitor_cart_joins_the_customer_and_the_page_links_the_legal_pages() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    let (_db, handle) = workspace("acme").await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", 2500).await?;
    let beaker = published_listing(&handle, "BEAKER", "Glass beaker", "beaker", 1000).await?;
    let left = xlarge_platform::ids::new_id();
    let right = xlarge_platform::ids::new_id();
    let visitor = cart::for_visitor(&handle, &left, at()).await?;
    let again = cart::for_visitor(&handle, &left, at()).await?;
    assert_eq!(visitor, again);
    let other = cart::for_visitor(&handle, &right, at()).await?;
    assert_ne!(visitor, other);
    cart::add(&handle, &visitor, &flask, 2, at()).await?;
    cart::add(&handle, &visitor, &flask, 1, at()).await?;
    let customer = cart::for_customer(&handle, "ada", at()).await?;
    cart::add(&handle, &customer, &flask, 1, at()).await?;
    cart::add(&handle, &customer, &beaker, 1, at()).await?;
    let joined = cart::merge(&handle, &left, "ada", at()).await?;
    assert_eq!(joined, customer);
    assert!(cart::for_visitor(&handle, &left, at()).await? != joined);
    let view = cart::preview(&handle, &joined, "TRY").await?;
    let flask_line = view
        .lines
        .iter()
        .find(|line| line.listing == flask)
        .expect("flask");
    assert_eq!(flask_line.qty, 4);
    assert_eq!(flask_line.line_kurus, 10000);
    assert!(view.lines.iter().any(|line| line.listing == beaker));

    let bare = cart::pay(
        &Ctx::system(&_db, &Store::in_memory(), "acme").await?,
        &joined,
        PayAsk {
            provider: "demo".into(),
            distance: false,
            preliminary: false,
            terms: false,
            payer: None,
            callback: None,
        },
    )
    .await
    .expect_err("the boxes are unticked");
    assert_eq!(bare.code, "website.cart.no_payment");
    xlarge_platform::entitlement::grant(&_db, "acme", "payment", None, None).await?;
    let ctx = Ctx::system(&_db, &Store::in_memory(), "acme").await?;
    let unticked = cart::pay(
        &ctx,
        &joined,
        PayAsk {
            distance: false,
            preliminary: true,
            ..ask("demo", None)
        },
    )
    .await
    .expect_err("one box is missing");
    assert_eq!(unticked.code, "website.cart.consent");
    let unpublished = cart::pay(&ctx, &joined, ask("demo", None))
        .await
        .expect_err("the pages are not published");
    assert_eq!(unpublished.code, "website.cart.legal");

    pages(&handle).await?;
    let method = courier(&handle).await?;
    cart::set_method(&handle, &joined, &method, at()).await?;
    cart::set_address(
        &handle,
        &joined,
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
    let view = cart::preview(&handle, &joined, "TRY").await?;
    assert_eq!(view.goods_kurus, 11000);
    assert_eq!(view.delivery_kurus, Some(1500));
    assert_eq!(view.total_kurus, 12500);
    assert_eq!(view.distance_href.as_deref(), Some("/distance-sales"));
    assert_eq!(view.preliminary_href.as_deref(), Some("/preliminary-info"));
    let html = cart::html("default", "en", &view, None, None);
    assert!(html.contains("href=\"/distance-sales\""), "{html}");
    assert!(html.contains("href=\"/preliminary-info\""), "{html}");
    assert!(html.contains("name=\"distance\""), "{html}");
    assert!(html.contains("name=\"preliminary\""), "{html}");
    assert!(html.contains("distance sales contract"), "{html}");
    assert!(html.contains("preliminary information form"), "{html}");
    assert!(!html.contains("the parties agree"), "{html}");
    assert!(!html.contains("işbu"), "{html}");
    assert!(!html.contains("name=\"terms\""), "{html}");
    Ok(())
}

#[tokio::test]
async fn demo_writes_one_order_when_the_payment_is_done() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    engine::clear_script();
    let (db, handle) = workspace("acme").await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", 2500).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    plan::keep(&db, "acme", trial()).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let visitor = xlarge_platform::ids::new_id();
    let cart_id = ready_cart(&handle, &visitor, &flask, &method).await?;

    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let failed = cart::pay(&ctx, &cart_id, ask("demo", None)).await?;
    assert_eq!(failed.state, "failed");
    assert!(failed.order.is_none());
    assert!(order_ids(&handle).await?.is_empty());
    let still = cart::settle(&ctx, &cart_id).await.expect_err("not paid");
    assert_eq!(still.code, "website.cart.not_paid");

    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    let paid = cart::pay(&ctx, &cart_id, ask("demo", None)).await?;
    assert_eq!(paid.state, "done");
    assert!(paid.link.len() > 8);
    let order = paid.order.expect("one order");
    let shown = cart::preview(&handle, &cart_id, "TRY").await?;
    let page = cart::html("default", "en", &shown, None, None);
    assert!(page.contains(&format!("Your order is {order}.")), "{page}");
    let again = cart::pay(&ctx, &cart_id, ask("demo", None)).await?;
    assert_eq!(again.order.as_deref(), Some(order.as_str()));
    let settled = cart::settle(&ctx, &cart_id).await?;
    assert_eq!(settled.id, order);
    assert_eq!(settled.goods_kurus, 5000);
    assert_eq!(settled.delivery_kurus, 1500);
    assert_eq!(settled.total_kurus, 6500);
    assert_eq!(settled.currency, "TRY");
    assert_eq!(settled.provider, "demo");
    assert_eq!(order_ids(&handle).await?.len(), 1);
    engine::clear_script();
    Ok(())
}

/// A fee is part of the amount already sent to the payment. Changing the
/// delivery method, the lines, or the code after that would make `place`
/// refuse the paid total and leave no order.
#[tokio::test]
async fn a_pending_payment_refuses_a_fee_change() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    engine::clear_script();
    let (db, handle) = workspace("acme").await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", 2500).await?;
    let method = courier(&handle).await?;
    let dear = flat_method(&handle, "Express", 9000).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    plan::keep(&db, "acme", trial()).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let cart_id = ready_cart(&handle, &xlarge_platform::ids::new_id(), &flask, &method).await?;
    engine::script(Step {
        paid: false,
        fee_kurus: 0,
    });
    let failed = cart::pay(&ctx, &cart_id, ask("demo", None)).await?;
    assert_eq!(failed.state, "failed");
    assert!(failed.order.is_none());

    let method_change = cart::set_method(&handle, &cart_id, &dear, at())
        .await
        .expect_err("the payment is still on the cart");
    assert_eq!(method_change.code, "website.cart.closed");
    let added = cart::add(&handle, &cart_id, &flask, 1, at())
        .await
        .expect_err("a line would change the goods");
    assert_eq!(added.code, "website.cart.closed");
    let coded = cart::set_code(&handle, &cart_id, "SAVE10", 2, at())
        .await
        .expect_err("a code would change the total");
    assert_eq!(coded.code, "website.cart.closed");

    let view = cart::preview(&handle, &cart_id, "TRY").await?;
    assert_eq!(view.delivery_kurus, Some(1500));
    assert_eq!(view.goods_kurus, 5000);
    assert!(view.coupon.is_none());
    engine::clear_script();
    Ok(())
}

#[tokio::test]
async fn a_transfer_writes_the_order_while_the_payment_stays_pending() -> Result<()> {
    let (db, handle) = workspace("acme").await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", 2500).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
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
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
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
    let cart_id = ready_cart(&handle, &xlarge_platform::ids::new_id(), &flask, &method).await?;
    let paid = cart::pay(&ctx, &cart_id, ask("transfer", None)).await?;
    assert_eq!(paid.state, "pending");
    assert_eq!(paid.provider, "transfer");
    let order = paid.order.expect("the transfer writes the order");
    let again = cart::settle(&ctx, &cart_id).await?;
    assert_eq!(again.id, order);
    assert_eq!(again.total_kurus, 6500);
    assert_eq!(order_ids(&handle).await?.len(), 1);
    let opened = engine::opened(&ctx, &paid.payment).await?;
    assert_eq!(opened.state, "pending");
    assert_eq!(opened.document_kind, "cart");
    Ok(())
}

fn payer_of(buyer: xlarge_platform::iyzico::Buyer) -> Payer {
    Payer {
        id: buyer.id,
        name: buyer.name,
        surname: buyer.surname,
        email: buyer.email,
        identity_number: buyer.identity_number,
        address: buyer.address,
        city: buyer.city,
        country: buyer.country,
        zip: buyer.zip,
        ip: buyer.ip,
    }
}

#[tokio::test]
async fn iyzico_writes_one_order_only_after_the_signed_notice() -> Result<()> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let fake = Fake::new("acme-key", "acme-secret")?;
    let (db, handle) = workspace("acme").await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", 2500).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "iyzico".into(),
            enabled: true,
            live: false,
            api_key: Some("acme-key".into()),
            secret: Some("acme-secret".into()),
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let door: &'static StandIn = Box::leak(Box::new(StandIn {
        egress: fake.egress(),
    }));
    xlarge_module_payment::port::wire(door);
    let cart_id = ready_cart(&handle, &xlarge_platform::ids::new_id(), &flask, &method).await?;
    let buyer = payer_of(Fake::buyer());
    let pending = cart::pay(&ctx, &cart_id, ask("iyzico", Some(buyer))).await?;
    assert_eq!(pending.state, "pending");
    assert!(pending.order.is_none());
    assert!(
        pending
            .page
            .as_ref()
            .is_some_and(|url| url.contains("tok-"))
    );
    assert!(order_ids(&handle).await?.is_empty());
    let kept = stored(&handle).await?;
    assert!(!kept.contains("11111111111"), "{kept}");

    let bad = cart::noted(
        &ctx,
        NoticeIn {
            signature: Some("not-the-signature".into()),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            conversation_id: pending.payment.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await
    .expect_err("a bad signature writes nothing");
    assert_eq!(bad.code, "payment.bad_signature");
    assert!(order_ids(&handle).await?.is_empty());

    let header = fake.webhook_header("CHECKOUT_FORM_AUTH", "pay-1", &pending.payment, "SUCCESS");
    let order = cart::noted(
        &ctx,
        NoticeIn {
            signature: Some(header),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            conversation_id: pending.payment.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await?
    .expect("one order");
    let again = cart::settle(&ctx, &cart_id).await?;
    assert_eq!(again.id, order);
    assert_eq!(again.total_kurus, 6500);
    assert_eq!(again.provider, "iyzico");
    assert_eq!(order_ids(&handle).await?.len(), 1);
    let kept = stored(&handle).await?;
    assert!(!kept.contains("11111111111"), "{kept}");
    Ok(())
}

/// The amount sent to iyzico is the order. A listing price that moves after
/// the attempt is open must not leave a done payment with no order.
#[tokio::test]
async fn a_price_change_after_iyzico_still_writes_the_paid_order() -> Result<()> {
    second_step::serve(second_step::Served {
        key: || Some(&*KEY),
        everybody: || false,
        issuer: || "XL".to_string(),
    });
    let fake = Fake::new("acme-key", "acme-secret")?;
    let (db, handle) = workspace("acme").await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", 2500).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "iyzico".into(),
            enabled: true,
            live: false,
            api_key: Some("acme-key".into()),
            secret: Some("acme-secret".into()),
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let door: &'static StandIn = Box::leak(Box::new(StandIn {
        egress: fake.egress(),
    }));
    xlarge_module_payment::port::wire(door);
    let cart_id = ready_cart(&handle, &xlarge_platform::ids::new_id(), &flask, &method).await?;
    let pending = cart::pay(&ctx, &cart_id, ask("iyzico", Some(payer_of(Fake::buyer())))).await?;
    assert_eq!(pending.state, "pending");
    assert!(pending.order.is_none());

    let listing = shop::listing(&handle, &flask).await?;
    shop::update_listing(
        &handle,
        &flask,
        ListingChange {
            version: listing.version,
            price_kurus: Some(Some(9000)),
            ..ListingChange::default()
        },
    )
    .await?;

    let header = fake.webhook_header("CHECKOUT_FORM_AUTH", "pay-1", &pending.payment, "SUCCESS");
    let order_id = cart::noted(
        &ctx,
        NoticeIn {
            signature: Some(header),
            event_type: "CHECKOUT_FORM_AUTH".into(),
            payment_id: "pay-1".into(),
            conversation_id: pending.payment.clone(),
            status: "SUCCESS".into(),
        },
    )
    .await?
    .expect("a done payment still writes the order");
    let order = cart::settle(&ctx, &cart_id).await?;
    assert_eq!(order.id, order_id);
    assert_eq!(order.goods_kurus, 5000);
    assert_eq!(order.delivery_kurus, 1500);
    assert_eq!(order.total_kurus, 6500);
    let view = cart::preview(&handle, &cart_id, "TRY").await?;
    assert_eq!(view.goods_kurus, 5000);
    assert_eq!(view.total_kurus, 6500);
    Ok(())
}

#[tokio::test]
async fn shop_terms_are_the_merchants_and_the_order_keeps_the_time() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    engine::clear_script();
    let (db, handle) = workspace("acme").await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", 2500).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    plan::keep(&db, "acme", trial()).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let visitor = xlarge_platform::ids::new_id();
    let cart_id = ready_cart(&handle, &visitor, &flask, &method).await?;
    let open = cart::preview(&handle, &cart_id, "TRY").await?;
    let bare = cart::html("default", "en", &open, None, None);
    assert!(!bare.contains("name=\"terms\""), "{bare}");
    assert!(cart::published_terms(&handle).await?.is_none());

    let sentence = "Bench terms for this shop.";
    let version = cart::save_terms(&handle, sentence).await?;
    let gated = cart::preview(&handle, &cart_id, "TRY").await?;
    assert_eq!(gated.terms_href.as_deref(), Some("/shop/terms"));
    let html = cart::html("default", "en", &gated, None, None);
    assert!(html.contains("name=\"terms\""), "{html}");
    assert!(html.contains("href=\"/shop/terms\""), "{html}");
    assert!(html.contains("I accept the shop terms"), "{html}");
    let terms = xlarge_module_website::draw::terms_page("default", "en", Some(sentence));
    assert!(terms.contains(sentence), "{terms}");
    assert!(!terms.contains("the parties agree"), "{terms}");
    assert!(!terms.contains("işbu"), "{terms}");

    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    let refused = cart::pay(&ctx, &cart_id, ask("demo", None))
        .await
        .expect_err("the terms box is unticked");
    assert_eq!(refused.code, "website.cart.terms");
    assert!(order_ids(&handle).await?.is_empty());

    let paid = cart::pay(
        &ctx,
        &cart_id,
        PayAsk {
            terms: true,
            ..ask("demo", None)
        },
    )
    .await?;
    let order = paid.order.expect("one order");
    let settled = cart::settle(&ctx, &cart_id).await?;
    assert_eq!(settled.id, order);
    let when = settled.terms_accepted_at.expect("the acceptance time");
    assert_eq!(
        cart::settle(&ctx, &cart_id).await?.terms_accepted_at,
        Some(when)
    );

    cart::save_settings(
        &handle,
        ShopSetup {
            distance_slug: Some("distance-sales".into()),
            preliminary_slug: Some("preliminary-info".into()),
            remind_hours: Some(4),
            terms: None,
            version,
        },
    )
    .await?;
    assert_eq!(
        cart::published_terms(&handle).await?.as_deref(),
        Some(sentence)
    );
    cart::save_terms(&handle, "").await?;
    assert!(cart::published_terms(&handle).await?.is_none());
    let cleared = cart::preview(&handle, &cart_id, "TRY").await?;
    let after = cart::html("default", "en", &cleared, None, None);
    assert!(!after.contains("name=\"terms\""), "{after}");
    engine::clear_script();
    Ok(())
}

/// A shop with one listing at `price`, a courier at `fee` and Demo switched
/// on, and a cart holding two of the listing.
async fn a_shop_in(currency: &str, price: i64, fee: i64) -> Result<(Db, Handle, Ctx, String)> {
    let (db, handle) = workspace_in("acme", Some(currency)).await?;
    let flask = published_listing(&handle, "FLASK", "Glass flask", "flask", price).await?;
    let method = flat_method(&handle, "Courier", fee).await?;
    pages(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "payment", None, None).await?;
    xlarge_module_payment::migrate(&handle).await?;
    plan::keep(&db, "acme", trial()).await?;
    let ctx = Ctx::system(&db, &Store::in_memory(), "acme").await?;
    settings::save(
        &ctx,
        Save {
            kind: "demo".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: None,
            currency: None,
            version: 0,
        },
    )
    .await?;
    let visitor = xlarge_platform::ids::new_id();
    let cart_id = ready_cart(&handle, &visitor, &flask, &method).await?;
    Ok((db, handle, ctx, cart_id))
}

/// A cart of 65 yen is 65 yen on the page, in the payment and on the order,
/// and a cart of dinars keeps its third place in all three.
#[tokio::test]
async fn a_cart_is_in_the_currency_s_own_minor_units_everywhere() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    for (currency, price, fee, total, shown) in [
        ("JPY", 25, 15, 65, "65 JPY"),
        ("KWD", 1234, 500, 2968, "2.968 KWD"),
        ("TRY", 2500, 1500, 6500, "65.00 TRY"),
    ] {
        engine::clear_script();
        let (_db, handle, ctx, cart_id) = a_shop_in(currency, price, fee).await?;
        let view = cart::preview(&handle, &cart_id, currency).await?;
        assert_eq!(view.total_kurus, total, "{currency}");
        let page = cart::html("default", "en", &view, None, None);
        assert!(page.contains(shown), "{page}");

        engine::script(Step {
            paid: true,
            fee_kurus: 0,
        });
        let paid = cart::pay(&ctx, &cart_id, ask("demo", None)).await?;
        let opened = xlarge_module_payment::published::opened(&ctx, &paid.payment).await?;
        assert_eq!(
            (opened.amount_kurus, opened.currency.as_str()),
            (total, currency)
        );
        let order = cart::settle(&ctx, &cart_id).await?;
        assert_eq!(
            (order.total_kurus, order.currency.as_str()),
            (total, currency)
        );
        engine::clear_script();
    }
    Ok(())
}

/// A payment that was opened when the shop counted another figure settles at
/// what it asked for, and the order says that figure.
#[tokio::test]
async fn a_payment_opened_before_the_change_still_settles() -> Result<()> {
    let _demo = crate::DEMO.lock().await;
    engine::clear_script();
    let (_db, handle, ctx, cart_id) = a_shop_in("JPY", 25, 15).await?;
    let attempt =
        xlarge_module_payment::published::begin(&ctx, "demo", "cart", &cart_id, 6500, "JPY")
            .await?;
    handle
        .conn()
        .query(
            "UPDATE shop_cart_line SET quoted_unit_kurus = 2500, quoted_line_kurus = 5000
             WHERE cart = type::record('shop_cart', $cart);
             UPDATE type::record('shop_cart', $cart) SET payment = $payment,
                 quoted_goods_kurus = 5000, quoted_delivery_kurus = 1500,
                 quoted_discount_kurus = 0, quoted_total_kurus = 6500,
                 version = version + 1",
        )
        .bind(("cart", cart_id.clone()))
        .bind(("payment", attempt.id))
        .await?
        .check()?;
    engine::script(Step {
        paid: true,
        fee_kurus: 0,
    });
    let order = cart::settle(&ctx, &cart_id).await?;
    assert_eq!((order.goods_kurus, order.total_kurus), (5000, 6500));
    engine::clear_script();
    Ok(())
}
