//! A purchase line names a variant (spec 187).
//!
//! The default variant when the product has none named; the supplier's price
//! plus the variant's extra, in hundredths. A line written before this field
//! existed reads as the default, and its quantity does not move.

use rust_decimal::Decimal;
use xlarge_module_products::model::{NewAttribute, NewVariant, ProductAttributes};
use xlarge_module_products::{actions as products, variants as product_variants};
use xlarge_module_purchase::model::{
    LineChange, NewLine, NewOrder, NewReturn, NewSupplierInvoice, NewSupplierPrice, Receiving,
};
use xlarge_module_purchase::{orders, prices, returns, supplier_invoices};
use xlarge_platform::error::{AppError, Result};

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

struct Acid {
    product: String,
    default: String,
    medium: String,
}

async fn acid_with_size(world: &rules::World) -> Result<Acid> {
    with_extra(world, 1_500).await
}

async fn with_extra(world: &rules::World, extra: i64) -> Result<Acid> {
    let size = product_variants::add_attribute(
        &world.handle,
        NewAttribute {
            name: "Size".into(),
            values: vec!["M".into()],
            sequence: None,
        },
    )
    .await?;
    // ACID is already in the fixture. Give it a size and a priced variant.
    let found = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("the fixture's acid");
    let product = products::get(&world.handle, &found.id).await?;
    product_variants::set_on_product(
        &world.handle,
        ProductAttributes {
            id: product.id.clone(),
            version: product.version,
            attributes: vec![size.id.clone()],
        },
    )
    .await?;
    let medium = product_variants::add_variant(
        &world.handle,
        NewVariant {
            product: product.id.clone(),
            code: Some("ACID-M".into()),
            barcode: None,
            values: vec![size.values[0].id.clone()],
            price_extra: Some(extra),
            cost: Some(800),
        },
    )
    .await?;
    let default = product_variants::live(&world.handle, &product.id, false)
        .await?
        .into_iter()
        .find(|row| row.is_default)
        .expect("the product itself")
        .id;
    prices::set(
        &world.buyer,
        NewSupplierPrice {
            product: "ACID".into(),
            partner: world.supplier.clone(),
            currency: None,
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
        default,
        medium: medium.id,
    })
}

fn line_on(order: &str, variant: Option<&str>) -> NewLine {
    NewLine {
        id: order.into(),
        product: "ACID".into(),
        variant: variant.map(str::to_string),
        qty: d("1"),
        unit: Some("KG".into()),
        unit_price: d("1"),
        discount: None,
        expected_on: None,
        vat_code: "KDV20A".into(),
        description: None,
    }
}

#[tokio::test]
async fn a_purchase_line_names_a_variant_and_adds_its_extra() -> Result<()> {
    let world = rules::ready().await?;
    let acid = acid_with_size(&world).await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let plain = orders::add_line(&world.buyer, line_on(&order.row.id, None)).await?;
    assert_eq!(plain.line.variant.as_deref(), Some(acid.default.as_str()));
    assert_eq!(plain.line.unit_price, d("100"));

    let sized = orders::add_line(&world.buyer, line_on(&order.row.id, Some(&acid.medium))).await?;
    assert_eq!(sized.line.variant.as_deref(), Some(acid.medium.as_str()));
    assert_eq!(sized.line.unit_price, d("115"));
    Ok(())
}

/// A line written before this field existed reads as the product's default
/// variant, and its quantity is the quantity it already had.
#[tokio::test]
async fn an_old_purchase_line_reads_as_the_default_variant() -> Result<()> {
    let world = rules::ready().await?;
    let acid = acid_with_size(&world).await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let found = xlarge_module_products::published::by_sku(&world.handle, "ACID")
        .await?
        .expect("the fixture's acid");
    let product = products::get(&world.handle, &found.id).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE purchase_order_line SET
                 purchase_order = type::record('purchase_order', $order), position = 1,
                 product = type::record('product', $product),
                 description = 'old line', qty = 7dec, unit_price = 100dec,
                 vat_code = 'KDV20A', vat_rate = 20dec",
        )
        .bind(("order", order.row.id.clone()))
        .bind(("product", product.id))
        .await?
        .check()?;
    let read = orders::get(&world.handle, &order.row.id).await?;
    assert_eq!(read.lines.len(), 1);
    assert_eq!(read.lines[0].qty, d("7"));
    assert_eq!(
        read.lines[0].variant.as_deref(),
        Some(acid.default.as_str())
    );
    Ok(())
}

/// An approved order of `qty` acid on one line, of `variant` or of the
/// product's default when none is named. Its line's id.
async fn approved_line(world: &rules::World, variant: Option<&str>, qty: &str) -> Result<String> {
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let line = orders::add_line(
        &world.buyer,
        NewLine {
            qty: d(qty),
            ..line_on(&order.row.id, variant)
        },
    )
    .await?;
    let order = orders::get(&world.handle, &order.row.id).await?;
    orders::submit(&world.buyer, rules::at(&order)).await?;
    rules::decide(world, &world.manager, &order.row.id).await?;
    Ok(line.line.id)
}

fn arriving(line: &str, qty: &str) -> Receiving {
    Receiving {
        id: line.into(),
        qty: d(qty),
        place: "STOCK".into(),
        lot: None,
        produced_on: None,
        expires_on: None,
    }
}

fn sending(receipt: &str, qty: &str) -> NewReturn {
    NewReturn {
        receipt: receipt.into(),
        qty: d(qty),
        reason: "Wrong size".into(),
        supplier_invoice_number: "ABC2026000000123".into(),
        supplier_invoice_date: "2026-10-01".into(),
    }
}

/// The receipts of one line, oldest first.
async fn receipts_of(world: &rules::World, line: &str) -> Result<Vec<String>> {
    world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM purchase_receipt
             WHERE order_line = type::record('purchase_order_line', $line) ORDER BY at",
        )
        .bind(("line", line.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// What the shelves hold of the medium size and of the product itself.
async fn held(world: &rules::World, acid: &Acid) -> Result<(Decimal, Decimal)> {
    let medium = xlarge_module_stock::published::on_hand_of(
        &world.handle,
        &acid.product,
        &acid.medium,
        false,
    )
    .await?;
    let default = xlarge_module_stock::published::on_hand_of(
        &world.handle,
        &acid.product,
        &acid.default,
        true,
    )
    .await?;
    Ok((medium, default))
}

/// The variant each line of the stock moves named `reference` stored.
async fn moved_variants(world: &rules::World, reference: &str) -> Result<Vec<Option<String>>> {
    world
        .handle
        .conn()
        .query(
            "SELECT VALUE IF variant = NONE THEN NONE ELSE record::id(variant) END
             FROM stock_move WHERE reference = $reference",
        )
        .bind(("reference", reference.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// Goods ordered in a size arrive on that size's shelf, and a return takes
/// them off it: five of M received, M holds five and the product itself
/// nothing; two sent back leave three. The size archived since does not stop
/// a return of goods already on the shelf.
#[tokio::test]
async fn a_receipt_and_its_return_move_the_line_s_variant() -> Result<()> {
    let world = rules::ready().await?;
    let acid = acid_with_size(&world).await?;
    let line = approved_line(&world, Some(&acid.medium), "5").await?;
    orders::receive(&world.buyer, arriving(&line, "5")).await?;
    assert_eq!(held(&world, &acid).await?, (d("5"), d("0")));

    let receipt = receipts_of(&world, &line).await?.remove(0);
    let back = returns::send_back(&world.buyer, sending(&receipt, "2")).await?;
    assert_eq!(held(&world, &acid).await?, (d("3"), d("0")));
    assert_eq!(
        moved_variants(&world, &back.code).await?,
        vec![Some(acid.medium.clone()), Some(acid.medium.clone())]
    );

    let medium = product_variants::get_variant(&world.handle, &acid.medium).await?;
    product_variants::archive_variant(&world.handle, &acid.medium, medium.version).await?;
    returns::send_back(&world.buyer, sending(&receipt, "1")).await?;
    assert_eq!(held(&world, &acid).await?, (d("2"), d("0")));
    Ok(())
}

/// A bill that asks more than a size was received at moves that size's value,
/// which is where its receipt put the goods, and not the product's own.
#[tokio::test]
async fn a_bill_s_difference_lands_on_the_variant_received() -> Result<()> {
    let world = rules::ready().await?;
    let acid = acid_with_size(&world).await?;
    let line = approved_line(&world, Some(&acid.medium), "5").await?;
    orders::receive(&world.buyer, arriving(&line, "5")).await?;
    let held = async || {
        let mut response = world
            .handle
            .conn()
            .query("SELECT VALUE [record::id(id), <string> value] FROM stock_cost")
            .await
            .map_err(AppError::from)?;
        response.take::<Vec<Vec<String>>>(0).map_err(AppError::from)
    };
    let before = held().await?;
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(before[0][0], acid.medium, "the size's own row");
    let order = orders::line(&world.handle, &line).await?.order;
    let bill = supplier_invoices::enter(
        &world.buyer,
        NewSupplierInvoice {
            id: order,
            number: "SUP-M".into(),
            day: world.buyer.today().to_string(),
            net: Some(Some(d(&before[0][1]) + d("7"))),
            vat: None,
        },
    )
    .await?;
    assert_eq!(bill.difference, d("7"));
    assert_eq!(
        held().await?,
        vec![vec![
            acid.medium.clone(),
            (d(&before[0][1]) + d("7")).normalize().to_string()
        ]]
    );
    Ok(())
}

/// A line on the product's own default variant still lands on no variant,
/// the shelf issues and deliveries count, and its return leaves from there:
/// the default's id is never written on a move.
#[tokio::test]
async fn a_line_on_the_default_variant_moves_no_variant() -> Result<()> {
    let world = rules::ready().await?;
    let acid = acid_with_size(&world).await?;
    let line = approved_line(&world, Some(&acid.default), "4").await?;
    let order = orders::receive(&world.buyer, arriving(&line, "4"))
        .await?
        .order;
    let code = orders::get(&world.handle, &order).await?.row.code;
    assert_eq!(moved_variants(&world, &code).await?, vec![None, None]);
    assert_eq!(held(&world, &acid).await?, (d("0"), d("4")));

    let receipt = receipts_of(&world, &line).await?.remove(0);
    let back = returns::send_back(&world.buyer, sending(&receipt, "1")).await?;
    assert_eq!(moved_variants(&world, &back.code).await?, vec![None, None]);
    assert_eq!(held(&world, &acid).await?, (d("0"), d("3")));
    Ok(())
}

/// A receipt written before the receipt kept its variant put its goods on the
/// product's own shelf, whatever size the line named. Its return takes them
/// from there, not from the line's size.
#[tokio::test]
async fn an_old_receipt_returns_from_the_default_variant() -> Result<()> {
    let world = rules::ready().await?;
    let acid = acid_with_size(&world).await?;
    let line = approved_line(&world, Some(&acid.medium), "5").await?;
    let today = world.buyer.today().to_string();
    // What the old receipt moved: two onto the product's own shelf.
    xlarge_module_stock::published::receive(
        &world.handle,
        &world.buyer.principal().user,
        xlarge_module_stock::published::Receiving {
            sku: "ACID".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d("2"),
            unit: Some("KG".into()),
            value: d("230"),
            reference: "OLD".into(),
            rate: None,
            variant: None,
        },
        &today,
    )
    .await?;
    // And the receipt it wrote, with no variant on it.
    world
        .handle
        .conn()
        .query(
            "CREATE purchase_receipt SET
                 order_line = type::record('purchase_order_line', $line),
                 qty = 2dec, place = 'STOCK', received_on = $today, value = 230dec,
                 by = type::record('app_user', $by)",
        )
        .bind(("line", line.clone()))
        .bind(("today", today))
        .bind(("by", world.buyer.principal().user.clone()))
        .await?
        .check()?;
    assert_eq!(held(&world, &acid).await?, (d("0"), d("2")));

    let receipt = receipts_of(&world, &line).await?.remove(0);
    returns::send_back(&world.buyer, sending(&receipt, "2")).await?;
    assert_eq!(held(&world, &acid).await?, (d("0"), d("0")));
    Ok(())
}

#[tokio::test]
async fn currency_places_round_the_variant_surcharge() -> Result<()> {
    for (currency, price) in [("JPY", "116"), ("KWD", "115.50"), ("TRY", "115.50")] {
        let world = rules::ready_in(currency).await?;
        let acid = with_extra(&world, 1_550).await?;
        let order = orders::create(
            &world.buyer,
            NewOrder {
                partner: world.supplier.clone(),
                currency: None,
                note: None,
            },
        )
        .await?;
        let sized =
            orders::add_line(&world.buyer, line_on(&order.row.id, Some(&acid.medium))).await?;
        assert_eq!(sized.line.unit_price, d(price), "{currency}");
    }
    Ok(())
}

#[tokio::test]
async fn precise_unit_price_on_a_purchase() -> Result<()> {
    let world = rules::ready().await?;
    let item = with_extra(&world, 50).await?;
    world
        .handle
        .guarded("UPDATE supplier_price SET unit_price = 0.0375dec, version += 1")
        .run()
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
    for (variant, price, net) in [
        (None, "0.0375", "3.75"),
        (Some(item.medium.as_str()), "0.5375", "53.75"),
    ] {
        let mut input = line_on(&order.row.id, variant);
        input.qty = d("100");
        let added = orders::add_line(&world.buyer, input).await?;
        assert_eq!(added.line.unit_price, d(price));
        assert_eq!(added.line.net, d(net));
    }
    Ok(())
}

/// A changed quantity is priced from the supplier's list again, and the
/// variant's extra stays on top of it.
#[tokio::test]
async fn a_changed_quantity_keeps_the_variants_extra() -> Result<()> {
    let world = rules::ready().await?;
    let acid = acid_with_size(&world).await?;
    let order = orders::create(
        &world.buyer,
        NewOrder {
            partner: world.supplier.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    let change = |line: &xlarge_module_purchase::model::OrderLine| LineChange {
        id: line.id.clone(),
        version: line.version,
        qty: Some(d("2")),
        unit_price: None,
        discount: None,
        expected_on: None,
    };
    let sized = orders::add_line(&world.buyer, line_on(&order.row.id, Some(&acid.medium))).await?;
    assert_eq!(sized.line.unit_price, d("115"));
    let changed = orders::update_line(&world.buyer, change(&sized.line)).await?;
    assert_eq!(changed.line.unit_price, d("115"), "the extra was dropped");
    // The product itself has no extra, and gets none.
    let plain = orders::add_line(&world.buyer, line_on(&order.row.id, None)).await?;
    let changed = orders::update_line(&world.buyer, change(&plain.line)).await?;
    assert_eq!(changed.line.unit_price, d("100"));
    Ok(())
}
