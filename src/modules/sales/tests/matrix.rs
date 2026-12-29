//! A sales order takes many variants of one product from one grid (spec 187).
//!
//! The product has two attributes. Quantities typed at once become lines, at
//! the list price plus each variant's extra. A zero cell is skipped and does
//! not create a variant. A product with one attribute is not a grid.

use rust_decimal::Decimal;
use xlarge_module_products::model::{NewAttribute, NewRecord, NewVariant, ProductAttributes};
use xlarge_module_products::{actions as products, variants as product_variants};
use xlarge_module_sales::matrix::{self, ApplyMatrix, MatrixAsk, MatrixCell};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_platform::error::Result;

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct Cloth {
    medium_red: String,
}

async fn cloth(world: &rules::World) -> Result<Cloth> {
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
            values: vec!["M".into(), "L".into()],
            sequence: None,
        },
    )
    .await?;
    let colour = product_variants::add_attribute(
        &world.handle,
        NewAttribute {
            name: "Colour".into(),
            values: vec!["Red".into(), "Blue".into()],
            sequence: None,
        },
    )
    .await?;
    product_variants::set_on_product(
        &world.handle,
        ProductAttributes {
            id: made.id.clone(),
            version: made.version,
            attributes: vec![size.id, colour.id],
        },
    )
    .await?;
    let medium_red = product_variants::add_variant(
        &world.handle,
        NewVariant {
            product: made.id.clone(),
            code: Some("TS-MR".into()),
            barcode: None,
            values: vec![size.values[0].id.clone(), colour.values[0].id.clone()],
            price_extra: Some(1_500),
            cost: None,
        },
    )
    .await?;
    Ok(Cloth {
        medium_red: medium_red.id,
    })
}

#[tokio::test]
async fn a_grid_of_two_attributes_becomes_lines_and_skips_an_empty_cell() -> Result<()> {
    let world = rules::ready().await?;
    let made = cloth(&world).await?;
    let grid = matrix::order_matrix(
        &world.ctx,
        MatrixAsk {
            product: "TSHIRT".into(),
        },
    )
    .await?;
    assert_eq!(grid.rows.name, "Size");
    assert_eq!(grid.columns.name, "Colour");
    assert_eq!(grid.rows.values.len(), 2);
    assert_eq!(grid.columns.values.len(), 2);
    let before = product_variants::live(&world.handle, &grid.product, false).await?;
    assert_eq!(before.len(), 2);

    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let medium = grid.rows.values[0].id.clone();
    let large = grid.rows.values[1].id.clone();
    let red = grid.columns.values[0].id.clone();
    let blue = grid.columns.values[1].id.clone();
    let written = matrix::apply_matrix(
        &world.ctx,
        ApplyMatrix {
            id: order.row.id.clone(),
            product: "TSHIRT".into(),
            cells: vec![
                MatrixCell {
                    values: vec![medium.clone(), red],
                    qty: d("2"),
                },
                MatrixCell {
                    values: vec![medium, blue.clone()],
                    qty: d("0"),
                },
                MatrixCell {
                    values: vec![large.clone(), blue.clone()],
                    qty: d("1"),
                },
            ],
        },
    )
    .await?;
    assert_eq!(written.lines.len(), 2);
    let known = written
        .lines
        .iter()
        .find(|line| line.row.variant.as_deref() == Some(made.medium_red.as_str()))
        .expect("the medium red line");
    assert_eq!(known.row.qty, d("2"));
    assert_eq!(known.row.unit_price, d("115"));
    let fresh = written
        .lines
        .iter()
        .find(|line| line.row.variant.as_deref() != Some(made.medium_red.as_str()))
        .expect("the large blue line");
    assert_eq!(fresh.row.qty, d("1"));
    assert_eq!(fresh.row.unit_price, d("100"));
    let created = product_variants::get_variant(
        &world.handle,
        fresh.row.variant.as_deref().expect("a variant"),
    )
    .await?;
    let values: Vec<&str> = created
        .values
        .iter()
        .map(|value| value.id.as_str())
        .collect();
    assert!(values.contains(&large.as_str()));
    assert!(values.contains(&blue.as_str()));
    let after = product_variants::live(&world.handle, &grid.product, false).await?;
    assert_eq!(after.len(), 3);

    let negative = matrix::apply_matrix(
        &world.ctx,
        ApplyMatrix {
            id: order.row.id.clone(),
            product: "TSHIRT".into(),
            cells: ["-0", ".5", "-1"]
                .map(|qty| MatrixCell {
                    values: vec![large.clone(), blue.clone()],
                    qty: d(qty),
                })
                .into(),
        },
    )
    .await
    .expect_err("a negative cell");
    assert_eq!(negative.field.as_deref(), Some("cells.2.qty"));

    let empty = matrix::apply_matrix(
        &world.ctx,
        ApplyMatrix {
            id: order.row.id,
            product: "TSHIRT".into(),
            cells: vec![MatrixCell {
                values: vec![large, blue],
                qty: d("0"),
            }],
        },
    )
    .await
    .expect_err("nothing typed");
    assert_eq!(empty.code, "sales.matrix_empty");
    Ok(())
}

#[tokio::test]
async fn one_attribute_is_not_a_matrix() -> Result<()> {
    let world = rules::ready().await?;
    let made = products::create(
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
            id: made.id,
            version: made.version,
            attributes: vec![size.id],
        },
    )
    .await?;
    let refused = matrix::order_matrix(
        &world.ctx,
        MatrixAsk {
            product: "HAT".into(),
        },
    )
    .await
    .expect_err("one attribute");
    assert_eq!(refused.code, "products.matrix_needs_two");
    Ok(())
}

/// A product the grid cannot find is named in the refusal, so the screen
/// says which one (upstream issue 43).
#[tokio::test]
async fn a_missing_product_is_named_in_the_refusal() -> Result<()> {
    let world = rules::ready().await?;
    let refused = matrix::order_matrix(
        &world.ctx,
        MatrixAsk {
            product: " GONE-SKU ".into(),
        },
    )
    .await
    .expect_err("no such product");
    assert_eq!(refused.code, "sales.no_such_product");
    assert_eq!(refused.params["product"], "GONE-SKU");

    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let refused = matrix::apply_matrix(
        &world.ctx,
        ApplyMatrix {
            id: order.row.id,
            product: "GONE-SKU".into(),
            cells: vec![],
        },
    )
    .await
    .expect_err("no such product");
    assert_eq!(refused.code, "sales.no_such_product");
    assert_eq!(refused.params["product"], "GONE-SKU");
    Ok(())
}
