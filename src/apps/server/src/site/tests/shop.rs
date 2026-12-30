//! The shop, the wishlist and the product feed.

use super::*;

/// `/shop` and `/shop/<slug>` are HTML. A draft product is on neither.
#[tokio::test]
async fn the_shop_serves_a_published_product_and_hides_a_draft() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_uom::migrate(&handle).await.expect("units");
    xlarge_module_uom::actions::seed(&handle)
        .await
        .expect("seeded units");
    xlarge_module_products::migrate(&handle)
        .await
        .expect("products");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "FLASK".into(),
            name: "Glass flask".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await
    .expect("a product");
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BEAKER".into(),
            name: "Hidden beaker".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await
    .expect("a second product");
    let shown = xlarge_module_website::shop::create_listing(
        &handle,
        xlarge_module_website::model::NewListing {
            sku: "FLASK".into(),
            slug: "flask".into(),
            description: Some("Holds 250 ml.".into()),
            images: vec!["/flask.png".into()],
            category: None,
            seo_title: Some("Glass flask for the bench".into()),
            seo_description: None,
            canonical: None,
            price_kurus: None,
        },
    )
    .await
    .expect("a listing");
    xlarge_module_website::shop::update_listing(
        &handle,
        &shown.id,
        xlarge_module_website::model::ListingChange {
            version: shown.version,
            published: Some(true),
            ..xlarge_module_website::model::ListingChange::default()
        },
    )
    .await
    .expect("published");
    xlarge_module_website::shop::create_listing(
        &handle,
        xlarge_module_website::model::NewListing {
            sku: "BEAKER".into(),
            slug: "beaker".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: None,
        },
    )
    .await
    .expect("a draft");
    let method = xlarge_module_website::delivery::create(
        &handle,
        xlarge_module_website::model::NewDelivery {
            name: "Courier".into(),
            region: Some("Marmara".into()),
            bands: vec![xlarge_module_website::model::DeliveryBand {
                kind: "flat".into(),
                from_value: 0,
                fee_kurus: 1500,
            }],
        },
    )
    .await
    .expect("a delivery method");
    xlarge_module_website::delivery::update(
        &handle,
        &method.id,
        xlarge_module_website::model::DeliveryChange {
            version: method.version,
            published: Some(true),
            ..xlarge_module_website::model::DeliveryChange::default()
        },
    )
    .await
    .expect("the method published");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, content_type, body) = send(&app, "GET", "acme.sites.test", "/shop", "en").await;
    assert_eq!(status, 200);
    site_page(&body, &content_type);
    assert!(body.contains("Glass flask"), "{body}");
    assert!(body.contains("href=\"/shop/flask\""), "{body}");
    assert!(!body.contains("Hidden beaker"), "{body}");
    assert!(!body.contains("list_price"), "{body}");
    assert!(!body.contains("15.00 TRY"), "{body}");
    assert!(!body.contains("Courier"), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/shop/flask", "de").await;
    assert_eq!(status, 200);
    site_page(&body, &content_type);
    assert!(body.contains("lang=\"de\""), "{body}");
    assert!(body.contains("Glass flask for the bench"), "{body}");
    assert!(body.contains("Holds 250 ml."), "{body}");
    assert!(body.contains("/flask.png"), "{body}");
    assert!(!body.contains("Hidden beaker"), "{body}");
    assert!(body.contains("Lieferung"), "{body}");
    assert!(body.contains("Courier"), "{body}");
    assert!(body.contains("Marmara"), "{body}");
    assert!(body.contains("15.00 TRY"), "{body}");
    assert!(!body.contains("list_price"), "{body}");
    assert!(!body.contains("name=\"intent\""), "{body}");

    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/shop/beaker", "en").await;
    assert_eq!(status, 404);
    site_page(&body, &content_type);

    let (status, _, body) = send(&app, "GET", "acme.sites.test", "/sitemap.xml", "en").await;
    assert_eq!(status, 200);
    assert!(body.contains("<loc>/shop</loc>"), "{body}");
    assert!(body.contains("<loc>/shop/flask</loc>"), "{body}");
    assert!(!body.contains("beaker"), "{body}");
}

/// A size with no variant is the product page saying so, not a query
/// the server refused to read (spec 187). One `a` is the link that size is.
#[tokio::test]
async fn a_size_with_no_variant_says_it_is_not_for_sale() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_uom::migrate(&handle).await.expect("units");
    xlarge_module_uom::actions::seed(&handle)
        .await
        .expect("seeded units");
    xlarge_module_products::migrate(&handle)
        .await
        .expect("products");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    let product = xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "FLASK".into(),
            name: "Glass flask".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await
    .expect("a product");
    let size = xlarge_module_products::variants::add_attribute(
        &handle,
        xlarge_module_products::model::NewAttribute {
            name: "Size".into(),
            values: vec!["M".into()],
            sequence: None,
        },
    )
    .await
    .expect("a size");
    xlarge_module_products::variants::set_on_product(
        &handle,
        xlarge_module_products::model::ProductAttributes {
            id: product.id.clone(),
            version: product.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await
    .expect("the size on the flask");
    xlarge_module_products::variants::add_variant(
        &handle,
        xlarge_module_products::model::NewVariant {
            product: product.id.clone(),
            code: Some("FLASK-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: Some(1500),
            cost: None,
        },
    )
    .await
    .expect("medium");
    let small = xlarge_module_products::variants::add_attribute_value(
        &handle,
        xlarge_module_products::model::NewAttributeValue {
            attribute: size.values[0].attribute.clone(),
            value: "S".into(),
            sequence: None,
        },
    )
    .await
    .expect("small");
    let shown = xlarge_module_website::shop::create_listing(
        &handle,
        xlarge_module_website::model::NewListing {
            sku: "FLASK".into(),
            slug: "flask".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(2500),
        },
    )
    .await
    .expect("a listing");
    xlarge_module_website::shop::update_listing(
        &handle,
        &shown.id,
        xlarge_module_website::model::ListingChange {
            version: shown.version,
            published: Some(true),
            ..xlarge_module_website::model::ListingChange::default()
        },
    )
    .await
    .expect("published");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, _, body) = send(
        &app,
        "GET",
        "acme.sites.test",
        &format!("/shop/flask?a={}", small.id),
        "en",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("That combination is not for sale."), "{body}");
    assert!(!body.contains("Failed to deserialize"), "{body}");
    assert!(!body.contains("name=\"variant\""), "{body}");

    let (status, _, body) = send(
        &app,
        "GET",
        "acme.sites.test",
        &format!("/shop/flask?a={}&a={}", size.values[0].id, small.id),
        "en",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.contains("Failed to deserialize"), "{body}");
}

/// A portal customer keeps a published product. A stranger, a staff
/// session and another customer do not see that list.
#[tokio::test]
async fn a_portal_customer_keeps_a_published_product_on_a_wishlist() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_uom::migrate(&handle).await.expect("units");
    xlarge_module_uom::actions::seed(&handle)
        .await
        .expect("seeded units");
    xlarge_module_products::migrate(&handle)
        .await
        .expect("products");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "FLASK".into(),
            name: "Glass flask".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await
    .expect("a product");
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "BEAKER".into(),
            name: "Hidden beaker".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await
    .expect("a second product");
    let shown = xlarge_module_website::shop::create_listing(
        &handle,
        xlarge_module_website::model::NewListing {
            sku: "FLASK".into(),
            slug: "flask".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: None,
        },
    )
    .await
    .expect("a listing");
    xlarge_module_website::shop::update_listing(
        &handle,
        &shown.id,
        xlarge_module_website::model::ListingChange {
            version: shown.version,
            published: Some(true),
            ..xlarge_module_website::model::ListingChange::default()
        },
    )
    .await
    .expect("published");
    xlarge_module_website::shop::create_listing(
        &handle,
        xlarge_module_website::model::NewListing {
            sku: "BEAKER".into(),
            slug: "beaker".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: None,
        },
    )
    .await
    .expect("a draft");
    let (ada, _) = xlarge_platform::identity::open_portal_session(&handle, "partner:ada")
        .await
        .expect("ada");
    let (bert, _) = xlarge_platform::identity::open_portal_session(&handle, "partner:bert")
        .await
        .expect("bert");
    let staff = session_for(
        &handle,
        "reader@acme.test",
        xlarge_platform::identity::Role::Staff,
    )
    .await;
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));

    let (status, _, _) = send_editor(&app, "GET", "/shop/wishes", None, None).await;
    assert_eq!(status, 404);
    let (status, _, _) = send_editor(&app, "GET", "/shop/wishes", Some(&staff), None).await;
    assert_eq!(status, 404);
    let (status, _, body) = send_editor(
        &app,
        "POST",
        "/shop/wishes",
        Some(&staff),
        Some("slug=flask&intent=keep"),
    )
    .await;
    assert_eq!(status, 404, "{body}");

    let (status, content_type, body) =
        send_editor(&app, "GET", "/shop/flask", Some(&ada), None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Save"), "{body}");
    assert!(body.contains(&ada), "{body}");
    assert!(!body.contains("<script"), "{body}");

    let (status, content_type, body) = send_editor(
        &app,
        "POST",
        "/shop/wishes",
        Some(&ada),
        Some("slug=flask&intent=keep"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Wishlist"), "{body}");
    assert_eq!(body.matches("Glass flask").count(), 1, "{body}");
    assert!(body.contains("Remove"), "{body}");

    let (status, _, body) = send_editor(
        &app,
        "POST",
        "/shop/wishes",
        Some(&ada),
        Some("slug=flask&intent=keep"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body.matches("Glass flask").count(), 1, "{body}");

    let (status, _, body) = send_editor(
        &app,
        "POST",
        "/shop/wishes",
        Some(&ada),
        Some("slug=beaker&intent=keep"),
    )
    .await;
    assert_eq!(status, 404, "{body}");

    let (status, content_type, body) =
        send_editor(&app, "GET", "/shop/wishes", Some(&bert), None).await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Nothing saved yet."), "{body}");
    assert!(!body.contains("Glass flask"), "{body}");

    let (status, _, body) = send_editor(&app, "GET", "/shop/flask", Some(&ada), None).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("Remove"), "{body}");

    let (status, content_type, body) = send_editor(
        &app,
        "POST",
        "/shop/wishes",
        Some(&ada),
        Some("slug=flask&intent=away"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    site_page(&body, &content_type);
    assert!(body.contains("Nothing saved yet."), "{body}");
    assert!(!body.contains("Glass flask"), "{body}");
}

/// The shop feed is XML and CSV on the site host. With nothing priced, both
/// are empty of products.
#[tokio::test]
async fn the_product_feed_is_xml_and_csv_on_the_site_host() {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("the workspace");
    let tenant = xlarge_platform::db::TenantId::parse("acme").expect("acme");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    let app = app_router(api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    ));
    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/shop/feed.xml", "en").await;
    assert_eq!(status, 200, "{body}");
    assert!(
        content_type.starts_with("application/xml"),
        "{content_type}"
    );
    assert!(body.contains("<channel>"), "{body}");
    assert!(body.contains("http://base.google.com/ns/1.0"), "{body}");
    assert!(!body.contains("<item>"), "{body}");
    let (status, content_type, body) =
        send(&app, "GET", "acme.sites.test", "/shop/feed.csv", "en").await;
    assert_eq!(status, 200, "{body}");
    assert!(content_type.starts_with("text/csv"), "{content_type}");
    assert_eq!(
        body,
        "id,title,description,link,image_link,availability,price\n"
    );
}

/// A site whose workspace record cannot be read, so nothing says which
/// currency its prices are in. The shop's own tables are there and answer.
async fn site_with_no_currency() -> (Router, xlarge_platform::db::Handle) {
    let db = xlarge_platform::db::Db::in_memory()
        .await
        .expect("a database");
    let tenant = xlarge_platform::db::TenantId::parse("ghost").expect("ghost");
    let handle = db.tenant(&tenant).await.expect("the workspace");
    xlarge_platform::identity::migrate(&handle)
        .await
        .expect("identity");
    xlarge_module_uom::migrate(&handle).await.expect("units");
    xlarge_module_uom::actions::seed(&handle)
        .await
        .expect("seeded units");
    xlarge_module_products::migrate(&handle)
        .await
        .expect("products");
    xlarge_module_website::migrate(&handle)
        .await
        .expect("the website schema");
    let api = api_for(
        db,
        Served::ByHost {
            domain: "lab.test".into(),
        },
        Some("sites.test"),
    );
    let app = router(api).layer(Extension(tenant));
    (app, handle)
}

/// A price is published in the workspace's currency or not at all. A read
/// that failed is answered "not now", which a visitor and a feed's reader try
/// again; a price in lira would be believed.
#[tokio::test]
async fn no_price_is_published_in_a_currency_that_was_not_read() {
    let (app, handle) = site_with_no_currency().await;
    xlarge_module_products::actions::create(
        &handle,
        xlarge_module_products::model::NewRecord {
            sku: "FLASK".into(),
            name: "Glass flask".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await
    .expect("a product");
    let listing = xlarge_module_website::shop::create_listing(
        &handle,
        xlarge_module_website::model::NewListing {
            sku: "FLASK".into(),
            slug: "flask".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(6500),
        },
    )
    .await
    .expect("a listing");
    xlarge_module_website::shop::update_listing(
        &handle,
        &listing.id,
        xlarge_module_website::model::ListingChange {
            version: listing.version,
            published: Some(true),
            ..xlarge_module_website::model::ListingChange::default()
        },
    )
    .await
    .expect("published");
    for path in [
        "/shop",
        "/shop/flask",
        "/shop/feed.xml",
        "/shop/feed.csv",
        "/shop/cart",
        "/shop/compare",
        "/events/any",
    ] {
        let (status, _, body) = send(&app, "GET", "ghost.sites.test", path, "en").await;
        assert!(!body.contains("TRY"), "{path}: {body}");
        assert_eq!(status, 503, "{path}: {body}");
        assert!(body.contains("Not available right now"), "{path}: {body}");
    }
    // A form is refused before it changes anything.
    let form = format!("listing={}&qty=1", listing.id);
    let (status, _, body) = post_form(&app, "ghost.sites.test", "/shop/cart", "en", &form).await;
    assert_eq!(status, 503, "{body}");
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM shop_cart")
        .await
        .expect("asked");
    let carts: Vec<String> = response.take(0).expect("read");
    assert!(carts.is_empty(), "{carts:?}");
}

/// The cart page as the shop draws it around one notice.
fn cart_page_with(language: &str, notice: &str) -> String {
    let view = xlarge_module_website::cart::CartView {
        id: "cart1".to_string(),
        lines: Vec::new(),
        goods_kurus: 0,
        delivery_kurus: None,
        discount_kurus: 0,
        total_kurus: 0,
        currency: "TRY".to_string(),
        places: 2,
        coupon: None,
        coupon_notice: None,
        can_redeem: true,
        can_pay: true,
        distance_href: None,
        preliminary_href: None,
        terms_href: None,
        methods: Vec::new(),
        order: None,
        step: None,
        extras: Vec::new(),
    };
    xlarge_module_website::cart::html("default", language, &view, Some(notice), None)
}

/// A refused payment reads in the visitor's language, never as its code
/// (issue #26). A code the payment module owns comes from its dictionary, and
/// keys the merchant has not set read as payment being unavailable: the
/// visitor cannot set them, so the merchant's instruction is not shown.
#[test]
fn a_refused_payment_reads_in_the_visitor_s_language_not_as_its_code() {
    for language in ["tr", "en", "de"] {
        let unavailable =
            xlarge_module_website::draw::word(language, "website.cart.payment_unavailable");
        assert_ne!(
            unavailable, "website.cart.payment_unavailable",
            "{language}"
        );
        let instruction = xlarge_platform::i18n::say_from(
            xlarge_module_payment::dictionary,
            language,
            "payment.keys_missing",
            &[],
        );
        for code in ["payment.keys_missing", "iyzico.keys_missing"] {
            let page = cart_page_with(language, &shop_notice(language, code.to_string()));
            assert!(page.contains(&unavailable), "{language} {code}: {page}");
            assert!(!page.contains(code), "{language} {code}: {page}");
            assert!(!page.contains(&instruction), "{language} {code}: {page}");
        }
        let off = xlarge_platform::i18n::say_from(
            xlarge_module_payment::dictionary,
            language,
            "payment.provider_off",
            &[],
        );
        assert_ne!(off, "payment.provider_off", "{language}");
        let page = cart_page_with(
            language,
            &shop_notice(language, "payment.provider_off".to_string()),
        );
        assert!(page.contains(&off), "{language}: {page}");
        assert!(!page.contains("payment.provider_off"), "{language}: {page}");
        let short = xlarge_module_website::draw::word(language, "website.cart.short");
        let page = cart_page_with(
            language,
            &shop_notice(language, "website.cart.short".to_string()),
        );
        assert!(page.contains(&short), "{language}: {page}");
    }
}
