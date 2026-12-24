//! The catalogue list shows a price, a category tree, and a ribbon (spec 191).

use xlarge_module_products::model::{NewAttribute, NewRecord, NewVariant, ProductAttributes};
use xlarge_module_products::variants as product_variants;
use xlarge_module_website::draw;
use xlarge_module_website::model::{CategoryChange, ListingChange, NewCategory, NewListing};
use xlarge_module_website::shop;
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

async fn product(handle: &Handle, sku: &str, name: &str) -> Result<String> {
    let made = xlarge_module_products::actions::create(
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
    Ok(made.id)
}

async fn publish(
    handle: &Handle,
    sku: &str,
    slug: &str,
    price: i64,
    category: Option<String>,
) -> Result<xlarge_module_website::model::ShopListing> {
    let made = shop::create_listing(
        handle,
        NewListing {
            sku: sku.into(),
            slug: slug.into(),
            description: None,
            images: vec![],
            category,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(price),
        },
    )
    .await?;
    shop::update_listing(
        handle,
        &made.id,
        ListingChange {
            version: made.version,
            published: Some(true),
            ..ListingChange::default()
        },
    )
    .await
}

#[tokio::test]
async fn the_list_shows_the_listing_price() -> Result<()> {
    let handle = ready().await?;
    product(&handle, "CUP", "Plain cup").await?;
    publish(&handle, "CUP", "cup", 1500, None).await?;
    let shown = shop::catalogue(&handle).await?;
    let prices = shop::shown_prices(
        &handle,
        &shown,
        &xlarge_module_website::tender::Tender::lira(),
    )
    .await?;
    assert_eq!(prices[0].as_ref().map(|price| price.kurus), Some(1500));
    assert_eq!(prices[0].as_ref().map(|price| price.from), Some(false));
    let page = draw::shop_list("default", "en", &shown, &[], &prices, &[]);
    assert!(page.contains("15.00 TRY"), "{page}");
    assert!(!page.contains("From"), "{page}");
    let one = draw::shop_one("default", "en", &shown[0], &[], None, None, None, None);
    assert!(!one.contains("15.00 TRY"), "{one}");
    Ok(())
}

#[tokio::test]
async fn a_variant_list_shows_the_lowest_price_as_from() -> Result<()> {
    let handle = ready().await?;
    let product = product(&handle, "FLASK", "Glass flask").await?;
    let size = product_variants::add_attribute(
        &handle,
        NewAttribute {
            name: "Size".into(),
            values: vec!["M".into(), "L".into()],
            sequence: None,
        },
    )
    .await?;
    product_variants::set_on_product(
        &handle,
        ProductAttributes {
            id: product.clone(),
            version: 1,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    product_variants::add_variant(
        &handle,
        NewVariant {
            product: product.clone(),
            code: Some("FLASK-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: Some(0),
            cost: None,
        },
    )
    .await?;
    product_variants::add_variant(
        &handle,
        NewVariant {
            product,
            code: Some("FLASK-L".into()),
            barcode: None,
            values: vec![size.values[1].id.clone()],
            price_extra: Some(1500),
            cost: None,
        },
    )
    .await?;
    publish(&handle, "FLASK", "flask", 2500, None).await?;
    let shown = shop::catalogue(&handle).await?;
    let prices = shop::shown_prices(
        &handle,
        &shown,
        &xlarge_module_website::tender::Tender::lira(),
    )
    .await?;
    assert_eq!(
        prices[0].as_ref().map(|price| (price.kurus, price.from)),
        Some((2500, true))
    );
    let page = draw::shop_list("default", "en", &shown, &[], &prices, &[]);
    assert!(page.contains("From"), "{page}");
    assert!(page.contains("25.00 TRY"), "{page}");
    assert!(!page.contains("40.00 TRY"), "{page}");
    Ok(())
}

#[tokio::test]
async fn a_category_tree_a_page_and_crumbs_name_the_parent() -> Result<()> {
    let handle = ready().await?;
    let glass = shop::create_category(
        &handle,
        NewCategory {
            name: "Glass".into(),
            slug: "glass".into(),
            parent: None,
        },
    )
    .await?;
    let beakers = shop::create_category(
        &handle,
        NewCategory {
            name: "Beakers".into(),
            slug: "beakers".into(),
            parent: Some(glass.id.clone()),
        },
    )
    .await?;
    assert_eq!(beakers.parent.as_deref(), Some(glass.id.as_str()));
    product(&handle, "BEAKER", "Glass beaker").await?;
    let listed = publish(&handle, "BEAKER", "beaker", 900, Some(beakers.id.clone())).await?;
    let tree = shop::category_tree(&handle).await?;
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].name, "Glass");
    assert_eq!(tree[0].href, "/shop/category/glass");
    assert_eq!(tree[0].children.len(), 1);
    assert_eq!(tree[0].children[0].href, "/shop/category/beakers");
    let list = draw::shop_list("default", "en", &[], &[], &[], &tree);
    assert!(list.contains("Categories"), "{list}");
    assert!(list.contains("/shop/category/beakers"), "{list}");

    let page = shop::browse_category(&handle, "glass")
        .await?
        .expect("glass");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].slug, "beaker");
    assert!(
        page.crumbs
            .iter()
            .any(|crumb| crumb.name == "Glass" && crumb.href.is_none())
    );
    let drawn = draw::category_page("default", "en", &page.name, &page.crumbs, &page.items, &[]);
    assert!(drawn.contains("<h1>Glass</h1>"), "{drawn}");
    assert!(drawn.contains("href=\"/shop\""), "{drawn}");
    assert!(drawn.contains("Glass beaker"), "{drawn}");

    let child = shop::browse_category(&handle, "beakers")
        .await?
        .expect("beakers");
    assert!(
        child
            .crumbs
            .iter()
            .any(|crumb| crumb.href.as_deref() == Some("/shop/category/glass"))
    );
    assert!(
        child
            .crumbs
            .iter()
            .any(|crumb| crumb.name == "Beakers" && crumb.href.is_none())
    );

    let crumbs = shop::product_crumbs(&handle, Some(&beakers.id)).await?;
    let product_page = draw::product_page(
        "default",
        "en",
        &listed,
        &[],
        None,
        None,
        None,
        None,
        &crumbs,
        &[],
        None,
        &xlarge_module_website::tender::Tender::lira(),
    );
    assert!(
        product_page.contains("/shop/category/glass"),
        "{product_page}"
    );
    assert!(
        product_page.contains("/shop/category/beakers"),
        "{product_page}"
    );
    assert!(
        product_page.contains("<h1>Glass beaker</h1>"),
        "{product_page}"
    );
    assert!(!product_page.contains("9.00 TRY"), "{product_page}");

    let paths = shop::public_paths(&handle).await?;
    assert!(paths.iter().any(|path| path == "/shop/category/glass"));
    assert!(paths.iter().any(|path| path == "/shop/category/beakers"));

    let cycle = shop::update_category(
        &handle,
        &glass.id,
        CategoryChange {
            version: glass.version,
            parent: Some(Some(beakers.id.clone())),
            ..CategoryChange::default()
        },
    )
    .await
    .expect_err("a cycle");
    assert_eq!(cycle.code, "website.category_cycle");
    let self_parent = shop::update_category(
        &handle,
        &glass.id,
        CategoryChange {
            version: glass.version,
            parent: Some(Some(glass.id.clone())),
            ..CategoryChange::default()
        },
    )
    .await
    .expect_err("itself");
    assert_eq!(self_parent.code, "website.category_cycle");
    Ok(())
}

#[tokio::test]
async fn a_ribbon_is_on_the_list_and_the_page() -> Result<()> {
    let handle = ready().await?;
    product(&handle, "FLASK", "Glass flask").await?;
    let made = publish(&handle, "FLASK", "flask", 1500, None).await?;
    let marked = shop::update_listing(
        &handle,
        &made.id,
        ListingChange {
            version: made.version,
            ribbon: Some(Some("new".into())),
            ..ListingChange::default()
        },
    )
    .await?;
    assert_eq!(marked.ribbon.as_deref(), Some("new"));
    let shown = shop::catalogue(&handle).await?;
    let list = draw::shop_list("default", "en", &shown, &[], &[], &[]);
    assert!(list.contains("New"), "{list}");
    let page = draw::shop_one("default", "en", &shown[0], &[], None, None, None, None);
    assert!(page.contains("New"), "{page}");
    assert!(!page.contains("15.00 TRY"), "{page}");

    let custom = shop::update_listing(
        &handle,
        &made.id,
        ListingChange {
            version: marked.version,
            ribbon: Some(Some("Bench".into())),
            ..ListingChange::default()
        },
    )
    .await?;
    assert_eq!(custom.ribbon.as_deref(), Some("Bench"));
    let sold = shop::update_listing(
        &handle,
        &made.id,
        ListingChange {
            version: custom.version,
            ribbon: Some(Some("sold_out".into())),
            ..ListingChange::default()
        },
    )
    .await?;
    let page = draw::shop_one("default", "tr", &sold, &[], None, None, None, None);
    assert!(page.contains("Tükendi"), "{page}");
    let bad = shop::update_listing(
        &handle,
        &made.id,
        ListingChange {
            version: sold.version,
            ribbon: Some(Some("@@".into())),
            ..ListingChange::default()
        },
    )
    .await
    .expect_err("a mark that is not a word");
    assert_eq!(bad.code, "website.bad_ribbon");
    Ok(())
}
