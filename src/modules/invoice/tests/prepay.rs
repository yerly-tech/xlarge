//! A down-payment invoice keeps the paid gross exact, and the final invoice
//! deducts it once (spec 191).

use rust_decimal::Decimal;
use xlarge_module_invoice::down;
use xlarge_module_invoice::invoices;
use xlarge_module_sales::model::{At, NewLine};
use xlarge_module_sales::orders::{self, NewOrder};
use xlarge_platform::error::Result;

use super::rules;

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

#[tokio::test]
async fn a_down_payment_splits_an_uneven_gross_and_is_deducted_once() -> Result<()> {
    let world = rules::ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: Some("VISIT".into()),
            variant: None,
            description: None,
            qty: d("1"),
            unit: None,
            unit_price: None,
            discount: None,
            vat_code: None,
        },
    )
    .await?;
    let found = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: found.row.id.clone(),
            version: found.row.version,
        },
    )
    .await?;

    // 11.97 at 20% has no exact net: 9.98 + 1.99, and the gross stays 11.97.
    let down_id = down::issue_down_payment(&world.ctx, &order.row.id, "dp1197", 1197).await?;
    let down_invoice = invoices::get(&world.handle, &down_id).await?;
    assert_eq!(down_invoice.lines.len(), 1);
    assert_eq!(down_invoice.lines[0].row.line_kind, "down_payment");
    assert_eq!(down_invoice.net, d("9.98"));
    assert_eq!(down_invoice.vat, d("1.99"));
    assert_eq!(down_invoice.gross, d("11.97"));
    assert_eq!(stored_total(&world.handle, &down_id).await?, d("11.97"));

    let final_invoice = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(final_invoice.lines.len(), 2);
    assert_eq!(final_invoice.lines[0].row.unit_price, d("800"));
    assert_eq!(final_invoice.lines[1].row.line_kind, "down_payment");
    assert_eq!(final_invoice.lines[1].net, d("-9.98"));
    assert_eq!(final_invoice.lines[1].vat, d("-1.99"));
    assert_eq!(final_invoice.lines[1].gross, d("-11.97"));
    // The visit is 960. The final total is that minus the prepaid 11.97.
    assert_eq!(final_invoice.gross, d("948.03"));
    assert_eq!(
        stored_total(&world.handle, &final_invoice.row.id).await?,
        d("948.03")
    );

    let again = down::deduct_down_payments(&world.ctx, &final_invoice.row.id, &order.row.id).await;
    assert_eq!(
        again.expect_err("deducted once").code,
        "invoice.down_payment_deducted"
    );
    Ok(())
}

/// Loyalty reduces both the order and its down payment. The final invoice
/// allocates that discount and deducts the reduced payment once (spec 200).
#[tokio::test]
async fn a_loyalty_discount_and_reduced_down_payment_are_not_double_counted() -> Result<()> {
    let world = rules::ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("A visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let statement =
        xlarge_module_sales::published::loyalty_discount_statement("order").expect("an order");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", order.row.id.clone()))
        .bind(("amount", 1200))
        .await?
        .check()?;
    let discounted = orders::get(&world.ctx, &order.row.id).await?;
    assert_eq!(discounted.gross, d("108.00"));
    orders::confirm(
        &world.ctx,
        At {
            id: discounted.row.id.clone(),
            version: discounted.row.version,
        },
    )
    .await?;

    let down_id = down::issue_down_payment(&world.ctx, &order.row.id, "dp1080", 1080).await?;
    let down_invoice = invoices::get(&world.handle, &down_id).await?;
    assert_eq!(down_invoice.gross, d("10.80"));

    let final_invoice = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(final_invoice.lines[0].row.loyalty_discount, 1200);
    assert_eq!(final_invoice.lines[0].gross, d("108.00"));
    assert_eq!(final_invoice.lines[1].gross, d("-10.80"));
    assert_eq!(final_invoice.gross, d("97.20"));
    assert_eq!(
        stored_total(&world.handle, &final_invoice.row.id).await?,
        d("97.20")
    );
    let again = down::deduct_down_payments(&world.ctx, &final_invoice.row.id, &order.row.id).await;
    assert_eq!(
        again.expect_err("deducted once").code,
        "invoice.down_payment_deducted"
    );
    Ok(())
}

async fn stored_total(handle: &xlarge_platform::db::Handle, id: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE total FROM ONLY type::record('invoice', $id)")
        .bind(("id", id.to_string()))
        .await?;
    let total: Option<Decimal> = response.take(0)?;
    Ok(total.unwrap_or(Decimal::ZERO))
}

/// An advance on an order without VAT says why, from the customer's position.
/// Its rate is the order's: only the reason comes from there. What is missing
/// is asked for while nobody has paid yet.
#[tokio::test]
async fn an_advance_without_vat_takes_the_customers_reason() -> Result<()> {
    use serde_json::json;
    use xlarge_module_invoice::{fiscal, identity};

    let world = rules::ready().await?;
    identity::set(
        &world.ctx,
        serde_json::from_value(json!({
            "legalName": "Acme Lab", "taxNumber": "1234567890",
            "city": "Istanbul", "district": "Kadikoy",
        }))
        .expect("an identity"),
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('partner', $id) SET city = 'Izmir', district = 'Konak',
                 version += 1",
        )
        .bind(("id", world.customer.clone()))
        .await?
        .check()?;
    let customer = async |change: serde_json::Value| {
        let mut change = change;
        let now = identity::partner_fiscal(&world.handle, &world.customer).await?;
        change["id"] = json!(world.customer);
        change["version"] = json!(now.version);
        identity::set_partner_fiscal(
            &world.ctx,
            serde_json::from_value(change).expect("a change"),
        )
        .await
        .map(|_| ())
    };
    customer(json!({ "eInvoice": true })).await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("A visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV0".into()),
        },
    )
    .await?;

    let refused = down::check_down_payment(&world.ctx, &order.row.id, 3000)
        .await
        .expect_err("no reason for the missing VAT");
    assert_eq!(refused.code, "invoice.file_needs_exemption");
    let mut written = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM invoice")
        .await?;
    let written: Vec<String> = written.take(0)?;
    assert!(written.is_empty(), "asking writes nothing: {written:?}");

    let position = fiscal::save(
        &world.handle,
        serde_json::from_value(json!({ "name": "Exempt", "exemptionCode": "350" })).expect("one"),
    )
    .await?;
    customer(json!({ "fiscalPosition": position.id })).await?;
    down::check_down_payment(&world.ctx, &order.row.id, 3000).await?;
    let id = down::issue_down_payment(&world.ctx, &order.row.id, "dp3000", 3000).await?;
    let issued = invoices::get(&world.handle, &id).await?;
    assert_eq!(issued.row.state, "issued");
    assert_eq!(issued.gross, d("30.00"));
    assert_eq!(issued.lines[0].row.vat_code, "KDV0");
    assert_eq!(issued.lines[0].row.exemption_code.as_deref(), Some("350"));
    Ok(())
}

/// The file prints two decimals, so an advance or a discount of a dinar's
/// third is refused in words: the advance before the money is asked for.
#[tokio::test]
async fn a_third_decimal_is_refused_before_the_money_is_taken() -> Result<()> {
    let world = rules::ready().await?;
    world
        .handle
        .conn()
        .query(
            "UPDATE currency SET in_use = true, version = version + 1 WHERE code = 'KWD';
             CREATE exchange_rate SET day = '2026-09-29', rate = 47.5dec,
                 currency = (SELECT VALUE id FROM currency WHERE code = 'KWD')[0],
                 source = 'tcmb', entered_by = 'test';",
        )
        .await?
        .check()?;
    let mut orders_of = Vec::new();
    for _ in 0..2 {
        let order = orders::create(
            &world.ctx,
            NewOrder {
                partner: world.customer.clone(),
                currency: Some("KWD".into()),
                note: None,
            },
        )
        .await?;
        orders::add_line(
            &world.ctx,
            NewLine {
                id: order.row.id.clone(),
                version: None,
                panel: None,
                product: None,
                variant: None,
                description: Some("A visit".into()),
                qty: d("1"),
                unit: None,
                unit_price: Some(d("10.125")),
                discount: None,
                vat_code: Some("KDV20".into()),
            },
        )
        .await?;
        orders_of.push(order.row.id);
    }
    let [advanced, discounted] = orders_of.as_slice() else {
        unreachable!("two orders");
    };
    let statement =
        xlarge_module_sales::published::loyalty_discount_statement("order").expect("an order");
    world
        .handle
        .conn()
        .query(statement)
        .bind(("document", discounted.clone()))
        .bind(("amount", 1005))
        .await?
        .check()?;
    for id in [advanced, discounted] {
        let found = orders::get(&world.ctx, id).await?;
        orders::confirm(
            &world.ctx,
            At {
                id: id.clone(),
                version: found.row.version,
            },
        )
        .await?;
    }
    for refused in [
        down::check_down_payment(&world.ctx, advanced, 5005).await,
        down::issue_down_payment(&world.ctx, advanced, "dp5005", 5005)
            .await
            .map(|_| ()),
        invoices::from_order(&world.ctx, discounted)
            .await
            .map(|_| ()),
        // The order is free again, and says the same thing.
        invoices::from_order(&world.ctx, discounted)
            .await
            .map(|_| ()),
    ] {
        let err = refused.expect_err("more than the file prints");
        assert_eq!(err.code, "invoice.file_has_two_places");
        assert_eq!(err.params["currency"], "KWD");
    }

    // 5.01 is written, in two places, and taken off the last invoice.
    let id = down::issue_down_payment(&world.ctx, advanced, "dp5010", 5010).await?;
    let advance = invoices::get(&world.handle, &id).await?;
    assert_eq!(
        (advance.net, advance.vat, advance.gross),
        (d("4.18"), d("0.83"), d("5.01"))
    );
    let last = invoices::from_order(&world.ctx, advanced).await?;
    assert_eq!(last.gross, d("7.15"), "12.16 less the 5.01 paid");
    assert_eq!(stored_total(&world.handle, &last.row.id).await?, d("7.15"));
    Ok(())
}

/// How many advances are marked as taken off.
async fn taken_off(world: &rules::World) -> Result<usize> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM invoice_down_deduction")
        .await?;
    let found: Vec<String> = response.take(0)?;
    Ok(found.len())
}

/// A draft thrown away gives back the advances it had taken off, by hand or
/// because one of them could not be: the order is invoiced once the cause is
/// gone. A mark an earlier version left behind stops nobody either.
#[tokio::test]
async fn a_draft_thrown_away_gives_its_advances_back() -> Result<()> {
    let world = rules::ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("A visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let found = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: order.row.id.clone(),
            version: found.row.version,
        },
    )
    .await?;
    let first = down::issue_down_payment(&world.ctx, &order.row.id, "one", 201).await?;
    let second = down::issue_down_payment(&world.ctx, &order.row.id, "two", 302).await?;
    let finer = async |id: &str, gross: &str| -> Result<()> {
        world
            .handle
            .conn()
            .query(format!(
                "OPTION IMPORT; UPDATE invoice_line SET signed_gross = {gross}dec
                     WHERE invoice = type::record('invoice', $id);"
            ))
            .bind(("id", id.to_string()))
            .await?
            .check()?;
        Ok(())
    };
    // Whichever is taken off first, the other is refused after it.
    for (id, gross) in [(&first, "2.01"), (&second, "3.02")] {
        finer(id, "2.015").await?;
        for _ in 0..2 {
            let err = invoices::from_order(&world.ctx, &order.row.id)
                .await
                .expect_err("a third decimal");
            assert_eq!(err.code, "invoice.file_has_two_places");
            assert_eq!(taken_off(&world).await?, 0);
        }
        finer(id, gross).await?;
    }

    let last = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!((last.gross, taken_off(&world).await?), (d("114.97"), 2));
    invoices::delete_draft(
        &world.ctx,
        xlarge_module_invoice::model::At {
            id: last.row.id.clone(),
            version: last.row.version,
        },
    )
    .await?;
    assert_eq!(taken_off(&world).await?, 0);

    // As an earlier version left it: marked for a draft that is gone.
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT; CREATE type::record('invoice_down_deduction', $down) SET
                 invoice = type::record('invoice', $gone),
                 down_payment = type::record('invoice', $down);",
        )
        .bind(("down", first.clone()))
        .bind(("gone", last.row.id.clone()))
        .await?
        .check()?;
    let last = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!((last.gross, taken_off(&world).await?), (d("114.97"), 2));
    Ok(())
}

/// Yen and dollars beside the lira.
async fn other_currencies(world: &rules::World) -> Result<()> {
    world
        .handle
        .conn()
        .query("UPDATE currency SET in_use = true, version = version + 1 WHERE code IN ['JPY', 'USD'];")
        .await?
        .check()?;
    Ok(())
}

/// Another person's change of a draft's currency, as another server writes it.
async fn switched(world: &rules::World, id: &str, currency: &str, places: i64) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('invoice', $id) SET
                 currency = $currency, places = $places, version = version + 1",
        )
        .bind(("id", id.to_string()))
        .bind(("currency", currency.to_string()))
        .bind(("places", places))
        .await?
        .check()?;
    Ok(())
}

/// An order of 1,920.00 with 5.01 paid ahead, whose advance an earlier version
/// left marked as taken by a draft that is gone.
async fn order_with_a_lost_advance(world: &rules::World) -> Result<(String, String)> {
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("A visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("1600")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let found = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: order.row.id.clone(),
            version: found.row.version,
        },
    )
    .await?;
    let down = down::issue_down_payment(&world.ctx, &order.row.id, "ahead", 501).await?;
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT; CREATE type::record('invoice_down_deduction', $down) SET
                 invoice = type::record('invoice', 'gone'), down_payment = type::record('invoice', $down);",
        )
        .bind(("down", down.clone()))
        .await?
        .check()?;
    Ok((order.row.id, down))
}

/// The draft made for this order, and how many lines it has.
async fn drafted_for(world: &rules::World, order: &str) -> Result<Option<(String, usize)>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM invoice
             WHERE sales_order = type::record('sales_order', $order) AND kind = 'sale'",
        )
        .bind(("order", order.to_string()))
        .await?;
    let found: Vec<String> = response.take(0)?;
    let Some(id) = found.into_iter().next() else {
        return Ok(None);
    };
    let lines = invoices::get(&world.handle, &id).await?.lines.len();
    Ok(Some((id, lines)))
}

/// Lets the workspace's writers go one at a time until the order's draft has
/// its line and its advance has been asked whether it fits, then changes the
/// draft's currency and lets the advance be written.
async fn switch_before_the_advance(
    world: &rules::World,
    order: &str,
    currency: &str,
    places: i64,
) -> Result<()> {
    let mut turn = xlarge_platform::series::hold(&world.handle).await;
    for _ in 0..30 {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        match drafted_for(world, order).await? {
            Some((id, 1)) => {
                switched(world, &id, currency, places).await?;
                drop(turn);
                return Ok(());
            }
            _ => {
                let (next, ()) =
                    tokio::join!(xlarge_platform::series::hold(&world.handle), async {
                        drop(turn);
                    });
                turn = next;
            }
        }
    }
    panic!("the order {order} got no draft with its one line before the advance");
}

/// An advance is asked whether it fits the draft and then waits its turn. When
/// the draft moves to another currency in that moment it is asked again: 5.01
/// is no amount in yen, so nothing is written, the draft goes and the order is
/// invoiced afterwards. In dollars it fits, and is taken off once.
#[tokio::test]
async fn an_advance_is_held_to_the_draft_it_was_asked_of() -> Result<()> {
    let world = rules::ready().await?;
    other_currencies(&world).await?;
    let (order, down) = order_with_a_lost_advance(&world).await?;
    let (made, switched) = tokio::join!(
        invoices::from_order(&world.ctx, &order),
        switch_before_the_advance(&world, &order, "JPY", 0)
    );
    switched?;
    let err = made.expect_err("5.01 is not an amount in yen");
    assert_eq!(err.code, "invoice.file_has_two_places");
    assert_eq!(drafted_for(&world, &order).await?, None);

    let (made, switched) = tokio::join!(
        invoices::from_order(&world.ctx, &order),
        switch_before_the_advance(&world, &order, "USD", 2)
    );
    switched?;
    let made = made?;
    assert_eq!(
        (made.row.currency.as_str(), made.gross),
        ("USD", d("1914.99"))
    );
    let taken: Vec<_> = made
        .lines
        .iter()
        .filter_map(|line| line.row.signed_gross)
        .collect();
    assert_eq!(taken, [d("-5.01")]);
    assert_eq!(taken_off(&world).await?, 1, "{down}");
    Ok(())
}

/// The same for a line somebody adds: the draft they wrote it for is not in
/// that currency any more. By the screen's own change of currency, one of the
/// two is told; by another server's, the line is.
#[tokio::test]
async fn an_added_line_is_held_to_the_draft_it_was_written_for() -> Result<()> {
    let world = rules::ready().await?;
    other_currencies(&world).await?;
    let more = |id: &str| xlarge_module_invoice::model::NewLine {
        id: id.to_string(),
        product: None,
        description: Some("More".into()),
        qty: d("1"),
        unit: None,
        unit_price: d("5.01"),
        discount: None,
        vat_code: "KDV20".into(),
        withholding_code: None,
    };
    for by_the_screen in [true, false] {
        let made = invoices::create(
            &world.ctx,
            xlarge_module_invoice::model::NewInvoice {
                partner: world.customer.clone(),
                currency: None,
                payment_days: None,
                note: None,
            },
        )
        .await?;
        let id = made.row.id.clone();
        let turn = xlarge_platform::series::hold(&world.handle).await;
        let (added, changed) = tokio::join!(invoices::add_line(&world.ctx, more(&id)), async {
            // The line has been checked and waits for its turn.
            tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            if !by_the_screen {
                switched(&world, &id, "JPY", 0).await?;
                drop(turn);
                return Ok(());
            }
            let change = serde_json::from_value(serde_json::json!({
                "id": id, "version": made.row.version, "currency": "JPY",
            }))
            .expect("a change");
            let (changed, ()) = tokio::join!(invoices::update(&world.ctx, change), async {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                drop(turn);
            });
            changed.map(|_| ())
        });
        let now = invoices::get(&world.handle, &id).await?;
        if by_the_screen {
            let refused = match (added, changed) {
                (Ok(_), Err(refused)) => refused,
                (Err(refused), Ok(())) => refused,
                other => panic!("one of the two: {other:?}"),
            };
            assert_eq!(refused.code, "invoice.stale");
            assert_eq!(now.lines.len(), usize::from(now.row.currency == "TRY"));
        } else {
            changed?;
            assert_eq!(added.expect_err("yen now").code, "invoice.stale");
            assert_eq!((now.row.currency.as_str(), now.lines.len()), ("JPY", 0));
        }
    }
    Ok(())
}

/// The line that takes a paid advance off stays as long as the draft does: the
/// invoice does not ask for the advance again. The draft thrown away frees the
/// advance, and the next one takes it off.
#[tokio::test]
async fn an_advance_s_line_is_not_taken_off_the_final_invoice() -> Result<()> {
    let world = rules::ready().await?;
    let order = orders::create(
        &world.ctx,
        NewOrder {
            partner: world.customer.clone(),
            currency: None,
            note: None,
        },
    )
    .await?;
    orders::add_line(
        &world.ctx,
        NewLine {
            id: order.row.id.clone(),
            version: None,
            panel: None,
            product: None,
            variant: None,
            description: Some("A visit".into()),
            qty: d("1"),
            unit: None,
            unit_price: Some(d("100")),
            discount: None,
            vat_code: Some("KDV20".into()),
        },
    )
    .await?;
    let found = orders::get(&world.ctx, &order.row.id).await?;
    orders::confirm(
        &world.ctx,
        At {
            id: found.row.id.clone(),
            version: found.row.version,
        },
    )
    .await?;
    down::issue_down_payment(&world.ctx, &order.row.id, "half", 6000).await?;
    let draft = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(draft.gross, d("60"));
    let refused = invoices::remove_line(&world.ctx, &draft.lines[1].row.id)
        .await
        .expect_err("the advance would be asked for twice");
    assert_eq!(refused.code, "invoice.advance_line_stays");
    assert_eq!(
        invoices::get(&world.handle, &draft.row.id).await?.gross,
        d("60")
    );
    // Another line comes and goes as before.
    let after = invoices::remove_line(&world.ctx, &draft.lines[0].row.id).await?;
    assert_eq!(after.lines.len(), 1);
    invoices::delete_draft(
        &world.ctx,
        xlarge_module_invoice::model::At {
            id: after.row.id.clone(),
            version: after.row.version,
        },
    )
    .await?;
    let again = invoices::from_order(&world.ctx, &order.row.id).await?;
    assert_eq!(
        again.gross,
        d("60"),
        "the advance is taken off the new draft"
    );
    Ok(())
}
