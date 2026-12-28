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

/// The invoice as a version before the file's two places issued it: counted in
/// thousandths, with the figures it kept then.
async fn issued_in_thousandths(w: &World, net: Decimal, rate: &str) -> Result<()> {
    let base = xlarge_platform::money::Rounding::HalfUp.apply(net * d(rate) * d("100"), 0);
    w.handle
        .conn()
        .query(
            "OPTION IMPORT;
             UPDATE type::record('invoice', $id) SET places = 3,
                 base_net = <int> $base, base_vat = 0, base_owed = <int> $base;
             UPDATE invoice_line SET issued_net = $net, issued_vat = 0dec
                 WHERE invoice = type::record('invoice', $id);",
        )
        .bind(("id", w.invoice.clone()))
        .bind(("net", net))
        .bind(("base", base))
        .await?
        .check()?;
    let now = invoices::get(&w.handle, &w.invoice).await?;
    assert_eq!((now.row.places, now.open), (3, net));
    Ok(())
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
    // An invoice still counted in thousandths takes new notes at the two places
    // of their files. Its other amounts keep an odd thousandth.
    let thousandths = (code, places) == ("KWD", 3);
    let units = |n| {
        if thousandths {
            Decimal::new(n * 11, 3)
        } else {
            Decimal::new(n, places)
        }
    };
    let noted = if thousandths {
        Decimal::new(1, 2)
    } else {
        units(1)
    };
    let w = crate::fx::in_currency(&db, &units(4).to_string(), rate, code).await?;
    if thousandths {
        issued_in_thousandths(&w, units(4), rate).await?;
    }
    // What the provider is asked for is in the currency's own minor units: a
    // hundredth of a dinar is ten of them.
    let minor = |n: i64| match (code, places) {
        ("KWD", 2) => n * 10,
        ("KWD", _) => n * 11,
        _ => n,
    };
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
                tx = engine::begin(&w.owner, "transfer", "invoice", &w.invoice, minor(3), code)
                    .await?
                    .id;
                engine::confirm(&w.owner, &tx).await?;
            }
            Step::Part => {
                engine::refund(&w.owner, &tx, minor(2)).await?;
            }
            Step::Last => {
                engine::refund(&w.owner, &tx, minor(1)).await?;
                cleared = true;
            }
            Step::Credit => {
                note(&w, noted, false).await?;
            }
            Step::Debit => {
                note(&w, noted, true).await?;
            }
            Step::Return => {
                back = returned(&w, "0.75").await?.id;
            }
            Step::VoidReturn => {
                let version = collections::get_return(&w.handle, &back).await?.row.version;
                collections::void_return(&w.owner, voiding(&back, version)).await?;
            }
            Step::Other => {
                other = collections::record_payment(&w.owner, payment_input(&w, "cash", noted))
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

/// The same two sequences on an invoice that counts dinars at the two places
/// its file prints.
#[tokio::test]
async fn settlement_properties_last_refund_kwd_at_two_places() -> Result<()> {
    last_refund("KWD", 2, "135").await
}

#[tokio::test]
async fn dinar_last_refund_and_settling_return_at_two_places() -> Result<()> {
    use Step::*;
    sequence(
        "KWD",
        2,
        "135",
        "135",
        &[Pay, Part, Credit, Last, Return, Debit, Other, VoidOther],
        0x55,
    )
    .await
}
