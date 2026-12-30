//! Optional products are the accessory links, accepted or declined in one
//! step when a product is added (spec 191). An alternative stays on the page.
//! A product with no published accessory is today's add-to-cart.

use xlarge_module_products::model::{Change, NewRecord};
use xlarge_module_website::draw;
use xlarge_module_website::model::{ListingChange, NewListing};
use xlarge_module_website::{cart, shop};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;

#[tokio::test]
async fn an_accessory_is_one_step_and_an_alternative_is_not() -> Result<()> {
    let db = Db::in_memory().await?;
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
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_website::migrate(&handle).await?;

    let flask = goods(&handle, "FLASK", "Glass flask").await?;
    let stand = goods(&handle, "STAND", "Flask stand").await?;
    let beaker = goods(&handle, "BEAKER", "Glass beaker").await?;
    let flask_listing = publish(&handle, "FLASK", "flask", 2500).await?;
    let stand_listing = publish(&handle, "STAND", "stand", 500).await?;
    let beaker_listing = publish(&handle, "BEAKER", "beaker", 900).await?;
    let row = xlarge_module_products::actions::get(&handle, &flask).await?;
    xlarge_module_products::actions::update(
        &handle,
        &flask,
        Change {
            version: row.version,
            alternatives: Some(vec![beaker]),
            accessories: Some(vec![stand.clone()]),
            ..Change::default()
        },
    )
    .await?;

    let picks = shop::optional_picks(&handle, &flask_listing).await?;
    assert_eq!(picks.len(), 1);
    assert_eq!(picks[0].listing, stand_listing);
    assert_eq!(picks[0].name, "Flask stand");
    let back = shop::optional_picks(&handle, &stand_listing).await?;
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].listing, flask_listing);
    assert_eq!(back[0].name, "Glass flask");
    let quiet = shop::optional_picks(&handle, &beaker_listing).await?;
    assert!(quiet.is_empty());

    let page = draw::optional_offer("default", "en", &picks);
    assert_eq!(page.matches("<form").count(), 1, "{page}");
    assert!(page.contains("Add these too?"), "{page}");
    assert!(page.contains("name=\"intent\" value=\"accept\""), "{page}");
    assert!(page.contains("name=\"intent\" value=\"decline\""), "{page}");
    assert!(
        page.contains(&format!("name=\"pick_{stand_listing}\"")),
        "{page}"
    );
    assert!(page.contains("Flask stand"), "{page}");
    assert!(!page.contains("Glass beaker"), "{page}");

    let at = chrono::TimeZone::with_ymd_and_hms(&chrono::Utc, 2026, 11, 17, 12, 0, 0).unwrap();
    let visitor = xlarge_platform::ids::new_id();
    let cart_id = cart::for_visitor(&handle, &visitor, at).await?;
    cart::add(&handle, &cart_id, &flask_listing, 1, at).await?;
    let ctx = xlarge_platform::context::Ctx::stranger(
        &db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
    )
    .await?;
    let before = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(before.lines.len(), 1);
    cart::add(&handle, &cart_id, &stand_listing, 1, at).await?;
    let after = cart::preview(&ctx, &cart_id, "TRY").await?;
    assert_eq!(after.lines.len(), 2);
    let added = after
        .lines
        .iter()
        .find(|line| line.listing == stand_listing)
        .expect("stand");
    assert_eq!(added.qty, 1);
    Ok(())
}

async fn goods(handle: &Handle, sku: &str, name: &str) -> Result<String> {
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

async fn publish(handle: &Handle, sku: &str, slug: &str, price: i64) -> Result<String> {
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
