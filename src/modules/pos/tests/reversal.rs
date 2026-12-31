//! A reversal is one thing: the sale marked, its goods back on the shelf and
//! the books told, or none of it. One an older version stopped half way is
//! finished with what it still owes.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_pos::counter;
use xlarge_module_pos::model::{Closing, NewLine, Paying, Reversing, Sale};
use xlarge_module_stock::published::{Receiving, Selling, receive, unsell};
use xlarge_platform::db;
use xlarge_platform::error::{AppError, Result};

use crate::rules::{World, a_sale_of, code, d, ready};

const DAY: &str = "2026-10-13";

/// Five of a second product, sold beside the paper.
async fn ink(world: &World) -> Result<()> {
    let product = xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "INK", "name": "Ink", "unit": "PCS" }))
            .expect("a product"),
    )
    .await?;
    xlarge_module_sales::actions::set_price(
        &world.owner,
        serde_json::from_value(json!({
            "id": format!("product:{}", product.id), "price": "50", "vat": "KDV20"
        }))
        .expect("a price"),
    )
    .await?;
    receive(
        &world.handle,
        &world.owner.principal().user,
        Receiving {
            sku: "INK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d("5"),
            unit: None,
            value: d("100"),
            reference: "R-2".into(),
            rate: None,
            variant: None,
        },
        DAY,
    )
    .await?;
    Ok(())
}

/// Two of the paper, one of the ink and one more of the paper: 420.00 with
/// the VAT, a hundred by card, a hundred by transfer and the rest in cash.
async fn sold(world: &World) -> Result<Sale> {
    ink(world).await?;
    let mut sale = a_sale_of(world, "2").await?;
    for (product, qty) in [("INK", "1"), ("PAPER", "1")] {
        sale = counter::add_line(
            &world.clerk,
            NewLine {
                id: sale.row.id.clone(),
                version: sale.row.version,
                product: product.into(),
                qty: d(qty),
                price: None,
            },
        )
        .await?;
    }
    counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("220")),
            card: Some(d("100")),
            transfer: Some(d("100")),
        },
    )
    .await
}

async fn reverse(world: &World, sale: &Sale, reason: &str) -> Result<Sale> {
    counter::reverse(
        &world.owner,
        Reversing {
            id: sale.row.id.clone(),
            version: sale.row.version,
            reason: reason.into(),
        },
    )
    .await
}

/// How much of a product stands on the till's shelf.
async fn on_hand(world: &World, sku: &str) -> Result<Decimal> {
    let mut response = world
        .handle
        .conn()
        .query(
            "RETURN <decimal> math::sum(SELECT VALUE qty FROM stock_move
                 WHERE location.code = 'STOCK' AND product.sku = $sku);",
        )
        .bind(("sku", sku.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// What the books were told of the sale's reversal, one line per amount.
async fn told_back(world: &World, sale: &Sale) -> Result<Vec<String>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE [payload.kind, payload.amount] FROM _outbox
             WHERE name = 'books.entry_due'
               AND string::starts_with(payload.document, $of)
               AND string::ends_with(payload.document, '_back')",
        )
        .bind(("of", format!("pos_sale:{}:", sale.row.id)))
        .await
        .map_err(AppError::from)?;
    let told: Vec<Vec<String>> = response.take(0).map_err(AppError::from)?;
    let mut told: Vec<String> = told
        .iter()
        .map(|one| format!("{} {}", one[0], d(&one[1]).normalize()))
        .collect();
    told.sort();
    Ok(told)
}

fn all_of_it() -> Vec<String> {
    vec![
        "counter.card_back 100".to_string(),
        "counter.cash_back 220".to_string(),
        "counter.transfer_back 100".to_string(),
    ]
}

async fn asked(world: &World, text: &str, id: &str) -> Result<()> {
    world
        .handle
        .conn()
        .query(text.to_string())
        .bind(("id", id.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// A reversal as the version before left it when it stopped: the sale marked
/// some minutes ago, and the goods of its first `lines` lines back.
async fn half_reversed(world: &World, sale: &Sale, lines: usize) -> Result<Sale> {
    asked(
        world,
        "UPDATE type::record('pos_sale', $id) SET state = 'reversed', reason = 'Wrong goods',
             reversed_at = time::now() - 5m, version += 1;",
        &sale.row.id,
    )
    .await?;
    for line in &sale.row.lines[..lines] {
        unsell(
            &world.handle,
            &world.owner.principal().user,
            Selling {
                sku: line.sku.clone(),
                lot: None,
                shelf: "STOCK".into(),
                qty: line.qty,
                reference: sale.row.code.clone().expect("a number"),
            },
            DAY,
        )
        .await?;
    }
    counter::sale(&world.owner, &sale.row.id).await
}

/// The till's shelf takes one product only. The paper could go back, the ink
/// could not: nothing of the sale moves, and it is reversed whole once the
/// shelf takes both.
#[tokio::test]
async fn a_line_the_shelf_refuses_leaves_the_sale_completed() -> Result<()> {
    let world = ready().await?;
    ink(&world).await?;
    let mut sale = a_sale_of(&world, "2").await?;
    sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "INK".into(),
            qty: d("5"),
            price: None,
        },
    )
    .await?;
    let sale = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("540")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    let same = "CREATE stock_storage_category:one SET name = 'One product', allow_new = 'same';
         UPDATE stock_location SET storage_category = stock_storage_category:one,
             version += 1 WHERE code = 'STOCK' AND $id != '';";
    asked(&world, same, &sale.row.id).await?;
    let refused = reverse(&world, &sale, "Returned")
        .await
        .expect_err("another product is there");
    assert_eq!(code(&refused), "stock.shelf_same_product");
    let after = counter::sale(&world.owner, &sale.row.id).await?;
    assert_eq!(after.row.state, "completed");
    assert_eq!(after.row.version, sale.row.version);
    assert_eq!(on_hand(&world, "PAPER").await?, d("3"), "still sold");
    assert!(told_back(&world, &sale).await?.is_empty());

    let mixed = "UPDATE stock_storage_category SET allow_new = 'mixed' WHERE $id != '';";
    asked(&world, mixed, &sale.row.id).await?;
    let back = reverse(&world, &after, "Returned").await?;
    assert_eq!(back.row.state, "reversed");
    assert_eq!(on_hand(&world, "PAPER").await?, d("5"));
    assert_eq!(on_hand(&world, "INK").await?, d("5"));
    assert_eq!(
        told_back(&world, &sale).await?,
        ["counter.cash_back 540".to_string()]
    );
    let refused = reverse(&world, &back, "Again").await.expect_err("once");
    assert_eq!(code(&refused), "pos.not_completed");
    Ok(())
}

/// The program stops after the first write a reversal commits.
#[tokio::test]
async fn a_reversal_that_stops_after_its_first_write_is_whole() -> Result<()> {
    let world = ready().await?;
    let sale = sold(&world).await?;
    db::stopped_after(
        |body| body.contains("reversed_at"),
        reverse(&world, &sale, "Returned"),
    )
    .await;
    assert_eq!(on_hand(&world, "PAPER").await?, d("5"));
    assert_eq!(on_hand(&world, "INK").await?, d("5"));
    assert_eq!(told_back(&world, &sale).await?, all_of_it());
    Ok(())
}

/// The write was kept and its answer was lost: the person is told it is
/// reversed, and not that nobody knows.
#[tokio::test]
async fn a_reversal_whose_answer_is_lost_is_found_done() -> Result<()> {
    let world = ready().await?;
    let sale = sold(&world).await?;
    let back = db::reply_lost(
        |body| body.contains("reversed_at"),
        reverse(&world, &sale, "Returned"),
    )
    .await?;
    assert_eq!(back.row.state, "reversed");
    assert_eq!(on_hand(&world, "PAPER").await?, d("5"));
    assert_eq!(told_back(&world, &sale).await?, all_of_it());
    Ok(())
}

/// However far the version before came, the rest is done once: the goods
/// still out, and the books when they were not told.
#[tokio::test]
async fn a_sale_left_half_reversed_is_finished_once() -> Result<()> {
    for lines in 0..=3 {
        let world = ready().await?;
        let sale = sold(&world).await?;
        let half = half_reversed(&world, &sale, lines).await?;
        assert!(
            counter::reversal_unfinished(&world.owner, &half).await?,
            "{lines} lines back"
        );
        crate::rules::sale_buttons(
            &world.owner,
            &half.row.id,
            &[
                ("reversal_unfinished", true),
                ("finish_reversal", true),
                ("finish_without_stock", true),
                ("reverse", false),
            ],
        )
        .await?;
        let (one, other) = tokio::join!(reverse(&world, &half, ""), reverse(&world, &half, ""));
        let finished = match (one, other) {
            (Ok(done), Err(refused)) | (Err(refused), Ok(done)) => {
                assert!(
                    ["pos.stale", "pos.not_completed"].contains(&code(&refused)),
                    "{refused:?}"
                );
                done
            }
            (one, other) => panic!("one of the two: {one:?} {other:?}"),
        };
        assert_eq!(finished.row.state, "reversed");
        assert_eq!(finished.row.reversed_at, half.row.reversed_at);
        assert_eq!(finished.row.goods_already_back, Some(false));
        assert!(json!(finished)["reversalFinishedAt"].is_string());
        assert_eq!(finished.row.reason.as_deref(), Some("Wrong goods"));
        assert_eq!(on_hand(&world, "PAPER").await?, d("5"), "{lines} lines");
        assert_eq!(on_hand(&world, "INK").await?, d("5"), "{lines} lines");
        assert_eq!(told_back(&world, &sale).await?, all_of_it());
        crate::rules::sale_buttons(
            &world.owner,
            &finished.row.id,
            &[("reversal_unfinished", false), ("finish_reversal", false)],
        )
        .await?;
        let refused = reverse(&world, &finished, "").await.expect_err("once");
        assert_eq!(code(&refused), "pos.not_completed");
    }
    Ok(())
}

/// Its session's report left the sale out when it closed, so finishing it
/// changes no report. The version before may still be at work on a reversal it
/// began a moment ago: that one is left to it.
#[tokio::test]
async fn a_half_reversal_is_finished_after_its_session_closed_and_not_while_it_runs() -> Result<()>
{
    let world = ready().await?;
    let sale = sold(&world).await?;
    let half = half_reversed(&world, &sale, 1).await?;
    let session = sale.row.session.clone().expect("a session");
    let open = counter::session(&world.owner, &session).await?;
    counter::close_session(
        &world.owner,
        Closing {
            id: session,
            version: open.row.version,
            counted_cash: d("0"),
            pin: None,
        },
    )
    .await?;
    let now = "UPDATE type::record('pos_sale', $id) SET reversed_at = time::now(), version += 1;";
    asked(&world, now, &sale.row.id).await?;
    let running = counter::sale(&world.owner, &sale.row.id).await?;
    assert!(!counter::reversal_unfinished(&world.owner, &running).await?);
    let refused = reverse(&world, &running, "").await.expect_err("running");
    assert_eq!(code(&refused), "pos.not_completed");

    let ago =
        "UPDATE type::record('pos_sale', $id) SET reversed_at = time::now() - 5m, version += 1;";
    asked(&world, ago, &sale.row.id).await?;
    let half = counter::sale(&world.owner, &half.row.id).await?;
    reverse(&world, &half, "").await?;
    assert_eq!(on_hand(&world, "PAPER").await?, d("5"));
    assert_eq!(told_back(&world, &sale).await?, all_of_it());
    Ok(())
}

#[tokio::test]
async fn a_whole_reversal_needs_no_stock_or_books_history() -> Result<()> {
    let world = ready().await?;
    let sale = sold(&world).await?;
    let back = reverse(&world, &sale, "Returned").await?;
    crate::rules::sale_buttons(&world.owner, &back.row.id, &[("stock_exception", false)]).await?;
    // Old enough for recovery, with neither history available to read.
    asked(
        &world,
        "UPDATE type::record('pos_sale', $id) SET reversed_at = time::now() - 1h, version += 1;
        REMOVE TABLE stock_move; REMOVE TABLE _outbox;",
        &back.row.id,
    )
    .await?;
    crate::rules::sale_buttons(
        &world.owner,
        &back.row.id,
        &[("reversal_unfinished", false)],
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_shelf_already_counted_is_left_alone_when_finishing() -> Result<()> {
    let world = ready().await?;
    let sale = sold(&world).await?;
    let action = xlarge_module_pos::actions::definitions()
        .into_iter()
        .find(|a| a.name == "pos.reverse")
        .expect("action");
    let close = |sale: &Sale| {
        (action.handler)(
            world.owner.clone(),
            json!({"id":sale.row.id,"version":sale.row.version,"goodsAlreadyBack":true,"reason":"Returned"}),
        )
    };
    let half = half_reversed(&world, &sale, 2).await?;
    unsell(
        &world.handle,
        &world.owner.principal().user,
        Selling {
            sku: "PAPER".into(),
            lot: None,
            shelf: "STOCK".into(),
            qty: d("1"),
            reference: "Shelf count".into(),
        },
        DAY,
    )
    .await?;
    let finished = close(&half).await?;
    assert_eq!(on_hand(&world, "PAPER").await?, d("5"));
    assert_eq!(told_back(&world, &sale).await?, all_of_it());
    assert_eq!(finished["reason"], "Wrong goods");
    assert_eq!(finished["goodsAlreadyBack"], true);
    assert_eq!(finished["stockSkippedBy"], "Store owner");
    assert_eq!(finished["stockSkipped"], json!([{"sku":"PAPER","qty":"1"}]));
    let saved = counter::sale(&world.owner, &sale.row.id).await?;
    assert_eq!(json!(saved)["stockSkipped"], finished["stockSkipped"]);
    crate::rules::sale_buttons(&world.owner, &sale.row.id, &[("stock_exception", true)]).await?;
    assert_eq!(finished["reversedAt"], json!(half.row.reversed_at));
    assert!(finished["reversalFinishedAt"].is_string());
    crate::rules::sale_buttons(&world.owner, &sale.row.id, &[("finish_reversal", false)]).await?;
    assert!(close(&half).await.is_err());
    Ok(())
}

#[tokio::test]
async fn a_normal_reversal_cannot_leave_goods_out() -> Result<()> {
    let world = ready().await?;
    let sale = sold(&world).await?;
    let action = xlarge_module_pos::actions::definitions()
        .into_iter()
        .find(|a| a.name == "pos.reverse")
        .expect("action");
    let answer = (action.handler)(world.owner.clone(),
        json!({"id":sale.row.id,"version":sale.row.version,"goodsAlreadyBack":true,"reason":"Returned"})).await;
    assert!(answer.is_err());
    assert_eq!(on_hand(&world, "PAPER").await?, d("2"));
    assert!(told_back(&world, &sale).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn an_empty_shelf_takes_every_line_of_one_reversal() -> Result<()> {
    let world = ready().await?;
    let sale = a_sale_of(&world, "2").await?;
    let sale = counter::add_line(
        &world.clerk,
        NewLine {
            id: sale.row.id.clone(),
            version: sale.row.version,
            product: "PAPER".into(),
            qty: d("3"),
            price: None,
        },
    )
    .await?;
    let sale = counter::complete(
        &world.clerk,
        Paying {
            id: sale.row.id.clone(),
            version: sale.row.version,
            cash: Some(d("600")),
            card: None,
            transfer: None,
        },
    )
    .await?;
    assert_eq!(sale.row.lines.len(), 2);
    assert_eq!(on_hand(&world, "PAPER").await?, Decimal::ZERO);
    asked(
        &world,
        "CREATE stock_storage_category:alone SET name = 'Empty', allow_new = 'empty';
        UPDATE stock_location SET storage_category = stock_storage_category:alone,
        version += 1 WHERE code = 'STOCK' AND $id != '';",
        &sale.row.id,
    )
    .await?;
    reverse(&world, &sale, "Returned").await?;
    assert_eq!(on_hand(&world, "PAPER").await?, d("5"));
    Ok(())
}
