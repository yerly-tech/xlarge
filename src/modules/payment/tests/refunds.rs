//! A refund of an invoice's payment is a document of its own, in dollars: its
//! day, its rate, what it puts back on 120 and what left the bank are stored
//! on its row when it is recorded. The payment's row and its entries are never
//! touched. Every test goes through the real actions and runs the posting
//! twice: the second run posts, reverses and waits for nothing.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_accounting::model::{AccountChange, Closing, Reopening};
use xlarge_module_accounting::{check, ledger, posting};
use xlarge_module_invoice::model::{At, NewPayment, Voiding};
use xlarge_module_invoice::{collections, invoices, published};
use xlarge_module_payment::engine;
use xlarge_platform::clock::Clock;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::Result;

use crate::fx::{World, d, net, row, twice, usd_rate_on, usd_rate_today, world_of};

/// A dollar invoice paid by transfer.
struct Paid {
    world: World,
    transaction: String,
    payment: String,
}

fn payment_input(w: &World, method: &str, amount: Decimal) -> NewPayment {
    NewPayment {
        id: w.invoice.clone(),
        paid_on: w.owner.today().to_string(),
        amount,
        method: method.into(),
        reference: None,
    }
}

async fn profile(w: &World, id: &str, position: i64, account: &str) -> Result<()> {
    posting::update_profile(
        &w.owner,
        posting::ProfileChange {
            id: id.into(),
            position,
            account: account.into(),
            version: None,
        },
    )
    .await?;
    Ok(())
}

async fn november() -> Result<Db> {
    Ok(Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("November")))
}

fn at(world: &World, instant: &str) {
    world
        .owner
        .db()
        .set_clock(Clock::fixed(instant).expect("an instant"));
}

/// An invoice of `price` dollars at `rate`, issued on 20 November and paid that
/// day, `cents` of it, at `paid_at`. Nothing posted yet.
async fn paid(price: &str, rate: &str, cents: i64, paid_at: &str) -> Result<Paid> {
    paid_in(price, rate, cents, paid_at, "TRY").await
}

async fn paid_in(price: &str, rate: &str, cents: i64, paid_at: &str, base: &str) -> Result<Paid> {
    let db = november().await?;
    let world = crate::fx::with_base(&db, price, rate, "USD", base).await?;
    usd_rate_today(&world, paid_at).await?;
    let transaction = begin(&world, "transfer", cents).await?;
    engine::confirm(&world.owner, &transaction).await?;
    let payment = row(&world.handle, &transaction)
        .await?
        .invoice_payment
        .expect("the payment recorded");
    Ok(Paid {
        world,
        transaction,
        payment,
    })
}

/// The invoice above of 10.00 dollars at 41.50, paid whole at 42.00, posted,
/// November closed, and the clock on 10 December with the dollar at 42.50.
async fn paid_in_a_closed_november() -> Result<Paid> {
    let paid = paid("10", "41.5", 1000, "42").await?;
    twice(&paid.world).await?;
    close(&paid.world, "2026-11").await?;
    at(&paid.world, "2026-12-10T09:00:00Z");
    usd_rate_today(&paid.world, "42.5").await?;
    Ok(paid)
}

async fn close(world: &World, month: &str) -> Result<()> {
    ledger::close(&world.owner, Closing { id: month.into() }).await?;
    Ok(())
}

async fn archived(world: &World, code: &str, archived: bool) -> Result<()> {
    let account = ledger::by_code(&world.handle, code)
        .await?
        .expect("in the chart");
    ledger::update_account(
        &world.owner,
        AccountChange {
            id: account.id,
            version: account.version,
            name: None,
            archived: Some(archived),
        },
    )
    .await?;
    Ok(())
}

/// A payment's refund rows, in the order they were recorded.
pub(crate) async fn refunds_of(handle: &Handle, payment: &str) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, created_at FROM invoice_refund
             WHERE payment = type::record('invoice_payment', $id) ORDER BY created_at",
        )
        .bind(("id", payment.to_string()))
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    Ok(rows
        .iter()
        .map(|row| row["id"].as_str().unwrap_or_default().to_string())
        .collect())
}

/// Every VUK entry of a document: its id and its day.
async fn entries(handle: &Handle, document: &str) -> Result<Vec<(String, String)>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE [record::id(id), day] FROM journal_entry
             WHERE document = $document AND (ledger ?? 'VUK') = 'VUK' ORDER BY id",
        )
        .bind(("document", document.to_string()))
        .await?;
    Ok(response.take(0)?)
}

/// The payment's own entries and its exchange difference's.
async fn payment_entries(paid: &Paid) -> Result<Vec<(String, String)>> {
    let mut out = entries(&paid.world.handle, &format!("payment:{}", paid.payment)).await?;
    out.extend(entries(&paid.world.handle, &format!("fx:{}", paid.payment)).await?);
    Ok(out)
}

/// How many entries, of both ledgers, lie in a month.
async fn in_month(handle: &Handle, month: &str) -> Result<usize> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE id FROM journal_entry WHERE period = $month")
        .bind(("month", month.to_string()))
        .await?;
    let rows: Vec<surrealdb::types::RecordId> = response.take(0)?;
    Ok(rows.len())
}

/// What the whole VUK journal leaves on each account, debit less credit.
async fn books(handle: &Handle) -> Result<BTreeMap<String, Decimal>> {
    crate::fx::journal_net(handle, None).await
}

fn on(lines: &[(&str, &str)]) -> BTreeMap<String, Decimal> {
    lines
        .iter()
        .map(|(account, amount)| ((*account).to_string(), d(amount)))
        .collect()
}

/// The invoice as a screen reads it.
async fn shown(world: &World) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(invoices::get(&world.handle, &world.invoice).await?).expect("json"))
}

async fn open(world: &World) -> Result<Decimal> {
    Ok(invoices::get(&world.handle, &world.invoice).await?.open)
}

async fn statement(handle: &Handle, sql: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(sql)
        .bind(("id", id.to_string()))
        .await?
        .check()?;
    Ok(())
}

async fn refused(handle: &Handle, sql: &str, id: &str, code: &str) {
    let err = statement(handle, sql, id).await.expect_err(code);
    assert!(format!("{err:?}").contains(code), "{code}: {err:?}");
}

fn voiding(id: &str, version: i64) -> Voiding {
    Voiding {
        id: id.to_string(),
        version,
        void_reason: Some("Recorded by mistake".into()),
    }
}

/// 4.00 of 10.00 dollars given back at 42.50: 120 gets back 166.00, 170.00
/// leaves the bank, and the 4.00 between them is a loss. The payment's
/// entries stay as they were.
#[tokio::test]
async fn a_part_refund_at_another_rate_is_its_own_entry_and_its_own_difference() -> Result<()> {
    let paid = paid("10", "41.5", 1000, "42").await?;
    twice(&paid.world).await?;
    let before = payment_entries(&paid).await?;
    assert_eq!(before.len(), 2);
    at(&paid.world, "2026-11-25T09:00:00Z");
    usd_rate_today(&paid.world, "42.5").await?;
    let refunded = engine::refund(&paid.world.owner, &paid.transaction, 400).await?;
    assert_eq!(refunded.state, "partly_refunded");
    let ran = twice(&paid.world).await?;
    assert_eq!((ran.posted, ran.reversed), (2, 0), "{ran:?}");
    let own = refunds_of(&paid.world.handle, &paid.payment).await?;
    assert_eq!(own.len(), 1);
    assert_eq!(
        net(&paid.world.handle, &format!("refund:{}", own[0])).await?,
        on(&[("102", "-166"), ("120", "166")])
    );
    assert_eq!(
        net(&paid.world.handle, &format!("fx:{}", own[0])).await?,
        on(&[("102", "-4"), ("656", "4")])
    );
    assert_eq!(payment_entries(&paid).await?, before);
    let books = books(&paid.world.handle).await?;
    assert_eq!(books["102"], d("250"), "420 came in and 170 went out");
    assert_eq!(books["120"], d("166"));
    assert_eq!((books["646"], books["656"]), (d("-5"), d("4")));
    assert_eq!(open(&paid.world).await?, d("4"));
    Ok(())
}

/// Two cents at 41.50 are 83 kurus, paid at 41.80 for 84. One cent back that
/// day puts 41 on 120 and takes 42 from the bank: the kurus of gain and the
/// kurus of loss cancel. The other cent takes the 42 left: 102 is nought.
#[tokio::test]
async fn a_cent_refunded_at_the_payment_s_rate_leaves_no_kurus_of_difference() -> Result<()> {
    let paid = paid("0.02", "41.5", 2, "41.8").await?;
    twice(&paid.world).await?;
    engine::refund(&paid.world.owner, &paid.transaction, 1).await?;
    twice(&paid.world).await?;
    let own = refunds_of(&paid.world.handle, &paid.payment).await?;
    assert_eq!(
        net(&paid.world.handle, &format!("refund:{}", own[0])).await?,
        on(&[("102", "-0.41"), ("120", "0.41")])
    );
    assert_eq!(
        net(&paid.world.handle, &format!("fx:{}", own[0])).await?,
        on(&[("102", "-0.01"), ("656", "0.01")])
    );
    let after = books(&paid.world.handle).await?;
    assert_eq!(after["646"] + after["656"], d("0"), "{after:?}");
    assert_eq!(after["102"], d("0.42"));

    engine::refund(&paid.world.owner, &paid.transaction, 1).await?;
    twice(&paid.world).await?;
    let after = books(&paid.world.handle).await?;
    assert_eq!(after.get("102"), None, "{after:?}");
    assert_eq!(after["120"], d("0.83"));
    Ok(())
}

/// Refunded on 10 December after November closed: the refund and its
/// difference are dated that day, nothing goes into November and nothing
/// waits.
#[tokio::test]
async fn a_refund_after_the_month_closed_is_dated_its_own_day() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    let before = payment_entries(&paid).await?;
    let november = in_month(&paid.world.handle, "2026-11").await?;
    engine::refund(&paid.world.owner, &paid.transaction, 400).await?;
    let own = refunds_of(&paid.world.handle, &paid.payment).await?;
    let found = check::findings(&paid.world.owner).await?;
    assert_eq!(
        found
            .iter()
            .map(|one| (one.document.clone(), one.kind.as_str(), one.day.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (format!("fx:{}", own[0]), "not_posted", "2026-12-10"),
            (format!("refund:{}", own[0]), "not_posted", "2026-12-10"),
        ]
    );
    // The run is a day later; the entries are the refund's day.
    at(&paid.world, "2026-12-11T09:00:00Z");
    let ran = twice(&paid.world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (2, 0, 0),
        "{ran:?}"
    );
    for document in ["refund", "fx"] {
        let written = entries(&paid.world.handle, &format!("{document}:{}", own[0])).await?;
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].1, "2026-12-10", "{document}");
    }
    assert_eq!(payment_entries(&paid).await?, before);
    assert_eq!(in_month(&paid.world.handle, "2026-11").await?, november);
    assert!(check::findings(&paid.world.owner).await?.is_empty());
    Ok(())
}

/// The whole payment given back after its month closed: a refund of 10.00,
/// not a void. The invoice is open again, the payment reads as refunded, it
/// is not voided any more, and it does not hold its invoice's cancelling.
#[tokio::test]
async fn a_full_refund_in_a_closed_month_is_a_refund_and_not_a_void() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    let world = &paid.world;
    let before = payment_entries(&paid).await?;
    let refunded = engine::refund(&world.owner, &paid.transaction, 1000).await?;
    assert_eq!(refunded.state, "refunded");
    let ran = twice(world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (2, 0, 0),
        "{ran:?}"
    );
    let own = refunds_of(&world.handle, &paid.payment).await?;
    assert_eq!(
        net(&world.handle, &format!("refund:{}", own[0])).await?,
        on(&[("102", "-415"), ("120", "415")])
    );
    assert_eq!(
        net(&world.handle, &format!("fx:{}", own[0])).await?,
        on(&[("102", "-10"), ("656", "10")])
    );
    assert_eq!(payment_entries(&paid).await?, before);
    assert_eq!(books(&world.handle).await?["120"], d("415"));

    let invoice = shown(world).await?;
    assert_eq!(open(world).await?, d("10"));
    assert_eq!(invoice["paymentState"], "open");
    assert_eq!(invoice["payments"][0]["live"], true, "not voided");
    assert_eq!(invoice["payments"][0]["state"], "refunded");
    assert_eq!(invoice["payments"][0]["voidable"], false);

    let payment = collections::payment(&world.handle, &paid.payment).await?;
    let err = collections::void_payment(&world.owner, voiding(&payment.id, payment.version))
        .await
        .expect_err("refunded");
    assert_eq!(err.code, "invoice.payment_has_refunds");

    let row = invoices::get(&world.handle, &world.invoice).await?.row;
    let cancelled = invoices::cancel(
        &world.owner,
        At {
            id: row.id,
            version: row.version,
        },
    )
    .await?;
    assert_eq!(cancelled.row.state, "cancelled");
    twice(world).await?;
    let after = books(&world.handle).await?;
    assert_eq!(after.get("120"), None, "{after:?}");
    assert_eq!(after["102"], d("-5"), "420 came in and 425 went out");
    Ok(())
}

/// Rows as an older build wrote them: no stored lira amounts. The import
/// option runs no event, as a restored backup does.
async fn as_an_older_build_wrote_them(world: &World) -> Result<()> {
    statement(
        &world.handle,
        "OPTION IMPORT;
         UPDATE _schema_version:invoice SET version = 35;
         UPDATE invoice SET base_net = NONE, base_vat = NONE, base_owed = NONE;
         UPDATE invoice_payment SET base_settled = NONE, base_cash = NONE, cash_rate = NONE;",
        "",
    )
    .await?;
    xlarge_module_invoice::migrate(&world.handle).await?;
    Ok(())
}

/// What an older build's part refund wrote: the payment lowered, its stored
/// lira gone, and what was given back kept on the transaction alone.
pub(crate) async fn an_older_build_refunded(
    handle: &Handle,
    transaction: &str,
    kurus: i64,
    amount: Decimal,
) -> Result<()> {
    handle
        .conn()
        .query(
            "OPTION IMPORT;
             LET $payment = (SELECT VALUE invoice_payment
                 FROM ONLY type::record('payment_transaction', $id));
             UPDATE type::record('invoice_payment', $payment) SET
                 amount = amount - $amount, version = version + 1,
                 base_settled = NONE, base_cash = NONE, cash_rate = NONE;
             UPDATE type::record('payment_transaction', $id) SET
                 refunded_kurus = $kurus, state = 'partly_refunded', version = version + 1;",
        )
        .bind(("id", transaction.to_string()))
        .bind(("kurus", kurus))
        .bind(("amount", amount))
        .await?
        .check()?;
    xlarge_module_invoice::migrate(handle).await?;
    Ok(())
}

/// A payment an older build recorded and posted is not posted again, and a
/// refund of it after the upgrade is its own document at its own rate.
#[tokio::test]
async fn a_refund_of_a_payment_an_older_build_recorded_leaves_its_entry_alone() -> Result<()> {
    let paid = paid("10", "41.5", 1000, "42").await?;
    as_an_older_build_wrote_them(&paid.world).await?;
    twice(&paid.world).await?;
    let before = payment_entries(&paid).await?;
    close(&paid.world, "2026-11").await?;
    at(&paid.world, "2026-12-10T09:00:00Z");
    let ran = twice(&paid.world).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 0), "{ran:?}");
    usd_rate_today(&paid.world, "42.5").await?;
    engine::refund(&paid.world.owner, &paid.transaction, 400).await?;
    let ran = twice(&paid.world).await?;
    assert_eq!((ran.posted, ran.reversed), (2, 0), "{ran:?}");
    assert_eq!(payment_entries(&paid).await?, before);
    let own = refunds_of(&paid.world.handle, &paid.payment).await?;
    assert_eq!(
        net(&paid.world.handle, &format!("refund:{}", own[0])).await?,
        on(&[("102", "-166"), ("120", "166")])
    );
    // The USD 4 at 42.50 stays outside the receipt-rate total. Returning
    // USD 6 at 42 takes 252, leaving 420 - 170 - 252 on the bank.
    usd_rate_today(&paid.world, "42").await?;
    engine::refund(&paid.world.owner, &paid.transaction, 600).await?;
    twice(&paid.world).await?;
    let after = books(&paid.world.handle).await?;
    assert_eq!(after["102"], d("-2"), "{after:?}");
    assert_eq!(after["646"] + after["656"], d("2"));
    assert_eq!(payment_entries(&paid).await?, before);
    assert_eq!(after["120"], d("415"));
    Ok(())
}

/// A payment an older build lowered to 6.00 before the upgrade, posted at
/// 6.00 already: its entry still says the same, so nothing is written for
/// it. No refund row is made up from what the transaction says was refunded.
#[tokio::test]
async fn a_payment_refunded_before_the_upgrade_and_posted_is_left_alone() -> Result<()> {
    let paid = paid("10", "41.5", 1000, "42").await?;
    let handle = &paid.world.handle;
    twice(&paid.world).await?;
    an_older_build_refunded(handle, &paid.transaction, 400, d("4")).await?;
    let ran = twice(&paid.world).await?;
    assert_eq!((ran.posted, ran.reversed), (2, 2), "{ran:?}");
    let before = payment_entries(&paid).await?;
    close(&paid.world, "2026-11").await?;
    at(&paid.world, "2026-12-10T09:00:00Z");
    xlarge_module_invoice::migrate(handle).await?;
    let ran = twice(&paid.world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 0, 0),
        "{ran:?}"
    );
    assert_eq!(payment_entries(&paid).await?, before);
    assert!(refunds_of(handle, &paid.payment).await?.is_empty());
    assert_eq!(open(&paid.world).await?, d("4"));
    Ok(())
}

/// The same payment, which the run had not caught up with when November
/// closed: its reversal and its entry at 6.00 are written together on the
/// run's day. A second refund, after the upgrade, is capped at what the
/// payment holds now and is a document of its own.
#[tokio::test]
async fn a_payment_refunded_before_the_upgrade_and_not_posted_gets_one_pair() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    let handle = &paid.world.handle;
    let november = in_month(handle, "2026-11").await?;
    an_older_build_refunded(handle, &paid.transaction, 400, d("4")).await?;
    let ran = twice(&paid.world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (2, 2, 0),
        "{ran:?}"
    );
    assert_eq!(in_month(handle, "2026-11").await?, november);
    assert!(refunds_of(handle, &paid.payment).await?.is_empty());
    let payment = format!("payment:{}", paid.payment);
    assert_eq!(
        net(handle, &payment).await?,
        on(&[("102", "249"), ("120", "-249")])
    );
    let before = payment_entries(&paid).await?;

    let err = published::payment_refunded(&paid.world.owner, &paid.payment, d("6.01"))
        .await
        .expect_err("more than the payment holds");
    assert_eq!(err.code, "invoice.refund_more_than_payment");
    let part = engine::refund(&paid.world.owner, &paid.transaction, 200).await?;
    assert_eq!(
        (part.state.as_str(), part.refunded_kurus),
        ("partly_refunded", 600)
    );
    let ran = twice(&paid.world).await?;
    assert_eq!((ran.posted, ran.reversed), (2, 0), "{ran:?}");
    let own = refunds_of(handle, &paid.payment).await?;
    assert_eq!(
        net(handle, &format!("refund:{}", own[0])).await?,
        on(&[("102", "-83"), ("120", "83")])
    );
    assert_eq!(open(&paid.world).await?, d("6"));
    let rest = engine::refund(&paid.world.owner, &paid.transaction, 400).await?;
    assert_eq!(rest.state, "refunded");
    twice(&paid.world).await?;
    assert_eq!(payment_entries(&paid).await?, before);
    assert_eq!(books(handle).await?["120"], d("415"));
    assert_eq!(open(&paid.world).await?, d("10"));
    Ok(())
}

/// A cent of 1,200.00 dollars at 0.4, paid at 0.399996: its share of 120 and
/// its cash are both nought kurus. Nothing is posted, nothing is reversed and
/// nothing waits, and the invoice is open for the cent.
#[tokio::test]
async fn a_refund_worth_no_kurus_posts_nothing_and_never_waits() -> Result<()> {
    let paid = paid("1200", "0.4", 120_000, "0.399996").await?;
    twice(&paid.world).await?;
    close(&paid.world, "2026-11").await?;
    at(&paid.world, "2026-12-10T09:00:00Z");
    engine::refund(&paid.world.owner, &paid.transaction, 1).await?;
    let ran = twice(&paid.world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 0, 0),
        "{ran:?}"
    );
    assert!(check::findings(&paid.world.owner).await?.is_empty());
    assert_eq!(open(&paid.world).await?, d("0.01"));
    assert_eq!(
        refunds_of(&paid.world.handle, &paid.payment).await?.len(),
        1
    );
    Ok(())
}

/// The loss account archived: the refund is posted and its difference is
/// refused by name. With December closed it waits, and once the account is
/// back and the month reopened it is posted on the refund's day.
#[tokio::test]
async fn a_refund_s_refused_difference_is_posted_on_the_refund_s_day_later() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    let world = &paid.world;
    archived(world, "656", true).await?;
    engine::refund(&world.owner, &paid.transaction, 400).await?;
    let own = refunds_of(&world.handle, &paid.payment).await?;
    let fx = format!("fx:{}", own[0]);
    for posted in [1, 0] {
        let ran = posting::run(&world.owner).await?;
        assert_eq!(
            (ran.posted, ran.reversed, ran.waiting),
            (posted, 0, 0),
            "{ran:?}"
        );
        assert_eq!(ran.refused.len(), 1, "{ran:?}");
        assert_eq!(
            (
                ran.refused[0].document.as_str(),
                ran.refused[0].code.as_str(),
                ran.refused[0].account.as_str()
            ),
            (fx.as_str(), "accounting.account_archived", "656")
        );
    }
    close(world, "2026-12").await?;
    at(world, "2027-01-02T09:00:00Z");
    for _ in 0..2 {
        let ran = posting::run(&world.owner).await?;
        assert_eq!(
            (ran.posted, ran.reversed, ran.waiting),
            (0, 0, 1),
            "{ran:?}"
        );
    }
    archived(world, "656", false).await?;
    ledger::reopen(
        &world.owner,
        Reopening {
            id: "2026-12".into(),
            reopen_reason: "The loss account is back".into(),
        },
    )
    .await?;
    let ran = twice(world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    let written = entries(&world.handle, &fx).await?;
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].1, "2026-12-10");
    assert_eq!(
        net(&world.handle, &fx).await?,
        on(&[("102", "-4"), ("656", "4")])
    );
    Ok(())
}

/// The bank's account archived after a refund was posted: the entry still
/// says what the refund comes to, so no run refuses it or posts it again.
#[tokio::test]
async fn a_posted_refund_stays_posted_when_its_account_is_archived() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    engine::refund(&paid.world.owner, &paid.transaction, 400).await?;
    twice(&paid.world).await?;
    archived(&paid.world, "102", true).await?;
    let ran = twice(&paid.world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 0, 0),
        "{ran:?}"
    );
    assert!(check::findings(&paid.world.owner).await?.is_empty());
    Ok(())
}

/// The refund's rate is frozen when it is recorded: one typed later for its
/// day moves nothing posted.
#[tokio::test]
async fn a_rate_typed_after_a_refund_changes_nothing() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    engine::refund(&paid.world.owner, &paid.transaction, 400).await?;
    twice(&paid.world).await?;
    let before = books(&paid.world.handle).await?;
    at(&paid.world, "2026-12-11T09:00:00Z");
    usd_rate_on(&paid.world, "2026-12-10", "44").await?;
    usd_rate_on(&paid.world, "2026-11-20", "44").await?;
    let ran = twice(&paid.world).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 0), "{ran:?}");
    assert_eq!(books(&paid.world.handle).await?, before);
    Ok(())
}

/// 3.33 of 10.00 dollars paid at 41.80 brought 139.20: its share, 138.20, and
/// a lira of difference. Given back whole that day it takes the 139.20, not
/// its own conversion of 139.19, so 102 is nought.
#[tokio::test]
async fn a_payment_given_back_at_its_own_rate_leaves_the_bank_at_zero() -> Result<()> {
    let paid = paid("10", "41.5", 333, "41.8").await?;
    twice(&paid.world).await?;
    engine::refund(&paid.world.owner, &paid.transaction, 333).await?;
    twice(&paid.world).await?;
    let after = books(&paid.world.handle).await?;
    assert_eq!(after.get("102"), None, "{after:?}");
    assert_eq!(after["120"], d("415"));
    assert_eq!(after["646"] + after["656"], d("0"));
    Ok(())
}

/// The invoice rate differs from the receipt rate. Cash rounds to 138.20
/// independently of the 138.19 restored to 120. The next payment closes 120.
#[tokio::test]
async fn a_refund_at_the_invoice_s_rate_converts_independently_and_120_closes_again() -> Result<()>
{
    let paid = paid("10", "41.5", 333, "42").await?;
    let world = &paid.world;
    collections::record_payment(&world.owner, payment_input(world, "transfer", d("6.67"))).await?;
    twice(world).await?;
    at(world, "2026-11-25T09:00:00Z");
    usd_rate_today(world, "41.5").await?;
    engine::refund(&world.owner, &paid.transaction, 333).await?;
    let ran = twice(world).await?;
    assert_eq!((ran.posted, ran.reversed), (2, 0), "{ran:?}");
    let own = refunds_of(&world.handle, &paid.payment).await?;
    // 415.00 less R(415.00 x 667 / 1000) = 276.81.
    assert_eq!(
        net(&world.handle, &format!("refund:{}", own[0])).await?,
        on(&[("102", "-138.19"), ("120", "138.19")])
    );
    assert_eq!(
        net(&world.handle, &format!("fx:{}", own[0])).await?,
        on(&[("102", "-0.01"), ("656", "0.01")])
    );
    collections::record_payment(&world.owner, payment_input(world, "transfer", d("3.33"))).await?;
    twice(world).await?;
    assert_eq!(open(world).await?, d("0"));
    let after = books(&world.handle).await?;
    assert_eq!(after.get("120"), None, "{after:?}");
    Ok(())
}

/// Every place that says what the payment still holds takes the refund off:
/// the database's open amount, the invoice, the payment, the receivables and
/// their aging. The payment's own row says what was received.
#[tokio::test]
async fn every_reader_takes_the_refund_off_what_the_payment_holds() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    let world = &paid.world;
    engine::refund(&world.owner, &paid.transaction, 400).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE owed FROM type::record('invoice', $id)")
        .bind(("id", world.invoice.clone()))
        .await?;
    let owed: Vec<Decimal> = response.take(0)?;
    assert_eq!(owed, vec![d("4")]);

    let invoice = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!((invoice.open, invoice.paid), (d("4"), d("6")));
    assert_eq!(invoice.payment_state, "partly_paid");
    assert_eq!(invoice.payments[0].amount, d("10"), "what was received");
    let payment = shown(world).await?["payments"][0].clone();
    assert_eq!(payment["state"], "partly_refunded");
    for (field, amount) in [("refunded", "4"), ("held", "6")] {
        assert_eq!(
            d(payment[field].as_str().unwrap_or("nothing")),
            d(amount),
            "{field}"
        );
    }

    let listed = collections::receivables(&world.owner, Default::default(), None).await?;
    assert_eq!(listed.rows.len(), 1);
    assert_eq!((listed.rows[0].open, listed.rows[0].paid), (d("4"), d("6")));
    let aging = serde_json::to_value(collections::aging(&world.owner).await?).expect("json");
    assert!(aging.to_string().contains("4.00"), "{aging}");
    Ok(())
}

/// A payment with a refund is neither voided nor out of the way of its
/// invoice's cancelling, and a refund is never changed, deleted or more than
/// the payment holds: by the actions and by a write straight to the database.
#[tokio::test]
async fn the_database_keeps_a_refund_and_the_payment_under_it() -> Result<()> {
    let paid = paid_in_a_closed_november().await?;
    let world = &paid.world;
    engine::refund(&world.owner, &paid.transaction, 400).await?;
    let own = refunds_of(&world.handle, &paid.payment).await?;
    let payment = collections::payment(&world.handle, &paid.payment).await?;
    let err = collections::void_payment(&world.owner, voiding(&payment.id, payment.version))
        .await
        .expect_err("part of it is refunded");
    assert_eq!(err.code, "invoice.payment_has_refunds");
    let err = published::transfer_voided(&world.owner, &payment.id, "bank.match_undone")
        .await
        .expect_err("the bank's undo asks the same");
    assert_eq!(err.code, "invoice.payment_has_refunds");
    refused(
        &world.handle,
        "UPDATE type::record('invoice_payment', $id) SET voided_at = time::now(),
             voided_by = created_by, void_reason = 'x', version = version + 1",
        &paid.payment,
        "invoice.payment_has_refunds",
    )
    .await;
    refused(
        &world.handle,
        "UPDATE type::record('invoice_payment', $id) SET amount = 6dec, version = version + 1",
        &paid.payment,
        "invoice.payment_kept",
    )
    .await;
    for (sql, code) in [
        (
            "UPDATE type::record('invoice_refund', $id) SET base_cash = 1",
            "db.readonly",
        ),
        (
            "DELETE type::record('invoice_refund', $id)",
            "invoice.refund_kept",
        ),
    ] {
        refused(&world.handle, sql, &own[0], code).await;
    }
    refused(
        &world.handle,
        "LET $of = (SELECT invoice, created_by FROM ONLY type::record('invoice_payment', $id));
         CREATE invoice_refund SET payment = type::record('invoice_payment', $id),
             invoice = $of.invoice, amount = 6.01dec, refunded_on = '2026-12-10',
             base_settled = 1, base_cash = 1, created_by = $of.created_by",
        &paid.payment,
        "invoice.refund_more_than_payment",
    )
    .await;

    let row = invoices::get(&world.handle, &world.invoice).await?.row;
    let err = invoices::cancel(
        &world.owner,
        At {
            id: row.id.clone(),
            version: row.version,
        },
    )
    .await
    .expect_err("six dollars are held");
    assert_eq!(err.code, "invoice.has_payments");
    let cancel = "UPDATE type::record('invoice', $id) SET state = 'cancelled',
         version = version + 1";
    refused(&world.handle, cancel, &row.id, "invoice.has_payments").await;
    engine::refund(&world.owner, &paid.transaction, 600).await?;
    statement(&world.handle, cancel, &row.id).await
}

/// A voided payment takes no refund.
#[tokio::test]
async fn a_voided_payment_is_not_refunded() -> Result<()> {
    let paid = paid("10", "41.5", 1000, "42").await?;
    let payment = collections::payment(&paid.world.handle, &paid.payment).await?;
    collections::void_payment(&paid.world.owner, voiding(&payment.id, payment.version)).await?;
    let err = engine::refund(&paid.world.owner, &paid.transaction, 400)
        .await
        .expect_err("voided");
    assert_eq!(err.code, "invoice.already_voided");
    refused(
        &paid.world.handle,
        "LET $of = (SELECT invoice, created_by FROM ONLY type::record('invoice_payment', $id));
         CREATE invoice_refund SET payment = type::record('invoice_payment', $id),
             invoice = $of.invoice, amount = 1dec, refunded_on = '2026-11-20',
             base_settled = 1, base_cash = 1, created_by = $of.created_by",
        &paid.payment,
        "invoice.already_voided",
    )
    .await;
    Ok(())
}

/// Money taken in another currency than the invoice's is not read as the
/// invoice's: the refund is refused by name and writes nothing.
#[tokio::test]
async fn a_refund_in_another_currency_than_the_invoice_s_is_refused() -> Result<()> {
    let paid = paid("10", "41.5", 1000, "42").await?;
    let world = &paid.world;
    statement(
        &world.handle,
        "UPDATE type::record('payment_transaction', $id) SET currency = 'EUR',
             version = version + 1",
        &paid.transaction,
    )
    .await?;
    let err = engine::refund(&world.owner, &paid.transaction, 400)
        .await
        .expect_err("euros against dollars");
    assert_eq!(err.code, "payment.refund_currency");
    let said = format!("{err:?}");
    assert!(said.contains("EUR") && said.contains("USD"), "{said}");
    assert_eq!(row(&world.handle, &paid.transaction).await?.state, "done");
    assert!(refunds_of(&world.handle, &paid.payment).await?.is_empty());
    assert_eq!(open(world).await?, d("0"));
    Ok(())
}

/// No rate on or before the refund's day: refused, naming the currency and
/// the day, and nothing is written.
#[tokio::test]
async fn a_refund_with_no_rate_for_its_day_is_refused_by_currency_and_day() -> Result<()> {
    let paid = paid("10", "41.5", 1000, "42").await?;
    let world = &paid.world;
    statement(&world.handle, "OPTION IMPORT; DELETE exchange_rate;", "").await?;
    let err = engine::refund(&world.owner, &paid.transaction, 400)
        .await
        .expect_err("no dollar rate");
    assert_eq!(err.code, "invoice.no_rate_for_the_day");
    let said = format!("{err:?}");
    assert!(
        said.contains("USD") && said.contains("2026-11-20"),
        "{said}"
    );
    assert_eq!(row(&world.handle, &paid.transaction).await?.state, "done");
    assert!(refunds_of(&world.handle, &paid.payment).await?.is_empty());
    Ok(())
}

/// A refund worked out against the invoice as it was, run after a payment
/// moved it, is refused as stale: two never take the same kurus.
#[tokio::test]
async fn a_refund_worked_out_before_a_payment_landed_is_refused_as_stale() -> Result<()> {
    let paid = paid("10", "41.5", 333, "42").await?;
    let world = &paid.world;
    let written = published::payment_refunded(&world.owner, &paid.payment, d("1")).await?;
    collections::record_payment(&world.owner, payment_input(world, "transfer", d("1"))).await?;
    let ran = world
        .handle
        .guarded(written.statement)
        .bind("xl_open", true)
        .bind("xl_companies", json!([]))
        .bind(written.bind, written.values)
        .run()
        .await;
    let err = match ran {
        Ok(_) => panic!("the invoice moved, and the refund was written"),
        Err(err) => err,
    };
    assert_eq!(err.code, "invoice.stale");
    assert!(refunds_of(&world.handle, &paid.payment).await?.is_empty());
    Ok(())
}

/// A payment lands between a refund's reading and its write: the refund is
/// worked out again against the invoice as it stands, so both are recorded,
/// neither takes the other's kurus, and 120 is what is open.
#[tokio::test]
async fn a_refund_a_payment_overtook_is_worked_out_again() -> Result<()> {
    struct Hold;
    impl Drop for Hold {
        fn drop(&mut self) {
            engine::overlap_for_test(false);
        }
    }
    let paid = paid("10", "41.5", 333, "42").await?;
    let world = &paid.world;
    let _hold = Hold;
    engine::overlap_for_test(true);
    for _ in 0..5 {
        let (refunded, landed) = tokio::join!(
            engine::refund(&world.owner, &paid.transaction, 7),
            collections::record_payment(&world.owner, payment_input(world, "transfer", d("0.13"))),
        );
        refunded?;
        landed?;
    }
    engine::overlap_for_test(false);
    twice(world).await?;
    // 10.00 less 3.33 and 0.65, and 0.35 back: 6.37 open. 120 holds 415.00
    // less R(415.00 x 363 / 1000) = 150.65.
    assert_eq!(open(world).await?, d("6.37"));
    assert_eq!(books(&world.handle).await?["120"], d("264.35"));
    Ok(())
}

use xlarge_module_invoice::{
    model::{NewReturn, NewReturnLine},
    notes,
};

async fn note(world: &World, net: Decimal, debit: bool) -> Result<String> {
    let input = notes::NewNote {
        invoice: world.invoice.clone(),
        id: None,
        lines: vec![notes::NewNoteLine { position: 1, net }],
        note: None,
        day: None,
        credit_note: None,
    };
    let note = if debit {
        notes::debit_note(&world.owner, input).await?
    } else {
        notes::credit_note(&world.owner, input).await?
    };
    Ok(note.id)
}

async fn returned(world: &World, qty: &str) -> Result<Voiding> {
    let back = collections::start_return(
        &world.owner,
        NewReturn {
            id: world.invoice.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: world.owner.today().to_string(),
            note: None,
        },
    )
    .await?;
    let id = back.row.id;
    collections::add_return_line(
        &world.owner,
        NewReturnLine {
            id: id.clone(),
            position: 1,
            qty: d(qty),
        },
    )
    .await?;
    Ok(voiding(
        &id,
        collections::get_return(&world.handle, &id)
            .await?
            .row
            .version,
    ))
}

async fn cancel(world: &World) -> Result<()> {
    let row = invoices::get(&world.handle, &world.invoice).await?.row;
    invoices::cancel(
        &world.owner,
        At {
            id: row.id,
            version: row.version,
        },
    )
    .await?;
    Ok(())
}

async fn begin(w: &World, provider: &str, cents: i64) -> Result<String> {
    Ok(
        engine::begin(&w.owner, provider, "invoice", &w.invoice, cents, "USD")
            .await?
            .id,
    )
}

async fn pending(provider: &str) -> Result<(World, String)> {
    let db = november().await?;
    let world = world_of(&db, "17", "41.50").await?;
    usd_rate_today(&world, "41.50").await?;
    let id = begin(&world, provider, 1700).await?;
    Ok((world, id))
}

async fn interrupted(provider: &str) -> Result<(World, String)> {
    let (world, id) = pending(provider).await?;
    engine::stop_once_for_test(&id, engine::Stop::AfterFee);
    let result = if provider == "transfer" {
        engine::confirm(&world.owner, &id).await
    } else {
        engine::collect(&world.owner, &id).await
    };
    assert_eq!(result.expect_err("refused").code, "payment.stale");
    assert!(row(&world.handle, &id).await?.invoice_payment.is_none());
    Ok((world, id))
}

#[tokio::test]
async fn interrupted_transfer_records_both_sides_before_retry() -> Result<()> {
    let (w, id) = interrupted("transfer").await?;
    engine::refund(&w.owner, &id, 425).await?;
    let _ = engine::confirm(&w.owner, &id).await;
    assert_eq!(open(&w).await?, d("4.25"));
    assert_eq!(
        invoices::get(&w.handle, &w.invoice).await?.payments.len(),
        1
    );
    let payment = row(&w.handle, &id)
        .await?
        .invoice_payment
        .expect("recorded payment");
    assert_eq!(refunds_of(&w.handle, &payment).await?.len(), 1);
    Ok(())
}

#[test]
fn interrupted_demo_redelivery_races_a_refund() -> Result<()> {
    let _hold = crate::pay::hold_demo_script();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(interrupted_demo_redelivery_races_a_refund_case())
}

async fn interrupted_demo_redelivery_races_a_refund_case() -> Result<()> {
    let (w, id) = interrupted("demo").await?;
    let (finish, refund) = tokio::join!(
        engine::collect(&w.owner, &id),
        engine::refund(&w.owner, &id, 425)
    );
    finish?;
    refund?;
    let payment = row(&w.handle, &id)
        .await?
        .invoice_payment
        .expect("recorded payment");
    assert_eq!(refunds_of(&w.handle, &payment).await?.len(), 1);
    assert_eq!(open(&w).await?, d("4.25"));
    assert_eq!(
        invoices::get(&w.handle, &w.invoice).await?.payments.len(),
        1
    );
    Ok(())
}

#[tokio::test]
async fn interrupted_transfer_checks_currency_before_recording() -> Result<()> {
    let (w, id) = interrupted("transfer").await?;
    statement(
        &w.handle,
        "UPDATE type::record('payment_transaction',$id) SET currency = 'EUR', version += 1",
        &id,
    )
    .await?;
    assert_eq!(
        engine::refund(&w.owner, &id, 425)
            .await
            .expect_err("refused")
            .code,
        "payment.refund_currency"
    );
    assert_eq!(open(&w).await?, d("17"));
    Ok(())
}

#[tokio::test]
async fn interrupted_transfer_larger_than_the_balance_can_be_returned() -> Result<()> {
    let (w, id) = interrupted("transfer").await?;
    collections::record_payment(&w.owner, payment_input(&w, "cash", d("10"))).await?;
    let part = engine::refund(&w.owner, &id, 425).await?;
    assert_eq!(
        part.unrecorded.as_deref(),
        Some("invoice.pays_more_than_open")
    );
    assert_eq!(part.refunded_kurus, 425);
    let _ = engine::confirm(&w.owner, &id).await;
    assert_eq!(engine::refund(&w.owner, &id, 1275).await?.state, "refunded");
    assert!(row(&w.handle, &id).await?.invoice_payment.is_none());
    assert_eq!(open(&w).await?, d("7"));
    Ok(())
}

#[tokio::test]
async fn unlinked_partial_refund_without_a_reason_stays_untouched() -> Result<()> {
    let (w, id) = interrupted("transfer").await?;
    statement(
        &w.handle,
        "UPDATE type::record('payment_transaction', $id) SET
        state = 'partly_refunded', refunded_kurus = 425, version += 1",
        &id,
    )
    .await?;
    let before = transaction_snapshot(&w, &id).await?;
    assert_eq!(
        engine::refund(&w.owner, &id, 425)
            .await
            .expect_err("refused")
            .code,
        "payment.refund_unrecorded"
    );
    assert_eq!(before, transaction_snapshot(&w, &id).await?);
    Ok(())
}

#[tokio::test]
async fn refused_transfer_after_cash_or_credit_is_returned_in_full() -> Result<()> {
    for credit in [false, true] {
        let (w, id) = pending("transfer").await?;
        if credit {
            note(&w, d("5"), false).await?;
        } else {
            collections::record_payment(&w.owner, payment_input(&w, "cash", d("10"))).await?;
        }
        let before = shown(&w).await?;
        let done = engine::confirm(&w.owner, &id).await?;
        assert_eq!(
            done.unrecorded.as_deref(),
            Some("invoice.pays_more_than_open")
        );
        assert_eq!(engine::refund(&w.owner, &id, 1700).await?.state, "refunded");
        let _ = engine::confirm(&w.owner, &id).await;
        assert!(row(&w.handle, &id).await?.invoice_payment.is_none());
        assert_eq!(shown(&w).await?, before);
    }
    Ok(())
}

#[tokio::test]
async fn sale_cancelled_after_voiding_the_return_clears_receivable_and_fx() -> Result<()> {
    let p = paid("0.02", "41.50", 1, "42.50").await?;
    let w = &p.world;
    twice(w).await?;
    let back = returned(w, "0.5").await?;
    twice(w).await?;
    engine::refund(&w.owner, &p.transaction, 1).await?;
    twice(w).await?;
    let fx = format!("fx:void_return:{}", back.id);
    collections::void_return(&w.owner, back).await?;
    twice(w).await?;
    at(w, "2026-12-10T09:00:00Z");
    cancel(w).await?;
    at(w, "2026-12-11T09:00:00Z");
    twice(w).await?;
    let b = books(&w.handle).await?;
    assert!(!b.contains_key("120") && !b.contains_key("102"), "{b:?}");
    assert_eq!(b["646"] + b["656"], Decimal::ZERO);
    // The void already cleared the difference.
    assert_eq!(entries(&w.handle, &fx).await?[0].1, "2026-11-20");
    assert!(
        entries(&w.handle, &format!("fx:cancel:{}", w.invoice))
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_cent_of_credit_after_a_refund_needs_no_closing_gain() -> Result<()> {
    let p = paid("0.02", "41.30", 2, "42.30").await?;
    let w = &p.world;
    twice(w).await?;
    note(w, d("0.02"), false).await?;
    twice(w).await?;
    engine::refund(&w.owner, &p.transaction, 1).await?;
    twice(w).await?;
    // One cent at 41.30, even though two cents rounded to 83 kurus.
    assert_eq!(books(&w.handle).await?["120"], d("-0.41"));
    let id = note(w, d("0.01"), true).await?;
    twice(w).await?;
    assert_eq!(open(w).await?, Decimal::ZERO);
    assert!(!books(&w.handle).await?.contains_key("120"));
    assert!(
        entries(&w.handle, &format!("fx:note:{id}"))
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn final_debit_clears_the_last_kurus_once() -> Result<()> {
    let p = paid("0.03", "41.30", 3, "42.30").await?;
    let w = &p.world;
    twice(w).await?;
    note(w, d("0.03"), false).await?;
    twice(w).await?;
    engine::refund(&w.owner, &p.transaction, 1).await?;
    twice(w).await?;
    // Two cents of credit round to 83 kurus. Each debit rounds to 41.
    assert_eq!(books(&w.handle).await?["120"], d("-0.83"));
    note(w, d("0.01"), true).await?;
    twice(w).await?;
    assert_eq!(books(&w.handle).await?["120"], d("-0.42"));
    let id = note(w, d("0.01"), true).await?;
    at(w, "2026-12-11T09:00:00Z");
    twice(w).await?;
    assert_eq!(open(w).await?, Decimal::ZERO);
    assert!(!books(&w.handle).await?.contains_key("120"));
    assert_eq!(
        entries(&w.handle, &format!("fx:note:{id}")).await?[0].1,
        "2026-11-20"
    );
    note(w, d("0.01"), true).await?;
    twice(w).await?;
    assert_eq!(books(&w.handle).await?["120"], d("0.41"));
    Ok(())
}

#[test]
fn configured_card_account_carries_the_difference_across_close() -> Result<()> {
    let _hold = crate::pay::hold_demo_script();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(configured_card_account_carries_the_difference_across_close_case())
}

async fn configured_card_account_carries_the_difference_across_close_case() -> Result<()> {
    for rate in ["41.50", "41.75"] {
        let db = november().await?;
        let w = world_of(&db, "10", "41.50").await?;
        profile(&w, "payment.card", 1, "108").await?;
        usd_rate_today(&w, rate).await?;
        twice(&w).await?;
        let id = begin(&w, "demo", 1000).await?;
        engine::collect(&w.owner, &id).await?;
        twice(&w).await?;
        let received = d(rate) * d("10");
        assert_eq!(books(&w.handle).await?["108"], received);
        close(&w, "2026-11").await?;
        at(&w, "2026-12-10T09:00:00Z");
        usd_rate_today(&w, "42").await?;
        engine::refund(&w.owner, &id, 1000).await?;
        twice(&w).await?;
        cancel(&w).await?;
        twice(&w).await?;
        let b = books(&w.handle).await?;
        assert_eq!(b.get("108"), Some(&(received - d("420"))), "{b:?}");
        assert!(!b.contains_key("102"));
        assert_eq!(b["656"], d("5"));
    }
    Ok(())
}

async fn transaction_snapshot(w: &World, id: &str) -> Result<serde_json::Value> {
    let mut response = w
        .handle
        .conn()
        .query(
            "SELECT state, version, refunded_kurus, invoice_payment, unrecorded, fee_posted
                FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.to_string()))
        .await?;
    Ok(response
        .take::<Option<serde_json::Value>>(0)?
        .expect("the transaction"))
}

#[tokio::test]
async fn legacy_void_reports_zero_with_or_without_an_earlier_posting() -> Result<()> {
    use xlarge_platform::reportable::{Catalog, SourceSchema};
    let manifest =
        xlarge_platform::ModuleManifest::parse(include_str!("../../invoice/module.toml"))
            .expect("invoice report source");
    let catalog = Catalog::read(&[SourceSchema {
        manifest: &manifest,
        schema: vec![
            include_str!("../../invoice/schema.surql"),
            include_str!("../../invoice/extends.surql"),
        ],
    }])
    .expect("invoice report source");
    for posted in [false, true] {
        let p = paid("17", "41.50", 1300, "41.50").await?;
        let w = &p.world;
        if posted {
            twice(w).await?;
        }
        // Restore the shape of a full refund written by schema 35, with
        // no computed fields. Reinstall the current definitions over it.
        statement(
            &w.handle,
            "REMOVE FIELD held ON invoice_payment;
             REMOVE FIELD refunded ON invoice_payment;
             UPDATE _schema_version:invoice SET version = 35;
             UPDATE type::record('invoice_payment', $id) SET voided_at = time::now(),
                 voided_by = created_by, void_reason = 'Refund', version += 1;
             UPDATE payment_transaction SET state = 'refunded', refunded_kurus = amount_kurus,
                 version += 1;",
            &p.payment,
        )
        .await?;
        xlarge_module_invoice::migrate(&w.handle).await?;
        twice(w).await?;
        assert_eq!(open(w).await?, d("17"));
        assert!(refunds_of(&w.handle, &p.payment).await?.is_empty());
        let plan = catalog.plan(
            w.owner.role(),
            &|_| true,
            &w.owner.today(),
            json!({"source":"payments","measures":[{"fn":"sum","field":"amount"}]}),
        )?;
        let result = plan.run(&w.owner).await?;
        assert_eq!(
            d(&result[0]["sum_amount"].to_string().replace('"', "")),
            Decimal::ZERO
        );
    }
    Ok(())
}

// Generate valid interleavings of a credit and return with partial and final
// refunds. Each prefix can be posted independently. Keep the journal lines
// already seen, including those of entries subsequently reversed.
#[derive(Default)]
struct Journal(BTreeMap<String, serde_json::Value>);

impl Journal {
    async fn check(&mut self, w: &World, returned_all: bool) -> Result<()> {
        twice(w).await?;
        let mut response = w
            .handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM journal_entry")
            .await?;
        let ids: Vec<String> = response.take(0)?;
        assert!(self.0.keys().all(|id| ids.contains(id)));
        for id in ids {
            let entry = ledger::entry(&w.handle, &id).await?;
            assert_eq!(entry.debit, entry.credit);
            let original = json!([entry.day, entry.posting, entry.lines]);
            if let Some(previous) = self.0.insert(id, original.clone()) {
                assert_eq!(previous, original);
            }
        }
        let invoice = invoices::get(&w.handle, &w.invoice).await?;
        let b = books(&w.handle).await?;
        if invoice.row.state == "cancelled" || (invoice.open.is_zero() && invoice.credit.is_zero())
        {
            assert!(!b.contains_key("120"), "{b:?}");
        }
        if returned_all {
            assert!(!b.contains_key("102"), "{b:?}");
        }
        Ok(())
    }
}

#[tokio::test]
async fn settlement_properties_with_two_payments_and_a_void() -> Result<()> {
    for void in [true, false] {
        let p = paid("0.02", "41.50", 1, "41.50").await?;
        let w = &p.world;
        let mut journal = Journal::default();
        journal.check(w, false).await?;
        usd_rate_today(w, "42.50").await?;
        let second =
            collections::record_payment(&w.owner, payment_input(w, "cash", d("0.01"))).await?;
        journal.check(w, false).await?;
        if void {
            note(w, d("0.01"), false).await?;
            journal.check(w, false).await?;
            collections::void_payment(&w.owner, voiding(&second.id, second.version)).await?;
            journal.check(w, false).await?;
        } else {
            usd_rate_today(w, "41.50").await?;
            engine::refund(&w.owner, &p.transaction, 1).await?;
            journal.check(w, true).await?;
            usd_rate_today(w, "42.50").await?;
            let written = published::payment_refunded(&w.owner, &second.id, d("0.01")).await?;
            w.handle
                .guarded(written.statement)
                .bind("xl_open", true)
                .bind("xl_companies", json!([]))
                .bind(written.bind, written.values)
                .run()
                .await?;
            journal.check(w, true).await?;
            cancel(w).await?;
            journal.check(w, true).await?;
            let b = books(&w.handle).await?;
            assert!(!b.contains_key("100"), "{b:?}");
            assert_eq!(
                b.get("646").copied().unwrap_or_default()
                    + b.get("656").copied().unwrap_or_default(),
                Decimal::ZERO
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn interrupted_busy_refund_retries_only_the_guarded_write_and_only_three_times() -> Result<()>
{
    let p = paid("10", "41.5", 333, "42").await?;
    for attempts in [3, 2] {
        for _ in 0..attempts {
            engine::stop_once_for_test(&p.transaction, engine::Stop::RefundBusy);
        }
        let result = engine::refund(&p.world.owner, &p.transaction, 7).await;
        if attempts == 3 {
            assert_eq!(result.expect_err("refused").code, "db.busy");
            assert!(refunds_of(&p.world.handle, &p.payment).await?.is_empty());
        } else {
            assert_eq!(result?.refunded_kurus, 7);
            assert_eq!(refunds_of(&p.world.handle, &p.payment).await?.len(), 1);
        }
    }
    Ok(())
}

mod sequences;

async fn refused_transfer(cancelled: bool) -> Result<()> {
    let (w, id) = pending("transfer").await?;
    let reason = if cancelled {
        cancel(&w).await?;
        "invoice.not_issued"
    } else {
        collections::record_payment(&w.owner, payment_input(&w, "cash", d("17"))).await?;
        "invoice.pays_more_than_open"
    };
    let done = engine::confirm(&w.owner, &id).await?;
    assert_eq!(done.state, "done");
    assert_eq!(done.unrecorded.as_deref(), Some(reason));
    let before = shown(&w).await?;
    let refunded = engine::refund(&w.owner, &id, 1700).await?;
    assert_eq!(refunded.state, "refunded");
    assert_eq!(refunded.refunded_kurus, 1700);
    let _ = engine::confirm(&w.owner, &id).await;
    assert!(row(&w.handle, &id).await?.invoice_payment.is_none());
    assert_eq!(shown(&w).await?, before);
    let mut response = w
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM invoice_refund")
        .await?;
    let rows: Vec<String> = response.take(0)?;
    assert!(rows.is_empty());
    Ok(())
}

#[tokio::test]
async fn review_refund_after_cancellation() -> Result<()> {
    refused_transfer(true).await
}

#[tokio::test]
async fn review_refund_after_cash_payment() -> Result<()> {
    refused_transfer(false).await
}

#[tokio::test]
async fn review_refund_order_keeps_the_same_bank_and_loss() -> Result<()> {
    let mut balances = Vec::new();
    for refunds in [[(9000, "40"), (1000, "30")], [(1000, "30"), (9000, "40")]] {
        let paid = paid("100", "30", 10000, "30").await?;
        let w = &paid.world;
        twice(w).await?;
        for ((amount, rate), day) in refunds
            .into_iter()
            .zip(["2026-11-21T09:00:00Z", "2026-11-22T09:00:00Z"])
        {
            at(w, day);
            usd_rate_today(w, rate).await?;
            engine::refund(&w.owner, &paid.transaction, amount).await?;
            twice(w).await?;
        }
        balances.push(balances_of(w).await?);
    }
    assert_eq!(balances, vec![(d("3000"), d("-900"), d("900")); 2]);
    Ok(())
}

async fn standing_receipt(legacy: bool, first: i64) -> Result<()> {
    let p = paid("10", "41.50", 1000, "42").await?;
    let w = &p.world;
    if legacy {
        an_older_build_refunded(&w.handle, &p.transaction, 400, d("4")).await?;
    }
    twice(w).await?;
    let before = payment_entries(&p).await?;
    assert_eq!(before.len(), 2);
    if first > 0 {
        engine::refund(&w.owner, &p.transaction, first).await?;
        twice(w).await?;
    }
    close(w, "2026-11").await?;
    at(w, "2026-12-10T09:00:00Z");
    if legacy {
        usd_rate_on(w, "2026-11-20", "43").await?;
    } else {
        profile(w, "payment.transfer", 1, "100").await?;
    }
    usd_rate_today(w, "42").await?;
    let rest = if legacy { 600 } else { 1000 };
    engine::refund(&w.owner, &p.transaction, rest - first).await?;
    let ran = twice(w).await?;
    assert_eq!(ran.reversed, 0, "{ran:?}");
    assert_eq!(payment_entries(&p).await?, before);
    cancel(w).await?;
    twice(w).await?;
    let b = books(&w.handle).await?;
    assert!(!b.contains_key("102") && !b.contains_key("100"), "{b:?}");
    assert_eq!(b["646"] + b["656"], Decimal::ZERO);
    Ok(())
}

#[tokio::test]
async fn standing_receipt_after_profile_change() -> Result<()> {
    standing_receipt(false, 0).await
}
#[tokio::test]
async fn standing_receipt_across_profile_change() -> Result<()> {
    standing_receipt(false, 400).await
}
#[tokio::test]
async fn standing_receipt_after_rate_correction() -> Result<()> {
    standing_receipt(true, 0).await
}
#[tokio::test]
async fn standing_receipt_across_rate_correction() -> Result<()> {
    standing_receipt(true, 200).await
}

#[tokio::test]
async fn closing_difference_follows_the_issued_receivable() -> Result<()> {
    let p = paid("0.02", "41.50", 1, "42.50").await?;
    let w = &p.world;
    for (id, position) in [
        ("sale.home", 1),
        ("payment.transfer", 2),
        ("return.slip", 3),
    ] {
        profile(w, id, position, "127").await?;
    }
    twice(w).await?;
    let back = returned(w, "0.5").await?;
    twice(w).await?;
    engine::refund(&w.owner, &p.transaction, 1).await?;
    twice(w).await?;
    collections::void_return(&w.owner, back).await?;
    twice(w).await?;
    cancel(w).await?;
    twice(w).await?;
    let b = books(&w.handle).await?;
    assert!(!b.contains_key("120") && !b.contains_key("127"), "{b:?}");
    Ok(())
}

#[tokio::test]
async fn upgraded_payment_retries_missing_gain() -> Result<()> {
    let p = paid("10", "41.50", 1000, "42").await?;
    let w = &p.world;
    as_an_older_build_wrote_them(w).await?;
    archived(w, "646", true).await?;
    for _ in 0..2 {
        assert_eq!(posting::run(&w.owner).await?.refused.len(), 1);
    }
    archived(w, "646", false).await?;
    twice(w).await?;
    assert_eq!(books(&w.handle).await?["102"], d("420"));
    engine::refund(&w.owner, &p.transaction, 1000).await?;
    cancel(w).await?;
    twice(w).await?;
    assert_eq!(balances_of(w).await?, (d("0"), d("0"), d("0")));
    Ok(())
}

async fn balances_of(w: &World) -> Result<(Decimal, Decimal, Decimal)> {
    let b = books(&w.handle).await?;
    let get = |a: &str| b.get(a).copied().unwrap_or_default();
    Ok((get("120"), get("102"), get("646") + get("656")))
}

#[tokio::test]
async fn upgraded_payment_split_cash() -> Result<()> {
    for (base, places, parts, rate, settled, cash) in [
        ("TRY", 2, 3, "41.80", 13820, 13919),
        ("TRY", 2, 9, "41.7777", 41459, 41736),
        ("JPY", 0, 9, "41.7777", 415, 417),
        ("KWD", 3, 9, "41.7777", 414585, 417359),
    ] {
        let old = paid_in("10", "41.50", 111 * parts, rate, base).await?;
        let new = paid_in("10", "41.50", 111 * parts, rate, base).await?;
        let w = &old.world;
        // Post main's independently rounded conversions before restoring its row.
        w.handle
            .conn()
            .query("OPTION IMPORT; UPDATE invoice_payment SET base_settled=$s, base_cash=$c")
            .bind(("s", settled))
            .bind(("c", cash))
            .await?
            .check()?;
        twice(w).await?;
        let before = payment_entries(&old).await?;
        as_an_older_build_wrote_them(w).await?;
        for _ in 0..2 {
            let ran = twice(w).await?;
            assert_eq!((ran.posted, ran.reversed), (0, 0));
            assert_eq!(payment_entries(&old).await?, before);
            xlarge_module_invoice::migrate(&w.handle).await?;
        }
        for part in 0..=parts {
            let mut balances = vec![];
            for p in [&old, &new] {
                if part > 0 {
                    engine::refund(&p.world.owner, &p.transaction, 111).await?;
                }
                twice(&p.world).await?;
                balances.push(balances_of(&p.world).await?);
            }
            let [(ar, bank, fx), (other, now, gain)] = balances[..] else {
                unreachable!()
            };
            assert_eq!(ar, other);
            assert!((bank - now).abs() <= Decimal::new(1, places));
            assert_eq!(bank - now, gain - fx);
            if part == 0 {
                assert_eq!(bank, Decimal::new(cash, places));
                if parts == 3 {
                    assert_eq!(now, d("139.20"));
                }
            }
            if part == parts {
                assert_eq!(balances, vec![(d("415"), d("0"), d("0")); 2]);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn upgraded_payment_resumes_beside_another_writer() -> Result<()> {
    let p = paid("20", "41.50", 333, "41.80").await?;
    let w = &p.world;
    let h = &w.handle;
    let (_, write) =
        published::payment_unwritten(&w.owner, payment_input(w, "transfer", d("3.33"))).await?;
    // Interrupt conversion on the second row. The first must stay frozen.
    statement(
        h,
        "OPTION IMPORT;
        UPDATE invoice_payment SET base_settled=NONE, base_cash=NONE, cash_rate=NONE;
        CREATE invoice_payment:zzzz SET invoice=type::record('invoice',$id),
            amount=1dec, method='transfer', paid_on='2026-11-21', version=1, created_at=time::now(),
            created_by=(SELECT VALUE created_by FROM invoice_payment LIMIT 1)[0];
        DEFINE EVENT cut_upgrade ON invoice_payment WHEN $after.id = invoice_payment:zzzz
            THEN { THROW '{\"code\":\"invoice.stale\"}' };",
        &w.invoice,
    )
    .await?;
    let err = xlarge_module_invoice::migrate(h).await.unwrap_err();
    assert_eq!(err.code, "invoice.stale");
    let frozen: Vec<i64> = h
        .conn()
        .query("SELECT VALUE base_cash FROM invoice_payment WHERE base_cash != NONE")
        .await?
        .take(0)?;
    assert_eq!(frozen, [13919]);
    statement(h, "REMOVE EVENT cut_upgrade ON invoice_payment", "").await?;
    usd_rate_today(w, "43").await?;
    let other = w
        .owner
        .handle()
        .guarded(write.statement)
        .bind(write.bind, write.values);
    let (upgrade, landed) = tokio::join!(xlarge_module_invoice::migrate(h), other.run());
    upgrade?;
    landed?;
    xlarge_module_invoice::migrate(h).await?;
    let mut cash: Vec<i64> = h
        .conn()
        .query("SELECT VALUE base_cash FROM invoice_payment")
        .await?
        .take(0)?;
    cash.sort();
    assert_eq!(cash, [4300, 13919, 13919]);
    Ok(())
}

/// A dinar card is charged in fils, and the invoice counts at the two places
/// its file prints. A refund finer than that is refused before the provider is
/// asked; one that fits is recorded.
#[tokio::test]
async fn a_refund_in_dinars_is_one_the_invoice_can_record() -> Result<()> {
    let db = november().await?;
    let world = crate::fx::with_base(&db, "10", "41.50", "KWD", "TRY").await?;
    crate::fx::rate_today(&world, "KWD", "41.50").await?;
    let attempt = engine::begin(
        &world.owner,
        "transfer",
        "invoice",
        &world.invoice,
        10_000,
        "KWD",
    )
    .await?;
    engine::confirm(&world.owner, &attempt.id).await?;
    let open = async || -> Result<Decimal> {
        Ok(
            xlarge_module_invoice::published::invoice_to_pay(&world.handle, &world.invoice)
                .await?
                .open,
        )
    };
    assert_eq!(open().await?, d("0"), "10000 fils are ten dinars");
    let err = engine::refund(&world.owner, &attempt.id, 1005)
        .await
        .expect_err("a third decimal");
    assert_eq!(err.code, "payment.amount_places");
    let after = engine::refund(&world.owner, &attempt.id, 1010).await?;
    assert_eq!(after.refunded_kurus, 1010, "the refused one gave nothing");
    assert_eq!(open().await?, d("1.01"));
    Ok(())
}

/// 1.005 dinars taken for an invoice that counts at two places, as an earlier
/// version let them be: the invoice never records them, and they are given
/// back to the last fils. No new payment is taken so.
#[tokio::test]
async fn a_payment_in_fils_is_given_back_to_its_last_one() -> Result<()> {
    let db = november().await?;
    let w = crate::fx::with_base(&db, "10", "41.50", "KWD", "TRY").await?;
    crate::fx::rate_today(&w, "KWD", "41.50").await?;
    let err = engine::begin(&w.owner, "transfer", "invoice", &w.invoice, 1005, "KWD")
        .await
        .expect_err("a third decimal");
    assert_eq!(err.code, "payment.amount_places");
    let taken = engine::begin(&w.owner, "transfer", "invoice", &w.invoice, 1010, "KWD").await?;
    w.handle
        .conn()
        .query("OPTION IMPORT; UPDATE payment_transaction SET amount_kurus = 1005")
        .await?
        .check()?;
    engine::confirm(&w.owner, &taken.id).await?;
    for (given, back, state) in [
        (2, 2, "partly_refunded"),
        (1002, 1004, "partly_refunded"),
        (1, 1005, "refunded"),
    ] {
        let now = engine::refund(&w.owner, &taken.id, given).await?;
        assert_eq!((now.refunded_kurus, now.state.as_str()), (back, state));
    }
    let invoice = invoices::get(&w.handle, &w.invoice).await?;
    assert_eq!((invoice.open, invoice.paid), (d("10.00"), d("0")));
    Ok(())
}
