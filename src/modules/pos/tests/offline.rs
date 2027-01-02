//! A till's queue sent over a line that breaks (spec 178): the reply of a write
//! that was made is lost, or the server stops after it. The same sale is sent
//! again, in a larger batch and from two tabs at once, and is rung up once.

use rust_decimal::Decimal;
use xlarge_module_pos::model::{Flushed, OfflineQueue, QueuedLine, QueuedSale};
use xlarge_module_pos::offline;
use xlarge_platform::context::Ctx;
use xlarge_platform::db;
use xlarge_platform::error::{AppError, Result};

use crate::rules::{World, d, on_the_shelf, ready};

fn queued(key: &str, qty: &str) -> QueuedSale {
    let line = |qty: Decimal| QueuedLine {
        product: "PAPER".into(),
        qty,
        name: Some("Filter paper".into()),
        price: Some(d("100")),
    };
    // Two lines, so that a stop can come between them.
    QueuedSale {
        sold_at: None,
        key: key.into(),
        local_code: format!("L-{key}"),
        partner: None,
        lines: vec![line(d(qty)), line(d("1"))],
        cash: Some((d(qty) + d("1")) * d("120")),
        card: None,
        transfer: None,
    }
}

async fn flush(ctx: &Ctx, till: &str, sales: &[QueuedSale]) -> Result<Flushed> {
    let till = till.to_string();
    let sales = sales.to_vec();
    offline::flush(
        ctx,
        OfflineQueue {
            till,
            sales,
            till_now: None,
        },
    )
    .await
}

async fn stock_up(world: &World, qty: &str) -> Result<()> {
    receive_on(world, qty, "2026-10-13").await
}

async fn receive_on(world: &World, qty: &str, day: &str) -> Result<()> {
    xlarge_module_stock::published::receive(
        &world.handle,
        &world.owner.principal().user,
        xlarge_module_stock::published::Receiving {
            sku: "PAPER".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d(qty),
            unit: None,
            value: d(qty) * d("40"),
            reference: "R-2".into(),
            rate: None,
            variant: None,
        },
        day,
    )
    .await
}

async fn count(world: &World, what: &str) -> Result<i64> {
    let mut found = world
        .handle
        .conn()
        .query(format!("RETURN count({what})"))
        .await
        .map_err(AppError::from)?;
    let found: Option<i64> = found.take(0).map_err(AppError::from)?;
    Ok(found.unwrap_or_default())
}

/// How many sales were completed, and that nothing else is left of the queue:
/// no draft, no half-made sale, a key for each sale, the goods and the money
/// told to the books once.
async fn completed(world: &World) -> Result<i64> {
    let made = count(world, "SELECT id FROM pos_sale WHERE state = 'completed'").await?;
    for (what, expected) in [
        (
            "SELECT id FROM pos_sale WHERE state IN ['draft', 'completing']",
            0,
        ),
        ("SELECT id FROM pos_offline_key", made),
        (
            "array::distinct(SELECT VALUE local_code FROM pos_sale WHERE state = 'completed')",
            made,
        ),
        (
            "SELECT id FROM stock_move WHERE qty < 0dec AND reason = 'issue'",
            made * 2,
        ),
        (
            "SELECT id FROM _outbox WHERE name = 'books.entry_due' AND payload.kind = 'counter.cash'",
            made,
        ),
        (
            "SELECT id FROM _outbox WHERE name = 'pos.sale_completed'",
            made,
        ),
    ] {
        assert_eq!(count(world, what).await?, expected, "{what}");
    }
    Ok(made)
}

/// The queue goes again until the door takes it, as the till does.
async fn until_sent(world: &World, sales: &[QueuedSale]) -> Result<Flushed> {
    for _ in 0..3 {
        if let Ok(sent) = flush(&world.owner, &world.till, sales).await {
            return Ok(sent);
        }
    }
    flush(&world.owner, &world.till, sales).await
}

/// Picks the write a break comes after, and says whether it came.
fn the(
    nth: usize,
) -> (
    impl Fn(&str) -> bool + Send + Sync + 'static,
    std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let seen = std::sync::Arc::new(AtomicUsize::new(0));
    let count = seen.clone();
    let here = move |_: &str| count.fetch_add(1, Ordering::SeqCst) + 1 == nth;
    (here, seen)
}

async fn broken_at_each_write(stops: bool) -> Result<()> {
    let world = ready().await?;
    stock_up(&world, "1000").await?;
    let mut made = 0;
    for nth in 1..=60 {
        let sale = queued(&format!("a{nth}"), "2");
        let shelf = on_the_shelf(&world.handle).await?;
        let (here, seen) = the(nth);
        let one = [sale.clone()];
        let sending = flush(&world.owner, &world.till, &one);
        if stops {
            db::stopped_after(here, sending).await;
        } else {
            let _ = db::reply_lost(here, sending).await;
        }
        let broke = seen.load(std::sync::atomic::Ordering::SeqCst) >= nth;

        // The same sale with one more: another batch, from two tabs at once.
        let both = [sale, queued(&format!("b{nth}"), "2")];
        let (here, there) = tokio::join!(
            flush(&world.owner, &world.till, &both),
            flush(&world.clerk, &world.till, &both)
        );
        for answer in [here, there] {
            if let Err(err) = answer {
                assert_eq!(err.code, "pos.offline_in_flight", "write {nth}: {err:?}");
            }
        }
        let sent = until_sent(&world, &both).await?;
        for sale in &sent.sales {
            assert_eq!(sale.sale.row.state, "completed", "write {nth}");
        }
        made += 2;
        assert_eq!(completed(&world).await?, made, "write {nth}");
        assert_eq!(
            on_the_shelf(&world.handle).await?,
            shelf - d("6"),
            "write {nth}"
        );
        if !broke {
            assert!(nth > 5, "a sale is more than {nth} writes");
            return Ok(());
        }
    }
    panic!("a sale is still writing after sixty writes");
}

#[tokio::test]
async fn a_queued_sale_whose_reply_was_lost_at_any_write_is_rung_up_once() -> Result<()> {
    Box::pin(broken_at_each_write(false)).await
}

#[tokio::test]
async fn a_queued_sale_the_server_stopped_in_at_any_write_is_rung_up_once() -> Result<()> {
    Box::pin(broken_at_each_write(true)).await
}

/// Another tab sends the same sale right after this one opened its draft: it
/// takes the draft over, and this one is told that the sale is being sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_queued_sale_another_tab_took_over_is_said_to_be_in_flight() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let world = ready().await?;
    stock_up(&world, "100").await?;
    let sale = [queued("both", "2")];
    let (clerk, till, same) = (world.clerk.clone(), world.till.clone(), sale.clone());
    let taken = AtomicBool::new(false);
    let take_over = move |_: &str| {
        if !taken.swap(true, Ordering::SeqCst) {
            let (clerk, till, same) = (clerk.clone(), till.clone(), same.clone());
            let other = tokio::spawn(async move { flush(&clerk, &till, &same).await });
            let sent =
                tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(other));
            sent.expect("the other tab").expect("it is rung up there");
        }
        false
    };
    let late = db::reply_lost(take_over, flush(&world.owner, &world.till, &sale)).await;
    assert_eq!(late.expect_err("late").code, "pos.offline_in_flight");
    assert_eq!(completed(&world).await?, 1);
    Ok(())
}

/// The write that completes the sale is made and its reply is lost: the next
/// sending is answered with that very sale.
#[tokio::test]
async fn a_queued_sale_completed_without_a_reply_is_answered_with_that_sale() -> Result<()> {
    let world = ready().await?;
    let sale = [queued("last", "2")];
    let lost = db::reply_lost(
        |body| body.contains("state = 'completed'"),
        flush(&world.owner, &world.till, &sale),
    )
    .await;
    assert_eq!(lost.expect_err("no reply").code, "db.outcome_unknown");
    let made: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM pos_sale WHERE state = 'completed'")
        .await
        .and_then(|mut found| found.take(0))
        .map_err(AppError::from)?;
    let sent = flush(&world.owner, &world.till, &sale).await?;
    assert_eq!(completed(&world).await?, 1, "the sale was rung up twice");
    assert!(sent.sales[0].repeated);
    assert_eq!(made, [sent.sales[0].sale.row.id.clone()]);
    Ok(())
}

/// A shelf named anew behind the till's back, and named back.
async fn rename_shelf(world: &World, from: &str, to: &str) -> Result<()> {
    world
        .handle
        .guarded("UPDATE stock_location SET code = $to, version += 1 WHERE code = $from")
        .bind("from", from)
        .bind("to", to)
        .run()
        .await?;
    Ok(())
}

/// A sale the shelf refuses is refused each time, whatever was lost of the
/// first try: goods kept in batches by the handover's own write, a shelf that
/// is not there before it. It is rung up once the shelf is there again.
#[tokio::test]
async fn a_queued_sale_refused_after_a_lost_reply_can_be_sent_again() -> Result<()> {
    for (stops, batch) in [(false, false), (true, false), (false, true), (true, true)] {
        let lot = batch.then(|| "LOT-1".to_string());
        let world = crate::rules::stocked("TRY", lot).await?;
        if !batch {
            rename_shelf(&world, "STOCK", "GONE").await?;
        }
        for nth in 1.. {
            let sale = [queued(&format!("c{nth}"), "2")];
            let (here, seen) = the(nth);
            let sending = flush(&world.owner, &world.till, &sale);
            if stops {
                db::stopped_after(here, sending).await;
            } else {
                let _ = db::reply_lost(here, sending).await;
            }
            for _ in 0..2 {
                let refused = flush(&world.owner, &world.till, &sale).await;
                let code = refused.expect_err("the shelf refuses").code;
                assert!(code.starts_with("stock."), "write {nth}: {code}");
            }
            let gone = "SELECT id FROM stock_move WHERE reason = 'issue'";
            assert_eq!(count(&world, gone).await?, 0, "write {nth}");
            assert_eq!(count(&world, "SELECT id FROM pos_offline_key").await?, 0);
            if seen.load(std::sync::atomic::Ordering::SeqCst) < nth {
                break;
            }
        }
        if batch {
            continue;
        }
        rename_shelf(&world, "GONE", "STOCK").await?;
        let sale = [queued("c1", "2")];
        assert!(!flush(&world.owner, &world.till, &sale).await?.sales[0].repeated);
        assert!(flush(&world.owner, &world.till, &sale).await?.sales[0].repeated);
        assert_eq!(completed(&world).await?, 1);
    }
    Ok(())
}

/// A key an earlier version left without its sale: it is not in flight for
/// good. What was made is found by the till's own number, and only once.
#[tokio::test]
async fn a_key_left_without_its_sale_finds_it_or_starts_again() -> Result<()> {
    let world = ready().await?;
    stock_up(&world, "100").await?;
    // Made, and the key never heard of it.
    let made = [queued("made", "2")];
    let first = flush(&world.owner, &world.till, &made).await?;
    world
        .handle
        .guarded(
            "DELETE pos_offline_key WHERE key = 'made';
             CREATE pos_offline_key SET key = 'made', till = type::record('pos_till', $till),
                 local_code = 'L-made', sale = NONE, created_at = time::now() - 1h;",
        )
        .bind("till", &world.till)
        .run()
        .await?;
    let again = flush(&world.owner, &world.till, &made).await?;
    assert!(again.sales[0].repeated);
    assert_eq!(again.sales[0].sale.row.id, first.sales[0].sale.row.id);

    // Never made: another till window's sale of the same number is not it.
    let mut lost = queued("lost", "2");
    lost.local_code = "L-9".into();
    let mut other = queued("other", "2");
    other.local_code = "L-9".into();
    world
        .handle
        .guarded(
            "CREATE pos_offline_key SET key = 'lost', till = type::record('pos_till', $till),
                 local_code = 'L-9', sale = NONE;",
        )
        .bind("till", &world.till)
        .run()
        .await?;
    let theirs = flush(&world.owner, &world.till, &[other]).await?;
    let ours = flush(&world.owner, &world.till, &[lost]).await?;
    assert!(!ours.sales[0].repeated);
    assert_ne!(ours.sales[0].sale.row.id, theirs.sales[0].sale.row.id);
    Ok(())
}

fn dated(world: &World, key: &str, at: &str) -> OfflineQueue {
    let mut sale = serde_json::to_value(queued(key, "1")).expect("queued sale");
    sale["soldAt"] = at.into();
    serde_json::from_value(serde_json::json!({
        "till": world.till, "sales": [sale], "tillNow": "2027-01-07T22:00:00Z"
    }))
    .expect("queue")
}

fn after_midnight(world: &World) {
    world
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T22:00:00Z").expect("arrival"));
}

#[tokio::test]
async fn sale_day_follows_the_till_across_new_year() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    let ctx = &world.owner;
    let mut batch = dated(&world, "today", "2027-01-07T21:30:00Z");
    batch
        .sales
        .extend(dated(&world, "yesterday", "2027-01-07T20:00:00Z").sales);
    let made = offline::flush(ctx, batch.clone()).await?;
    let row = &made.sales[1].sale.row;
    assert_eq!(row.completed_on.as_deref(), Some("2026-12-31"));
    assert_eq!(
        row.completed_at.expect("sale moment").to_rfc3339(),
        "2026-12-31T20:00:00+00:00"
    );
    assert_eq!(row.code.as_deref(), Some("SAT-2026-0001"));
    assert_eq!(
        made.sales[0].sale.row.code.as_deref(),
        Some("SAT-2027-0001")
    );
    assert_eq!(
        count(
            &world,
            "SELECT id FROM stock_move WHERE moved_on = '2026-12-31' AND qty < 0dec"
        )
        .await?,
        2
    );
    for name in ["books.entry_due", "pos.sale_completed"] {
        assert!(
            count(
                &world,
                &format!(
                    "SELECT id FROM _outbox WHERE name = '{name}' AND payload.day = '2026-12-31'"
                )
            )
            .await?
                > 0
        );
    }
    assert_eq!(
        xlarge_module_pos::counter::day(
            ctx,
            xlarge_module_pos::model::SaleFilter {
                till: None,
                day: None
            }
        )
        .await?
        .gross,
        d("240")
    );
    world
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2027-01-02T22:00:00Z").expect("retry"));
    batch.sales.reverse();
    let again = offline::flush(ctx, batch).await?;
    assert_eq!(again.sales[0].sale.row.code, row.code);
    assert_eq!(again.sales[0].sale.row.completed_on, row.completed_on);
    assert_eq!(completed(&world).await?, 2);
    Ok(())
}

#[tokio::test]
async fn sale_day_explains_unusable_times() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    stock_up(&world, "20").await?;
    world
        .handle
        .conn()
        .query("CREATE type::record('fiscal_period','2026-12') SET state = 'closed'")
        .await?
        .check()?;
    for (reason, at) in [
        ("future", "2027-01-08T00:00:00Z"),
        ("old", "2026-11-01T00:00:00Z"),
        ("closed", "2027-01-07T20:00:00Z"),
        ("missing", ""),
    ] {
        let sale = offline::flush(&world.owner, dated(&world, reason, at)).await?;
        let row = serde_json::to_value(&sale.sales[0]).expect("sale response");
        assert_eq!(row["completedOn"], "2027-01-01");
        assert_eq!(row["dateReason"], reason);
        let note = row["dateNote"].as_str().expect("date explanation");
        assert!(note.contains("2027-01-01") && !note.contains('{'), "{note}");
        if !at.is_empty() {
            assert!(note.contains(&at[..10]), "{note}");
        }
    }
    Ok(())
}

#[tokio::test]
async fn sale_day_adds_a_supplement_to_a_counted_session() -> Result<()> {
    use xlarge_module_pos::{counter, model::Closing};
    let world = ready().await?;
    after_midnight(&world);
    let ctx = &world.owner;
    let row = counter::current_session(ctx, &world.till)
        .await?
        .expect("session")
        .row;
    let id = row.id.clone();
    counter::close_session(
        ctx,
        Closing {
            id: id.clone(),
            version: row.version,
            counted_cash: Decimal::ZERO,
            pin: None,
        },
    )
    .await?;
    let mut batch = dated(&world, "late", "2027-01-07T20:00:00Z");
    batch.sales[0].cash = Some(d("200"));
    batch.sales[0].card = Some(d("60"));
    batch.sales[0].transfer = Some(d("30"));
    for _ in 0..2 {
        offline::flush(ctx, batch.clone()).await?;
    }
    for kind in ["counter.cash", "counter.card", "counter.transfer"] {
        let due = format!(
            "SELECT id FROM _outbox WHERE name = 'books.entry_due'
            AND payload.day = '2026-12-31' AND payload.kind = '{kind}'"
        );
        assert_eq!(count(&world, &due).await?, 1);
    }
    let report = counter::z_report(ctx, &id).await?;
    assert_eq!(report.z.gross, Decimal::ZERO);
    for value in [
        serde_json::to_value(report).expect("Z report"),
        serde_json::to_value(counter::session(ctx, &id).await?).expect("session response"),
    ] {
        assert_eq!(value["lateGross"], serde_json::json!(d("240.00")));
        assert_eq!(value["lateCash"], serde_json::json!(d("150.00")));
        assert_eq!(
            value["correctedDifference"],
            serde_json::json!(d("-150.00"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn sale_day_is_local_to_each_till_and_leaves_a_reservation_alone() -> Result<()> {
    use xlarge_module_pos::{
        counter,
        model::{NewSession, NewTill},
    };
    let world = ready().await?;
    after_midnight(&world);
    let ctx = &world.owner;
    let product: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM product WHERE sku = 'PAPER'")
        .await?
        .take(0)?;
    xlarge_module_stock::delivery::hold(&world.handle, "other", "held", &product[0], None, d("1"))
        .await?;
    let till = counter::add_till(
        &world.handle,
        NewTill {
            name: "Second counter".into(),
            shelf: "STOCK".into(),
            discount_limit: None,
            discount_percent: None,
            discount_product: None,
            sms_template: None,
        },
    )
    .await?
    .id;
    counter::open_session(
        ctx,
        NewSession {
            till: till.clone(),
            opening_cash: None,
            pin: None,
        },
    )
    .await?;
    let first = dated(&world, "first", "2027-01-07T20:00:00Z");
    let mut other = dated(&world, "second", "2027-01-07T20:00:00Z");
    other.till = till;
    let (a, b) = tokio::join!(offline::flush(ctx, first), offline::flush(ctx, other));
    let a = a?;
    let b = b?;
    assert_eq!(
        a.sales[0].sale.row.completed_on.as_deref(),
        Some("2026-12-31")
    );
    assert_eq!(
        b.sales[0].sale.row.completed_on.as_deref(),
        Some("2027-01-01")
    );
    assert_eq!(
        serde_json::to_value(&b.sales[0]).expect("second sale")["dateReason"],
        "session"
    );
    assert_eq!(
        count(&world, "SELECT id FROM stock_reservation WHERE qty = 1dec").await?,
        1
    );
    assert_eq!(completed(&world).await?, 2);
    Ok(())
}

#[tokio::test]
async fn review_stock_on_each_day() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    receive_on(&world, "100", "2027-01-01").await?;
    offline::flush(&world.owner, dated(&world, "stock", "2027-01-07T20:00:00Z")).await?;
    for (day, qty) in [("2026-12-31", "3"), ("2027-01-01", "103")] {
        let rows = xlarge_module_stock::worth::on_day(
            &world.handle,
            day.parse().expect("day"),
            world.owner.timezone(),
        )
        .await?;
        let paper = rows.iter().find(|r| r.sku == "PAPER").expect("paper");
        assert_eq!((paper.qty, paper.value), (d(qty), d(qty) * d("40")));
    }
    Ok(())
}

#[tokio::test]
async fn review_month_closes_after_numbering() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    let batch = dated(&world, "resume", "2027-01-07T20:00:00Z");
    db::stopped_after(
        |body| body.contains("state = 'completing', cash"),
        offline::flush(&world.owner, batch.clone()),
    )
    .await;
    assert_eq!(
        count(
            &world,
            "SELECT id FROM pos_sale WHERE state='completing' AND code='SAT-2026-0001'"
        )
        .await?,
        1
    );
    world
        .handle
        .conn()
        .query("CREATE type::record('fiscal_period','2026-12') SET state = 'closed'")
        .await?
        .check()?;
    let made = offline::flush(&world.owner, batch).await?;
    let row = &made.sales[0].sale.row;
    assert_eq!(row.completed_on.as_deref(), Some("2027-01-01"));
    assert_eq!(row.code.as_deref(), Some("SAT-2026-0001"));
    assert_eq!(row.date_reason.as_deref(), Some("closed"));
    assert_eq!(
        count(
            &world,
            "SELECT id FROM stock_move WHERE moved_on='2027-01-01' AND qty < 0dec"
        )
        .await?,
        2
    );
    Ok(())
}

async fn counted(world: &World, cash: &str) -> Result<String> {
    use xlarge_module_pos::{counter, model::Closing};
    let ctx = &world.owner;
    let row = counter::current_session(ctx, &world.till)
        .await?
        .expect("session")
        .row;
    counter::close_session(
        ctx,
        Closing {
            id: row.id.clone(),
            version: row.version,
            counted_cash: d(cash),
            pin: None,
        },
    )
    .await?;
    Ok(row.id)
}

async fn posted_cash(world: &World) -> Result<(Decimal, Decimal, Decimal)> {
    xlarge_module_accounting::posting::run(&world.owner).await?;
    xlarge_module_accounting::posting::run(&world.owner).await?;
    let entries: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK'")
        .await?
        .take(0)?;
    let mut cash = Decimal::ZERO;
    let mut over = Decimal::ZERO;
    let mut short = Decimal::ZERO;
    for entry in entries {
        for line in xlarge_module_accounting::ledger::entry(&world.handle, &entry)
            .await?
            .lines
        {
            match line.account.as_str() {
                "100" => cash += line.debit - line.credit,
                "397" => over += line.credit - line.debit,
                "197" => short += line.debit - line.credit,
                _ => {}
            }
        }
    }
    Ok((cash, over, short))
}

#[tokio::test]
async fn review_cash_count_is_the_balance() -> Result<()> {
    use xlarge_module_pos::counter;
    for (counted_cash, card, corrected) in
        [("480", "0", "0"), ("0", "0", "-480"), ("180", "120", "-60")]
    {
        let world = ready().await?;
        after_midnight(&world);
        let id = counted(&world, counted_cash).await?;
        xlarge_module_accounting::posting::run(&world.owner).await?;
        for key in ["a", "b"] {
            let mut batch = dated(&world, key, "2027-01-07T20:00:00Z");
            batch.sales[0].card = Some(d(card));
            offline::flush(&world.owner, batch.clone()).await?;
            offline::flush(&world.owner, batch).await?;
        }
        let events: Vec<serde_json::Value> = world
            .handle
            .conn()
            .query(
                "SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'
                AND payload.kind IN ['counter.cash','counter.over','counter.short']",
            )
            .await?
            .take(0)?;
        let mut balance = Decimal::ZERO;
        let mut difference = Decimal::ZERO;
        for event in events {
            let amount = d(event["amount"].as_str().expect("amount"));
            match event["kind"].as_str() {
                Some("counter.cash") => balance += amount,
                Some("counter.short") => difference -= amount,
                _ => difference += amount,
            }
        }
        assert_eq!(balance + difference, d(counted_cash));
        assert_eq!(difference, d(corrected));
        let (cash, over, short) = posted_cash(&world).await?;
        assert_eq!(cash, d(counted_cash));
        assert_eq!(over, Decimal::ZERO);
        assert_eq!(short, -d(corrected));
        assert_eq!(
            counter::z_report(&world.owner, &id).await?.z.difference,
            d(counted_cash)
        );
    }
    Ok(())
}

#[tokio::test]
async fn review_late_sale_can_be_returned() -> Result<()> {
    use xlarge_module_pos::{counter, model::Reversing};
    let world = ready().await?;
    after_midnight(&world);
    let id = counted(&world, "240").await?;
    let made = offline::flush(
        &world.owner,
        dated(&world, "return", "2027-01-07T20:00:00Z"),
    )
    .await?;
    let sale = &made.sales[0].sale;
    assert!(sale.reversible);
    counter::reverse(
        &world.owner,
        Reversing {
            id: sale.row.id.clone(),
            version: sale.row.version,
            reason: "Returned".into(),
        },
    )
    .await?;
    assert_eq!(
        counter::z_report(&world.owner, &id).await?.z.difference,
        d("240")
    );
    Ok(())
}

#[tokio::test]
async fn review_day_shows_its_late_takings() -> Result<()> {
    use xlarge_module_pos::{counter, model::SaleFilter};
    let world = ready().await?;
    after_midnight(&world);
    offline::flush(&world.owner, dated(&world, "late", "2027-01-07T20:00:00Z")).await?;
    let day = counter::day(
        &world.owner,
        SaleFilter {
            day: Some("2026-12-31".into()),
            till: None,
        },
    )
    .await?;
    assert_eq!(
        serde_json::to_value(day).expect("day")["lateGross"],
        serde_json::json!(d("240.00"))
    );
    Ok(())
}

#[tokio::test]
async fn review_a_lot_is_never_guessed_from_the_total() -> Result<()> {
    let world = crate::rules::stocked("TRY", Some("LOT-1".into())).await?;
    after_midnight(&world);
    let batch = dated(&world, "lot", "2027-01-07T20:00:00Z");
    assert_eq!(
        offline::flush(&world.owner, batch)
            .await
            .expect_err("needs a lot")
            .code,
        "stock.lot_required"
    );
    assert_eq!(on_the_shelf(&world.handle).await?, d("5"));
    assert_eq!(completed(&world).await?, 0);
    Ok(())
}

/// What the stock list says of a product, and what the ledger check finds
/// below zero.
async fn shortage(world: &World, sku: &str) -> Result<(String, Vec<String>)> {
    let state = xlarge_module_stock::levels::levels(&world.handle, None, "2026-10-02")
        .await?
        .into_iter()
        .find(|level| level.sku == sku)
        .map_or_else(String::new, |level| level.state);
    let found = xlarge_module_accounting::check::findings(&world.owner)
        .await?
        .into_iter()
        .filter(|finding| finding.kind == "below_zero")
        .map(|finding| {
            assert_eq!(finding.severity, "error");
            finding.reference
        })
        .collect();
    Ok((state, found))
}

/// The goods have left the shop and the money is in the drawer: the sale is
/// recorded, and the shelf is short until somebody enters what came in.
#[tokio::test]
async fn late_sale_of_sold_out_goods_is_recorded_once_and_the_shelf_is_short() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    flush(&world.owner, &world.till, &[queued("last", "4")]).await?;
    assert_eq!(on_the_shelf(&world.handle).await?, Decimal::ZERO);
    assert_eq!(shortage(&world, "PAPER").await?, (String::new(), vec![]));
    let batch = dated(&world, "retry", "2027-01-07T20:00:00Z");
    for repeated in [false, true, true] {
        let sent = offline::flush(&world.owner, batch.clone()).await?;
        assert_eq!(sent.sales[0].repeated, repeated);
        assert_eq!(completed(&world).await?, 2);
        assert_eq!(on_the_shelf(&world.handle).await?, d("-2"));
    }
    assert_eq!(
        shortage(&world, "PAPER").await?,
        ("short".to_string(), vec!["PAPER · STOCK (-2)".to_string()])
    );
    xlarge_module_accounting::check::check(&world.owner).await?;
    assert!(
        count(
            &world,
            "SELECT id FROM notification WHERE code = 'accounting.alert.findings'"
        )
        .await?
            > 0
    );
    stock_up(&world, "5").await?;
    offline::flush(&world.owner, batch).await?;
    assert_eq!(completed(&world).await?, 2);
    assert_eq!(on_the_shelf(&world.handle).await?, d("3"));
    assert_eq!(
        shortage(&world, "PAPER").await?,
        ("none".to_string(), vec![])
    );
    Ok(())
}

/// What a till cannot name is refused with a connection and without one: a
/// batch, a serial number, a shelf that is not there. The sale stays in the
/// queue, and is refused the same way when it is sent again.
#[tokio::test]
async fn late_sale_the_till_cannot_name_stays_in_the_queue() -> Result<()> {
    for what in ["batch", "serial", "shelf"] {
        let world = ready().await?;
        ink(&world).await?;
        clock_at(&world, "2026-12-28T09:00:00Z");
        match what {
            "batch" => {
                xlarge_module_stock::actions::keep_in_batches(
                    &world.handle,
                    xlarge_module_stock::model::KeepingInBatches {
                        sku: "INK".into(),
                        batches: true,
                    },
                )
                .await?;
            }
            "serial" => {
                xlarge_module_stock::actions::keep_by_serial(
                    &world.handle,
                    xlarge_module_stock::model::KeepingBySerial {
                        sku: "INK".into(),
                        serials: true,
                    },
                )
                .await?;
            }
            _ => {
                ink_arrives(&world, "2", "20", "2026-12-28").await?;
            }
        }
        if what == "shelf" {
            rename_shelf(&world, "STOCK", "GONE").await?;
        }
        let online = ink_sold_online(&world, "1").await.expect_err(what).code;
        for _ in 0..2 {
            let late = ink_sent_late(&world, "1", "2026-12-28T08:00:00Z").await;
            assert_eq!(late.expect_err(what).code, online, "{what}");
            assert_eq!(completed(&world).await?, 0, "{what}");
        }
        if what == "shelf" {
            rename_shelf(&world, "GONE", "STOCK").await?;
            ink_sent_late(&world, "1", "2026-12-28T08:00:00Z").await?;
            assert_eq!(
                ink_on(&world, "2026-12-28", "20").await?,
                (d("1"), d("10"), d("10"))
            );
        }
    }
    Ok(())
}
#[tokio::test]
async fn second_handover_touches_the_ledger_month_key() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    let guard = "SELECT id FROM fiscal_period_key WHERE record::id(id)='2026-12'";
    assert_eq!(count(&world, guard).await?, 0);
    offline::flush(&world.owner, dated(&world, "key", "2027-01-07T20:00:00Z")).await?;
    assert_eq!(count(&world, guard).await?, 1);
    Ok(())
}

#[tokio::test]
async fn second_difference_and_its_correction_share_the_close_day() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    counted(&world, "240").await?;
    offline::flush(&world.owner, dated(&world, "count", "2027-01-07T20:00:00Z")).await?;
    let entries = "SELECT id FROM _outbox WHERE name='books.entry_due'
        AND payload.kind='counter.over' AND payload.day='2027-01-01'";
    assert_eq!(count(&world, entries).await?, 2);
    // A second sale reaches the same drawer after January is locked.
    world
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2027-02-02T10:00:00Z").expect("February"));
    world
        .handle
        .conn()
        .query("CREATE type::record('fiscal_period','2027-01') SET state='closed'")
        .await?
        .check()?;
    offline::flush(
        &world.owner,
        dated(&world, "after-close", "2027-01-07T20:00:00Z"),
    )
    .await?;
    assert_eq!(count(&world, entries).await?, 2);
    let short = "SELECT id FROM _outbox WHERE name='books.entry_due'
        AND payload.kind='counter.short' AND payload.day='2027-02-02'";
    assert_eq!(count(&world, short).await?, 1);
    Ok(())
}

#[tokio::test]
async fn second_refund_leaves_only_the_current_drawer() -> Result<()> {
    use xlarge_module_pos::{
        counter,
        model::{NewSession, NewTill, Reversing},
    };
    for (shift, card) in [(2, "0"), (3, "120"), (1, "0"), (2, "240")] {
        let world = ready().await?;
        after_midnight(&world);
        let ctx = &world.owner;
        let cash = d("240") - d(card);
        if shift > 1 {
            counted(&world, &cash.to_string()).await?;
        }
        let mut batch = dated(&world, "returned", "2027-01-07T20:00:00Z");
        batch.sales[0].card = Some(d(card));
        let sale = offline::flush(ctx, batch).await?.sales.remove(0).sale;
        assert_eq!(posted_cash(&world).await?.0, cash);
        for i in 2..=shift {
            world.db.advance_days(1);
            counter::open_session(
                ctx,
                NewSession {
                    till: world.till.clone(),
                    opening_cash: Some(cash),
                    pin: None,
                },
            )
            .await?;
            if i < shift {
                counted(&world, &cash.to_string()).await?;
            }
        }
        let other = counter::add_till(
            &world.handle,
            NewTill {
                name: "Other".into(),
                shelf: "STOCK".into(),
                discount_limit: None,
                discount_percent: None,
                discount_product: None,
                sms_template: None,
            },
        )
        .await?
        .id;
        counter::open_session(
            ctx,
            NewSession {
                till: other.clone(),
                opening_cash: None,
                pin: None,
            },
        )
        .await?;
        counter::reverse(
            ctx,
            Reversing {
                id: sale.row.id,
                version: sale.row.version,
                reason: "Returned".into(),
            },
        )
        .await?;
        assert_eq!(
            counter::current_session(ctx, &other)
                .await?
                .expect("other")
                .cash,
            Decimal::ZERO
        );
        let id = counted(&world, "0").await?;
        let z = counter::z_report(ctx, &id).await?.z;
        assert_eq!(posted_cash(&world).await?.0, Decimal::ZERO);
        assert_eq!(z.expected_cash, Decimal::ZERO);
        assert_eq!(z.difference, Decimal::ZERO);
    }
    Ok(())
}

/// A product of its own, so that the amounts are the test's.
async fn ink(world: &World) -> Result<String> {
    let made = xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "sku": "INK", "name": "Ink", "unit": "PCS"
        }))
        .expect("a product"),
    )
    .await?;
    xlarge_module_sales::actions::set_price(
        &world.owner,
        serde_json::from_value(serde_json::json!({
            "id": format!("product:{}", made.id), "price": "100", "vat": "KDV20"
        }))
        .expect("a price"),
    )
    .await?;
    Ok(made.id)
}

async fn ink_arrives(world: &World, qty: &str, value: &str, day: &str) -> Result<()> {
    xlarge_module_stock::published::receive(
        &world.handle,
        &world.owner.principal().user,
        xlarge_module_stock::published::Receiving {
            sku: "INK".into(),
            lot: None,
            produced_on: None,
            expires_on: None,
            to: "STOCK".into(),
            qty: d(qty),
            unit: None,
            value: d(value),
            reference: "INK-IN".into(),
            rate: None,
            variant: None,
        },
        day,
    )
    .await
}

fn clock_at(world: &World, instant: &str) {
    world
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed(instant).expect("an instant"));
}

/// A sale made with a connection, at the clock's own moment.
async fn ink_sold_online(world: &World, qty: &str) -> Result<()> {
    use xlarge_module_pos::{
        counter,
        model::{NewLine, NewSale, Paying},
    };
    let ctx = &world.owner;
    let draft = counter::open(
        ctx,
        NewSale {
            till: world.till.clone(),
            partner: None,
        },
    )
    .await?;
    let draft = counter::add_line(
        ctx,
        NewLine {
            id: draft.row.id.clone(),
            version: draft.row.version,
            product: "INK".into(),
            qty: d(qty),
            price: None,
        },
    )
    .await?;
    counter::complete(
        ctx,
        Paying {
            id: draft.row.id.clone(),
            version: draft.row.version,
            cash: Some(draft.gross),
            card: None,
            transfer: None,
        },
    )
    .await?;
    Ok(())
}

/// The same sale made without one at `sold`, and sent at the clock's moment.
async fn ink_sent_late(world: &World, qty: &str, sold: &str) -> Result<serde_json::Value> {
    let now = world.owner.now().to_rfc3339();
    let queue = serde_json::from_value(serde_json::json!({
        "till": world.till, "tillNow": now,
        "sales": [{ "key": format!("ink-{sold}"), "localCode": "L-INK", "cash": "1000",
                    "soldAt": sold, "lines": [{ "product": "INK", "qty": qty }] }]
    }))
    .expect("a queue");
    let made = offline::flush(&world.owner, queue).await?.sales.remove(0);
    Ok(serde_json::to_value(made).expect("the answer"))
}

/// What the stock list shows at the end of `day`, and what the stock account
/// holds then: `paid` less every cost of goods told to the books by that day,
/// and what came back of it.
async fn ink_on(world: &World, day: &str, paid: &str) -> Result<(Decimal, Decimal, Decimal)> {
    let rows = xlarge_module_stock::worth::on_day(
        &world.handle,
        day.parse().expect("a day"),
        world.owner.timezone(),
    )
    .await?;
    let (qty, listed) = rows
        .iter()
        .find(|row| row.sku == "INK")
        .map_or((Decimal::ZERO, Decimal::ZERO), |row| (row.qty, row.value));
    let mut costs = world
        .handle
        .conn()
        .query(
            "SELECT VALUE payload.amount FROM _outbox WHERE name = 'books.entry_due'
             AND payload.kind = 'delivery.cost' AND payload.day <= $day;
             SELECT VALUE payload.amount FROM _outbox WHERE name = 'books.entry_due'
             AND payload.kind = 'return.cost' AND payload.day <= $day",
        )
        .bind(("day", day.to_owned()))
        .await?;
    let back: Vec<String> = costs.take(1)?;
    let costs: Vec<String> = costs.take(0)?;
    let out = costs.iter().map(|cost| d(cost)).sum::<Decimal>()
        - back.iter().map(|cost| d(cost)).sum::<Decimal>();
    Ok((
        qty.normalize(),
        listed.round_dp(2).normalize(),
        (d(paid) - out).round_dp(2).normalize(),
    ))
}

/// Ten for 100, four sold, then a bill dated before that sale asks 20 more.
/// A late sale between two others takes nothing of the bill away.
#[tokio::test]
async fn late_sale_keeps_a_bill_entered_between_two_days() -> Result<()> {
    use xlarge_module_stock::value_share::{BilledDifference, BilledReceipt, billed};
    let world = ready().await?;
    let product = ink(&world).await?;
    clock_at(&world, "2026-12-01T09:00:00Z");
    ink_arrives(&world, "10", "100", "2026-12-01").await?;
    clock_at(&world, "2026-12-05T09:00:00Z");
    ink_sold_online(&world, "4").await?;
    clock_at(&world, "2026-12-06T09:00:00Z");
    let bill = billed(
        &world.handle,
        &world.owner.principal().user,
        &BilledDifference {
            bill: "supplier_invoice:ink".into(),
            reference: "INK-BILL".into(),
            company: "the".into(),
            day: "2026-12-03".into(),
            difference: d("20"),
            places: 2,
            receipts: vec![BilledReceipt {
                document: "receipt:ink".into(),
                product,
                variant: None,
                place: "STOCK".into(),
                qty: d("10"),
                value: d("100"),
            }],
        },
    )?;
    let mut write = world.handle.guarded(bill.statement);
    for (key, value) in bill.binds {
        write = write.bind(key, value);
    }
    write.run().await?;
    clock_at(&world, "2026-12-08T09:00:00Z");
    ink_sold_online(&world, "1").await?;
    let late = ink_sent_late(&world, "1", "2026-12-07T09:00:00Z").await?;
    assert_eq!(late["completedOn"], "2026-12-07");
    for (day, qty, value) in [
        ("2026-12-05", "6", "80"),
        ("2026-12-07", "5", "66.67"),
        ("2026-12-08", "4", "53.33"),
    ] {
        assert_eq!(
            ink_on(&world, day, "120").await?,
            (d(qty), d(value), d(value)),
            "{day}"
        );
    }
    Ok(())
}

/// Two worth 20 on the shelf, three sold on 31 December, and the ten that
/// covered them entered on 2 January before the sale arrived.
#[tokio::test]
async fn late_sale_of_goods_entered_afterwards_leaves_list_and_account_equal() -> Result<()> {
    let world = ready().await?;
    ink(&world).await?;
    clock_at(&world, "2026-12-28T09:00:00Z");
    ink_arrives(&world, "2", "20", "2026-12-28").await?;
    clock_at(&world, "2027-01-02T09:00:00Z");
    ink_arrives(&world, "10", "100", "2027-01-02").await?;
    let late = ink_sent_late(&world, "3", "2026-12-31T09:00:00Z").await?;
    assert_eq!(late["completedOn"], "2026-12-31");
    assert_eq!(
        ink_on(&world, "2026-12-31", "20").await?,
        (d("-1"), d("-10"), d("-10"))
    );
    assert_eq!(
        ink_on(&world, "2027-01-02", "120").await?,
        (d("9"), d("90"), d("90"))
    );
    Ok(())
}

/// November holds the receipt and its freight, and is closed. December is
/// open, so a sale of 10 December stays on it and gives no reason.
#[tokio::test]
async fn late_sale_keeps_its_open_day_after_an_earlier_month_closed() -> Result<()> {
    use xlarge_module_stock::landed::{self, At, NewLanded};
    let world = ready().await?;
    ink(&world).await?;
    clock_at(&world, "2026-11-20T09:00:00Z");
    ink_arrives(&world, "10", "100", "2026-11-20").await?;
    let moves: Vec<String> = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM stock_move
             WHERE product.sku = 'INK' AND location.kind = 'internal'",
        )
        .await?
        .take(0)?;
    clock_at(&world, "2026-11-25T09:00:00Z");
    let freight = landed::add(
        &world.handle,
        &world.owner.principal().user,
        "2026-11-25",
        NewLanded {
            code: "FREIGHT-1".into(),
            kind: "freight".into(),
            method: "qty".into(),
            amount: 2_000,
            moves,
            note: None,
        },
    )
    .await?;
    landed::post(
        &world.owner,
        At {
            id: freight.id,
            version: freight.version,
        },
    )
    .await?;
    clock_at(&world, "2026-12-15T09:00:00Z");
    close_month(&world, "2026-11").await?;
    ink_sold_online(&world, "1").await?;
    let late = ink_sent_late(&world, "1", "2026-12-10T09:00:00Z").await?;
    assert_eq!(late["completedOn"], "2026-12-10");
    assert_eq!(late["dateReason"], serde_json::Value::Null);
    assert_eq!(late["dateNote"], serde_json::Value::Null);
    for (day, qty, value) in [
        ("2026-11-30", "10", "120"),
        ("2026-12-10", "9", "108"),
        ("2026-12-15", "8", "96"),
    ] {
        assert_eq!(
            ink_on(&world, day, "120").await?,
            (d(qty), d(value), d(value)),
            "{day}"
        );
    }
    Ok(())
}

async fn close_month(world: &World, month: &str) -> Result<()> {
    xlarge_module_accounting::ledger::close(
        &world.owner,
        xlarge_module_accounting::model::Closing { id: month.into() },
    )
    .await
    .map(|_| ())
}

/// The close has read December as open and is not written yet when the late
/// sale lands. Only one of them may stand on what it read.
#[tokio::test]
async fn late_sale_and_a_month_closing_at_the_same_moment_do_not_both_land() -> Result<()> {
    let world = ready().await?;
    after_midnight(&world);
    let closing = surrealdb::Surreal::clone(world.handle.conn())
        .begin()
        .await?;
    closing
        .query("CREATE type::record('fiscal_period', '2026-12') SET state = 'closed'")
        .await?
        .check()?;
    let first =
        offline::flush(&world.owner, dated(&world, "first", "2027-01-07T20:00:00Z")).await?;
    assert_eq!(
        first.sales[0].sale.row.completed_on.as_deref(),
        Some("2026-12-31")
    );
    assert!(
        closing.commit().await.is_err(),
        "the close stood on a month without the sale"
    );
    assert!(!xlarge_module_accounting::ledger::closed(&world.handle, "2026-12").await?);
    // The close is made again and sees the sale. What comes after it does not
    // enter December.
    close_month(&world, "2026-12").await?;
    let next = offline::flush(&world.owner, dated(&world, "next", "2027-01-07T20:00:00Z")).await?;
    let row = &next.sales[0].sale.row;
    assert_eq!(row.completed_on.as_deref(), Some("2027-01-01"));
    assert_eq!(row.date_reason.as_deref(), Some("closed"));
    Ok(())
}

/// Sold on 31 January, and February is closed when the sale comes in on
/// 1 March. January is open, and still no day of it: February carried its
/// balance. Goods, sale, receipt, books, count and points take 1 March.
#[tokio::test]
async fn late_sale_before_a_closed_month_carries_one_day() -> Result<()> {
    for closes_after_numbering in [false, true] {
        let world = ready().await?;
        ink(&world).await?;
        clock_at(&world, "2027-01-20T09:00:00Z");
        ink_arrives(&world, "10", "100", "2027-01-20").await?;
        clock_at(&world, "2027-01-31T18:00:00Z");
        // The drawer holds the 120 of the sale the server has not seen.
        counted(&world, "120").await?;
        clock_at(&world, "2027-03-01T09:00:00Z");
        let close = "CREATE type::record('fiscal_period', '2027-02') SET state = 'closed'";
        let told = "SELECT VALUE { kind: payload.kind, day: payload.day } FROM _outbox
            WHERE name = 'books.entry_due'
              AND (payload.kind != 'counter.over' OR payload.day != '2027-01-31')";
        if closes_after_numbering {
            let sending = ink_sent_late(&world, "1", "2027-01-31T09:00:00Z");
            db::stopped_after(|body| body.contains("state = 'completing', cash"), sending).await;
        }
        world.handle.conn().query(close).await?.check()?;
        let late = ink_sent_late(&world, "1", "2027-01-31T09:00:00Z").await?;
        assert_eq!(late["completedOn"], "2027-03-01");
        assert_eq!(late["dateReason"], "closed_later");
        let note = late["dateNote"].as_str().expect("a reason");
        assert!(note.contains("a month after the sale"), "{note}");
        let id = late["id"].as_str().expect("an id");
        let moment = xlarge_module_pos::published::offline_moment(&world.owner, id).await?;
        assert_eq!(
            moment.expect("points").date_naive().to_string(),
            "2027-03-01"
        );
        let moved = "SELECT id FROM stock_move WHERE reason = 'issue' AND moved_on = '2027-03-01'";
        assert_eq!(count(&world, moved).await?, 2);
        let told: Vec<serde_json::Value> = world.handle.conn().query(told).await?.take(0)?;
        // The receipt of the goods is the test's own and tells nothing.
        let kinds: Vec<&str> = told.iter().filter_map(|row| row["kind"].as_str()).collect();
        for kind in ["delivery.cost", "counter.cash", "counter.over"] {
            assert!(kinds.contains(&kind), "{kind} in {kinds:?}");
        }
        for row in &told {
            assert_eq!(row["day"], "2027-03-01", "{row}");
        }
        for (day, qty, value) in [("2027-02-28", "10", "100"), ("2027-03-01", "9", "90")] {
            assert_eq!(
                ink_on(&world, day, "100").await?,
                (d(qty), d(value), d(value)),
                "{day}"
            );
        }
    }
    Ok(())
}

/// February is read as open and its close is not written yet when a sale of
/// 31 January lands. The close must be made again, on a balance with the sale.
#[tokio::test]
async fn late_sale_and_a_later_month_closing_at_the_same_moment_do_not_both_land() -> Result<()> {
    let world = ready().await?;
    ink(&world).await?;
    clock_at(&world, "2027-01-20T09:00:00Z");
    ink_arrives(&world, "10", "100", "2027-01-20").await?;
    clock_at(&world, "2027-03-01T09:00:00Z");
    let closing = surrealdb::Surreal::clone(world.handle.conn())
        .begin()
        .await?;
    closing
        .query("CREATE type::record('fiscal_period', '2027-02') SET state = 'closed'")
        .await?
        .check()?;
    let late = ink_sent_late(&world, "1", "2027-01-31T09:00:00Z").await?;
    assert_eq!(late["completedOn"], "2027-01-31");
    assert!(
        closing.commit().await.is_err(),
        "the close stood on a balance without the sale"
    );
    Ok(())
}

/// Two for 20 on the shelf and three sold: one short, worth 10 less than
/// nothing. Undone before the missing goods are entered, the three come back at
/// the 30 they left at. Undone after them, those the dearer goods covered come
/// back at 12: one of the three, or all where the shelf never had any. No sale
/// is left, so the shelf is worth all that was paid.
#[tokio::test]
async fn late_sale_undone_puts_the_goods_back_at_what_they_left_at() -> Result<()> {
    use xlarge_module_pos::{counter, model::Reversing};
    for (held, paid, entered, dearer, short, after) in [
        ("2", "20", "0", "0", ("-1", "-10"), ("2", "20")),
        ("2", "20", "10", "120", ("-1", "-10"), ("12", "140")),
        ("0", "0", "0", "0", ("-3", "0"), ("0", "0")),
        ("0", "0", "10", "120", ("-3", "0"), ("10", "120")),
    ] {
        let world = ready().await?;
        ink(&world).await?;
        clock_at(&world, "2026-12-28T09:00:00Z");
        if held != "0" {
            ink_arrives(&world, held, paid, "2026-12-28").await?;
        }
        clock_at(&world, "2027-01-02T09:00:00Z");
        let late = ink_sent_late(&world, "3", "2026-12-31T09:00:00Z").await?;
        let (qty, value) = (d(short.0), d(short.1));
        assert_eq!(
            ink_on(&world, "2026-12-31", paid).await?,
            (qty, value, value)
        );
        if entered != "0" {
            ink_arrives(&world, entered, dearer, "2027-01-02").await?;
        }
        counter::reverse(
            &world.owner,
            Reversing {
                id: late["id"].as_str().expect("an id").into(),
                version: late["version"].as_i64().expect("a version"),
                reason: "Returned".into(),
            },
        )
        .await?;
        let (qty, value) = (d(after.0), d(after.1));
        let all = (d(paid) + d(dearer)).to_string();
        assert_eq!(
            ink_on(&world, "2027-01-02", &all).await?,
            (qty, value, value),
            "{held} held, {entered} entered"
        );
        assert_eq!(shortage(&world, "INK").await?.1, Vec::<String>::new());
    }
    Ok(())
}
