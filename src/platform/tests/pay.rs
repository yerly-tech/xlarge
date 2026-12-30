//! Paying a month by card, against the iyzico fake (spec 171).
//!
//! The callback's token is not enough. A retrieve of SUCCESS for our
//! conversation and the exact amount extends `paid_until` once, even when
//! it is asked twice.

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::iyzico::fake::Fake;
use xlarge_platform::pay;
use xlarge_platform::prices::{self, Billing, Known, LineDraft, ListDraft};
use xlarge_platform::tenant;

fn agreed() -> pay::Consents {
    pay::Consents {
        pre_information: true,
        distance_contract: true,
        no_withdrawal: true,
    }
}

fn billing() -> Billing {
    Billing {
        apps: vec!["sales".into()],
        bundles: Vec::new(),
        free_app: None,
        period: "month".into(),
        paid_until: Some("2026-06-01".into()),
        price_version: Some(1),
        country: Some("TR".into()),
        currency: Some("TRY".into()),
        grandfathered: false,
    }
}

async fn published(platform: &xlarge_platform::db::Handle) -> Result<()> {
    let known = Known {
        apps: ["sales"].into_iter().map(str::to_string).collect(),
        bundles: Default::default(),
    };
    prices::save_draft(
        platform,
        ListDraft {
            currency_source: "USD".into(),
            cap_usd: 100_000,
            cap_lira: 100_000,
            cap_eur: 100_000,
            proposed_by: "agent".into(),
            sources: None,
            note: None,
            lines: vec![LineDraft {
                app: Some("sales".into()),
                bundle: None,
                usd: 700,
                lira: 34_900,
                eur: 650,
                outside_cap: false,
            }],
        },
        &known,
        "test",
    )
    .await?;
    prices::publish(platform, 1, "seed").await?;
    Ok(())
}

#[test]
fn a_month_is_added_from_paid_until_when_that_day_is_still_ahead() {
    assert_eq!(
        pay::add_month("2026-05-01", Some("2026-06-01")).expect("ahead"),
        "2026-07-01"
    );
    assert_eq!(
        pay::add_month("2026-08-01", Some("2026-06-01")).expect("past"),
        "2026-09-01"
    );
    assert_eq!(
        pay::add_month("2026-01-31", None).expect("jan"),
        "2026-02-28"
    );
}

#[test]
fn vat_is_twenty_percent_half_up_in_kurus() {
    assert_eq!(pay::vat_on(34_900), 6_980);
    assert_eq!(pay::total_with_vat(34_900), 41_880);
    assert_eq!(pay::vat_on(1), 0);
    assert_eq!(pay::vat_on(3), 1);
    assert_eq!(pay::vat_on(0), 0);
}

// turkish-on-purpose: the test checks the exact Turkish subject sent to the customer.
#[test]
fn a_confirmed_payment_s_mail_names_the_form_the_contract_and_the_cancellation_page() {
    let (subject, body) = pay::confirmation_mail();
    assert!(subject.contains("Ödemeniz alındı"), "{subject}");
    assert!(body.contains(pay::PRE_INFORMATION_URL), "{body}");
    assert!(body.contains(pay::DISTANCE_CONTRACT_URL), "{body}");
    assert!(body.contains(pay::CANCELLATION_URL), "{body}");
}

#[tokio::test]
async fn a_retrieve_extends_once_and_the_callback_alone_does_not() -> Result<()> {
    let fake = Fake::new("api-key", "secret")?;
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let db = xlarge_platform::db::Db::in_memory().await?;
        tenant::migrate(&db).await?;
        let platform = db.platform().await?;
        published(&platform).await?;
        prices::keep_billing(&platform, "acme", billing(), "test").await?;

        let started = pay::start_month(
            &platform,
            "acme",
            34_900,
            "https://xl.yerly.app/pay/iyzico/callback",
            Fake::buyer(),
            agreed(),
        )
        .await?;
        let still = prices::billing_of(&platform, "acme")
            .await?
            .expect("billing");
        assert_eq!(still.paid_until.as_deref(), Some("2026-06-01"));

        let first = pay::apply_token(&platform, &started.token, "2026-05-01").await?;
        assert!(!first.already);
        assert_eq!(first.paid_until, "2026-07-01");
        let billed = prices::billing_of(&platform, "acme").await?.expect("after");
        assert_eq!(billed.paid_until.as_deref(), Some("2026-07-01"));

        let second = pay::apply_token(&platform, &started.token, "2026-05-01").await?;
        assert!(second.already);
        assert_eq!(second.paid_until, "2026-07-01");

        let webhook = pay::apply_webhook(&platform, &first.conversation_id, "2026-05-01").await?;
        assert!(webhook.already);
        let billed = prices::billing_of(&platform, "acme").await?.expect("once");
        assert_eq!(billed.paid_until.as_deref(), Some("2026-07-01"));
        Ok(())
    })
    .await
}

/// Two card payments that both pass the retrieve at the same moment each add
/// a month. Reading `paid_until` and then storing the date that read produced
/// lets both writes store the same next day.
#[tokio::test]
async fn two_card_payments_at_once_each_add_a_month() -> Result<()> {
    let fake = Fake::new("api-key", "secret")?;
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let db = xlarge_platform::db::Db::in_memory().await?;
        tenant::migrate(&db).await?;
        let platform = db.platform().await?;
        published(&platform).await?;
        prices::keep_billing(&platform, "acme", billing(), "test").await?;

        let left = pay::start_month(
            &platform,
            "acme",
            34_900,
            "https://xl.yerly.app/pay/iyzico/callback",
            Fake::buyer(),
            agreed(),
        )
        .await?;
        let right = pay::start_month(
            &platform,
            "acme",
            34_900,
            "https://xl.yerly.app/pay/iyzico/callback",
            Fake::buyer(),
            agreed(),
        )
        .await?;
        let one = platform.own_session().await?;
        let other = platform.own_session().await?;
        let (first, second) = tokio::join!(
            pay::apply_token(&one, &left.token, "2026-05-01"),
            pay::apply_token(&other, &right.token, "2026-05-01"),
        );
        let first = first?;
        let second = second?;
        assert!(!first.already);
        assert!(!second.already);
        let mut gained = vec![first.paid_until, second.paid_until];
        gained.sort();
        assert_eq!(gained, ["2026-07-01", "2026-08-01"]);
        let billed = prices::billing_of(&platform, "acme").await?.expect("after");
        assert_eq!(billed.paid_until.as_deref(), Some("2026-08-01"));
        let history = prices::billing_history(&platform, "acme").await?;
        let mut stacked: Vec<String> = history
            .iter()
            .filter(|row| row.who == "iyzico")
            .map(|row| {
                let after: Billing =
                    serde_json::from_str(&row.after).unwrap_or_else(|_| panic!("{}", row.after));
                after.paid_until.expect("until")
            })
            .collect();
        stacked.sort();
        assert_eq!(stacked, ["2026-07-01", "2026-08-01"]);
        Ok(())
    })
    .await
}

/// The month added inside the billing write clamps the way `add_month` does.
#[tokio::test]
async fn a_card_payment_from_the_last_day_of_january_lands_in_february() -> Result<()> {
    let fake = Fake::new("api-key", "secret")?;
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let db = xlarge_platform::db::Db::in_memory().await?;
        tenant::migrate(&db).await?;
        let platform = db.platform().await?;
        published(&platform).await?;

        let mut ordinary = billing();
        ordinary.paid_until = Some("2026-01-31".into());
        prices::keep_billing(&platform, "acme", ordinary, "test").await?;
        let started = pay::start_month(
            &platform,
            "acme",
            34_900,
            "https://xl.yerly.app/pay/iyzico/callback",
            Fake::buyer(),
            agreed(),
        )
        .await?;
        let applied = pay::apply_token(&platform, &started.token, "2026-01-15").await?;
        assert_eq!(applied.paid_until, "2026-02-28");

        let mut leap = billing();
        leap.paid_until = Some("2024-01-31".into());
        prices::keep_billing(&platform, "beta", leap, "test").await?;
        let started = pay::start_month(
            &platform,
            "beta",
            34_900,
            "https://xl.yerly.app/pay/iyzico/callback",
            Fake::buyer(),
            agreed(),
        )
        .await?;
        let applied = pay::apply_token(&platform, &started.token, "2024-01-15").await?;
        assert_eq!(applied.paid_until, "2024-02-29");
        Ok(())
    })
    .await
}

/// iyzico accepted the form and the process died before the token was stored.
/// The callback still carries the token, and that is enough to apply the month.
#[tokio::test]
async fn a_callback_applies_a_started_payment_whose_token_was_never_stored() -> Result<()> {
    let fake = Fake::new("api-key", "secret")?;
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        let db = xlarge_platform::db::Db::in_memory().await?;
        tenant::migrate(&db).await?;
        let platform = db.platform().await?;
        published(&platform).await?;
        prices::keep_billing(&platform, "acme", billing(), "test").await?;
        let started = pay::start_month(
            &platform,
            "acme",
            34_900,
            "https://xl.yerly.app/pay/iyzico/callback",
            Fake::buyer(),
            agreed(),
        )
        .await?;
        platform
            .conn()
            .query("UPDATE hosted_payment SET checkout_token = NONE WHERE tenant = 'acme'")
            .await
            .map_err(xlarge_platform::error::AppError::from)?
            .check()
            .map_err(xlarge_platform::error::AppError::from)?;
        let applied = pay::apply_token(&platform, &started.token, "2026-05-01").await?;
        assert!(!applied.already);
        assert_eq!(applied.paid_until, "2026-07-01");
        let again = pay::apply_webhook(&platform, &applied.conversation_id, "2026-05-01").await?;
        assert!(again.already);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_transfer_is_asked_once_received_once_and_lapses_after_seven_days() -> Result<()> {
    pay::serve_iban("TR330006100519786457841326");
    pay::serve_holder("Yerly Tech");
    let db = xlarge_platform::db::Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let platform = db.platform().await?;
    published(&platform).await?;
    prices::keep_billing(&platform, "acme", billing(), "test").await?;

    let amount = prices::prepaid(34_900, prices::QUARTER_TENTHS);
    let first = pay::ask_transfer(
        &platform,
        "acme",
        "quarter",
        amount,
        "TRY",
        "2026-05-01",
        agreed(),
    )
    .await?;
    assert_eq!(first.iban, "TR330006100519786457841326");
    assert_eq!(first.holder, "Yerly Tech");
    assert_eq!(first.amount_kurus, amount);
    assert_eq!(first.expires_on, "2026-05-08");
    assert!(first.reference.starts_with("XL"), "{}", first.reference);
    let again = pay::ask_transfer(
        &platform,
        "acme",
        "year",
        amount,
        "TRY",
        "2026-05-01",
        agreed(),
    )
    .await?;
    assert_eq!(again.reference, first.reference);
    assert_eq!(again.period, "quarter");
    assert_eq!(again.currency.as_deref(), Some("TRY"));

    let lapsed = pay::receive_transfer(
        &platform,
        "acme",
        &first.reference,
        "console:owner",
        "2026-05-09",
    )
    .await
    .expect_err("lapsed");
    assert_eq!(lapsed.code, "pay.lapsed");
    let still = prices::billing_of(&platform, "acme")
        .await?
        .expect("billing");
    assert_eq!(still.paid_until.as_deref(), Some("2026-06-01"));

    let year = prices::prepaid(34_900, prices::YEAR_TENTHS);
    let asked = pay::ask_transfer(
        &platform,
        "acme",
        "year",
        year,
        "TRY",
        "2026-05-10",
        agreed(),
    )
    .await?;
    assert_ne!(asked.reference, first.reference);
    let first_mark = pay::receive_transfer(
        &platform,
        "acme",
        &asked.reference,
        "console:owner",
        "2026-05-10",
    )
    .await?;
    assert!(!first_mark.already);
    assert_eq!(first_mark.paid_until, "2027-06-01");
    let billed = prices::billing_of(&platform, "acme").await?.expect("after");
    assert_eq!(billed.paid_until.as_deref(), Some("2027-06-01"));
    assert_eq!(billed.period, "year");
    let second = pay::receive_transfer(
        &platform,
        "acme",
        &asked.reference,
        "console:owner",
        "2026-05-10",
    )
    .await?;
    assert!(second.already);
    assert_eq!(second.paid_until, "2027-06-01");
    Ok(())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Kept {
    pre_information: bool,
    distance_contract: bool,
    no_withdrawal: bool,
    consent_version: String,
    kept: bool,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct One {
    id: String,
}

async fn card_consents(platform: &Handle) -> Result<Vec<Kept>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT pre_information, distance_contract, no_withdrawal, consent_version, consent_at != NONE AS kept FROM hosted_payment",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

async fn transfer_consents(platform: &Handle) -> Result<Vec<Kept>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT pre_information, distance_contract, no_withdrawal, consent_version, consent_at != NONE AS kept FROM transfer_request",
        )
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

async fn card_ids(platform: &Handle) -> Result<Vec<One>> {
    let mut response = platform
        .conn()
        .query("SELECT conversation_id AS id FROM hosted_payment")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

async fn transfer_ids(platform: &Handle) -> Result<Vec<One>> {
    let mut response = platform
        .conn()
        .query("SELECT reference AS id FROM transfer_request")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

fn assert_kept(rows: &[Kept]) {
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert!(rows[0].pre_information);
    assert!(rows[0].distance_contract);
    assert!(rows[0].no_withdrawal);
    assert_eq!(rows[0].consent_version, pay::CONSENT_VERSION);
    assert!(rows[0].kept);
}

#[tokio::test]
async fn a_checkout_or_a_transfer_without_both_consents_is_refused() -> Result<()> {
    let fake = Fake::new("api-key", "secret")?;
    pay::with_serve(fake.keys(), false, fake.egress(), async {
        pay::serve_iban("TR330006100519786457841326");
        let db = xlarge_platform::db::Db::in_memory().await?;
        tenant::migrate(&db).await?;
        let platform = db.platform().await?;
        published(&platform).await?;
        prices::keep_billing(&platform, "acme", billing(), "test").await?;

        let missing = pay::Consents {
            pre_information: false,
            distance_contract: false,
            no_withdrawal: false,
        };
        let only_pre = pay::Consents {
            pre_information: true,
            distance_contract: false,
            no_withdrawal: true,
        };
        let only_contract = pay::Consents {
            pre_information: false,
            distance_contract: true,
            no_withdrawal: true,
        };
        let documents_without_withdrawal = pay::Consents {
            pre_information: true,
            distance_contract: true,
            no_withdrawal: false,
        };
        let only_withdrawal = pay::Consents {
            pre_information: false,
            distance_contract: false,
            no_withdrawal: true,
        };
        for consents in [
            missing,
            only_pre,
            only_contract,
            documents_without_withdrawal,
            only_withdrawal,
        ] {
            let refused = pay::start_month(
                &platform,
                "acme",
                34_900,
                "https://xl.yerly.app/pay/iyzico/callback",
                Fake::buyer(),
                consents,
            )
            .await
            .expect_err("no consent");
            assert_eq!(refused.code, "pay.consent_required");
            let quarter = pay::ask_transfer(
                &platform,
                "acme",
                "quarter",
                87_300,
                "TRY",
                "2026-05-01",
                consents,
            )
            .await
            .expect_err("no consent");
            assert_eq!(quarter.code, "pay.consent_required");
            let year = pay::ask_transfer(
                &platform,
                "acme",
                "year",
                314_100,
                "TRY",
                "2026-05-01",
                consents,
            )
            .await
            .expect_err("no consent");
            assert_eq!(year.code, "pay.consent_required");
        }
        assert!(card_ids(&platform).await?.is_empty());
        assert!(transfer_ids(&platform).await?.is_empty());

        pay::start_month(
            &platform,
            "acme",
            34_900,
            "https://xl.yerly.app/pay/iyzico/callback",
            Fake::buyer(),
            agreed(),
        )
        .await?;
        assert_kept(&card_consents(&platform).await?);

        let asked = pay::ask_transfer(
            &platform,
            "acme",
            "quarter",
            87_300,
            "TRY",
            "2026-05-01",
            agreed(),
        )
        .await?;
        assert_kept(&transfer_consents(&platform).await?);
        let again = pay::ask_transfer(&platform, "acme", "year", 1, "TRY", "2026-05-01", missing)
            .await
            .expect_err("an open request still needs the boxes");
        assert_eq!(again.code, "pay.consent_required");
        let open =
            pay::ask_transfer(&platform, "acme", "year", 1, "TRY", "2026-05-01", agreed()).await?;
        assert_eq!(open.reference, asked.reference);
        assert_eq!(transfer_ids(&platform).await?.len(), 1);
        Ok(())
    })
    .await
}
