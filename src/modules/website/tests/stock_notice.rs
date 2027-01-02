//! "Tell me when it is back" (gap B19). A customer who asked on their own
//! wishlist gets one mail when the product is on the shelves, once. A
//! customer who only kept the listing, and a product still out of stock, get
//! nothing.

use std::sync::{Arc, Mutex};

use xlarge_module_products::model::NewRecord;
use xlarge_module_website::model::{ListingChange, NewListing};
use xlarge_module_website::stock_notice;
use xlarge_module_website::{shop, wish};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::mail::{Answer, Letter};
use xlarge_platform::outgoing::{self, Limits, Post};

async fn ready() -> Result<(Db, Handle)> {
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
    xlarge_module_partners::migrate(&handle).await?;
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
    Ok((db, handle))
}

async fn published(handle: &Handle, sku: &str, name: &str, slug: &str) -> Result<String> {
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
            price_kurus: None,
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

async fn customer(handle: &Handle) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE partner:ada SET code = 'ADA', name = 'Ada Glass',
                 email = 'ada@example.com', kind = 'customer'",
        )
        .await?
        .check()?;
    Ok(())
}

async fn put_on_the_shelf(handle: &Handle, sku: &str, qty: i64) -> Result<()> {
    handle
        .conn()
        .query(
            "CREATE stock_move SET
                 product = (SELECT VALUE id FROM product WHERE sku = $sku)[0],
                 location = stock_location:wh, qty = <decimal> $qty,
                 reason = 'receipt', by = app_user:test",
        )
        .bind(("sku", sku.to_string()))
        .bind(("qty", qty))
        .await?
        .check()?;
    Ok(())
}

async fn take_mail(
    ctx: &xlarge_platform::context::Ctx,
    seen: &Arc<Mutex<Vec<Letter>>>,
) -> Result<()> {
    ctx.handle()
        .conn()
        .query("UPDATE mail SET next_at = time::now() - 1s, version += 1 WHERE state = 'waiting'")
        .await?
        .check()?;
    let kept = seen.clone();
    let post = Post::stand_in(move |letter| {
        kept.lock().expect("letters").push(letter.clone());
        Answer::Taken
    });
    outgoing::drain(ctx, &post, Limits::default()).await?;
    Ok(())
}

#[tokio::test]
async fn a_customer_who_asked_is_told_once_when_the_product_is_back() -> Result<()> {
    let (db, handle) = ready().await?;
    customer(&handle).await?;
    let flask = published(&handle, "FLASK", "Glass flask", "flask").await?;
    let beaker = published(&handle, "BEAKER", "Glass beaker", "beaker").await?;

    wish::add(&handle, "partner:ada", &flask).await?;
    wish::ask_to_be_told(&handle, "partner:ada", &flask).await?;
    wish::add(&handle, "partner:ada", &beaker).await?;
    for module in ["website", "stock", "partners"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }

    let ctx = xlarge_platform::context::Ctx::system(
        &db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
    )
    .await?;
    let seen = Arc::new(Mutex::new(Vec::new()));
    assert_eq!(stock_notice::tell_waiting(&ctx).await?, 0);
    take_mail(&ctx, &seen).await?;
    assert!(seen.lock().expect("letters").is_empty());

    put_on_the_shelf(&handle, "FLASK", 3).await?;
    put_on_the_shelf(&handle, "BEAKER", 4).await?;
    assert_eq!(stock_notice::tell_waiting(&ctx).await?, 1);
    take_mail(&ctx, &seen).await?;
    let letters = seen.lock().expect("letters").clone();
    assert_eq!(letters.len(), 1, "{letters:?}");
    assert_eq!(letters[0].to, "ada@example.com");
    assert!(letters[0].subject.contains("Glass flask"), "{letters:?}");
    assert!(letters[0].body.contains("Glass flask"), "{letters:?}");
    assert!(!letters[0].body.contains("Glass beaker"), "{letters:?}");

    // A second restock sends nothing: the mail went once.
    assert_eq!(stock_notice::tell_waiting(&ctx).await?, 0);
    take_mail(&ctx, &seen).await?;
    assert_eq!(seen.lock().expect("letters").len(), 1);

    let list = wish::list(&handle, "partner:ada").await?;
    let kept = list
        .iter()
        .find(|row| row.listing == flask)
        .expect("the flask is kept");
    assert!(kept.notify);
    let untouched = list
        .iter()
        .find(|row| row.listing == beaker)
        .expect("the beaker is kept");
    assert!(!untouched.notify);
    Ok(())
}

/// Goods past their day and goods held for somebody else are not back. The
/// mail goes when some can be bought, and once.
#[tokio::test]
async fn nobody_is_told_of_goods_they_cannot_buy() -> Result<()> {
    let (db, handle) = ready().await?;
    customer(&handle).await?;
    let flask = published(&handle, "FLASK", "Glass flask", "flask").await?;
    wish::add(&handle, "partner:ada", &flask).await?;
    wish::ask_to_be_told(&handle, "partner:ada", &flask).await?;
    for module in ["website", "stock", "partners"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let ctx = xlarge_platform::context::Ctx::system(
        &db,
        &xlarge_platform::files::Store::in_memory(),
        "acme",
    )
    .await?;

    handle
        .conn()
        .query(
            "LET $product = (SELECT VALUE id FROM product WHERE sku = 'FLASK')[0];
             CREATE stock_lot:old SET product = $product, code = 'OLD', expires_on = '2020-01-01';
             CREATE stock_move SET product = $product, lot = stock_lot:old,
                 location = stock_location:wh, qty = 5dec, reason = 'receipt',
                 by = app_user:test;",
        )
        .await?
        .check()?;
    assert_eq!(stock_notice::tell_waiting(&ctx).await?, 0, "expired");

    put_on_the_shelf(&handle, "FLASK", 3).await?;
    handle
        .conn()
        .query(
            "CREATE sales_order:one;
             CREATE stock_reservation:one SET sales_order = sales_order:one, qty = 3dec,
                 product = (SELECT VALUE id FROM product WHERE sku = 'FLASK')[0]",
        )
        .await?
        .check()?;
    assert_eq!(stock_notice::tell_waiting(&ctx).await?, 0, "held");

    handle
        .conn()
        .query("UPDATE stock_reservation:one SET qty = 2dec")
        .await?
        .check()?;
    assert_eq!(stock_notice::tell_waiting(&ctx).await?, 1);
    assert_eq!(stock_notice::tell_waiting(&ctx).await?, 0);
    Ok(())
}
