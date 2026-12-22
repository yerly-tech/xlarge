//! A quote and an order line name a variant (spec 187).
//!
//! The default variant when the product has none named; the price is the
//! product's list price plus the variant's extra, in whole kuruş. A line
//! written before this field existed reads as the default, and its quantity
//! does not move.

use rust_decimal::Decimal;
use xlarge_module_products::model::{NewAttribute, NewRecord, NewVariant, ProductAttributes};
use xlarge_module_products::{actions as products, variants as product_variants};
use xlarge_module_sales::actions;
use xlarge_module_sales::model::{NewLine, NewQuote};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_platform::error::Result;

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct Shirt {
    product: String,
    default: String,
    medium: String,
}

async fn shirt(world: &rules::World) -> Result<Shirt> {
    with_extra(world, 1_500).await
}

async fn with_extra(world: &rules::World, extra: i64) -> Result<Shirt> {
    let made = products::create(
        &world.handle,
        NewRecord {
            sku: "TSHIRT".into(),
            name: "T-shirt".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: None,
        },
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('list_price', $key) SET
                 product = type::record('product', $product),
                 price = 100dec, vat = 'KDV20'",
        )
        .bind(("key", format!("product_{}", made.id)))
        .bind(("product", made.id.clone()))
        .await?
        .check()?;
    let size = product_variants::add_attribute(
        &world.handle,
        NewAttribute {
            name: "Size".into(),
            values: vec!["M".into()],
            sequence: None,
        },
    )
    .await?;
    product_variants::set_on_product(
        &world.handle,
        ProductAttributes {
            id: made.id.clone(),
            version: made.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let medium = product_variants::add_variant(
        &world.handle,
        NewVariant {
            product: made.id.clone(),
            code: Some("TS-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: Some(extra),
            cost: Some(800),
        },
    )
    .await?;
    let default = product_variants::live(&world.handle, &made.id, false)
        .await?
        .into_iter()
        .find(|row| row.is_default)
        .expect("the product itself")
        .id;
    Ok(Shirt {
        product: made.id,
        default,
        medium: medium.id,
    })
}

fn product_line(document: &str, variant: Option<&str>) -> NewLine {
    NewLine {
        id: document.into(),
        version: None,
        panel: None,
        product: Some("TSHIRT".into()),
        variant: variant.map(str::to_string),
        description: None,
        qty: Decimal::ONE,
        unit: None,
        unit_price: None,
        discount: None,
        vat_code: None,
    }
}

#[tokio::test]
async fn a_quote_and_an_order_line_name_a_variant_and_add_its_extra() -> Result<()> {
    let world = rules::ready().await?;
    let shirt = shirt(&world).await?;

    let quote = actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let plain = actions::add_line(&world.ctx, product_line(&quote.row.id, None)).await?;
    assert_eq!(
        plain.line.row.variant.as_deref(),
        Some(shirt.default.as_str())
    );
    assert_eq!(plain.line.row.unit_price, d("100"));

    let sized =
        actions::add_line(&world.ctx, product_line(&quote.row.id, Some(&shirt.medium))).await?;
    assert_eq!(
        sized.line.row.variant.as_deref(),
        Some(shirt.medium.as_str())
    );
    assert_eq!(sized.line.row.unit_price, d("115"));

    let other = product_variants::add_attribute(
        &world.handle,
        NewAttribute {
            name: "Colour".into(),
            values: vec!["Red".into()],
            sequence: None,
        },
    )
    .await?;
    let hat = products::create(
        &world.handle,
        NewRecord {
            sku: "HAT".into(),
            name: "Hat".into(),
            barcode: None,
            customs_code: None,
            unit: "PCS".into(),
            kind: None,
        },
    )
    .await?;
    product_variants::set_on_product(
        &world.handle,
        ProductAttributes {
            id: hat.id.clone(),
            version: hat.version,
            attributes: vec![other.id.clone()],
        },
    )
    .await?;
    let red = product_variants::add_variant(
        &world.handle,
        NewVariant {
            product: hat.id,
            code: None,
            barcode: None,
            values: vec![other.values[0].id.clone()],
            price_extra: None,
            cost: None,
        },
    )
    .await?;
    let refused = actions::add_line(&world.ctx, product_line(&quote.row.id, Some(&red.id))).await;
    assert_eq!(
        refused.expect_err("a hat's variant is not a t-shirt").code,
        "sales.variant_not_of_product"
    );

    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let ordered =
        orders::add_line(&world.ctx, product_line(&order.row.id, Some(&shirt.medium))).await?;
    assert_eq!(
        ordered.line.row.variant.as_deref(),
        Some(shirt.medium.as_str())
    );
    assert_eq!(ordered.line.row.unit_price, d("115"));
    Ok(())
}

/// A line written before this field existed reads as the product's default
/// variant, and its quantity is the quantity it already had.
#[tokio::test]
async fn an_old_line_reads_as_the_default_variant() -> Result<()> {
    let world = rules::ready().await?;
    let shirt = shirt(&world).await?;
    let quote = actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "CREATE quote_line SET
                 quote = type::record('quote', $quote), position = 1,
                 product = type::record('product', $product),
                 description = 'old line', qty = 7dec, unit_price = 100dec,
                 vat_code = 'KDV20', vat_rate = 20dec",
        )
        .bind(("quote", quote.row.id.clone()))
        .bind(("product", shirt.product.clone()))
        .await?
        .check()?;
    let read = actions::get(&world.handle, &quote.row.id).await?;
    assert_eq!(read.lines.len(), 1);
    assert_eq!(read.lines[0].row.qty, d("7"));
    assert_eq!(read.lines[0].row.unit_price, d("100"));
    assert_eq!(
        read.lines[0].row.variant.as_deref(),
        Some(shirt.default.as_str())
    );
    Ok(())
}

#[tokio::test]
async fn currency_places_kwd_variant_extra_stays_in_hundredths() -> Result<()> {
    let world = rules::ready_in("2026-09-30T09:00:00Z", "KWD").await?;
    let shirt = shirt(&world).await?;
    let quote = actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    let sized =
        actions::add_line(&world.ctx, product_line(&quote.row.id, Some(&shirt.medium))).await?;
    assert_eq!(
        sized.line.row.variant.as_deref(),
        Some(shirt.medium.as_str())
    );
    assert_eq!(sized.line.row.unit_price, d("115"));

    Ok(())
}

#[tokio::test]
async fn precise_unit_price_on_a_quote() -> Result<()> {
    let world = rules::ready().await?;
    let item = with_extra(&world, 50).await?;
    world
        .handle
        .guarded("UPDATE list_price SET price = 0.0375dec")
        .run()
        .await?;
    let quote = actions::create(
        &world.ctx,
        NewQuote {
            partner: world.customer.clone(),
            currency: None,
            valid_until: None,
            note: None,
            prepayment_percent: None,
        },
    )
    .await?;
    for (variant, price, net) in [
        (None, "0.0375", "3.75"),
        (Some(item.medium.as_str()), "0.5375", "53.75"),
    ] {
        let mut input = product_line(&quote.row.id, variant);
        input.qty = d("100");
        let added = actions::add_line(&world.ctx, input).await?;
        assert_eq!(added.line.row.unit_price, d(price));
        assert_eq!(added.line.net, d(net));
    }
    Ok(())
}

#[tokio::test]
async fn precise_unit_price_on_an_order() -> Result<()> {
    let world = rules::ready().await?;
    let item = with_extra(&world, 50).await?;
    world
        .handle
        .guarded("UPDATE list_price SET price = 0.0375dec")
        .run()
        .await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    for (variant, price, net) in [
        (None, "0.0375", "3.75"),
        (Some(item.medium.as_str()), "0.5375", "53.75"),
    ] {
        let mut input = product_line(&order.row.id, variant);
        input.qty = d("100");
        let added = orders::add_line(&world.ctx, input).await?;
        assert_eq!(added.line.row.unit_price, d(price));
        assert_eq!(added.line.net, d(net));
    }
    Ok(())
}
