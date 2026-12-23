//! A bounded product of currency precision, rate, operation order and
//! posting boundaries. Each prefix is checked against the actual journal.
use super::*;

#[derive(Clone, Copy, Debug)]
enum Step {
    Pay,
    Part,
    Last,
    Credit,
    Debit,
    Return,
    VoidReturn,
    Other,
    VoidOther,
    Cancel,
}

async fn sequence(
    code: &str,
    places: u32,
    rate: &str,
    paid_at: &str,
    steps: &[Step],
    mask: u16,
) -> Result<()> {
    let db = november().await?;
    let units = |n| Decimal::new(n, places);
    let w = crate::fx::in_currency(&db, &units(4).to_string(), rate, code).await?;
    crate::fx::rate_today(&w, code, paid_at).await?;
    let mut journal = Journal::default();
    let mut tx = String::new();
    let mut back = String::new();
    let mut other = String::new();
    let mut cleared = false;
    journal.check(&w, false).await?;
    for (index, step) in steps.iter().enumerate() {
        match step {
            Step::Pay => {
                tx = engine::begin(&w.owner, "transfer", "invoice", &w.invoice, 3, code)
                    .await?
                    .id;
                engine::confirm(&w.owner, &tx).await?;
            }
            Step::Part => {
                engine::refund(&w.owner, &tx, 2).await?;
            }
            Step::Last => {
                engine::refund(&w.owner, &tx, 1).await?;
                cleared = true;
            }
            Step::Credit => {
                note(&w, units(1), false).await?;
            }
            Step::Debit => {
                note(&w, units(1), true).await?;
            }
            Step::Return => {
                back = returned(&w, "0.75").await?.id;
            }
            Step::VoidReturn => {
                let version = collections::get_return(&w.handle, &back).await?.row.version;
                collections::void_return(&w.owner, voiding(&back, version)).await?;
            }
            Step::Other => {
                other = collections::record_payment(&w.owner, payment_input(&w, "cash", units(1)))
                    .await?
                    .id;
            }
            Step::VoidOther => {
                let version = collections::payment(&w.handle, &other).await?.version;
                collections::void_payment(&w.owner, voiding(&other, version)).await?;
            }
            Step::Cancel => {
                cancel(&w).await?;
            }
        }
        if mask & (1 << index) != 0 {
            journal.check(&w, cleared).await?;
        }
    }
    journal.check(&w, cleared).await?;
    twice(&w).await?;
    Ok(())
}

#[tokio::test]
async fn yen_last_refund_and_settling_return() -> Result<()> {
    use Step::*;
    sequence(
        "JPY",
        0,
        "0.255",
        "0.255",
        &[Pay, Part, Credit, Last, Return, Debit, Other, VoidOther],
        0xff,
    )
    .await
}

#[tokio::test]
async fn dinar_last_refund_and_settling_return() -> Result<()> {
    use Step::*;
    sequence(
        "KWD",
        3,
        "135",
        "135",
        &[Pay, Part, Credit, Last, Return, Debit, Other, VoidOther],
        0x55,
    )
    .await
}

#[tokio::test]
async fn two_payments_void_and_cancel() -> Result<()> {
    use Step::*;
    sequence(
        "USD",
        2,
        "41.50",
        "42.50",
        &[
            Pay, Other, Part, Return, Last, VoidReturn, VoidOther, Cancel,
        ],
        0xaa,
    )
    .await
}

async fn last_refund(currency: &str, places: u32, rate: &str) -> Result<()> {
    use Step::*;
    sequence(
        currency,
        places,
        rate,
        rate,
        &[Pay, Part, Credit, Last, Return],
        u16::MAX,
    )
    .await
}

#[tokio::test]
async fn settlement_properties_last_refund_usd() -> Result<()> {
    last_refund("USD", 2, "41.50").await
}
#[tokio::test]
async fn settlement_properties_last_refund_jpy() -> Result<()> {
    last_refund("JPY", 0, "0.255").await
}
#[tokio::test]
async fn settlement_properties_last_refund_kwd() -> Result<()> {
    last_refund("KWD", 3, "135").await
}
