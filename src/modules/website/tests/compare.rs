//! The comparison page shows variants side by side (spec 187, B20).
//!
//! The cookie holds at most four. The same choice again is one column. The
//! price is the listing's kuruş plus the variant's extra. A product with
//! only its default variant is that default, with no attribute row of its own.

use xlarge_module_products::model::{
    NewAttribute, NewAttributeValue, NewRecord, NewVariant, ProductAttributes,
};
use xlarge_module_products::variants as product_variants;
use xlarge_module_website::model::{ListingChange, NewListing};
use xlarge_module_website::{compare, draw, shop};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::tenant::{self, NewTenant};

async fn workspace(key: &str) -> Result<Handle> {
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
    Ok(handle)
}

async fn published(handle: &Handle, sku: &str, slug: &str, price: i64) -> Result<String> {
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

struct Cloth {
    listing: String,
    medium: String,
    large: String,
}

async fn cloth(handle: &Handle) -> Result<Cloth> {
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
    let large_value = product_variants::add_attribute_value(
        handle,
        NewAttributeValue {
            attribute: size.id,
            value: "L".into(),
            sequence: None,
        },
    )
    .await?;
    let large = product_variants::add_variant(
        handle,
        NewVariant {
            product: product.id,
            code: Some("FLASK-L".into()),
            barcode: None,
            values: vec![large_value.id],
            price_extra: Some(0),
            cost: None,
        },
    )
    .await?;
    let listing = published(handle, "FLASK", "flask", 2500).await?;
    Ok(Cloth {
        listing,
        medium: medium.id,
        large: large.id,
    })
}

async fn plain(handle: &Handle, sku: &str, name: &str, slug: &str, price: i64) -> Result<String> {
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
    published(handle, sku, slug, price).await
}

#[tokio::test]
async fn four_variants_sit_side_by_side_and_a_fifth_does_not() -> Result<()> {
    let handle = workspace("acme").await?;
    let cloth = cloth(&handle).await?;
    let beaker = plain(&handle, "BEAKER", "Beaker", "beaker", 1000).await?;
    let cup = plain(&handle, "CUP", "Cup", "cup", 500).await?;
    let bowl = plain(&handle, "BOWL", "Bowl", "bowl", 800).await?;

    let once = compare::add(&handle, &[], &cloth.listing, Some(&cloth.medium)).await?;
    let again = compare::add(&handle, &once, &cloth.listing, Some(&cloth.medium)).await?;
    assert_eq!(again.len(), 1, "the same size is one column");
    let two = compare::add(&handle, &again, &cloth.listing, Some(&cloth.large)).await?;
    let three = compare::add(&handle, &two, &beaker, None).await?;
    let four = compare::add(&handle, &three, &cup, None).await?;
    let refused = compare::add(&handle, &four, &bowl, None).await;
    assert_eq!(refused.expect_err("a fifth").code, "website.compare.full");
    assert_eq!(four.len(), 4);

    let header = format!("theme=paper; xl_compare={}", compare::encode(&four));
    assert_eq!(compare::slots_of(&header), four);
    assert!(compare::slots_of("xl_compare=nope").is_empty());

    let lira = xlarge_module_website::tender::Tender::lira();
    let page = compare::show(&handle, &four, false, &lira).await?;
    assert_eq!(page.rows, vec!["Size".to_string()]);
    assert_eq!(page.columns[0].name, "Glass flask · M");
    assert_eq!(page.columns[0].price, Some(4000));
    assert_eq!(page.columns[0].cells, vec![Some("M".to_string())]);
    assert!(page.columns[0].href.starts_with("/shop/flask?a="));
    assert_eq!(page.columns[1].name, "Glass flask · L");
    assert_eq!(page.columns[1].price, Some(2500));
    assert_eq!(page.columns[1].cells, vec![Some("L".to_string())]);
    assert_eq!(page.columns[2].name, "Beaker");
    assert_eq!(page.columns[2].price, Some(1000));
    assert_eq!(page.columns[2].cells, vec![None]);
    assert_eq!(page.columns[2].href, "/shop/beaker");
    assert!(page.columns[2].on_hand.is_none());

    let html = draw::compare("default", "en", &page, Some("website.compare.full"), &lira);
    assert!(html.contains("Glass flask · M"));
    assert!(html.contains("40.00 TRY"));
    assert!(html.contains("25.00 TRY"));
    assert!(html.contains("10.00 TRY"));
    assert!(html.contains("Four is the most that fit side by side."));
    assert!(html.contains("Remove"));
    assert!(html.contains("max-width:40rem"));
    assert!(html.contains("Size"));

    let kept = compare::remove(&four, &cloth.listing, Some(&cloth.medium));
    assert!(kept.iter().all(|slot| slot.variant != cloth.medium));
    assert!(kept.iter().any(|slot| slot.variant == cloth.large));

    let foreign = compare::add(&handle, &[], &cloth.listing, Some(&page.columns[2].variant)).await;
    assert_eq!(
        foreign.expect_err("another product").code,
        "website.cart.no_variant"
    );

    xlarge_module_products::actions::create(
        &handle,
        NewRecord {
            sku: "DRAFT".into(),
            name: "Draft".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some("stocked".into()),
        },
    )
    .await?;
    let draft = shop::create_listing(
        &handle,
        NewListing {
            sku: "DRAFT".into(),
            slug: "draft".into(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(800),
        },
    )
    .await?;
    let hidden = compare::add(&handle, &[], &draft.id, None).await;
    assert_eq!(hidden.expect_err("a draft").code, "website.not_found");
    Ok(())
}
