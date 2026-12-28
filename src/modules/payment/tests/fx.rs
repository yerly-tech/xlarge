//! A dollar invoice paid through the engine. A transfer a person confirms on
//! a day with no dollar rate is refused by name and stays pending. A payment
//! the provider completed whose recording fails stays visibly waiting to be
//! reconciled, and is recorded once it can be. A part refund leaves the
//! payment's own exchange difference where it was and carries its own.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_invoice::invoices;
use xlarge_module_payment::engine;
use xlarge_module_payment::model::Save;
use xlarge_module_payment::settings;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::plan::{self, Draft};
use xlarge_platform::tenant::{self, NewTenant};

use crate::books;

const PASSWORD: &str = "a long enough password";
const USD_IBAN: &str = "TR290006400000112345678901";

pub(crate) struct World {
    pub(crate) handle: Handle,
    pub(crate) owner: Ctx,
    pub(crate) invoice: String,
}

pub(crate) fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn trial() -> Draft {
    Draft {
        plan: "standart".into(),
        paid_until: None,
        kept_app: None,
        grandfathered: false,
        trial_started: Some("2026-01-01".into()),
        trial_ends: Some("2099-01-01".into()),
        language: Some("en".into()),
        readonly_until: None,
        warned_23: false,
        warned_28: false,
    }
}

/// A workspace taking dollars by transfer and by Demo, with one invoice of
/// 1,000.00 dollars at no VAT, issued at `rate`.
async fn world(db: &Db, rate: &str) -> Result<World> {
    world_of(db, "1000", rate).await
}

/// The same workspace, its invoice of `price` dollars.
pub(crate) async fn world_of(db: &Db, price: &str, rate: &str) -> Result<World> {
    in_currency(db, price, rate, "USD").await
}

pub(crate) async fn in_currency(db: &Db, price: &str, rate: &str, currency: &str) -> Result<World> {
    with_base(db, price, rate, currency, "TRY").await
}

pub(crate) async fn with_base(
    db: &Db,
    price: &str,
    rate: &str,
    currency: &str,
    base: &str,
) -> Result<World> {
    let key = "acme";
    tenant::create(
        db,
        NewTenant {
            key: key.into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: Some(base.into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    for module in ["payment", "accounting"] {
        xlarge_platform::entitlement::grant(db, key, module, Some("for a test".into()), None)
            .await?;
    }
    xlarge_module_bank::migrate(&handle).await?;
    xlarge_module_payment::migrate(&handle).await?;
    handle
        .conn()
        .query(
            "CREATE bank_account SET name = 'Dollar', bank = 'Demo Bank', iban = $iban,
                 currency = $currency, ledger_account = '102';",
        )
        .bind(("iban", USD_IBAN))
        .bind(("currency", currency.to_owned()))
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
    plan::keep(db, key, trial()).await?;
    let grant = identity::sign_in(&handle, &format!("owner@{key}.test"), PASSWORD).await?;
    let owner = Ctx::open(db, &Store::in_memory(), key, &grant.token).await?;
    for (kind, iban, currency) in [
        (
            "transfer",
            Some(USD_IBAN.to_string()),
            Some(currency.to_string()),
        ),
        ("demo", None, None),
    ] {
        settings::save(
            &owner,
            Save {
                kind: kind.into(),
                enabled: true,
                live: false,
                api_key: None,
                secret: None,
                store_number: None,
                merchant_salt: None,
                fee_profile: None,
                iban,
                currency,
                version: 0,
            },
        )
        .await?;
    }
    let invoice = books::an_invoice(
        db,
        key,
        &owner,
        &handle,
        (Some(currency), price, "KDV0", Some(rate)),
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

/// The dollar's rate today, as the currency screen types it.
pub(crate) async fn usd_rate_today(world: &World, rate: &str) -> Result<()> {
    rate_today(world, "USD", rate).await
}

pub(crate) async fn rate_today(world: &World, currency: &str, rate: &str) -> Result<()> {
    let today = world.owner.today().to_string();
    xlarge_module_currency::actions::set_rate(
        &world.handle,
        serde_json::from_value(json!({ "currency": currency, "day": today, "rate": rate }))
            .expect("a rate"),
        "TRY",
        &today,
        world.owner.actor(),
    )
    .await?;
    Ok(())
}

#[derive(Debug, serde::Deserialize, surrealdb::types::SurrealValue)]
pub(crate) struct Row {
    pub(crate) state: String,
    pub(crate) invoice_payment: Option<String>,
    unrecorded: Option<String>,
}

pub(crate) async fn row(handle: &Handle, transaction: &str) -> Result<Row> {
    let mut response = handle
        .conn()
        .query(
            "SELECT state, invoice_payment, unrecorded
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", transaction.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Row> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move"))
}

/// Every debit and credit the books hold for one document, by account code.
pub(crate) async fn net(handle: &Handle, document: &str) -> Result<BTreeMap<String, Decimal>> {
    journal_net(handle, Some(document)).await
}

pub(crate) async fn journal_net(
    handle: &Handle,
    document: Option<&str>,
) -> Result<BTreeMap<String, Decimal>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE (($document ?? NONE) = NONE OR document = $document) AND (ledger ?? 'VUK') = 'VUK'",
        )
        .bind(("document", document.map(str::to_owned)))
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
    out.retain(|_, amount| !amount.is_zero());
    Ok(out)
}

/// The run, then a second right after it that posts, reverses and waits for
/// nothing.
pub(crate) async fn twice(world: &World) -> Result<xlarge_module_accounting::posting::Ran> {
    let ran = xlarge_module_accounting::posting::run(&world.owner).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    let again = xlarge_module_accounting::posting::run(&world.owner).await?;
    assert_eq!(
        (again.posted, again.reversed, again.waiting),
        (0, 0, 0),
        "the second run: {again:?}"
    );
    Ok(ran)
}

/// A person confirms a dollar transfer before anyone typed a dollar rate
/// for the day: refused by name, the transfer stays pending and the invoice
/// open. Typed, the same confirmation records the payment.
#[tokio::test]
async fn a_transfer_confirmed_on_a_day_with_no_dollar_rate_is_refused_and_stays_pending()
-> Result<()> {
    let db = Db::in_memory().await?;
    let world = world(&db, "30").await?;
    let opened = engine::begin(
        &world.owner,
        "transfer",
        "invoice",
        &world.invoice,
        100_000,
        "USD",
    )
    .await?;
    let refused = engine::confirm(&world.owner, &opened.id)
        .await
        .expect_err("no dollar rate on or before today");
    assert_eq!(refused.code, "invoice.no_rate_for_the_day");
    assert!(format!("{refused:?}").contains("USD"), "{refused:?}");
    let kept = row(&world.handle, &opened.id).await?;
    assert_eq!(kept.state, "pending");
    assert_eq!(kept.invoice_payment, None);
    let invoice = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!(invoice.open, d("1000.00"));

    usd_rate_today(&world, "30").await?;
    let done = engine::confirm(&world.owner, &opened.id).await?;
    assert_eq!(done.state, "done");
    assert!(
        row(&world.handle, &opened.id)
            .await?
            .invoice_payment
            .is_some()
    );
    let invoice = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!(invoice.open, d("0"));
    Ok(())
}

/// Demo took the money, but the payment cannot be recorded against the
/// invoice: no dollar rate for the day. The transaction is done, as the
/// money is, and says what it waits for; the next delivery, after the rate
/// is typed, records it and clears that.
async fn a_taken_payment_that_cannot_be_recorded_waits_visibly() -> Result<()> {
    let db = Db::in_memory().await?;
    let world = world(&db, "30").await?;
    let opened = engine::begin(
        &world.owner,
        "demo",
        "invoice",
        &world.invoice,
        100_000,
        "USD",
    )
    .await?;
    // The transaction handed back carries the mark, as a screen or a client
    // reading it sees it.
    let done = engine::collect(&world.owner, &opened.id).await?;
    assert_eq!(done.state, "done");
    assert_eq!(
        done.unrecorded.as_deref(),
        Some("invoice.no_rate_for_the_day")
    );
    let kept = row(&world.handle, &opened.id).await?;
    assert_eq!(kept.invoice_payment, None);
    assert_eq!(
        kept.unrecorded.as_deref(),
        Some("invoice.no_rate_for_the_day")
    );
    let invoice = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!(invoice.open, d("1000.00"));

    usd_rate_today(&world, "30").await?;
    engine::collect(&world.owner, &opened.id).await?;
    let kept = row(&world.handle, &opened.id).await?;
    assert!(kept.invoice_payment.is_some());
    assert_eq!(kept.unrecorded, None);
    let invoice = invoices::get(&world.handle, &world.invoice).await?;
    assert_eq!(invoice.open, d("0"));
    Ok(())
}

#[test]
fn a_provider_payment_whose_recording_fails_stays_visibly_unrecorded() -> Result<()> {
    let _hold = crate::pay::hold_demo_script();
    engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(a_taken_payment_that_cannot_be_recorded_waits_visibly());
    engine::clear_script();
    ran
}

/// 1,000.00 dollars issued at `issued_at` and paid by transfer at
/// `paid_at`: the rates differ by half a kurus on the whole, so the payment
/// posts a one-kurus gain. A part refund of `refund` cents the same day is a
/// document of its own: the payment keeps its entries and its kurus of gain,
/// and the refund has its own difference if its share of cash differs from 120.
async fn a_part_refund_keeps_the_payment_s_gain(
    issued_at: &str,
    paid_at: &str,
    refund: i64,
    loss: bool,
) -> Result<()> {
    let db = Db::in_memory().await?;
    let world = world(&db, issued_at).await?;
    usd_rate_today(&world, paid_at).await?;
    let opened = engine::begin(
        &world.owner,
        "transfer",
        "invoice",
        &world.invoice,
        100_000,
        "USD",
    )
    .await?;
    engine::confirm(&world.owner, &opened.id).await?;
    let payment = row(&world.handle, &opened.id)
        .await?
        .invoice_payment
        .expect("the payment recorded");
    twice(&world).await?;
    let fx = format!("fx:{payment}");
    let gain = BTreeMap::from([
        ("102".to_string(), d("0.01")),
        ("646".to_string(), d("-0.01")),
    ]);
    assert_eq!(net(&world.handle, &fx).await?, gain);

    let refunded = engine::refund(&world.owner, &opened.id, refund).await?;
    assert_eq!(refunded.state, "partly_refunded");
    let ran = twice(&world).await?;
    assert_eq!(
        (ran.posted, ran.reversed),
        (if loss { 2 } else { 1 }, 0),
        "{ran:?}"
    );
    assert_eq!(net(&world.handle, &fx).await?, gain, "the gain stays");
    let own = crate::refunds::refunds_of(&world.handle, &payment).await?;
    assert_eq!(own.len(), 1);
    assert_eq!(
        net(&world.handle, &format!("fx:{}", own[0])).await?,
        if loss {
            BTreeMap::from([
                ("102".to_string(), d("-0.01")),
                ("656".to_string(), d("0.01")),
            ])
        } else {
            BTreeMap::new()
        }
    );
    Ok(())
}

#[tokio::test]
async fn a_part_refund_of_800_dollars_keeps_the_one_kurus_gain() -> Result<()> {
    // The whole receipt rounds independently from 30,000.015 to 30,000.02.
    // 80% of the 30,000.02 received rounds to 24,000.02.
    // 120 gets back 30,000.01 less 6,000.00, a kurus less.
    a_part_refund_keeps_the_payment_s_gain("30.000010", "30.000015", 80_000, true).await
}

#[tokio::test]
async fn a_part_refund_of_400_dollars_at_30_keeps_the_one_kurus_gain() -> Result<()> {
    // 400 at 30.000005 is 12,000.002: what 120 gets back.
    a_part_refund_keeps_the_payment_s_gain("30", "30.000005", 40_000, false).await
}

/// The dollar's rate on a day, typed today.
pub(crate) async fn usd_rate_on(world: &World, day: &str, rate: &str) -> Result<()> {
    let today = world.owner.today().to_string();
    xlarge_module_currency::actions::set_rate(
        &world.handle,
        serde_json::from_value(json!({ "currency": "USD", "day": day, "rate": rate }))
            .expect("a rate"),
        "TRY",
        &today,
        world.owner.actor(),
    )
    .await?;
    Ok(())
}

/// Demo took the money on the first of October, when no dollar rate was
/// typed, so the payment waits to be recorded. The next delivery comes the
/// day after, once the first's rate of 30 and the second's of 31 are typed.
/// The payment is recorded on the day the money was taken, at that day's
/// rate: the invoice issued at 30 is paid at 30, and no exchange difference
/// is posted.
async fn a_payment_retried_a_day_later_is_recorded_on_the_day_it_went_done() -> Result<()> {
    let db = Db::in_memory().await?.with_clock(
        xlarge_platform::clock::Clock::fixed("2026-10-01T09:00:00Z").expect("an instant"),
    );
    let world = world(&db, "30").await?;
    let opened = engine::begin(
        &world.owner,
        "demo",
        "invoice",
        &world.invoice,
        100_000,
        "USD",
    )
    .await?;
    let done = engine::collect(&world.owner, &opened.id).await?;
    assert_eq!(done.state, "done");
    assert_eq!(
        done.unrecorded.as_deref(),
        Some("invoice.no_rate_for_the_day")
    );

    db.set_clock(xlarge_platform::clock::Clock::fixed("2026-10-02T09:00:00Z").expect("an instant"));
    usd_rate_on(&world, "2026-10-01", "30").await?;
    usd_rate_on(&world, "2026-10-02", "31").await?;
    engine::collect(&world.owner, &opened.id).await?;
    let kept = row(&world.handle, &opened.id).await?;
    assert_eq!(kept.unrecorded, None);
    let payment = kept.invoice_payment.expect("the payment recorded");
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE paid_on FROM type::record('invoice_payment', $id)")
        .bind(("id", payment.clone()))
        .await
        .map_err(AppError::from)?;
    let paid_on: Vec<String> = response.take(0).map_err(AppError::from)?;
    assert_eq!(paid_on, vec!["2026-10-01".to_string()]);
    twice(&world).await?;
    assert_eq!(
        net(&world.handle, &format!("fx:{payment}")).await?,
        BTreeMap::new()
    );
    Ok(())
}

#[test]
fn a_provider_payment_retried_on_a_later_day_is_recorded_on_the_day_it_went_done() -> Result<()> {
    let _hold = crate::pay::hold_demo_script();
    engine::clear_script();
    let ran = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(a_payment_retried_a_day_later_is_recorded_on_the_day_it_went_done());
    engine::clear_script();
    ran
}
