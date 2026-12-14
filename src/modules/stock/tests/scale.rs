//! A big workspace's stock value answers inside a deadline.

use chrono::NaiveDate;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::test_support::deadline;

use super::rules::ready;

/// The stock value on a day is a read with a deadline. At five thousand
/// products and sixty thousand priced receipt layers, the old loop scanned
/// every layer once per product and ran past the deadline on the async workers;
/// this test gives the read a short deadline, a simulated stalled step with no
/// network waited on, and expects an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_day_s_worth_answers_inside_a_deadline_at_scale() -> Result<()> {
    const PRODUCTS: usize = 5_000;
    const LAYERS: usize = 60_000;
    let (_db, handle, who) = ready().await?;
    // A big table seeded fast, and schemaless: this is a test of the read, not
    // of the write path's guards, and the guards would cost more than the
    // reading it measures. No product rows are needed: the read names a
    // product by its id and its SKU is allowed to be missing here.
    handle
        .conn()
        .query(
            "REMOVE TABLE stock_move;
             REMOVE TABLE stock_move_cost;
             REMOVE TABLE stock_cost;
             REMOVE TABLE product;
             DEFINE TABLE product SCHEMALESS;
             DEFINE TABLE stock_cost SCHEMALESS;
             DEFINE TABLE stock_move_cost SCHEMALESS;
             DEFINE TABLE stock_move SCHEMALESS;
             DEFINE INDEX stock_move_cost_product ON stock_move_cost FIELDS product, at;
             DEFINE INDEX stock_move_when ON stock_move FIELDS at;
             DEFINE INDEX stock_cost_company_product ON stock_cost FIELDS company, product;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    // One running row and one cost line per product. More is held than every
    // layer carries, so the FIFO report reads every layer for every product:
    // the old loop's work, not a shortcut through it.
    handle
        .conn()
        .query(
            "FOR $n IN 0..=4999 {
                 CREATE type::record('stock_cost', string::concat('w', <string> $n)) SET
                     product = type::record('product', string::concat('w', <string> $n)),
                     company = type::record('company', 'the'),
                     qty = 1000000dec, value = 1000000dec, unvalued = 0dec;
                 CREATE stock_move_cost SET
                     move = type::record('stock_move', string::concat('c', <string> $n)),
                     product = type::record('product', string::concat('w', <string> $n)),
                     company = type::record('company', 'the'),
                     location = type::record('stock_location', 'stock'),
                     reason = 'receipt', qty = 1dec, value = 1dec,
                     on_hand_qty = 1000000dec, on_hand_value = 1000000dec, average = 1dec,
                     unvalued = 0dec, at = time::now(), moved_on = $day;
             };",
        )
        .bind(("day", "2026-09-12"))
        .bind(("who", who.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    // The priced receipt layers, batched so one statement is not the whole
    // table.
    for from in (0..LAYERS).step_by(10_000) {
        let stop = (from + 10_000).min(LAYERS) - 1;
        handle
            .conn()
            .query(format!(
                "FOR $n IN {from}..={stop} {{
                     CREATE stock_move SET
                         product = type::record('product',
                             string::concat('w', <string> ($n % $products))),
                         company = type::record('company', 'the'),
                         location = type::record('stock_location', 'stock'),
                         qty = 1dec, value = 1dec, reason = 'receipt',
                         by = type::record('app_user', $who), moved_on = $day;
                 }};",
            ))
            .bind(("day", "2026-09-12"))
            .bind(("who", who.clone()))
            .bind(("products", PRODUCTS as i64))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }

    let day = NaiveDate::from_ymd_opt(2026, 9, 12).expect("a day");
    let read =
        tokio::spawn(async move { xlarge_module_stock::worth::on_day(&handle, day, "UTC").await });
    let rows = tokio::time::timeout(deadline(2_500), read)
        .await
        .expect("a day's value must answer inside its deadline")
        .expect("the read task")?;
    assert_eq!(rows.len(), PRODUCTS);
    Ok(())
}
