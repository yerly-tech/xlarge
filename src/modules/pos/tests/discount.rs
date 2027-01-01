//! The till's default discount and its discount product (spec 196).

use serde_json::json;
use xlarge_module_pos::model::{Discounting, NewLine, Splitting, TillChange};
use xlarge_module_pos::{counter, restaurant};

use crate::rules::{a_sale_of, code, d, ready};
use xlarge_platform::error::Result;

#[tokio::test]
async fn the_discount_button_uses_the_tills_percent_and_books_its_product() -> Result<()> {
    let world = ready().await?;
    let product = xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "DISC", "name": "Discount", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    let till = counter::till(&world.handle, &world.till).await?;
    let till = counter::change_till(
        &world.handle,
        TillChange {
            id: till.id,
            version: Some(till.version),
            name: None,
            active: None,
            discount_limit: Some(d("100")),
            discount_percent: Some(d("10")),
            discount_product: Some(product.id),
            sms_template: None,
        },
    )
    .await?;
    let sale = a_sale_of(&world, "1").await?;
    assert_eq!(sale.row.default_discount, d("10"));
    counter::discount(
        &world.clerk,
        Discounting {
            id: sale.row.id.clone(),
            version: sale.row.version,
            scope: "receipt".into(),
            position: None,
            percent: None,
        },
    )
    .await?;
    let after = counter::sale(&world.clerk, &sale.row.id).await?;
    assert_eq!(after.row.discount, Some(d("10")));
    assert_eq!(after.row.discount_product, till.discount_product);
    assert_eq!(after.row.discount_product_name.as_deref(), Some("Discount"));
    // 100 before VAT, less ten per cent, plus twenty per cent VAT.
    assert_eq!(
        (after.net, after.vat, after.gross),
        (d("90.00"), d("18.00"), d("108.00"))
    );
    let printed = counter::receipt(&world.clerk, &sale.row.id).await?;
    let closing = printed["printed"]["closing"].to_string();
    assert!(closing.contains("Discount"), "{closing}");
    Ok(())
}

#[tokio::test]
async fn a_till_without_a_default_refuses_the_empty_discount_button() -> Result<()> {
    let world = ready().await?;
    let sale = a_sale_of(&world, "1").await?;
    let refused = counter::discount(
        &world.clerk,
        Discounting {
            id: sale.row.id,
            version: sale.row.version,
            scope: "receipt".into(),
            position: None,
            percent: None,
        },
    )
    .await
    .expect_err("no default");
    assert_eq!(code(&refused), "pos.no_default_discount");
    Ok(())
}

#[tokio::test]
async fn a_missing_discount_product_and_a_strange_sms_are_refused() -> Result<()> {
    let world = ready().await?;
    let till = counter::till(&world.handle, &world.till).await?;
    let missing = counter::change_till(
        &world.handle,
        TillChange {
            id: till.id.clone(),
            version: Some(till.version),
            name: None,
            active: None,
            discount_limit: None,
            discount_percent: None,
            discount_product: Some("no-such-product".into()),
            sms_template: None,
        },
    )
    .await
    .expect_err("no product");
    assert_eq!(code(&missing), "pos.no_discount_product");
    let strange = counter::change_till(
        &world.handle,
        TillChange {
            id: till.id,
            version: Some(till.version),
            name: None,
            active: None,
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: Some("Hello {secret}".into()),
        },
    )
    .await
    .expect_err("bad template");
    assert_eq!(code(&strange), "pos.bad_sms_template");
    Ok(())
}

/// A bill split in two takes the receipt's discount with it, on both halves,
/// and names the product it was booked to on both.
#[tokio::test]
async fn two_bills_of_a_discounted_one_come_to_what_it_did() -> Result<()> {
    let world = ready().await?;
    let product = xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "DISC", "name": "Discount", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    let till = counter::till(&world.handle, &world.till).await?;
    counter::change_till(
        &world.handle,
        TillChange {
            id: till.id,
            version: Some(till.version),
            name: None,
            active: None,
            discount_limit: Some(d("100")),
            discount_percent: Some(d("10")),
            discount_product: Some(product.id),
            sms_template: None,
        },
    )
    .await?;
    let sale = a_sale_of(&world, "1").await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("2"),
            price: None,
        },
    )
    .await?;
    counter::discount(
        &world.clerk,
        Discounting {
            id: sale.row.id.clone(),
            version: sale.row.version,
            scope: "receipt".into(),
            position: None,
            percent: None,
        },
    )
    .await?;
    let sale = counter::sale(&world.clerk, &sale.row.id).await?;
    assert_eq!(sale.gross, d("324.00"));
    let split = restaurant::split(
        &world.owner,
        Splitting {
            id: sale.row.id.clone(),
            version: sale.row.version,
            positions: vec![2],
        },
    )
    .await?;
    assert_eq!(
        (split.original.gross, split.split.gross),
        (d("108.00"), d("216.00"))
    );
    assert_eq!(split.split.row.discount, sale.row.discount);
    assert_eq!(split.split.row.discount_product, sale.row.discount_product);
    assert_eq!(
        split.split.row.discount_product_name.as_deref(),
        Some("Discount")
    );
    Ok(())
}
