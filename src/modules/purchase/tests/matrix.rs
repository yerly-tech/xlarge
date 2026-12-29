//! A purchase order takes many variants of one product from one grid (spec 187).
//!
//! The product has two attributes. Quantities typed at once become lines, at
//! the supplier's price plus each variant's extra. A zero cell is skipped and
//! does not create a variant. A product with one attribute is not a grid.

use rust_decimal::Decimal;
use xlarge_module_products::model::{NewAttribute, NewVariant, ProductAttributes};
use xlarge_module_products::{actions as products, variants as product_variants};
use xlarge_module_purchase::matrix::{self, ApplyMatrix, MatrixAsk, MatrixCell};
use xlarge_module_purchase::model::{NewOrder, NewSupplierPrice};
use xlarge_module_purchase::{orders, prices};
use xlarge_platform::error::Result;

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct Acid {
    product: String,
    medium_red: String,
}

async fn acid(world: &rules::World) -> Result<Acid> {
    let found = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("the fixture's acid");
    let product = products::get(&world.handle, &found.id).await?;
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
            id: product.id.clone(),
            version: product.version,
            attributes: vec![size.id, colour.id],
        },
    )
    .await?;
    let medium_red = product_variants::add_variant(
        &world.handle,
        NewVariant {
            product: product.id.clone(),
            code: Some("ACID-MR".into()),
            barcode: None,
            values: vec![size.values[0].id.clone(), colour.values[0].id.clone()],
            price_extra: Some(1_500),
            cost: None,
        },
    )
    .await?;
    prices::set(
        &world.buyer,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: world.supplier.clone(),
            currency: Some("TRY".into()),
            min_qty: d("1"),
            unit_price: d("100"),
            lead_days: None,
            supplier_code: None,
            valid_from: None,
            valid_to: None,
        },
    )
    .await?;
    Ok(Acid {
        product: product.id,
        medium_red: medium_red.id,
    })
}

#[tokio::test]
async fn a_grid_of_two_attributes_becomes_lines_and_skips_an_empty_cell() -> Result<()> {
    let world = rules::ready().await?;
    let made = acid(&world).await?;
    let grid = matrix::order_matrix(
        &world.buyer,
        MatrixAsk {
            product: "ACID".into(),
        },
    )
    .await?;
    assert_eq!(grid.rows.values.len(), 2);
    assert_eq!(grid.columns.values.len(), 2);
    let before = product_variants::live(&world.handle, &made.product, false).await?;
    assert_eq!(before.len(), 2);

    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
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
        &world.buyer,
        ApplyMatrix {
            id: order.row.id.clone(),
            product: "ACID".into(),
            vat_code: "KDV20A".into(),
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
        .find(|line| line.variant.as_deref() == Some(made.medium_red.as_str()))
        .expect("the medium red line");
    assert_eq!(known.qty, d("2"));
    assert_eq!(known.unit_price, d("115"));
    let fresh = written
        .lines
        .iter()
        .find(|line| line.variant.as_deref() != Some(made.medium_red.as_str()))
        .expect("the large blue line");
    assert_eq!(fresh.qty, d("1"));
    assert_eq!(fresh.unit_price, d("100"));
    let created =
        product_variants::get_variant(&world.handle, fresh.variant.as_deref().expect("a variant"))
            .await?;
    let values: Vec<&str> = created
        .values
        .iter()
        .map(|value| value.id.as_str())
        .collect();
    assert!(values.contains(&large.as_str()));
    assert!(values.contains(&blue.as_str()));
    let after = product_variants::live(&world.handle, &made.product, false).await?;
    assert_eq!(after.len(), 3);

    let negative = matrix::apply_matrix(
        &world.buyer,
        ApplyMatrix {
            id: order.row.id.clone(),
            product: "ACID".into(),
            vat_code: "KDV20A".into(),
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
        &world.buyer,
        ApplyMatrix {
            id: order.row.id,
            product: "ACID".into(),
            vat_code: "KDV20A".into(),
            cells: vec![MatrixCell {
                values: vec![large, blue],
                qty: d("0"),
            }],
        },
    )
    .await
    .expect_err("nothing typed");
    assert_eq!(empty.code, "purchase.matrix_empty");
    Ok(())
}

#[tokio::test]
async fn one_attribute_is_not_a_matrix() -> Result<()> {
    let world = rules::ready().await?;
    let found = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("the fixture's acid");
    let product = products::get(&world.handle, &found.id).await?;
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
            id: product.id,
            version: product.version,
            attributes: vec![size.id],
        },
    )
    .await?;
    let refused = matrix::order_matrix(
        &world.buyer,
        MatrixAsk {
            product: "ACID".into(),
        },
    )
    .await
    .expect_err("one attribute");
    assert_eq!(refused.code, "products.matrix_needs_two");
    Ok(())
}

/// The web form sends this JSON, then closes only when the answer is a record
/// it can read (spec 187). Quantities are strings. A combination already
/// written — the sales matrix creates it first — is bought, not created again.
/// The answer is the order, with no sign-in token paired with a screen name,
/// which is the only shape the client would follow instead of the form's
/// `after`.
#[tokio::test]
async fn the_form_json_is_the_order_and_an_existing_combination_is_reused() -> Result<()> {
    let world = rules::ready().await?;
    let made = acid(&world).await?;
    let grid = matrix::order_matrix(
        &world.buyer,
        MatrixAsk {
            product: "ACID".into(),
        },
    )
    .await?;
    let medium = grid.rows.values[0].id.clone();
    let large = grid.rows.values[1].id.clone();
    let red = grid.columns.values[0].id.clone();
    let blue = grid.columns.values[1].id.clone();
    // The sales half of the walk writes L+Blue before the purchase grid does.
    let existing = product_variants::add_variant(
        &world.handle,
        NewVariant {
            product: made.product.clone(),
            code: Some("ACID-LB".into()),
            barcode: None,
            values: vec![large.clone(), blue.clone()],
            price_extra: None,
            cost: None,
        },
    )
    .await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let apply = matrix::definitions()
        .into_iter()
        .find(|def| def.name == "purchase.apply_matrix")
        .expect("the action");
    let payload = serde_json::json!({
        "id": order.row.id,
        "product": "ACID",
        "vatCode": "KDV20A",
        "cells": [
            { "values": [medium, red], "qty": "2" },
            { "values": [large, blue], "qty": "1" }
        ]
    });
    let answer = (apply.handler)(world.buyer.clone(), payload)
        .await
        .expect("the form's JSON is a purchase matrix");
    assert!(
        answer
            .get("token")
            .and_then(|value| value.as_str())
            .is_none()
    );
    assert!(answer.get("next").is_none());
    let lines = answer["lines"].as_array().expect("lines");
    assert_eq!(lines.len(), 2);
    let known = lines
        .iter()
        .find(|line| line["variant"].as_str() == Some(made.medium_red.as_str()))
        .expect("medium red");
    assert_eq!(known["unitPrice"].as_str(), Some("115"));
    let fresh = lines
        .iter()
        .find(|line| line["variant"].as_str() == Some(existing.id.as_str()))
        .expect("the large blue variant already written");
    assert_eq!(fresh["unitPrice"].as_str(), Some("100"));
    let again = serde_json::to_vec(&answer).expect("the answer is json");
    assert!(serde_json::from_slice::<serde_json::Value>(&again).is_ok());
    let after = product_variants::live(&world.handle, &made.product, false).await?;
    assert_eq!(after.len(), 3);
    Ok(())
}
