//! The product feed (spec 179, gap B22). A published listing with a price in
//! whole kuruş is in the XML and the CSV. A draft and a listing with no price
//! are not. The product page does not show the price.

use xlarge_module_products::model::NewRecord;
use xlarge_module_website::draw;
use xlarge_module_website::feed;
use xlarge_module_website::model::{ListingChange, NewListing};
use xlarge_module_website::shop;
use xlarge_module_website::tender::Tender;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    xlarge_platform::tenant::migrate(&db).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;
    Ok(handle)
}

async fn listing(
    handle: &Handle,
    sku: &str,
    name: &str,
    slug: &str,
    price: Option<i64>,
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
            description: Some("Holds 250 ml, glass".into()),
            images: vec!["/flask.png".into()],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: price,
        },
    )
    .await?;
    Ok(made.id)
}

#[tokio::test]
async fn a_priced_published_listing_is_in_both_feeds_and_off_the_page() -> Result<()> {
    let handle = ready().await?;
    let flask = listing(&handle, "FLASK", "Glass & flask", "flask", Some(1500)).await?;
    let shown = shop::update_listing(
        &handle,
        &flask,
        ListingChange {
            version: 1,
            published: Some(true),
            ..ListingChange::default()
        },
    )
    .await?;
    assert_eq!(shown.price_kurus, Some(1500));
    listing(&handle, "BEAKER", "Hidden beaker", "beaker", Some(900)).await?;
    let cup = listing(&handle, "CUP", "Cup", "cup", None).await?;
    shop::update_listing(
        &handle,
        &cup,
        ListingChange {
            version: 1,
            published: Some(true),
            ..ListingChange::default()
        },
    )
    .await?;
    assert_eq!(shop::catalogue(&handle).await?.len(), 2);

    let origin = "https://acme.test";
    let xml = feed::xml(&handle, origin, None, &Tender::lira()).await?;
    let csv = feed::csv(&handle, origin, None, &Tender::lira()).await?;
    assert!(xml.contains("<g:id>FLASK</g:id>"), "{xml}");
    assert!(xml.contains("Glass &amp; flask"), "{xml}");
    assert!(xml.contains("<g:price>15.00 TRY</g:price>"), "{xml}");
    assert!(xml.contains("https://acme.test/shop/flask"), "{xml}");
    assert!(xml.contains("https://acme.test/flask.png"), "{xml}");
    assert!(xml.contains("in_stock"), "{xml}");
    assert!(xml.contains("Holds 250 ml, glass"), "{xml}");
    assert!(!xml.contains("BEAKER"), "{xml}");
    assert!(!xml.contains("CUP"), "{xml}");
    assert!(
        csv.contains("FLASK,Glass & flask,\"Holds 250 ml, glass\",https://acme.test/shop/flask"),
        "{csv}"
    );
    assert!(csv.contains("15.00 TRY"), "{csv}");
    assert!(!csv.contains("BEAKER"), "{csv}");
    assert!(!csv.contains("CUP"), "{csv}");

    let page = draw::shop_one("default", "en", &shown, &[], None, None, None, None);
    assert!(!page.contains("15.00 TRY"), "{page}");
    assert!(!page.contains("list_price"), "{page}");

    let bad = shop::create_listing(
        &handle,
        NewListing {
            sku: "CUP".into(),
            slug: "other".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(-1),
        },
    )
    .await
    .expect_err("a negative price");
    assert_eq!(bad.code, "website.bad_price");
    assert_eq!(bad.field.as_deref(), Some("price"));
    Ok(())
}

#[tokio::test]
async fn the_feed_writes_stock_when_the_workspace_counts_it() -> Result<()> {
    let db = xlarge_platform::db::Db::in_memory().await?;
    xlarge_platform::tenant::migrate(&db).await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE stock_location:wh SET code = 'WH', name = 'Warehouse',
                 kind = 'internal'",
        )
        .await?
        .check()?;
    let id = listing(&handle, "FLASK", "Glass flask", "flask", Some(1500)).await?;
    shop::update_listing(
        &handle,
        &id,
        ListingChange {
            version: 1,
            published: Some(true),
            ..ListingChange::default()
        },
    )
    .await?;
    let origin = "https://acme.test";
    let empty = feed::xml(&handle, origin, Some("2026-10-02"), &Tender::lira()).await?;
    assert!(empty.contains("out_of_stock"), "{empty}");
    assert!(!empty.contains("in_stock"), "{empty}");
    handle
        .conn()
        .query(
            "CREATE stock_move SET
                 product = (SELECT VALUE id FROM product WHERE sku = $sku)[0],
                 location = stock_location:wh, qty = <decimal> $qty,
                 reason = 'receipt', by = app_user:test",
        )
        .bind(("sku", "FLASK".to_string()))
        .bind(("qty", 3_i64))
        .await?
        .check()?;
    let filled = feed::xml(&handle, origin, Some("2026-10-02"), &Tender::lira()).await?;
    assert!(filled.contains("in_stock"), "{filled}");
    assert!(!filled.contains("out_of_stock"), "{filled}");
    Ok(())
}
