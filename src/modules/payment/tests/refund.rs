//! A refund of a settled invoice payment gives the invoice its open amount
//! back and is posted as a document of its own; the payment's entry stays. A
//! payment an older build's refund lowered, or one that was voided, is changed
//! by the run: its reversal and its replacement together. The invoice
//! and the ledger are migrated here: the payment the engine recorded is the
//! one refunded, not a made-up invoice id.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use xlarge_module_accounting::model::{Closing, Reversing};
use xlarge_module_accounting::{check, ledger, posting};
use xlarge_module_invoice::model::Voiding;
use xlarge_module_invoice::{collections, invoices};
use xlarge_module_payment::engine;
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;
use crate::refunds::{an_older_build_refunded, refunds_of};

const PASSWORD: &str = "a long enough password";
const IBAN: &str = "TR330006100519786457841326";

struct World {
    handle: Handle,
    owner: Ctx,
    invoice: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn world(db: &Db) -> Result<World> {
    let key = "acme";
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_platform::entitlement::grant(db, key, "payment", Some("for a test".into()), None)
        .await?;
    xlarge_platform::entitlement::grant(db, key, "accounting", Some("for a test".into()), None)
        .await?;
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Lira', bank = 'Demo Bank', iban = $iban,
                 currency = 'TRY', ledger_account = '102';",
        )
        .bind(("iban", IBAN))
        .await?
        .check()?;
    identity::create_user(
        &handle,
        NewUser {
            email: format!("owner@{key}.test"),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, &format!("owner@{key}.test"), PASSWORD).await?;
    let owner = Ctx::open(db, &Store::in_memory(), key, &grant.token).await?;
    settings::save(
        &owner,
        Save {
            kind: "transfer".into(),
            enabled: true,
            live: false,
            api_key: None,
            secret: None,
            store_number: None,
            merchant_salt: None,
            fee_profile: None,
            iban: Some(IBAN.into()),
            currency: Some("TRY".into()),
            version: 0,
        },
    )
    .await?;
    let invoice = books::one_invoice(db, key, &owner, &handle).await?;
    xlarge_module_accounting::migrate(&handle).await?;
    xlarge_module_accounting::extend(&handle).await?;
    xlarge_module_accounting::seed(&handle).await?;
    Ok(World {
        handle,
        owner,
        invoice: invoice.id,
    })
}

/// Pay the invoice by transfer, confirm it, and post what the books hold.
async fn settled(world: &World) -> Result<String> {
    let transaction = confirmed(world).await?;
    let ran = xlarge_module_accounting::posting::run(&world.owner).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    Ok(transaction)
}

/// Pay the invoice by transfer and confirm it; nothing posted yet.
async fn confirmed(world: &World) -> Result<String> {
    let invoice = invoices::get(&world.handle, &world.invoice).await?;
    let kurus = engine::minor_of(invoice.open, invoice.row.places)?;
    let opened = engine::begin(
        &world.owner,
        "transfer",
        "invoice",
        &world.invoice,
        kurus,
        "TRY",
    )
    .await?;
    let done = engine::confirm(&world.owner, &opened.id).await?;
    assert_eq!(done.state, "done");
    Ok(opened.id)
}

async fn invoice_payment(handle: &Handle, transaction: &str) -> Result<String> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE invoice_payment
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", transaction.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found
        .filter(|payment| !payment.is_empty())
        .ok_or_else(|| AppError::not_found("payment.cannot_move"))
}

/// Every debit and credit the books hold for one document, by account code.
async fn net(handle: &Handle, document: &str) -> Result<BTreeMap<String, Decimal>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE document = $document AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut out: BTreeMap<String, Decimal> = BTreeMap::new();
    for id in ids {
        let entry = xlarge_module_accounting::ledger::entry(handle, &id).await?;
        for line in entry.lines {
            let at = out.entry(line.account).or_insert(Decimal::ZERO);
            *at += line.debit - line.credit;
        }
    }
    Ok(out)
}

fn of(lines: &BTreeMap<String, Decimal>, account: &str) -> Decimal {
    lines.get(account).copied().unwrap_or(Decimal::ZERO)
}

/// The one refund of the transaction's payment, as the ledger names it.
async fn refund_document(handle: &Handle, transaction: &str) -> Result<String> {
    let payment = invoice_payment(handle, transaction).await?;
    let rows = refunds_of(handle, &payment).await?;
    assert_eq!(rows.len(), 1, "one refund, one row");
    Ok(format!("refund:{}", rows[0]))
}

/// Paid 1,200 and refunded 1,200: the invoice is open again, the payment is
/// refunded and not voided, and the refund's entry gives 102 and 120 back.
#[tokio::test]
async fn a_full_refund_reopens_the_invoice_and_posts_its_own_entry() -> Result<()> {
    let db = Db::in_memory().await?;
    let world = world(&db).await?;
    let transaction = settled(&world).await?;
    let paid = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!(paid.open, Decimal::ZERO);
    assert_eq!(paid.payment_state, "paid");
    let document = format!(
        "payment:{}",
        invoice_payment(&world.handle, &transaction).await?
    );
    let before = net(&world.handle, &document).await?;
    assert_eq!(of(&before, "102"), d("1200"));
    assert_eq!(of(&before, "120"), d("-1200"));

    let refunded = engine::refund(&world.owner, &transaction, 120_000).await?;
    assert_eq!(refunded.state, "refunded");
    assert_eq!(refunded.refunded_kurus, 120_000);

    let reopened = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!(reopened.open, d("1200.00"));
    assert_eq!(reopened.payment_state, "open");
    assert!(reopened.payments[0].live, "refunded, not voided");
    assert_eq!(reopened.payments[0].amount, d("1200.00"));

    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    assert_eq!(net(&world.handle, &document).await?, before);
    let refund = refund_document(&world.handle, &transaction).await?;
    let back = net(&world.handle, &refund).await?;
    assert_eq!(of(&back, "102"), d("-1200"));
    assert_eq!(of(&back, "120"), d("1200"));
    Ok(())
}

/// Paid 1,200 and refunded 400: the invoice is open for 400, the payment
/// keeps its 1,200 and the refund's own 400 leaves 800 in the books.
#[tokio::test]
async fn a_part_refund_leaves_the_invoice_partly_paid_and_posts_its_own_entry() -> Result<()> {
    let db = Db::in_memory().await?;
    let world = world(&db).await?;
    let transaction = settled(&world).await?;
    let document = format!(
        "payment:{}",
        invoice_payment(&world.handle, &transaction).await?
    );

    let refunded = engine::refund(&world.owner, &transaction, 40_000).await?;
    assert_eq!(refunded.state, "partly_refunded");
    assert_eq!(refunded.refunded_kurus, 40_000);

    let reopened = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!(reopened.open, d("400.00"));
    assert_eq!(reopened.payment_state, "partly_paid");
    assert!(reopened.payments[0].live);
    assert_eq!(reopened.payments[0].amount, d("1200.00"));
    assert_eq!(reopened.paid, d("800.00"));

    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    let refund = refund_document(&world.handle, &transaction).await?;
    let (kept, back) = (
        net(&world.handle, &document).await?,
        net(&world.handle, &refund).await?,
    );
    assert_eq!((of(&kept, "102"), of(&back, "102")), (d("1200"), d("-400")));
    assert_eq!((of(&kept, "120"), of(&back, "120")), (d("-1200"), d("400")));
    Ok(())
}

/// Every entry of both ledgers as (day, ledger), sorted: what a run wrote is
/// what this grows by.
async fn written(handle: &Handle) -> Result<Vec<(String, String)>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE [day, ledger ?? 'VUK'] FROM journal_entry")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Vec<String>> = response.take(0).map_err(AppError::from)?;
    let mut out: Vec<(String, String)> = rows
        .into_iter()
        .map(|row| (row[0].clone(), row[1].clone()))
        .collect();
    out.sort();
    Ok(out)
}

/// The reversal and the replacement of one entry, or one of them, in both
/// ledgers on one day.
fn pair_on(day: &str, entries: usize) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for _ in 0..entries {
        out.push((day.to_string(), "TFRS_IFRS".to_string()));
        out.push((day.to_string(), "VUK".to_string()));
    }
    out
}

fn grown(before: &[(String, String)], by: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut out = before.to_vec();
    out.extend(by);
    out.sort();
    out
}

/// The run, and a second run right after it that writes nothing.
async fn twice(world: &World) -> Result<posting::Ran> {
    let ran = posting::run(&world.owner).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    let after = written(&world.handle).await?;
    let again = posting::run(&world.owner).await?;
    assert_eq!(
        (again.posted, again.reversed, again.waiting),
        (0, 0, 0),
        "the second run: {again:?}"
    );
    assert_eq!(written(&world.handle).await?, after, "the second run wrote");
    Ok(ran)
}

/// An invoice of 1,200 issued and paid on 20 November, posted, November
/// closed, and the clock on 10 December: the transaction and the payment's
/// document.
async fn paid_in_a_closed_november() -> Result<(World, String, String)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("November"));
    let world = world(&db).await?;
    let transaction = settled(&world).await?;
    let document = format!(
        "payment:{}",
        invoice_payment(&world.handle, &transaction).await?
    );
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-11".into(),
        },
    )
    .await?;
    world
        .owner
        .db()
        .set_clock(Clock::fixed("2026-12-10T09:00:00Z").expect("December"));
    Ok((world, transaction, document))
}

/// Paid 1,200 in November and 400 refunded in December, after November
/// closed: the refund is one entry of its own in both ledgers on its day, the
/// payment's stays, and nothing is written into November.
#[tokio::test]
async fn a_part_refund_after_the_month_closed_is_posted_on_its_own_day() -> Result<()> {
    let (world, transaction, document) = paid_in_a_closed_november().await?;
    let before = written(&world.handle).await?;
    engine::refund(&world.owner, &transaction, 40_000).await?;
    let ran = twice(&world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (1, 0, 0),
        "{ran:?}"
    );
    let refund = refund_document(&world.handle, &transaction).await?;
    let (kept, back) = (
        net(&world.handle, &document).await?,
        net(&world.handle, &refund).await?,
    );
    assert_eq!(of(&kept, "102") + of(&back, "102"), d("800.00"));
    assert_eq!(of(&kept, "120") + of(&back, "120"), d("-800.00"));
    assert_eq!(
        invoices::get(&world.handle, &world.invoice).await?.open,
        d("400.00")
    );
    assert_eq!(
        written(&world.handle).await?,
        grown(&before, pair_on("2026-12-10", 1))
    );
    assert!(check::findings(&world.owner).await?.is_empty());
    Ok(())
}

/// The run's own month is closed too: nothing is reversed, nothing is
/// posted, the refund waits and the payment's 1,200 still stands.
#[tokio::test]
async fn a_part_refund_waits_without_reversing_when_today_is_closed_too() -> Result<()> {
    let (world, transaction, document) = paid_in_a_closed_november().await?;
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-12".into(),
        },
    )
    .await?;
    let before = written(&world.handle).await?;
    engine::refund(&world.owner, &transaction, 40_000).await?;
    for _ in 0..2 {
        let ran = posting::run(&world.owner).await?;
        assert_eq!(
            (ran.posted, ran.reversed, ran.waiting),
            (0, 0, 1),
            "{ran:?}"
        );
        assert_eq!(written(&world.handle).await?, before);
    }
    let stands = net(&world.handle, &document).await?;
    assert_eq!(of(&stands, "102"), d("1200.00"));
    assert_eq!(of(&stands, "120"), d("-1200.00"));
    Ok(())
}

/// A payment an older build's refund lowered, its replacement refused by the
/// database: its reversal rolls back with it, and once the refusal is gone the next run writes both.
#[tokio::test]
async fn a_failed_replacement_rolls_back_the_reversal() -> Result<()> {
    let (world, transaction, document) = paid_in_a_closed_november().await?;
    let before = written(&world.handle).await?;
    an_older_build_refunded(&world.handle, &transaction, 40_000, d("400")).await?;
    world
        .handle
        .conn()
        .query(
            r#"DEFINE EVENT refuse_replacement ON TABLE journal_entry
               WHEN $after.source = 'posting' AND $after.ledger = 'TFRS_IFRS'
               THEN { THROW '{"code":"accounting.replacement_refused"}' };"#,
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let err = posting::run(&world.owner)
        .await
        .expect_err("the replacement is refused");
    assert_eq!(err.code, "accounting.replacement_refused");
    assert_eq!(written(&world.handle).await?, before);
    assert_eq!(
        of(&net(&world.handle, &document).await?, "102"),
        d("1200.00")
    );
    world
        .handle
        .conn()
        .query("REMOVE EVENT refuse_replacement ON TABLE journal_entry")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 1), "{ran:?}");
    assert_eq!(
        of(&net(&world.handle, &document).await?, "102"),
        d("800.00")
    );
    assert_eq!(
        written(&world.handle).await?,
        grown(&before, pair_on("2026-12-10", 2))
    );
    Ok(())
}

/// An earlier build reversed the payment's entry on 10 December and then
/// left the replacement waiting on closed November. The next run, on
/// 11 December, posts the replacement on its own day.
#[tokio::test]
async fn a_bare_reversal_an_earlier_run_left_is_replaced_on_the_run_day() -> Result<()> {
    let (world, transaction, document) = paid_in_a_closed_november().await?;
    an_older_build_refunded(&world.handle, &transaction, 40_000, d("400")).await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE document = $document AND source = 'posting' AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("document", document.clone()))
        .await
        .map_err(AppError::from)?;
    let stands: Vec<String> = response.take(0).map_err(AppError::from)?;
    ledger::reverse(
        &world.owner,
        Reversing {
            id: stands[0].clone(),
            day: Some("2026-12-10".into()),
            reason: None,
        },
    )
    .await?;
    let bare = net(&world.handle, &document).await?;
    assert_eq!(of(&bare, "102"), Decimal::ZERO, "only a reversal stands");
    world
        .owner
        .db()
        .set_clock(Clock::fixed("2026-12-11T09:00:00Z").expect("the next day"));
    let found = check::findings(&world.owner).await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].kind.as_str(), found[0].day.as_str()),
        ("not_posted", "2026-12-11")
    );
    let before = written(&world.handle).await?;
    let ran = twice(&world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (1, 0, 0),
        "{ran:?}"
    );
    let after = net(&world.handle, &document).await?;
    assert_eq!(of(&after, "102"), d("800.00"));
    assert_eq!(of(&after, "120"), d("-800.00"));
    assert_eq!(
        written(&world.handle).await?,
        grown(&before, pair_on("2026-12-11", 1))
    );
    Ok(())
}

/// Paid and voided in November, after the last run, and November
/// closed before the next: the void is reversed on the run's day in December,
/// and the check said so before the run.
#[tokio::test]
async fn a_void_whose_day_lies_in_a_closed_month_is_reversed_on_the_run_day() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("November"));
    let world = world(&db).await?;
    let transaction = settled(&world).await?;
    let payment = invoice_payment(&world.handle, &transaction).await?;
    let document = format!("payment:{payment}");
    let version = collections::payment(&world.handle, &payment).await?.version;
    collections::void_payment(
        &world.owner,
        Voiding {
            id: payment.clone(),
            version,
            void_reason: Some("Recorded by mistake".into()),
        },
    )
    .await?;
    // The void stamps the database's own time; put it on 25 November, the
    // day it was made in this story.
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
             UPDATE type::record('invoice_payment', $id) SET voided_at = d'2026-11-25T10:00:00Z';",
        )
        .bind(("id", payment))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-11".into(),
        },
    )
    .await?;
    world
        .owner
        .db()
        .set_clock(Clock::fixed("2026-12-10T09:00:00Z").expect("December"));
    let found = check::findings(&world.owner).await?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].kind.as_str(), found[0].day.as_str()),
        ("not_reversed", "2026-12-10")
    );
    let before = written(&world.handle).await?;
    let ran = twice(&world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 1, 0),
        "{ran:?}"
    );
    let after = net(&world.handle, &document).await?;
    assert_eq!(of(&after, "102"), Decimal::ZERO);
    assert_eq!(of(&after, "120"), Decimal::ZERO);
    assert_eq!(
        written(&world.handle).await?,
        grown(&before, pair_on("2026-12-10", 1))
    );
    Ok(())
}
