//! The till sells a variant (spec 187). A product that varies is not a line
//! until one variant is chosen. A variant's own barcode is that variant, with
//! its price extra in hundredths added to the list price. A product with no
//! other variant is sold as itself, and a line written before a till could
//! name a variant still reads.

use rust_decimal::Decimal;
use xlarge_module_pos::counter;
use xlarge_module_pos::model::{NewLine, NewSale};
use xlarge_module_products::model::{NewAttribute, NewRecord, NewVariant, ProductAttributes};
use xlarge_module_products::{actions as products, variants as product_variants};
use xlarge_platform::error::{AppError, Result};

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct Shirt {
    product: String,
    default_id: String,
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
        .check()
        .map_err(AppError::from)?;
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
            barcode: Some("TSM-BC".into()),
            values: vec![size.values[0].id.clone()],
            price_extra: Some(extra),
            cost: Some(800),
        },
    )
    .await?;
    let default_id = product_variants::live(&world.handle, &made.id, false)
        .await?
        .into_iter()
        .find(|row| row.is_default)
        .expect("the product itself")
        .id;
    Ok(Shirt {
        product: made.id,
        default_id,
        medium: medium.id,
    })
}

async fn open(world: &rules::World) -> Result<xlarge_module_pos::model::Sale> {
    counter::open(
        &world.clerk,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await
}

fn line(sale: &xlarge_module_pos::model::Sale, product: &str) -> NewLine {
    NewLine {
        id: sale.row.id.clone(),
        version: sale.row.version,
        product: product.into(),
        qty: Decimal::ONE,
        price: None,
    }
}

#[tokio::test]
async fn the_till_picks_a_variant_and_a_barcode_finds_it() -> Result<()> {
    let world = rules::ready().await?;
    let shirt = shirt(&world).await?;
    let sale = open(&world).await?;

    let refused = counter::add_line(&world.clerk, line(&sale, "TSHIRT"))
        .await
        .expect_err("a product that varies");
    assert_eq!(refused.code, "pos.pick_variant");
    assert_eq!(refused.field.as_deref(), Some("product"));
    let choices = refused.params.get("choices").expect("the choices");
    assert!(choices.contains("TS-M"), "{choices}");
    assert!(choices.contains("TSHIRT"), "{choices}");

    let offer = counter::variant_choices(&world.handle, "TSHIRT").await?;
    assert!(!offer.direct);
    assert!(offer.variants.iter().any(|row| row.code == "TS-M"));
    let direct = counter::variant_choices(&world.handle, "TSM-BC").await?;
    assert!(direct.direct);
    assert!(direct.variants.is_empty());

    let sized = counter::add_line(&world.clerk, line(&sale, "TS-M")).await?;
    assert_eq!(sized.row.lines[0].product, shirt.product);
    assert_ne!(shirt.default_id, shirt.medium);
    assert_eq!(
        sized.row.lines[0].variant.as_deref(),
        Some(shirt.medium.as_str())
    );
    assert_eq!(sized.row.lines[0].price, d("115"));
    assert_eq!(sized.row.lines[0].name, "T-shirt (M)");

    let scanned = counter::add_line(&world.clerk, line(&sized, "TSM-BC")).await?;
    assert_eq!(
        scanned.row.lines[1].variant.as_deref(),
        Some(shirt.medium.as_str())
    );
    assert_eq!(scanned.row.lines[1].price, d("115"));

    let plain = rules::a_sale_of(&world, "1").await?;
    let paper = xlarge_module_products::published::by_sku(&world.handle, "PAPER")
        .await?
        .expect("the paper");
    let itself = xlarge_module_products::published::default_variant(&world.handle, &paper.id)
        .await?
        .expect("the paper itself");
    assert_eq!(
        plain.row.lines[0].variant.as_deref(),
        Some(itself.id.as_str())
    );
    assert_eq!(plain.row.lines[0].price, d("100"));
    Ok(())
}

/// A line whose variant was never stored still reads, and its quantity is the
/// quantity it already had.
#[tokio::test]
async fn an_old_line_without_a_variant_still_reads() -> Result<()> {
    let world = rules::ready().await?;
    let sale = rules::a_sale_of(&world, "2").await?;
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('pos_sale', $id) SET
                 sold = array::map(sold, |$line| {
                     product: $line.product, sku: $line.sku, name: $line.name,
                     qty: $line.qty, list_price: $line.list_price, price: $line.price,
                     vat: $line.vat, rate: $line.rate, guest: $line.guest, confirmed: $line.confirmed
                 }),
                 version = version + 1",
        )
        .bind(("id", sale.row.id.clone()))
        .await?
        .check()
        .map_err(AppError::from)?;
    let again = counter::sale(&world.clerk, &sale.row.id).await?;
    assert!(again.row.lines[0].variant.is_none());
    assert_eq!(again.row.lines[0].qty, d("2"));
    Ok(())
}

#[tokio::test]
async fn currency_places_round_the_variant_surcharge() -> Result<()> {
    for (currency, price) in [("JPY", "116"), ("KWD", "115.50"), ("TRY", "115.50")] {
        let world = rules::ready_in(currency).await?;
        with_extra(&world, 1_550).await?;
        let sale = open(&world).await?;
        let sized = counter::add_line(&world.clerk, line(&sale, "TS-M")).await?;
        assert_eq!(sized.row.lines[0].price, d(price), "{currency}");
    }
    Ok(())
}

#[tokio::test]
async fn precise_unit_price_at_the_till() -> Result<()> {
    let world = rules::ready().await?;
    with_extra(&world, 50).await?;
    world
        .handle
        .guarded("UPDATE list_price SET price = 0.0375dec")
        .run()
        .await?;
    let mut sale = open(&world).await?;
    for (sku, price, net) in [("PAPER", "0.0375", "3.75"), ("TS-M", "0.5375", "53.75")] {
        let mut input = line(&sale, sku);
        input.qty = d("100");
        sale = counter::add_line(&world.clerk, input).await?;
        let added = sale.views.last().expect("added line");
        assert_eq!(added.line.price, d(price));
        assert_eq!(added.line.list_price, d(price));
        assert_eq!(added.net, d(net));
    }
    Ok(())
}
