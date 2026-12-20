//! A refund of a settled invoice payment gives the invoice its open amount
//! back and reverses what the ledger posted. The invoice
//! and the ledger are migrated here: the payment the engine recorded is the
//! one refunded, not a made-up invoice id.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use xlarge_module_accounting::{ledger, model::Closing, posting};
use xlarge_module_invoice::invoices;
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
    world_at_rate(db, None).await
}

async fn world_at_rate(db: &Db, usd_rate: Option<Decimal>) -> Result<World> {
    let currency = if usd_rate.is_some() { "USD" } else { "TRY" };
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
                 currency = $currency, ledger_account = '102';",
        )
        .bind(("iban", IBAN))
        .bind(("currency", currency))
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
            fee_profile: None,
            iban: Some(IBAN.into()),
            currency: Some(currency.into()),
            version: 0,
        },
    )
    .await?;
    let invoice = books::invoice_at_rate(
        db,
        key,
        &owner,
        &handle,
        usd_rate.map(|rate| (currency, rate)),
    )
    .await?;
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
    let tx = confirmed(world).await?;
    let ran = posting::run(&world.owner).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    Ok(tx)
}

async fn confirmed(world: &World) -> Result<String> {
    let invoice = invoices::get(&world.handle, &world.invoice).await?;
    let kurus = engine::minor_of(invoice.open, invoice.row.places)?;
    let opened = engine::begin(
        &world.owner,
        "transfer",
        "invoice",
        &world.invoice,
        kurus,
        &invoice.row.currency,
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

/// Paid 1,200 and refunded 1,200: the invoice is open again and the payment's
/// 102 and 120 are back.
#[tokio::test]
async fn a_full_refund_reopens_the_invoice_and_reverses_the_posting() -> Result<()> {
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
    assert!(!reopened.payments[0].live, "the payment is voided");

    let ran = xlarge_module_accounting::posting::run(&world.owner).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 1), "{ran:?}");
    let after = net(&world.handle, &document).await?;
    assert_eq!(of(&after, "102"), Decimal::ZERO);
    assert_eq!(of(&after, "120"), Decimal::ZERO);
    Ok(())
}

/// Paid 1,200 and refunded 400: the invoice is open for 400 and the payment
/// that stands is 800, so the books post 800.
#[tokio::test]
async fn a_part_refund_leaves_the_invoice_partly_paid_and_reduces_the_posting() -> Result<()> {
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
    assert_eq!(reopened.payments[0].amount, d("800.00"));

    let ran = xlarge_module_accounting::posting::run(&world.owner).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 1), "{ran:?}");
    let after = net(&world.handle, &document).await?;
    assert_eq!(of(&after, "102"), d("800.00"));
    assert_eq!(of(&after, "120"), d("-800.00"));
    Ok(())
}

async fn journal_days(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE day FROM journal_entry")
        .await?;
    let mut days: Vec<String> = response.take(0)?;
    days.sort();
    Ok(days)
}

async fn november_payment() -> Result<(World, String, String)> {
    november_payment_at_rates(None).await
}

async fn november_payment_at_rates(rates: Option<(&str, &str)>) -> Result<(World, String, String)> {
    let world = november_invoice(rates).await?;
    let tx = settled(&world).await?;
    let document = format!("payment:{}", invoice_payment(&world.handle, &tx).await?);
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
    Ok((world, tx, document))
}

async fn november_invoice(rates: Option<(&str, &str)>) -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").expect("November"));
    let world = world_at_rate(&db, rates.map(|(invoice, _)| d(invoice))).await?;
    if let Some((_, rate)) = rates {
        xlarge_module_currency::actions::set_rate(
            &world.handle,
            serde_json::from_value(
                serde_json::json!({"currency":"USD","day":"2026-11-20","rate":rate}),
            )
            .expect("a rate"),
            "TRY",
            "2026-11-20",
            world.owner.actor(),
        )
        .await?;
    }
    Ok(world)
}

#[tokio::test]
async fn a_part_refund_after_close_books_the_change_on_the_refund_day() -> Result<()> {
    let (world, tx, document) = november_payment().await?;
    let mut days = journal_days(&world.handle).await?;
    engine::refund(&world.owner, &tx, 40_000).await?;
    let ran = posting::run(&world.owner).await?;
    let after = net(&world.handle, &document).await?;
    assert_eq!(of(&after, "102"), d("800.00"));
    assert_eq!(of(&after, "120"), d("-800.00"));
    assert_eq!(
        invoices::get(&world.handle, &world.invoice).await?.open,
        d("400.00")
    );
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (1, 1, 0),
        "{ran:?}"
    );
    // Each ledger gets the reversal and the replacement.
    days.extend(vec!["2026-12-10".to_string(); 4]);
    assert_eq!(journal_days(&world.handle).await?, days);

    let again = posting::run(&world.owner).await?;
    assert_eq!(
        (again.posted, again.reversed, again.waiting),
        (0, 0, 0),
        "{again:?}"
    );
    assert_eq!(journal_days(&world.handle).await?, days);
    Ok(())
}

#[tokio::test]
async fn a_part_refund_waits_without_reversing_when_today_is_closed_too() -> Result<()> {
    let (world, tx, document) = november_payment().await?;
    ledger::close(
        &world.owner,
        Closing {
            id: "2026-12".into(),
        },
    )
    .await?;
    let days = journal_days(&world.handle).await?;
    engine::refund(&world.owner, &tx, 40_000).await?;
    let ran = posting::run(&world.owner).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 0, 1),
        "{ran:?}"
    );
    assert_eq!(journal_days(&world.handle).await?, days);
    assert_eq!(
        of(&net(&world.handle, &document).await?, "102"),
        d("1200.00")
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_replacement_rolls_back_the_reversal() -> Result<()> {
    let (world, tx, document) = november_payment().await?;
    let days = journal_days(&world.handle).await?;
    engine::refund(&world.owner, &tx, 40_000).await?;
    world
        .handle
        .conn()
        .query(
            r#"DEFINE EVENT reject_replacement ON TABLE journal_entry
               WHEN $after.source = 'posting' AND $after.ledger = 'TFRS_IFRS'
               THEN { THROW '{"code":"accounting.replacement_failed"}' };"#,
        )
        .await?
        .check()?;
    let err = posting::run(&world.owner)
        .await
        .expect_err("replacement refused");
    assert_eq!(err.code, "accounting.replacement_failed");
    assert_eq!(journal_days(&world.handle).await?, days);
    assert_eq!(
        of(&net(&world.handle, &document).await?, "102"),
        d("1200.00")
    );
    Ok(())
}

async fn check_fx_refund(
    invoice_rate: &str,
    paid_rate: &str,
    before: Decimal,
    after: Decimal,
) -> Result<()> {
    let (world, tx, payment) = november_payment_at_rates(Some((invoice_rate, paid_rate))).await?;
    let fx = format!("fx:{}", invoice_payment(&world.handle, &tx).await?);
    let original = net(&world.handle, &fx).await?;
    assert_eq!(of(&original, "102"), before);
    assert_eq!(of(&original, "646"), -before);
    let mut days = journal_days(&world.handle).await?;

    engine::refund(&world.owner, &tx, 40_000).await?;
    let ran = posting::run(&world.owner).await?;
    let difference = net(&world.handle, &fx).await?;
    assert_eq!(of(&difference, "102"), after, "{ran:?}");
    assert_eq!(of(&difference, "646"), -after);
    let remaining = net(&world.handle, &payment).await?;
    assert_eq!(of(&remaining, "102"), d("24000.00"));
    assert_eq!(of(&remaining, "120"), d("-24000.00"));
    assert_eq!(
        invoices::get(&world.handle, &world.invoice).await?.open,
        d("400.00")
    );
    assert_eq!(ran.waiting, 0);
    assert!(ran.refused.is_empty());
    // Both ledgers get a payment correction and a single FX entry or reversal.
    days.extend(vec!["2026-12-10".to_string(); 6]);
    assert_eq!(journal_days(&world.handle).await?, days);
    let again = posting::run(&world.owner).await?;
    assert_eq!(
        (again.posted, again.reversed, again.waiting),
        (0, 0, 0),
        "{again:?}"
    );
    assert!(again.refused.is_empty());
    assert_eq!(journal_days(&world.handle).await?, days);
    Ok(())
}

#[tokio::test]
async fn a_refund_reverses_an_fx_gain_that_rounds_to_zero() -> Result<()> {
    check_fx_refund("30", "30.000005", d("0.01"), Decimal::ZERO).await
}

#[tokio::test]
async fn a_refund_books_a_new_fx_gain_on_the_payment_correction_day() -> Result<()> {
    check_fx_refund("30.000006", "30.000007", Decimal::ZERO, d("0.01")).await
}

#[tokio::test]
async fn an_unposted_foreign_payment_and_its_gain_stay_in_the_closed_month_queue() -> Result<()> {
    let world = november_invoice(Some(("30", "32"))).await?;
    posting::run(&world.owner).await?;
    let days = journal_days(&world.handle).await?;
    confirmed(&world).await?;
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
    let ran = posting::run(&world.owner).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 0, 2),
        "{ran:?}"
    );
    assert_eq!(journal_days(&world.handle).await?, days);
    Ok(())
}

#[tokio::test]
async fn a_refund_fx_retry_uses_the_saved_payment_correction_day() -> Result<()> {
    let (world, tx, _) = november_payment_at_rates(Some(("30.000006", "30.000007"))).await?;
    engine::refund(&world.owner, &tx, 40_000).await?;
    world
        .handle
        .conn()
        .query(
            r#"DEFINE EVENT reject_fx ON TABLE journal_entry
           WHEN string::starts_with($after.document, 'fx:')
           THEN { THROW '{"code":"accounting.fx_failed"}' };"#,
        )
        .await?
        .check()?;
    let err = posting::run(&world.owner).await.expect_err("FX refused");
    assert_eq!(err.code, "accounting.fx_failed");
    world
        .handle
        .conn()
        .query("REMOVE EVENT reject_fx ON TABLE journal_entry")
        .await?
        .check()?;
    let mut days = journal_days(&world.handle).await?;
    world
        .owner
        .db()
        .set_clock(Clock::fixed("2026-12-11T09:00:00Z").expect("next day"));
    let ran = posting::run(&world.owner).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (1, 0, 0),
        "{ran:?}"
    );
    days.extend(vec!["2026-12-10".to_string(); 2]);
    assert_eq!(journal_days(&world.handle).await?, days);
    Ok(())
}
