//! The IBAN on a subscription transfer (spec 171).
//!
//! The server takes only a real IBAN for the transfer instructions, and a
//! request already asked keeps the IBAN and the holder it showed when the
//! server's setting changes later.
//!
//! Its own binary: the served IBAN is one value for the whole process, and
//! this file changes it while other tests read it.

use xlarge_platform::error::Result;
use xlarge_platform::pay;
use xlarge_platform::prices::{self, Billing, Known, LineDraft, ListDraft};
use xlarge_platform::tenant;

const FIRST: &str = "TR330006100519786457841326";
const SECOND: &str = "TR120001200009876543210001";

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

#[tokio::test]
async fn transfer_instructions_take_only_a_real_iban_and_an_open_request_keeps_its_own()
-> Result<()> {
    let db = xlarge_platform::db::Db::in_memory().await?;
    tenant::migrate(&db).await?;
    let platform = db.platform().await?;
    published(&platform).await?;
    prices::keep_billing(&platform, "acme", billing(), "test").await?;
    prices::keep_billing(&platform, "beta", billing(), "test").await?;
    let amount = prices::prepaid(34_900, prices::QUARTER_TENTHS);

    // A typo in the last digit, a word, a short number: none is an IBAN.
    pay::serve_holder("Yerly Tech");
    for wrong in ["TR330006100519786457841327", "pay us in cash", "TR33000610"] {
        pay::serve_iban(wrong);
        let refused = pay::ask_transfer(
            &platform,
            "acme",
            "quarter",
            amount,
            "TRY",
            "2026-05-01",
            agreed(),
        )
        .await
        .expect_err(wrong);
        assert_eq!(refused.code, "pay.bad_iban", "{wrong}");
    }
    assert!(pay::open_transfer(&platform, "acme").await?.is_none());

    // Spaces and lower case are how people write one; it is shown compact.
    pay::serve_iban("tr33 0006 1005 1978 6457 8413 26");
    let asked = pay::ask_transfer(
        &platform,
        "acme",
        "quarter",
        amount,
        "TRY",
        "2026-05-01",
        agreed(),
    )
    .await?;
    assert_eq!(asked.iban, FIRST);
    assert_eq!(asked.holder, "Yerly Tech");

    // The server's account changes while the request waits: the request keeps
    // what it showed, and a new one shows the new account.
    pay::serve_iban(SECOND);
    pay::serve_holder("Someone Else");
    let open = pay::open_transfer(&platform, "acme").await?.expect("open");
    assert_eq!(open.reference, asked.reference);
    assert_eq!(open.iban, FIRST);
    assert_eq!(open.holder, "Yerly Tech");
    let again = pay::ask_transfer(
        &platform,
        "acme",
        "quarter",
        amount,
        "TRY",
        "2026-05-02",
        agreed(),
    )
    .await?;
    assert_eq!(again.reference, asked.reference);
    assert_eq!(again.iban, FIRST);
    assert_eq!(again.holder, "Yerly Tech");
    let other = pay::ask_transfer(
        &platform,
        "beta",
        "quarter",
        amount,
        "TRY",
        "2026-05-02",
        agreed(),
    )
    .await?;
    assert_eq!(other.iban, SECOND);
    assert_eq!(other.holder, "Someone Else");
    let waiting = pay::waiting(&platform).await?;
    let shown = |tenant: &str| {
        waiting
            .iter()
            .find(|row| row.tenant == tenant)
            .map(|row| (row.iban.clone(), row.holder.clone()))
            .expect(tenant)
    };
    assert_eq!(shown("acme"), (FIRST.to_string(), "Yerly Tech".to_string()));
    assert_eq!(
        shown("beta"),
        (SECOND.to_string(), "Someone Else".to_string())
    );

    // A broken setting later never reaches a request already asked.
    pay::serve_iban("pay us in cash");
    let open = pay::open_transfer(&platform, "acme").await?.expect("open");
    assert_eq!(open.iban, FIRST);
    assert_eq!(pay::waiting(&platform).await?.len(), 2);
    Ok(())
}
