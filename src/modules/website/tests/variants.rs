//! The shop sells a variant (spec 187).
//!
//! The listing's own price, in whole minor units, is the base. The variant's extra
//! is added on top. Two sizes of one listing are two lines. A product with
//! only its default variant is the cart this shop already had. Stock, where
//! the workspace has it, is that variant's on hand, and a line that names no
//! variant is the default.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_module_products::model::{
    NewAttribute, NewAttributeValue, NewRecord, NewVariant, ProductAttributes,
};
use xlarge_module_products::variants as product_variants;
use xlarge_module_website::cart::{self, PayAsk, ShopSetup};
use xlarge_module_website::delivery;
use xlarge_module_website::model::{
    DeliveryBand, DeliveryChange, ListingChange, NewDelivery, NewListing, NewPage, PageChange,
};
use xlarge_module_website::tender::Tender;
use xlarge_module_website::{actions, compare, draw, feed, shop};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant};

const TRY_IBAN: &str = "TR330006100519786457841326";

fn at() -> chrono::DateTime<chrono::Utc> {
    chrono::TimeZone::with_ymd_and_hms(&chrono::Utc, 2026, 11, 15, 12, 0, 0).unwrap()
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
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;
    Ok((db, handle))
}

async fn published_listing(handle: &Handle, sku: &str, slug: &str, price: i64) -> Result<String> {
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

struct Flask {
    product: String,
    listing: String,
    default_variant: String,
    medium: String,
}

async fn flask(handle: &Handle) -> Result<Flask> {
    let product = xlarge_module_products::actions::create(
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
    let size = product_variants::add_attribute(
        handle,
        NewAttribute {
            name: "Size".into(),
            values: vec!["M".into()],
            sequence: None,
        },
    )
    .await?;
    product_variants::set_on_product(
        handle,
        ProductAttributes {
            id: product.id.clone(),
            version: product.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let medium = product_variants::add_variant(
        handle,
        NewVariant {
            product: product.id.clone(),
            code: Some("FLASK-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: Some(1500),
            cost: None,
        },
    )
    .await?;
    let listing = published_listing(handle, "FLASK", "flask", 2500).await?;
    let default = xlarge_module_products::published::default_variant(handle, &product.id)
        .await?
        .expect("the product's default variant");
    Ok(Flask {
        product: product.id,
        listing,
        default_variant: default.id,
        medium: medium.id,
    })
}

async fn courier(handle: &Handle) -> Result<String> {
    let made = delivery::create(
        handle,
        NewDelivery {
            name: "Courier".into(),
            region: None,
            bands: vec![DeliveryBand {
                kind: "flat".into(),
                from_value: 0,
                fee_kurus: 1500,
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

async fn address(handle: &Handle, cart_id: &str, method: &str) -> Result<()> {
    cart::set_address(
        handle,
        cart_id,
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
    cart::set_method(handle, cart_id, method, at()).await?;
    cart::set_contact(handle, cart_id, "ada@example.com", true, at()).await?;
    Ok(())
}

async fn transfer(db: &Db, handle: &Handle) -> Result<Ctx> {
    xlarge_platform::entitlement::grant(db, "acme", "payment", None, None).await?;
    xlarge_module_bank::migrate(handle).await?;
    xlarge_module_payment::migrate(handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Lira', bank = 'Demo Bank', iban = $iban,
                 currency = 'TRY', ledger_account = '102'",
        )
        .bind(("iban", TRY_IBAN.to_string()))
        .await?
        .check()?;
    let ctx = Ctx::system(db, &Store::in_memory(), "acme").await?;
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
    Ok(ctx)
}

/// A product with only its default variant still sums onto one line, at the
/// listing's price, and an old line that names no variant is that same line.
#[tokio::test]
async fn a_default_variant_still_sums_onto_one_line() -> Result<()> {
    let (_db, handle) = workspace("acme").await?;
    let made = flask(&handle).await?;
    let visitor = xlarge_platform::ids::new_id();
    let cart_id = cart::for_visitor(&handle, &visitor, at()).await?;
    handle
        .conn()
        .query(
            "CREATE shop_cart_line SET
                 cart = type::record('shop_cart', $cart),
                 listing = type::record('shop_listing', $listing),
                 qty = 1",
        )
        .bind(("cart", cart_id.clone()))
        .bind(("listing", made.listing.clone()))
        .await?
        .check()?;
    cart::add(&handle, &cart_id, &made.listing, 1, at()).await?;
    cart::add(&handle, &cart_id, &made.listing, 2, at()).await?;
    let ctx = Ctx::stranger(&_db, &Store::in_memory(), "acme").await?;
    let view = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(view.lines.len(), 1);
    assert_eq!(view.lines[0].qty, 4);
    assert_eq!(view.lines[0].unit_kurus, 2500);
    assert_eq!(view.lines[0].line_kurus, 10000);
    assert_eq!(view.lines[0].variant, made.default_variant);
    assert!(view.lines[0].is_default);
    assert_eq!(view.lines[0].name, "Glass flask");
    assert_eq!(view.goods_kurus, 10000);
    Ok(())
}

/// Two sizes are two lines. The medium's extra, in whole minor units, sits on the
/// listing's price. The default line does not gain it.
#[tokio::test]
async fn two_sizes_are_two_lines_and_the_extra_is_added() -> Result<()> {
    let (_db, handle) = workspace("acme").await?;
    let made = flask(&handle).await?;
    let cart_id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add(&handle, &cart_id, &made.listing, 1, at()).await?;
    cart::add_variant(
        &handle,
        &cart_id,
        &made.listing,
        Some(&made.medium),
        2,
        at(),
    )
    .await?;
    cart::add_variant(
        &handle,
        &cart_id,
        &made.listing,
        Some(&made.medium),
        1,
        at(),
    )
    .await?;
    let ctx = Ctx::stranger(&_db, &Store::in_memory(), "acme").await?;
    let view = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(view.lines.len(), 2);
    let plain = view
        .lines
        .iter()
        .find(|line| line.is_default)
        .expect("the default line");
    let medium = view
        .lines
        .iter()
        .find(|line| line.variant == made.medium)
        .expect("the medium line");
    assert_eq!(plain.qty, 1);
    assert_eq!(plain.unit_kurus, 2500);
    assert_eq!(plain.name, "Glass flask");
    assert_eq!(medium.qty, 3);
    assert_eq!(medium.unit_kurus, 4000);
    assert_eq!(medium.line_kurus, 12000);
    assert_eq!(medium.name, "Glass flask · M");
    assert_eq!(view.goods_kurus, 14500);
    Ok(())
}

/// A variant of another product is not a choice for this listing.
#[tokio::test]
async fn a_variant_of_another_product_is_refused() -> Result<()> {
    let (_db, handle) = workspace("acme").await?;
    let made = flask(&handle).await?;
    let other = xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "BEAKER".into(),
            name: "Beaker".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let foreign = xlarge_module_products::published::default_variant(&handle, &other.id)
        .await?
        .expect("a default");
    let cart_id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
    let refused = cart::add_variant(&handle, &cart_id, &made.listing, Some(&foreign.id), 1, at())
        .await
        .expect_err("another product");
    assert_eq!(refused.code, "website.cart.no_variant");
    let unknown = cart::add_variant(
        &handle,
        &cart_id,
        &made.listing,
        Some("no-such-variant"),
        1,
        at(),
    )
    .await
    .expect_err("no such variant");
    assert_eq!(unknown.code, "website.cart.no_variant");
    Ok(())
}

async fn shelve(handle: &Handle, product: &str, variant: Option<&str>, qty: i64) -> Result<()> {
    let response = if let Some(variant) = variant {
        handle
            .conn()
            .query(
                "CREATE stock_move SET
                     product = type::record('product', $product),
                     variant = type::record('product_variant', $variant),
                     location = stock_location:wh,
                     qty = <decimal> $qty, reason = 'receipt',
                     by = app_user:test",
            )
            .bind(("product", product.to_string()))
            .bind(("variant", variant.to_string()))
            .bind(("qty", qty))
            .await?
    } else {
        handle
            .conn()
            .query(
                "CREATE stock_move SET
                     product = type::record('product', $product),
                     location = stock_location:wh,
                     qty = <decimal> $qty, reason = 'receipt',
                     by = app_user:test",
            )
            .bind(("product", product.to_string()))
            .bind(("qty", qty))
            .await?
    };
    response.check()?;
    Ok(())
}

/// Checkout prices the line as the listing plus the extra, stores the variant,
/// and refuses a quantity the variant does not have on hand. A line whose
/// variant was wiped still reads as the default.
#[tokio::test]
async fn checkout_prices_the_variant_and_checks_its_stock() -> Result<()> {
    let (db, handle) = workspace("acme").await?;
    let made = flask(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    xlarge_module_stock::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:wh SET code = 'WH', name = 'Warehouse',
                 kind = 'internal'",
        )
        .await?
        .check()?;
    shelve(&handle, &made.product, None, 4).await?;
    shelve(&handle, &made.product, Some(&made.default_variant), 1).await?;
    shelve(&handle, &made.product, Some(&made.medium), 1).await?;
    let on_default = xlarge_module_stock::published::on_hand_of(
        &handle,
        &made.product,
        &made.default_variant,
        true,
    )
    .await?;
    let on_medium =
        xlarge_module_stock::published::on_hand_of(&handle, &made.product, &made.medium, false)
            .await?;
    assert_eq!(on_default, Decimal::from(5));
    assert_eq!(on_medium, Decimal::from(1));

    let ctx = transfer(&db, &handle).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;

    let short_id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add_variant(
        &handle,
        &short_id,
        &made.listing,
        Some(&made.medium),
        2,
        at(),
    )
    .await?;
    address(&handle, &short_id, &method).await?;
    let short = cart::pay(&ctx, &short_id, ask())
        .await
        .expect_err("two, with one on hand");
    assert_eq!(short.code, "website.cart.short");

    let cart_id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add_variant(
        &handle,
        &cart_id,
        &made.listing,
        Some(&made.medium),
        1,
        at(),
    )
    .await?;
    address(&handle, &cart_id, &method).await?;
    let paid = cart::pay(&ctx, &cart_id, ask()).await?;
    let order = paid.order.expect("the transfer writes the order");
    let lines = cart::order_lines(&handle, &order).await?;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].variant, made.medium);
    assert_eq!(lines[0].unit_kurus, 4000);
    assert_eq!(lines[0].line_kurus, 4000);
    assert_eq!(lines[0].name, "Glass flask · M");

    handle
        .conn()
        .query("UPDATE shop_order_line SET variant = NONE WHERE order = type::record('shop_order', $id)")
        .bind(("id", order.clone()))
        .await?
        .check()?;
    let wiped = cart::order_lines(&handle, &order).await?;
    assert_eq!(wiped.len(), 1);
    assert_eq!(wiped[0].variant, made.default_variant);
    assert_eq!(wiped[0].unit_kurus, 4000);
    Ok(())
}

/// A product with only its default variant still checks out when the workspace
/// has stock and the shelf is empty. That is the cart this shop already had
/// (spec 187): the per-variant count must not refuse it.
#[tokio::test]
async fn a_default_only_product_checks_out_with_nothing_on_hand() -> Result<()> {
    let (db, handle) = workspace("acme").await?;
    let product = xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "PLAIN".into(),
            name: "Plain flask".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let listing = published_listing(&handle, "PLAIN", "plain", 10000).await?;
    let default = xlarge_module_products::published::default_variant(&handle, &product.id)
        .await?
        .expect("the product's default variant");
    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    xlarge_module_stock::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:wh SET code = 'WH', name = 'Warehouse',
                 kind = 'internal'",
        )
        .await?
        .check()?;
    let ctx = transfer(&db, &handle).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;

    let cart_id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add(&handle, &cart_id, &listing, 1, at()).await?;
    address(&handle, &cart_id, &method).await?;
    let paid = cart::pay(&ctx, &cart_id, ask()).await?;
    let order = paid.order.expect("the transfer writes the order");
    let lines = cart::order_lines(&handle, &order).await?;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].variant, default.id);
    assert_eq!(lines[0].unit_kurus, 10000);
    assert_eq!(lines[0].line_kurus, 10000);
    assert_eq!(lines[0].name, "Plain flask");
    Ok(())
}

async fn receive(ctx: &Ctx, body: serde_json::Value) -> Result<serde_json::Value> {
    let action = xlarge_module_stock::actions::definitions()
        .into_iter()
        .find(|action| action.name == "stock.receive")
        .expect("stock.receive");
    (action.handler)(ctx.clone(), body).await
}

/// Receiving size M of a two-size product puts that one on M's shelf. A
/// receipt that names no variant stays on the product's own default. The
/// shop then checks M out, from the shelf the receipt wrote (spec 187).
#[tokio::test]
async fn receiving_size_m_puts_it_on_its_shelf_and_the_shop_checks_it_out() -> Result<()> {
    let (db, handle) = workspace("acme").await?;
    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_stock::extend(&handle).await?;
    xlarge_module_stock::actions::seed_locations(&handle).await?;

    let product = xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "TWOSIZE".into(),
            name: "Two sizes".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let size = product_variants::add_attribute(
        &handle,
        NewAttribute {
            name: "Size".into(),
            values: vec!["M".into(), "S".into()],
            sequence: None,
        },
    )
    .await?;
    product_variants::set_on_product(
        &handle,
        ProductAttributes {
            id: product.id.clone(),
            version: product.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let medium_value = size
        .values
        .iter()
        .find(|value| value.value == "M")
        .expect("M");
    let medium = product_variants::add_variant(
        &handle,
        NewVariant {
            product: product.id.clone(),
            code: Some("TWOSIZE-M".into()),
            barcode: None,
            values: vec![medium_value.id.clone()],
            price_extra: Some(1500),
            cost: None,
        },
    )
    .await?;
    let own = xlarge_module_products::published::default_variant(&handle, &product.id)
        .await?
        .expect("the product's default variant");
    let listing = published_listing(&handle, "TWOSIZE", "twosize", 2500).await?;

    identity::create_user(
        &handle,
        NewUser {
            email: "keeper@example.com".into(),
            name: "Keeper".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    identity::set_password(&handle, "keeper@example.com", "a long enough password").await?;
    let grant = identity::sign_in(&handle, "keeper@example.com", "a long enough password").await?;
    let keeper = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;

    let shelved = receive(
        &keeper,
        json!({
            "sku": "TWOSIZE",
            "variant": medium.id,
            "from": "SUPPLIER",
            "to": "STOCK",
            "qty": "1",
        }),
    )
    .await?;
    assert!(
        shelved.to_string().contains(&medium.id),
        "the receipt answers with the size it stored: {shelved}"
    );
    assert_eq!(
        xlarge_module_stock::published::on_hand_of(&handle, &product.id, &medium.id, false).await?,
        Decimal::from(1)
    );
    assert_eq!(
        xlarge_module_stock::published::on_hand_of(&handle, &product.id, &own.id, true).await?,
        Decimal::ZERO
    );

    // Nothing named is the product's own shelf, and M stays where it was.
    receive(
        &keeper,
        json!({
            "sku": "TWOSIZE",
            "from": "SUPPLIER",
            "to": "STOCK",
            "qty": "2",
        }),
    )
    .await?;
    assert_eq!(
        xlarge_module_stock::published::on_hand_of(&handle, &product.id, &medium.id, false).await?,
        Decimal::from(1)
    );
    assert_eq!(
        xlarge_module_stock::published::on_hand_of(&handle, &product.id, &own.id, true).await?,
        Decimal::from(2)
    );

    let ctx = transfer(&db, &handle).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;
    let cart_id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add_variant(&handle, &cart_id, &listing, Some(&medium.id), 1, at()).await?;
    address(&handle, &cart_id, &method).await?;
    let paid = cart::pay(&ctx, &cart_id, ask()).await?;
    let order = paid.order.expect("the transfer writes the order");
    let lines = cart::order_lines(&handle, &order).await?;
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].variant, medium.id);
    assert_eq!(lines[0].unit_kurus, 4000);
    assert_eq!(lines[0].line_kurus, 4000);
    assert_eq!(lines[0].name, "Two sizes · M");
    Ok(())
}

/// The product page follows the chosen variant. The first real size is
/// selected and priced as the listing plus its extra. A value with no variant
/// is not for sale, and the shop does not create one. A product that does not
/// vary keeps today's add form. On hand is that variant's, when stock is on.
#[tokio::test]
async fn the_product_page_follows_the_chosen_variant() -> Result<()> {
    let (db, handle) = workspace("acme").await?;
    let made = flask(&handle).await?;
    let medium = product_variants::get_variant(&handle, &made.medium).await?;
    let small = product_variants::add_attribute_value(
        &handle,
        NewAttributeValue {
            attribute: medium.values[0].attribute.clone(),
            value: "S".into(),
            sequence: None,
        },
    )
    .await?;
    let item = shop::offering(&handle, "flask")
        .await?
        .expect("the published flask");

    let offer = shop::variant_offer(&handle, &item, &[], None, &Tender::lira())
        .await?
        .expect("the flask varies");
    assert_eq!(offer.price.as_deref(), Some("40.00 TRY"));
    assert_eq!(offer.variant.as_deref(), Some(made.medium.as_str()));
    assert!(offer.on_hand.is_none());
    // The surcharge is hundredths in every currency: 15.00 is 15 yen.
    for (code, places, price) in [("JPY", 0, "2515 JPY"), ("KWD", 3, "17.500 KWD")] {
        let tender = Tender {
            code: code.into(),
            places,
        };
        let offer = shop::variant_offer(&handle, &item, &[], None, &tender)
            .await?
            .expect("the flask varies");
        assert_eq!(offer.price.as_deref(), Some(price));
    }
    let size = offer
        .axes
        .iter()
        .find(|axis| axis.name == "Size")
        .expect("size");
    let chosen = size
        .values
        .iter()
        .find(|value| value.selected)
        .expect("a selected size");
    assert_eq!(chosen.label, "M");
    assert!(chosen.href.starts_with("/shop/flask?a="));
    let page = draw::shop_one("default", "en", &item, &[], None, None, Some(&offer), None);
    assert!(page.contains("40.00 TRY"));
    assert!(page.contains("name=\"variant\""));
    assert!(page.contains(&made.medium));
    assert!(page.contains("aria-current=\"true\""));
    assert!(page.contains(&chosen.href));

    let missing = shop::variant_offer(
        &handle,
        &item,
        std::slice::from_ref(&small.id),
        None,
        &Tender::lira(),
    )
    .await?
    .expect("the size axis stays");
    assert!(missing.price.is_none());
    assert!(missing.variant.is_none());
    let small_link = missing
        .axes
        .iter()
        .find(|axis| axis.name == "Size")
        .expect("size")
        .values
        .iter()
        .find(|value| value.label == "S")
        .expect("small");
    assert!(small_link.selected);
    let refused = draw::shop_one(
        "default",
        "en",
        &item,
        &[],
        None,
        None,
        Some(&missing),
        None,
    );
    assert!(refused.contains("That combination is not for sale."));
    assert!(!refused.contains("name=\"variant\""));
    assert!(refused.contains(&small_link.href));

    let beaker = xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "BEAKER".into(),
            name: "Beaker".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    published_listing(&handle, &beaker.sku, "beaker", 1000).await?;
    let plain = shop::offering(&handle, "beaker")
        .await?
        .expect("the published beaker");
    assert!(
        shop::variant_offer(&handle, &plain, &[], None, &Tender::lira())
            .await?
            .is_none()
    );
    let today = draw::shop_one("default", "en", &plain, &[], None, None, None, None);
    assert!(today.contains("name=\"listing\""));
    assert!(!today.contains("name=\"variant\""));
    assert!(!today.contains("That combination is not for sale."));

    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    xlarge_module_stock::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:wh SET code = 'WH', name = 'Warehouse',
                 kind = 'internal'",
        )
        .await?
        .check()?;
    shelve(&handle, &made.product, Some(&made.medium), 3).await?;
    let stocked = shop::variant_offer(&handle, &item, &[], Some("2026-10-02"), &Tender::lira())
        .await?
        .expect("the flask varies");
    assert_eq!(stocked.on_hand.as_deref(), Some("3"));
    let counted = draw::shop_one(
        "default",
        "en",
        &item,
        &[],
        None,
        None,
        Some(&stocked),
        None,
    );
    assert!(counted.contains("On hand"));
    assert!(counted.contains("3"));
    Ok(())
}

/// Three of size M are on the shelf, one past its day and one held for an
/// order: the page, the comparison and the cart all say one. The default's
/// goods are not M's. A size put away is nobody's to buy.
#[tokio::test]
async fn a_size_is_there_as_far_as_an_order_could_hold_it() -> Result<()> {
    let (db, handle) = workspace("acme").await?;
    let made = flask(&handle).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    xlarge_module_stock::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:wh SET code = 'WH', name = 'Warehouse', kind = 'internal';
             LET $product = type::record('product', $product);
             LET $variant = type::record('product_variant', $variant);
             CREATE stock_lot:old SET product = $product, code = 'OLD', expires_on = '2026-10-01';
             CREATE stock_move SET product = $product, variant = $variant, lot = stock_lot:old,
                 location = stock_location:wh, qty = 1dec, reason = 'receipt',
                 by = app_user:test;",
        )
        .bind(("product", made.product.clone()))
        .bind(("variant", made.medium.clone()))
        .await?
        .check()?;
    shelve(&handle, &made.product, Some(&made.medium), 2).await?;
    handle
        .conn()
        .query(
            "CREATE sales_order:one;
             CREATE stock_reservation SET sales_order = sales_order:one, qty = 1dec,
                 product = type::record('product', $product),
                 variant = type::record('product_variant', $variant)",
        )
        .bind(("product", made.product.clone()))
        .bind(("variant", made.medium.clone()))
        .await?
        .check()?;

    let item = shop::offering(&handle, "flask").await?.expect("the flask");
    let today = Some("2026-10-02");
    let lira = Tender::lira();
    let offer = shop::variant_offer(&handle, &item, &[], today, &lira)
        .await?
        .expect("the flask varies");
    assert_eq!(offer.on_hand.as_deref(), Some("1"));
    let mut slots = compare::add(&handle, &[], &made.listing, Some(&made.medium)).await?;
    slots = compare::add(&handle, &slots, &made.listing, None).await?;
    let page = compare::show(&handle, &slots, today, &lira).await?;
    let said: Vec<_> = page.columns.iter().map(|c| c.on_hand.as_deref()).collect();
    assert_eq!(said, [Some("1"), Some("0")]);

    let ctx = transfer(&db, &handle).await?;
    let method = courier(&handle).await?;
    pages(&handle).await?;
    for (qty, refused) in [(2, true), (1, false)] {
        let id = cart::for_visitor(&handle, &xlarge_platform::ids::new_id(), at()).await?;
        cart::add_variant(&handle, &id, &made.listing, Some(&made.medium), qty, at()).await?;
        address(&handle, &id, &method).await?;
        let paid = cart::pay(&ctx, &id, ask()).await;
        assert_eq!(
            paid.err().map(|err| err.code).as_deref(),
            refused.then_some("website.cart.short"),
            "{qty}"
        );
    }

    let feed = feed::csv(&handle, "https://acme.test", today, &lira).await?;
    assert!(feed.contains(",in_stock,"), "{feed}");
    let variant = product_variants::get_variant(&handle, &made.medium).await?;
    product_variants::archive_variant(&handle, &made.medium, variant.version).await?;
    let feed = feed::csv(&handle, "https://acme.test", today, &lira).await?;
    assert!(feed.contains(",out_of_stock,"), "{feed}");
    Ok(())
}

async fn paid_variant(archive: bool) -> Result<()> {
    let (db, h) = workspace("acme").await?;
    let made = flask(&h).await?;
    xlarge_platform::entitlement::grant(&db, "acme", "stock", None, None).await?;
    xlarge_module_stock::migrate(&h).await?;
    h.conn()
        .query("CREATE stock_location:wh SET code = 'WH', name = 'Warehouse', kind = 'internal'")
        .await?
        .check()?;
    shelve(&h, &made.product, Some(&made.medium), 1).await?;
    let ctx = transfer(&db, &h).await?;
    crate::cart::enable_card(&ctx).await?;
    pages(&h).await?;
    let id = cart::for_visitor(&h, &xlarge_platform::ids::new_id(), at()).await?;
    cart::add_variant(&h, &id, &made.listing, Some(&made.medium), 1, at()).await?;
    address(&h, &id, &courier(&h).await?).await?;
    let mut request = ask();
    request.provider = "iyzico".into();
    let opened = cart::pay(&ctx, &id, request).await?;
    if archive {
        let variant = product_variants::get_variant(&h, &made.medium).await?;
        product_variants::archive_variant(&h, &made.medium, variant.version).await?;
    } else {
        h.conn()
            .query(
                "CREATE stock_move SET product = type::record('product', $product),
            variant = type::record('product_variant', $variant), location = stock_location:wh,
            qty = -1dec, reason = 'issue', by = app_user:test",
            )
            .bind(("product", made.product))
            .bind(("variant", made.medium.clone()))
            .await?
            .check()?;
    }
    crate::cart::charge(&h).await?;
    assert_eq!(cart::finish_paid(&ctx).await?, 1);
    let order = cart::settle(&ctx, &id).await?;
    assert_eq!(order.payment, opened.payment);
    let lines = cart::order_lines(&h, &order.id).await?;
    assert_eq!(lines[0].variant, made.medium);
    assert_eq!(lines[0].line_kurus, 4000);
    Ok(())
}

#[tokio::test]
async fn a_paid_variant_can_wait_for_stock() -> Result<()> {
    paid_variant(false).await
}

#[tokio::test]
async fn a_paid_variant_keeps_its_id_when_archived() -> Result<()> {
    paid_variant(true).await
}
