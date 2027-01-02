//! What the shop tells a customer is there is what an order could hold: goods
//! past their day, held for another order or another company's are not.

use xlarge_module_products::model::NewRecord;
use xlarge_module_website::model::{ListingChange, NewListing};
use xlarge_module_website::tender::Tender;
use xlarge_module_website::{feed, shop};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;

const TODAY: &str = "2026-10-02";

/// A shelf of the company the shop sells for, and one of another company.
async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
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
            "CREATE company:south SET name = 'South';
             CREATE stock_warehouse:south SET code = 'SOUTH', name = 'South',
                 company = company:south;
             CREATE stock_location:wh SET code = 'WH', name = 'Warehouse', kind = 'internal';
             CREATE stock_location:south SET code = 'SOUTH-WH', name = 'South',
                 kind = 'internal', warehouse = stock_warehouse:south;
             CREATE sales_order:home SET company = company:the;
             CREATE sales_order:south SET company = company:south;",
        )
        .await?
        .check()?;
    Ok(handle)
}

/// A published product with a price, by its SKU. Answers the product's id.
async fn offered(handle: &Handle, sku: &str, kind: &str) -> Result<String> {
    let product = xlarge_module_products::actions::create(
        handle,
        NewRecord {
            sku: sku.into(),
            name: sku.into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: Some(kind.into()),
        },
    )
    .await?;
    let made = shop::create_listing(
        handle,
        NewListing {
            sku: sku.into(),
            slug: sku.to_lowercase(),
            description: None,
            images: vec![],
            category: None,
            seo_title: None,
            seo_description: None,
            canonical: None,
            price_kurus: Some(1000),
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
    .await?;
    Ok(product.id)
}

/// Goods on a shelf, in a batch of their own when they have a last day.
async fn shelve(
    handle: &Handle,
    product: &str,
    place: &str,
    qty: i64,
    last_day: Option<&str>,
) -> Result<()> {
    handle
        .conn()
        .query(
            "LET $product = type::record('product', $id);
             LET $lot = IF $last_day = NONE THEN NONE ELSE
                 (CREATE ONLY stock_lot SET product = $product, code = $id,
                     expires_on = $last_day).id END;
             CREATE stock_move SET product = $product, lot = $lot,
                 location = type::record('stock_location', $place), qty = <decimal> $qty,
                 reason = 'receipt', by = app_user:test;",
        )
        .bind(("id", product.to_string()))
        .bind(("place", place.to_string()))
        .bind(("qty", qty))
        .bind(("last_day", last_day.map(str::to_string)))
        .await?
        .check()?;
    Ok(())
}

async fn hold(handle: &Handle, product: &str, order: &str, qty: i64) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE stock_reservation SET sales_order = type::record('sales_order', $order),
                 product = type::record('product', $id), qty = <decimal> $qty",
        )
        .bind(("id", product.to_string()))
        .bind(("order", order.to_string()))
        .bind(("qty", qty))
        .await?
        .check()?;
    Ok(())
}

/// What both feeds say of one product.
async fn said(handle: &Handle, sku: &str) -> Result<String> {
    let csv = feed::csv(handle, "https://acme.test", Some(TODAY), &Tender::lira()).await?;
    let row = csv
        .lines()
        .find(|line| line.starts_with(&format!("{sku},")))
        .expect("the product's row");
    let said = row.split(',').nth(5).expect("availability").to_string();
    let xml = feed::xml(handle, "https://acme.test", Some(TODAY), &Tender::lira()).await?;
    let item = xml
        .lines()
        .find(|line| line.contains(&format!("<g:id>{sku}</g:id>")))
        .expect("the product's item");
    assert!(
        item.contains(&format!("<g:availability>{said}</g:availability>")),
        "{item}"
    );
    Ok(said)
}

#[tokio::test]
async fn the_feed_says_in_stock_only_what_an_order_could_hold() -> Result<()> {
    let handle = ready().await?;
    for (sku, last_day, held, expected) in [
        ("GOOD", None, 0, "in_stock"),
        ("PART", None, 2, "in_stock"),
        ("HELD", None, 3, "out_of_stock"),
        ("LASTDAY", Some("2026-10-02"), 0, "in_stock"),
        ("EXPIRED", Some("2026-10-01"), 0, "out_of_stock"),
    ] {
        let product = offered(&handle, sku, "stocked").await?;
        shelve(&handle, &product, "wh", 3, last_day).await?;
        if held > 0 {
            hold(&handle, &product, "home", held).await?;
        }
        assert_eq!(said(&handle, sku).await?, expected, "{sku}");
    }

    // Past its removal day, with its last day still to come.
    let product = offered(&handle, "REMOVED", "stocked").await?;
    shelve(&handle, &product, "wh", 3, Some("2026-10-20")).await?;
    assert_eq!(said(&handle, "REMOVED").await?, "in_stock");
    handle
        .conn()
        .query(
            "UPSERT type::record('stock_item', $id) SET
                 product = type::record('product', $id), removal_days = 20",
        )
        .bind(("id", product))
        .await?
        .check()?;
    assert_eq!(said(&handle, "REMOVED").await?, "out_of_stock");
    Ok(())
}

#[tokio::test]
async fn the_feed_counts_the_shop_s_own_company() -> Result<()> {
    let handle = ready().await?;
    let theirs = offered(&handle, "THEIRS", "stocked").await?;
    shelve(&handle, &theirs, "south", 3, None).await?;
    assert_eq!(said(&handle, "THEIRS").await?, "out_of_stock");

    // What the other company's order holds is taken from its own goods.
    let both = offered(&handle, "BOTH", "stocked").await?;
    shelve(&handle, &both, "south", 3, None).await?;
    shelve(&handle, &both, "wh", 1, None).await?;
    hold(&handle, &both, "south", 3).await?;
    assert_eq!(said(&handle, "BOTH").await?, "in_stock");
    Ok(())
}

/// Nothing of these is held for an order under its own name, so they say what
/// they always said: what is on hand.
#[tokio::test]
async fn a_consumable_a_service_and_a_kit_say_what_they_said() -> Result<()> {
    let handle = ready().await?;
    let gloves = offered(&handle, "GLOVES", "consumable").await?;
    assert_eq!(said(&handle, "GLOVES").await?, "out_of_stock");
    shelve(&handle, &gloves, "wh", 2, Some("2026-10-01")).await?;
    assert_eq!(said(&handle, "GLOVES").await?, "in_stock");

    offered(&handle, "VISIT", "service").await?;
    assert_eq!(said(&handle, "VISIT").await?, "out_of_stock");

    let kit = offered(&handle, "KIT", "stocked").await?;
    let bolt = offered(&handle, "BOLT", "stocked").await?;
    xlarge_module_stock::published::set_kit(
        &handle,
        &kit,
        &[xlarge_module_stock::published::KitPart {
            component: bolt.clone(),
            sku: "BOLT".into(),
            name: "BOLT".into(),
            qty: 2.into(),
        }],
    )
    .await?;
    shelve(&handle, &bolt, "wh", 4, None).await?;
    assert_eq!(said(&handle, "KIT").await?, "out_of_stock");
    shelve(&handle, &kit, "wh", 1, Some("2026-10-01")).await?;
    assert_eq!(said(&handle, "KIT").await?, "in_stock");
    Ok(())
}
