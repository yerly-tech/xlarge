//! A big workspace and its statements answer inside a deadline.

use rust_decimal::Decimal;
use xlarge_module_accounting::statements::{self, Range};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::test_support::deadline;

use super::reports::ready;

/// A trial balance is a read with a deadline. The old projection asked the
/// database for a reversal and an address once per row, then the handler
/// looked every address up again: one query per entry.
///
/// A short wall-clock bound told a fast Mac from a busy one, not a good read
/// from a bad one, so the seed makes the bad read slow by itself. The journal
/// has no index, so a lookup of it per row scans every entry every time; and
/// reading an address takes about 20 ms, so one per row is several minutes. A
/// read that does neither answers in seconds. A bad query is cut by its own
/// TIMEOUT, the product's; the outer bound catches a bad handler.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_trial_balance_answers_inside_a_deadline_at_scale() -> Result<()> {
    const ENTRIES: usize = 20_000;
    let world = ready().await?;
    // A big table seeded fast, and schemaless: this is a test of the read, not
    // of the write path and its guards, which would cost more than the read
    // it measures. The chart is still the one the fixture sowed. The one
    // person every entry names is slow to read.
    world
        .handle
        .conn()
        .query(
            "REMOVE TABLE journal_entry;
             DEFINE TABLE journal_entry SCHEMALESS;
             REMOVE TABLE app_user;
             DEFINE TABLE app_user SCHEMALESS;
             DEFINE FIELD email ON app_user COMPUTED {
                 LET $slow = crypto::argon2::generate('slow');
                 RETURN IF $slow = NONE THEN NONE ELSE 'slow@example.com' END;
             };
             CREATE app_user:slow;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    for from in (0..ENTRIES).step_by(5_000) {
        let stop = (from + 5_000).min(ENTRIES) - 1;
        world
            .handle
            .conn()
            .query(format!(
                "FOR $n IN {from}..={stop} {{
                     CREATE journal_entry SET
                         number = string::concat(\"YEV-\", <string> $n),
                         day = \"2026-09-15\", period = \"2026-09\",
                         description = \"seeded entry\", source = \"manual\",
                         journal = \"general\", ledger = \"VUK\",
                         company = type::record(\"company\", \"the\"),
                         lines = [{{
                             account: {{ code: \"100\", name: \"Cash\" }},
                             partner: NONE, debit: 1dec, credit: 0dec,
                             note: NONE
                         }}],
                         created_by = \"slow\",
                         created_at = time::now();
                 }};",
            ))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }

    let ctx = world.ctx;
    let range = Range {
        from: Some("2026-09-01".into()),
        to: Some("2026-09-30".into()),
        ..Range::default()
    };
    let read = tokio::spawn(async move { statements::trial_balance(&ctx, range).await });
    let trial = tokio::time::timeout(deadline(60_000), read)
        .await
        .expect("a trial balance must answer inside its deadline")
        .expect("the read task")?;
    assert_eq!(trial.rows.len(), 2, "the account and the total");
    assert_eq!(trial.debit, Decimal::from(ENTRIES as i64));
    Ok(())
}
