//! The Central Bank's daily rates (spec 023): nothing is called until the
//! workspace sets an address, an address inside is refused, and the bulletin
//! is read into each offered currency's rate for its day, `source = 'tcmb'`,
//! with its selling rate beside it; an answer that is not the bulletin changes
//! no rate and is kept as the last error.

use std::net::IpAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rust_decimal::Decimal;
use xlarge_module_currency::central_bank::{self, SettingSource};
use xlarge_module_currency::{actions, published};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::egress::{Answer, Egress};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::tenant::{self, NewTenant};

const BULLETIN: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Tarih_Date Tarih="02.10.2026" Date="10/02/2026" Bulten_No="2026/188">
  <Currency CrossOrder="0" Kod="USD" CurrencyCode="USD">
    <Unit>1</Unit>
    <ForexBuying>41.6210</ForexBuying>
    <ForexSelling>41.6960</ForexSelling>
  </Currency>
  <Currency CrossOrder="10" Kod="JPY" CurrencyCode="JPY">
    <Unit>100</Unit>
    <ForexBuying>28.1534</ForexBuying>
    <ForexSelling>28.3398</ForexSelling>
  </Currency>
</Tarih_Date>"#;

async fn ready() -> Result<Ctx> {
    ready_in("TRY").await
}

async fn ready_in(currency: &str) -> Result<Ctx> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    xlarge_module_currency::migrate(&handle).await?;
    actions::seed(&handle).await?;
    Ctx::system(&db, &Store::in_memory(), "acme").await
}

/// A network on which every name is `address`, answering `answer` and
/// counting the calls.
fn network(address: &str, answer: (u16, &str)) -> (Egress, Arc<AtomicUsize>) {
    let address: IpAddr = address.parse().expect("an address");
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let answer = Arc::new(Mutex::new((answer.0, answer.1.as_bytes().to_vec())));
    let egress = Egress::stand_in(
        Arc::new(move |_| Box::pin(async move { Ok(vec![address]) })),
        Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            let (status, body) = answer.lock().expect("the answer").clone();
            Box::pin(async move { Ok(Answer { status, body }) })
        }),
    );
    (egress, calls)
}

#[tokio::test]
async fn nothing_is_called_until_an_address_is_set_and_one_inside_is_refused() -> Result<()> {
    let ctx = ready().await?;
    let (public, calls) = network("93.184.216.34", (200, BULLETIN));
    let shown = central_bank::source(ctx.handle()).await?;
    assert_eq!(shown.url, None);
    assert_eq!(shown.suggested, central_bank::SUGGESTED);
    let fetched = central_bank::fetch(&ctx, &public).await?;
    assert!(fetched.off);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "the suggested address is never called"
    );

    let (inside, _) = network("10.0.0.7", (200, BULLETIN));
    for (egress, url, code) in [
        (
            &inside,
            "https://rates.example.com/today.xml",
            "egress.address_refused",
        ),
        (
            &public,
            "https://169.254.169.254/today.xml",
            "egress.address_refused",
        ),
        (
            &public,
            "http://www.tcmb.gov.tr/kurlar/today.xml",
            "egress.https_only",
        ),
    ] {
        let err = central_bank::set_source(
            &ctx,
            egress,
            SettingSource {
                url: Some(url.into()),
            },
        )
        .await
        .expect_err(url);
        assert_eq!(err.code, code, "{url}");
    }
    assert_eq!(central_bank::source(ctx.handle()).await?.url, None);
    Ok(())
}

#[tokio::test]
async fn the_bulletin_is_read_into_each_offered_currency_s_rate_for_its_day() -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/central_bank.toml"))
        .expect("central bank");
    let path = screen
        .components
        .iter()
        .find(|c| c.id == "fetch")
        .expect("fetch")
        .properties["when"]
        .as_str()
        .expect("when");
    let read = actions::definitions()
        .into_iter()
        .find(|a| a.name == "currency.source")
        .expect("source");
    let visible = |source: serde_json::Value| {
        let data = serde_json::json!({"source":source});
        let flag = data.pointer(path).expect("flag");
        flag.as_bool()
            .unwrap_or_else(|| flag.as_str().is_some_and(|s| !s.is_empty()))
    };
    let ctx = ready().await?;
    let (egress, calls) = network("93.184.216.34", (200, BULLETIN));
    central_bank::set_source(
        &ctx,
        &egress,
        SettingSource {
            url: Some(central_bank::SUGGESTED.into()),
        },
    )
    .await?;
    let other = ready_in("USD").await?;
    central_bank::set_source(
        &other,
        &egress,
        SettingSource {
            url: Some(central_bank::SUGGESTED.into()),
        },
    )
    .await?;
    for (who, expected) in [(&ctx, true), (&other, false)] {
        assert_eq!(
            visible((read.handler)(who.clone(), serde_json::json!({})).await?),
            expected
        );
    }
    assert_eq!(
        central_bank::fetch(&other, &egress)
            .await
            .expect_err("lira only")
            .code,
        "currency.central_bank_needs_lira"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let fetched = central_bank::fetch(&ctx, &egress).await?;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(fetched.day.as_deref(), Some("2026-10-02"));
    // The dollar is offered; the yen is not, and is left alone.
    assert_eq!(fetched.written, 1);
    let dollar = published::rate_on(ctx.handle(), "USD", "2026-10-02")
        .await?
        .expect("the dollar's rate");
    assert_eq!(
        dollar.rate,
        Decimal::from_str_exact("41.621").expect("a number")
    );
    assert_eq!(dollar.source, "tcmb");
    assert_eq!(
        published::rate_on(ctx.handle(), "JPY", "2026-10-02").await?,
        None
    );
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE selling FROM exchange_rate WHERE day = '2026-10-02'")
        .await?;
    let selling: Vec<Decimal> = response.take(0)?;
    assert_eq!(
        selling,
        vec![Decimal::from_str_exact("41.696").expect("a number")]
    );
    let shown = central_bank::source(ctx.handle()).await?;
    assert_eq!(shown.last_day.as_deref(), Some("2026-10-02"));
    assert_eq!(shown.last_error, None);
    Ok(())
}

#[tokio::test]
async fn an_answer_that_is_not_the_bulletin_changes_no_rate() -> Result<()> {
    let ctx = ready().await?;
    let (egress, _) = network("93.184.216.34", (200, "<html>a page</html>"));
    central_bank::set_source(
        &ctx,
        &egress,
        SettingSource {
            url: Some(central_bank::SUGGESTED.into()),
        },
    )
    .await?;
    let err = central_bank::fetch(&ctx, &egress)
        .await
        .expect_err("not the bulletin");
    assert_eq!(err.code, "currency.central_bank_unreadable");
    assert_eq!(
        central_bank::source(ctx.handle())
            .await?
            .last_error
            .as_deref(),
        Some("unreadable")
    );
    assert_eq!(
        published::rate_on(ctx.handle(), "USD", "2026-12-31").await?,
        None
    );

    let (down, _) = network("93.184.216.34", (503, ""));
    let err = central_bank::fetch(&ctx, &down)
        .await
        .expect_err("an address that is down");
    assert_eq!(err.code, "currency.central_bank_unreachable");
    assert_eq!(
        central_bank::source(ctx.handle())
            .await?
            .last_error
            .as_deref(),
        Some("unreachable")
    );
    Ok(())
}
