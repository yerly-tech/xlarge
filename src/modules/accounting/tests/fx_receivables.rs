//! A foreign-currency invoice settled in parts (the receivables spec, steps 2
//! and 3): each payment, credit note and customer return stores, when it is
//! recorded, the lira it takes off 120, worked out from what the invoice has
//! settled so far, so the document that settles the last cent takes the last
//! kurus and 120 ends at exactly nought. An invoice stores its lira net, VAT
//! and owed at issue, the VAT converted on its own. The posting run only reads
//! them; rows an older build wrote keep the formula they were posted with.
//! Every test runs the posting twice: the second run posts, reverses and
//! waits for nothing.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_accounting::model::{Closing, Reopening};
use xlarge_module_accounting::{ledger, posting};
use xlarge_module_invoice::model::{
    Invoice, Issuing, NewInvoice, NewLine, NewPayment, NewReturn, NewReturnLine, Voiding,
};
use xlarge_module_invoice::{collections, invoices, notes, published};
use xlarge_platform::clock::Clock;
use xlarge_platform::error::{AppError, Result};

use crate::posting::{World, an_invoice, d, posted, ready};

mod histories;
mod old_rounding;
mod price_credits;
mod upgrade;

type Lines = Vec<(String, Decimal, Decimal, Option<String>)>;

/// The dollar's rate on a day, as the currency screen types it.
async fn usd_rate(world: &World, day: &str, rate: &str) -> Result<()> {
    day_rate(world, "USD", day, rate).await
}

async fn day_rate(world: &World, currency: &str, day: &str, rate: &str) -> Result<()> {
    xlarge_module_currency::actions::set_rate(
        &world.handle,
        serde_json::from_value(json!({ "currency": currency, "day": day, "rate": rate }))
            .expect("a rate"),
        "TRY",
        "2026-09-30",
        world.ctx.actor(),
    )
    .await?;
    Ok(())
}

/// A dollar invoice of one line for the customer.
async fn usd_invoice(world: &World, line: (&str, &str, &str), rate: &str) -> Result<Invoice> {
    an_invoice(world, &world.customer, Some("USD"), line, Some(rate)).await
}

async fn pay(world: &World, invoice: &str, amount: &str) -> Result<String> {
    Ok(collections::record_payment(
        &world.ctx,
        NewPayment {
            id: invoice.to_string(),
            paid_on: "2026-09-30".into(),
            amount: d(amount),
            method: "transfer".into(),
            reference: None,
        },
    )
    .await?
    .id)
}

async fn credit_at(world: &World, id: &str, position: i64, net: &str) -> Result<notes::Note> {
    notes::credit_note(
        &world.ctx,
        notes::NewNote {
            invoice: id.into(),
            lines: vec![notes::NewNoteLine {
                position,
                net: d(net),
            }],
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await
}

async fn credit(world: &World, invoice: &str, net: &str) -> Result<String> {
    Ok(credit_at(world, invoice, 1, net).await?.id)
}

/// Invariant 7: the run, then a second run right after it that posts 0,
/// reverses 0 and waits 0. What the first did is handed back.
async fn twice(world: &World) -> Result<posting::Ran> {
    let ran = posting::run(&world.ctx).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    let again = posting::run(&world.ctx).await?;
    assert!(again.refused.is_empty(), "{:?}", again.refused);
    assert_eq!(
        (again.posted, again.reversed, again.waiting),
        (0, 0, 0),
        "the second run: {again:?}"
    );
    Ok(ran)
}

/// The entry standing for a document: its id, so a later action can be shown
/// to have left it where it was.
async fn standing(world: &World, document: &str) -> Result<Option<String>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM journal_entry
             WHERE document = $document AND source = 'posting'
               AND (ledger ?? 'VUK') = 'VUK'
               AND (SELECT VALUE id FROM journal_entry WHERE reverses = $parent.id
                   AND (ledger ?? 'VUK') = 'VUK')[0] = NONE",
        )
        .bind(("document", document.to_string()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(ids.into_iter().next())
}

/// What the VUK journal adds up to, every entry and its reversals counted.
#[derive(Debug, Default)]
struct Books {
    /// 120 for the customer, debit less credit.
    receivable: Decimal,
    withheld: Decimal,
    /// 102, debit less credit.
    bank: Decimal,
    /// 646 credit less debit, and 656 debit less credit.
    gain: Decimal,
    loss: Decimal,
    /// 600 credit less debit, and 391 the same.
    revenue: Decimal,
    returns: Decimal,
    output_vat: Decimal,
    input_vat: Decimal,
}

/// The books, and invariant 2: every entry balances.
async fn books(world: &World) -> Result<Books> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK'")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    let mut out = Books::default();
    for id in ids {
        let entry = ledger::entry(&world.handle, &id).await?;
        let (mut debit, mut credit) = (Decimal::ZERO, Decimal::ZERO);
        for line in entry.lines {
            debit += line.debit;
            credit += line.credit;
            let moved = line.debit - line.credit;
            match line.account.as_str() {
                "120" if line.partner.as_deref() == Some(world.customer.as_str()) => {
                    out.receivable += moved;
                }
                "136.01" | "360" => out.withheld += moved,
                "102" => out.bank += moved,
                "646" => out.gain -= moved,
                "656" => out.loss += moved,
                "600" => out.revenue -= moved,
                "610" => out.returns += moved,
                "391" => out.output_vat -= moved,
                "191" => out.input_vat += moved,
                _ => {}
            }
        }
        assert_eq!(debit, credit, "entry {id} balances");
    }
    Ok(out)
}

/// Invariant 1: nothing open in dollars is nothing on 120 in lira.
async fn closed_at_zero(world: &World, invoice: &str) -> Result<Books> {
    let found = invoices::get(&world.handle, invoice).await?;
    assert_eq!(found.open, d("0"), "nothing is open in dollars");
    assert_eq!(found.credit, d("0"), "nothing is the customer's credit");
    let books = books(world).await?;
    assert_eq!(books.receivable, d("0"), "120 is nought in lira: {books:?}");
    Ok(books)
}

fn paid_lines(world: &World, bank: &str, receivable: &str) -> Lines {
    vec![
        ("102".into(), d(bank), d("0"), None),
        (
            "120".into(),
            d("0"),
            d(receivable),
            Some(world.customer.clone()),
        ),
    ]
}

fn gained(amount: &str) -> Lines {
    vec![
        ("102".into(), d(amount), d("0"), None),
        ("646".into(), d("0"), d(amount), None),
    ]
}

/// What the business earned in the month, whole and by product and by
/// customer, meets what the ledger's revenue says.
async fn assert_profit(world: &World, expected: Decimal) -> Result<()> {
    let period =
        xlarge_platform::clock::Period::asked("this_month", None, None, world.ctx.today().date)?;
    let earned = xlarge_module_accounting::profit::profitability(&world.ctx, period).await?;
    assert_eq!(earned.revenue, expected);
    for rows in [&earned.by_product, &earned.by_customer] {
        assert_eq!(
            rows.iter().map(|row| row.revenue).sum::<Decimal>(),
            expected
        );
    }
    Ok(())
}

/// Rows written as an older build wrote them: no stored lira amounts. The
/// import option runs no event, as a restored backup does.
async fn as_an_older_build_wrote_them(world: &World) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
             UPDATE invoice SET base_net = NONE, base_vat = NONE, base_owed = NONE;
             UPDATE invoice_payment SET base_settled = NONE, base_cash = NONE, cash_rate = NONE;
             UPDATE invoice_note SET base_settled = NONE, base_gross = NONE, base_vat = NONE;
             UPDATE invoice_return SET base_settled = NONE, base_vat = NONE, base_withheld = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_invoice::migrate(&world.handle).await?;
    Ok(())
}

// T1: 3.33 and then 6.67 dollars of a 10.00 invoice at 41.50 leave 120 at
// nought: the second takes 276.80, not its own 276.81.
#[tokio::test]
async fn a_dollar_invoice_paid_in_two_parts_leaves_120_at_zero() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let first = pay(&world, &invoice.row.id, "3.33").await?;
    twice(&world).await?;
    let second = pay(&world, &invoice.row.id, "6.67").await?;
    let ran = twice(&world).await?;
    assert_eq!(ran.posted, 1, "only the second payment: {ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("payment:{first}")).await?,
        paid_lines(&world, "138.20", "138.20")
    );
    assert_eq!(
        posted(&world.handle, &format!("payment:{second}")).await?,
        paid_lines(&world, "276.80", "276.80")
    );
    // Invariant 5: the rates are equal, so there is no exchange difference.
    for payment in [&first, &second] {
        assert!(
            posted(&world.handle, &format!("fx:{payment}"))
                .await?
                .is_empty()
        );
    }
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    // Invariant 6: 102 is the cash of the live payments.
    assert_eq!(books.bank, d("415"));
    assert_eq!((books.gain, books.loss), (d("0"), d("0")));
    Ok(())
}

// T2: 8.33 dollars and 20 percent VAT, 10.00 gross at 41.50: the gross is
// converted (415.00), the VAT on its own (69.31), and the net is the rest.
#[tokio::test]
async fn the_vat_of_a_dollar_invoice_is_converted_on_its_own() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "8.33", "KDV20"), "41.5").await?;
    let paid = pay(&world, &invoice.row.id, "10").await?;
    twice(&world).await?;
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", invoice.row.id)).await?,
        vec![
            (
                "120".into(),
                d("415.00"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("600".into(), d("0"), d("345.69"), None),
            ("391".into(), d("0"), d("69.31"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("payment:{paid}")).await?,
        paid_lines(&world, "415", "415")
    );
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    assert_eq!(books.output_vat, d("69.31"));
    assert_eq!(books.revenue, d("345.69"));
    Ok(())
}

// T4: a credit note that closes the invoice after a part payment takes the
// last kurus on revenue and never rewrites the payment's entry.
#[tokio::test]
async fn a_credit_note_after_a_payment_leaves_the_payment_entry_alone() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let paid = pay(&world, &invoice.row.id, "3.33").await?;
    twice(&world).await?;
    let document = format!("payment:{paid}");
    let entry = standing(&world, &document).await?;
    assert!(entry.is_some());
    let note = credit(&world, &invoice.row.id, "6.67").await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("note:{note}")).await?,
        vec![
            ("600".into(), d("276.80"), d("0"), None),
            (
                "120".into(),
                d("0"),
                d("276.80"),
                Some(world.customer.clone())
            ),
        ]
    );
    // Invariant 3: the payment keeps its entry, line for line.
    assert_eq!(standing(&world, &document).await?, entry);
    assert_eq!(
        posted(&world.handle, &document).await?,
        paid_lines(&world, "138.20", "138.20")
    );
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    assert_eq!(books.revenue, d("138.20"));
    assert_profit(&world, d("138.20")).await
}

// T9: the first of two payments voided after the second closed the invoice:
// the second keeps its entry, and the payment that closes it again takes
// what is left of 120.
#[tokio::test]
async fn voiding_the_first_of_two_payments_leaves_the_second_alone() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let first = pay(&world, &invoice.row.id, "3.33").await?;
    let second = pay(&world, &invoice.row.id, "6.67").await?;
    twice(&world).await?;
    let document = format!("payment:{second}");
    let entry = standing(&world, &document).await?;
    let found = collections::payment(&world.handle, &first).await?;
    collections::void_payment(
        &world.ctx,
        Voiding {
            id: first.clone(),
            version: found.version,
            void_reason: Some("bounced".into()),
        },
    )
    .await?;
    let ran = twice(&world).await?;
    // The payment stays at 276.80. On its own it would take 276.81.
    assert_eq!((ran.posted, ran.reversed), (1, 1), "{ran:?}");
    assert_eq!(books(&world).await?.receivable, d("138.19"));
    assert_eq!(standing(&world, &document).await?, entry);
    assert_eq!(
        posted(&world.handle, &document).await?,
        paid_lines(&world, "276.80", "276.80")
    );
    let again = pay(&world, &invoice.row.id, "3.33").await?;
    twice(&world).await?;
    assert_eq!(standing(&world, &document).await?, entry);
    assert_eq!(
        posted(&world.handle, &format!("payment:{again}")).await?,
        paid_lines(&world, "138.19", "138.19")
    );
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    assert_eq!(books.bank, d("414.99"));
    Ok(())
}

// T10: 0.04 dollars at 0.5 is two kurus. Four payments of a cent take 1, 0,
// 1 and 0 kurus off 120, never below nought; paid at the invoice's rate, the
// bank gets what 120 gives up and there is no exchange difference.
#[tokio::test]
async fn four_cents_at_half_a_lira_take_one_none_one_none_off_120() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "0.5").await?;
    let invoice = usd_invoice(&world, ("1", "0.04", "KDV0"), "0.5").await?;
    let mut paid = Vec::new();
    for _ in 0..4 {
        paid.push(pay(&world, &invoice.row.id, "0.01").await?);
        twice(&world).await?;
    }
    for (at, payment) in paid.iter().enumerate() {
        let entry = if at % 2 == 0 {
            paid_lines(&world, "0.01", "0.01")
        } else {
            Vec::new()
        };
        assert_eq!(
            posted(&world.handle, &format!("payment:{payment}")).await?,
            entry,
            "payment {at}"
        );
        assert!(
            posted(&world.handle, &format!("fx:{payment}"))
                .await?
                .is_empty(),
            "difference {at}"
        );
    }
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    assert_eq!(books.bank, d("0.02"));
    assert_eq!((books.gain, books.loss), (d("0"), d("0")));
    Ok(())
}

// T11: a debit note after the invoice was paid in full raises what is owed
// and what 120 holds; paid in two parts, 120 ends at nought again.
#[tokio::test]
async fn a_debit_note_after_full_payment_then_paid_in_parts_leaves_120_at_zero() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let full = pay(&world, &invoice.row.id, "10").await?;
    twice(&world).await?;
    let entries = [
        standing(&world, &format!("invoice:{}", invoice.row.id)).await?,
        standing(&world, &format!("payment:{full}")).await?,
    ];
    let note = notes::debit_note(
        &world.ctx,
        notes::NewNote {
            invoice: invoice.row.id.clone(),
            lines: vec![notes::NewNoteLine {
                position: 1,
                net: d("1"),
            }],
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    twice(&world).await?;
    assert_eq!(
        posted(&world.handle, &format!("note:{}", note.id)).await?,
        vec![
            (
                "120".into(),
                d("41.50"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("600".into(), d("0"), d("41.50"), None),
        ]
    );
    let part = pay(&world, &invoice.row.id, "0.33").await?;
    twice(&world).await?;
    let rest = pay(&world, &invoice.row.id, "0.67").await?;
    twice(&world).await?;
    assert_eq!(
        posted(&world.handle, &format!("payment:{part}")).await?,
        paid_lines(&world, "13.70", "13.70")
    );
    assert_eq!(
        posted(&world.handle, &format!("payment:{rest}")).await?,
        paid_lines(&world, "27.80", "27.80")
    );
    // Invariant 3: the invoice and the first payment were never reposted.
    assert_eq!(
        [
            standing(&world, &format!("invoice:{}", invoice.row.id)).await?,
            standing(&world, &format!("payment:{full}")).await?,
        ],
        entries
    );
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    assert_eq!(books.bank, d("456.50"));
    Ok(())
}

// T12: a customer's return that closes the invoice after a part payment takes
// what is left of 120, the last kurus on 610.
#[tokio::test]
async fn a_closing_customer_return_takes_what_is_left_of_120() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("10", "1", "KDV0"), "41.5").await?;
    let paid = pay(&world, &invoice.row.id, "3.33").await?;
    twice(&world).await?;
    let entry = standing(&world, &format!("payment:{paid}")).await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: invoice.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 1,
            qty: d("6.67"),
        },
    )
    .await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("return:{}", back.row.id)).await?,
        vec![
            ("610".into(), d("276.80"), d("0"), None),
            (
                "120".into(),
                d("0"),
                d("276.80"),
                Some(world.customer.clone())
            ),
        ]
    );
    assert_eq!(standing(&world, &format!("payment:{paid}")).await?, entry);
    closed_at_zero(&world, &invoice.row.id).await?;
    assert_profit(&world, d("138.20")).await
}

// T13: entries an older build posted are not posted again. Its invoice keeps
// 415.01 on 120, its payment 138.20; the payments recorded after the upgrade
// take what is left of that, so 120 still ends at nought.
#[tokio::test]
async fn legacy_entries_are_not_reposted_and_their_invoice_still_closes() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "8.33", "KDV20"), "41.5").await?;
    let old = pay(&world, &invoice.row.id, "3.33").await?;
    as_an_older_build_wrote_them(&world).await?;
    twice(&world).await?;
    let document = format!("invoice:{}", invoice.row.id);
    let legacy = vec![
        (
            "120".into(),
            d("415.01"),
            d("0"),
            Some(world.customer.clone()),
        ),
        ("600".into(), d("0"), d("345.70"), None),
        ("391".into(), d("0"), d("69.31"), None),
    ];
    assert_eq!(posted(&world.handle, &document).await?, legacy);
    let entries = [
        standing(&world, &document).await?,
        standing(&world, &format!("payment:{old}")).await?,
    ];
    let mut new = Vec::new();
    for amount in ["3.33", "1.67", "1.67"] {
        new.push(pay(&world, &invoice.row.id, amount).await?);
        let ran = twice(&world).await?;
        assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    }
    assert_eq!(posted(&world.handle, &document).await?, legacy);
    assert_eq!(
        posted(&world.handle, &format!("payment:{old}")).await?,
        paid_lines(&world, "138.20", "138.20")
    );
    assert_eq!(
        [
            standing(&world, &document).await?,
            standing(&world, &format!("payment:{old}")).await?,
        ],
        entries
    );
    let taken: Vec<Lines> = vec![
        paid_lines(&world, "138.20", "138.20"),
        paid_lines(&world, "69.30", "69.30"),
        paid_lines(&world, "69.31", "69.31"),
    ];
    for (payment, lines) in new.iter().zip(taken) {
        assert_eq!(
            posted(&world.handle, &format!("payment:{payment}")).await?,
            lines
        );
    }
    closed_at_zero(&world, &invoice.row.id).await?;
    Ok(())
}

#[tokio::test]
async fn voiding_a_payment_moves_one_kurus_to_the_return() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let sale = usd_invoice(&world, ("2", "0.01", "KDV0"), "41.5").await?;
    let id = &sale.row.id;
    let payment = pay(&world, id, "0.01").await?;
    let (_, back) = return_part(&world, id, 1, "1").await?;
    twice(&world).await?;
    let document = format!("return:{}", back.id);
    let original = posted(&world.handle, &document).await?;
    assert!(original.contains(&("610".into(), d("0.41"), d("0"), None)));
    collections::void_payment(
        &world.ctx,
        Voiding {
            version: collections::payment(&world.handle, &payment).await?.version,
            id: payment.clone(),
            void_reason: Some("Correction".into()),
        },
    )
    .await?;
    twice(&world).await?;
    assert_eq!(posted(&world.handle, &document).await?, original);
    let change = format!("closing:void_payment:{payment}:return.slip:1");
    let lines = posted(&world.handle, &change).await?;
    assert!(lines.contains(&("610".into(), d("0.01"), d("0"), None)));
    assert_eq!(books(&world).await?.receivable, d("0.41"));
    return_units(&world, id, 1, "1").await?;
    twice(&world).await?;
    closed_at_zero(&world, id).await?;
    Ok(())
}

/// The upgrade: rows from before the stored amounts read as they were posted.
/// The invoice converts its net and VAT apart, the payment converts its own
/// amount, a credit note its own net and VAT, at the invoice's rate.
#[tokio::test]
async fn rows_an_older_build_wrote_read_as_before() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "8.33", "KDV20"), "41.5").await?;
    let paid = pay(&world, &invoice.row.id, "3.33").await?;
    let note = credit(&world, &invoice.row.id, "1.11").await?;
    as_an_older_build_wrote_them(&world).await?;
    xlarge_module_invoice::migrate(&world.handle).await?;
    let documents = published::to_post(&world.handle, "Europe/Istanbul").await?;
    let of = |name: String| {
        documents
            .iter()
            .find(|found| found.document == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} is posted"))
    };
    let sale = of(format!("invoice:{}", invoice.row.id));
    assert_eq!(
        (sale.net, sale.vat, sale.gross, sale.withheld),
        (d("345.70"), d("69.31"), d("415.01"), d("0"))
    );
    let payment = of(format!("payment:{paid}"));
    assert_eq!((payment.net, payment.gross), (d("138.20"), d("138.20")));
    // 1.11 net and its 0.22 VAT, each at 41.50.
    let credited = of(format!("note:{note}"));
    assert_eq!(
        (credited.net, credited.vat, credited.gross),
        (d("46.07"), d("9.13"), d("55.20"))
    );
    Ok(())
}

/// A payment day with no rate for its currency, on it or before it, is
/// refused, naming the currency and the day: the invoice's rate is never
/// used in its place.
#[tokio::test]
async fn a_payment_with_no_rate_for_its_day_is_refused_by_currency_and_day() -> Result<()> {
    let world = ready().await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let refused = pay(&world, &invoice.row.id, "10")
        .await
        .expect_err("no dollar rate on or before the day");
    assert_eq!(refused.code, "invoice.no_rate_for_the_day");
    let said = format!("{refused:?}");
    assert!(
        said.contains("USD") && said.contains("2026-09-30"),
        "{said}"
    );
    // A rate from a day before is the rate of the day.
    usd_rate(&world, "2026-09-28", "42").await?;
    let paid = pay(&world, &invoice.row.id, "10").await?;
    twice(&world).await?;
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        gained("5")
    );
    closed_at_zero(&world, &invoice.row.id).await?;
    Ok(())
}

/// The cash rate is frozen when the payment is recorded: a rate typed later
/// for the payment's day moves nothing already posted.
#[tokio::test]
async fn a_rate_typed_after_the_payment_moves_nothing_posted() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "42").await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let paid = pay(&world, &invoice.row.id, "10").await?;
    twice(&world).await?;
    assert_eq!(
        posted(&world.handle, &format!("payment:{paid}")).await?,
        paid_lines(&world, "415", "415")
    );
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        gained("5")
    );
    usd_rate(&world, "2026-09-30", "43").await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (0, 0), "{ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        gained("5")
    );
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    // Invariant 6: 102 holds the cash of the payment, 420 lira.
    assert_eq!(books.bank, d("420"));
    Ok(())
}

/// Two writers cannot share what is already settled: a payment worked out
/// against the invoice as it was, run after another payment moved it, is
/// refused as stale instead of taking the same kurus twice.
#[tokio::test]
async fn a_payment_worked_out_before_another_landed_is_refused_as_stale() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let (_, written) = published::payment_unwritten(
        &world.ctx,
        NewPayment {
            id: invoice.row.id.clone(),
            paid_on: "2026-09-30".into(),
            amount: d("3.33"),
            method: "transfer".into(),
            reference: None,
        },
    )
    .await?;
    pay(&world, &invoice.row.id, "6.67").await?;
    let refused = match world
        .handle
        .guarded(written.statement)
        .bind(written.bind, written.values)
        .run()
        .await
    {
        Ok(_) => panic!("the invoice moved, and the payment was written"),
        Err(err) => err,
    };
    assert_eq!(refused.code, "invoice.stale");
    Ok(())
}

/// Invariant 8: a lira workspace posts what it posted before: each amount is
/// its own, and a payment, a return and a credit note take what they say.
#[tokio::test]
async fn a_lira_invoice_posts_what_it_posted_before() -> Result<()> {
    let world = ready().await?;
    let invoice = an_invoice(&world, &world.customer, None, ("3", "33.33", "KDV20"), None).await?;
    let first = pay(&world, &invoice.row.id, "50").await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: invoice.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 1,
            qty: d("1"),
        },
    )
    .await?;
    let note = credit(&world, &invoice.row.id, "10").await?;
    let rest = pay(&world, &invoice.row.id, "17.99").await?;
    twice(&world).await?;
    let customer = Some(world.customer.clone());
    assert_eq!(
        posted(&world.handle, &format!("invoice:{}", invoice.row.id)).await?,
        vec![
            ("120".into(), d("119.99"), d("0"), customer.clone()),
            ("600".into(), d("0"), d("99.99"), None),
            ("391".into(), d("0"), d("20"), None),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("payment:{first}")).await?,
        paid_lines(&world, "50", "50")
    );
    assert_eq!(
        posted(&world.handle, &format!("return:{}", back.row.id)).await?,
        vec![
            ("610".into(), d("33.33"), d("0"), None),
            ("391".into(), d("6.67"), d("0"), None),
            ("120".into(), d("0"), d("40"), customer.clone()),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("note:{note}")).await?,
        vec![
            ("600".into(), d("10"), d("0"), None),
            ("391".into(), d("2"), d("0"), None),
            ("120".into(), d("0"), d("12"), customer),
        ]
    );
    assert_eq!(
        posted(&world.handle, &format!("payment:{rest}")).await?,
        paid_lines(&world, "17.99", "17.99")
    );
    assert!(
        posted(&world.handle, &format!("fx:{rest}"))
            .await?
            .is_empty()
    );
    closed_at_zero(&world, &invoice.row.id).await?;
    Ok(())
}

async fn debit(world: &World, invoice: &str, net: &str) -> Result<String> {
    debit_at(world, invoice, 1, net).await
}

async fn debit_at(world: &World, invoice: &str, position: i64, net: &str) -> Result<String> {
    Ok(notes::debit_note(
        &world.ctx,
        notes::NewNote {
            invoice: invoice.to_string(),
            lines: vec![notes::NewNoteLine {
                position,
                net: d(net),
            }],
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?
    .id)
}

/// A dollar invoice of two lines, one of each price, at no VAT.
async fn two_line_invoice(world: &World, first: &str, second: &str, rate: &str) -> Result<Invoice> {
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: Some("USD".into()),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    for price in [first, second] {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d("1"),
                unit: None,
                unit_price: d(price),
                discount: None,
                vat_code: "KDV0".into(),
                withholding_code: None,
            },
        )
        .await?;
    }
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: Some(d(rate)),
        },
    )
    .await
}

fn lost(amount: &str) -> Lines {
    vec![
        ("656".into(), d(amount), d("0"), None),
        ("102".into(), d("0"), d(amount), None),
    ]
}

/// Two lines added at once to one customer return each work out what the
/// return takes off 120 from the return as they read it. The invoice's
/// version is read before the return's lines, so the one that read the
/// return before the other line landed is refused as stale instead of
/// writing a share that leaves that line out; asked again, it closes 120.
#[tokio::test]
async fn two_lines_added_at_once_to_one_return_never_share_a_reading() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = two_line_invoice(&world, "3.33", "6.67", "41.5").await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: invoice.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    let line = |position: i64| {
        collections::add_return_line(
            &world.ctx,
            NewReturnLine {
                id: back.row.id.clone(),
                position,
                qty: d("1"),
            },
        )
    };
    collections::meet_for_test(Some(&back.row.id));
    let (first, second) = tokio::join!(line(1), line(2));
    collections::meet_for_test(None);
    let (refused, again) = match (&first, &second) {
        (Ok(_), Err(err)) => (err.code.clone(), 2),
        (Err(err), Ok(_)) => (err.code.clone(), 1),
        _ => panic!(
            "one of the two is refused: {:?} and {:?}",
            first.as_ref().err(),
            second.as_ref().err()
        ),
    };
    assert_eq!(refused, "invoice.stale");
    line(again).await?;
    twice(&world).await?;
    assert_eq!(
        posted(&world.handle, &format!("return:{}", back.row.id)).await?,
        vec![
            ("610".into(), d("415"), d("0"), None),
            ("120".into(), d("0"), d("415"), Some(world.customer.clone())),
        ]
    );
    closed_at_zero(&world, &invoice.row.id).await?;
    Ok(())
}

// The four cents of 0.04 dollars at 0.5, three paid while an older build
// ran: each took a kurus off 120, three for what the invoice put there as
// two. The last cent, recorded now, takes the signed rest, one kurus back: it
// is posted as a correction, 120 debited and the bank credited, so 120 ends
// at nought and the bank holds the two kurus that came in.
#[tokio::test]
async fn a_negative_share_after_legacy_pennies_is_posted_as_a_correction() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "0.5").await?;
    let invoice = usd_invoice(&world, ("1", "0.04", "KDV0"), "0.5").await?;
    let mut old = Vec::new();
    for _ in 0..3 {
        old.push(pay(&world, &invoice.row.id, "0.01").await?);
    }
    as_an_older_build_wrote_them(&world).await?;
    twice(&world).await?;
    let entries = [
        standing(&world, &format!("invoice:{}", invoice.row.id)).await?,
        standing(&world, &format!("payment:{}", old[0])).await?,
        standing(&world, &format!("payment:{}", old[1])).await?,
        standing(&world, &format!("payment:{}", old[2])).await?,
    ];
    let last = pay(&world, &invoice.row.id, "0.01").await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("payment:{last}")).await?,
        vec![
            ("102".into(), d("0"), d("0.01"), None),
            (
                "120".into(),
                d("0.01"),
                d("0"),
                Some(world.customer.clone())
            ),
        ]
    );
    // The entries the older build posted stay as they were.
    assert_eq!(
        [
            standing(&world, &format!("invoice:{}", invoice.row.id)).await?,
            standing(&world, &format!("payment:{}", old[0])).await?,
            standing(&world, &format!("payment:{}", old[1])).await?,
            standing(&world, &format!("payment:{}", old[2])).await?,
        ],
        entries
    );
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    assert_eq!(books.bank, d("0.02"));
    assert_eq!((books.gain, books.loss), (d("0"), d("0")));
    Ok(())
}

// A credit note whose share of 120 comes out below nought, after eight cents
// an older build took a kurus each for: its VAT is its own conversion and
// stays where VAT goes, 120 is debited the kurus back, and revenue takes the
// rest on the other side.
#[tokio::test]
async fn a_credit_note_with_a_negative_share_keeps_its_vat() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "0.5").await?;
    let invoice = usd_invoice(&world, ("1", "1", "KDV20"), "0.5").await?;
    for _ in 0..8 {
        pay(&world, &invoice.row.id, "0.01").await?;
    }
    as_an_older_build_wrote_them(&world).await?;
    twice(&world).await?;
    let note = credit(&world, &invoice.row.id, "0.05").await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("note:{note}")).await?,
        vec![
            ("600".into(), d("0"), d("0.02"), None),
            ("391".into(), d("0.01"), d("0"), None),
            (
                "120".into(),
                d("0.01"),
                d("0"),
                Some(world.customer.clone())
            ),
        ]
    );
    let books = books(&world).await?;
    assert_eq!(books.receivable, d("0.53"));
    Ok(())
}

// A later rate correction cannot turn the posted gain into a loss.
#[tokio::test]
async fn a_legacy_gain_survives_a_rate_correction() -> Result<()> {
    let world = ready().await?;
    let (invoice, paid) = a_legacy_gain(&world).await?;
    let before = written(&world).await?;
    usd_rate(&world, "2026-09-30", "41.499").await?;
    let ran = twice(&world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (0, 0, 0),
        "{ran:?}"
    );
    assert_eq!(written(&world).await?, before);
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        gained("0.01")
    );
    let books = closed_at_zero(&world, &invoice.row.id).await?;
    assert_eq!((books.gain, books.loss), (d("0.01"), d("0")));
    Ok(())
}

// An invoice of 900 trillion dollars at 41.50 puts 3.735e18 kurus on 120;
// a debit note of as much doubles it, and a second one would pass what a
// whole number of kurus can hold. It is refused by name before it is
// written, and the invoice still takes a payment.
#[tokio::test]
async fn a_debit_note_past_what_the_receivable_can_hold_is_refused_as_too_large() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "900000000000000", "KDV0"), "41.5").await?;
    debit(&world, &invoice.row.id, "900000000000000").await?;
    let refused = debit(&world, &invoice.row.id, "900000000000000")
        .await
        .expect_err("past what the receivable can hold");
    assert_eq!(refused.code, "invoice.amount_too_large");
    let found = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(found.open, d("1800000000000000"));
    pay(&world, &invoice.row.id, "1").await?;
    Ok(())
}

/// A payment worked out against the invoice as it was, run after another
/// payment took what was open, is refused as stale before the cap is asked:
/// the version is moved ahead of the row, so the caller works it out again.
#[tokio::test]
async fn a_payment_worked_out_before_another_filled_the_invoice_is_refused_as_stale() -> Result<()>
{
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "41.5").await?;
    let invoice = usd_invoice(&world, ("1", "10", "KDV0"), "41.5").await?;
    let (_, written) = published::payment_unwritten(
        &world.ctx,
        NewPayment {
            id: invoice.row.id.clone(),
            paid_on: "2026-09-30".into(),
            amount: d("6.67"),
            method: "transfer".into(),
            reference: None,
        },
    )
    .await?;
    pay(&world, &invoice.row.id, "6.67").await?;
    let refused = match world
        .handle
        .guarded(written.statement)
        .bind(written.bind, written.values)
        .run()
        .await
    {
        Ok(_) => panic!("the invoice moved, and the payment was written"),
        Err(err) => err,
    };
    assert_eq!(refused.code, "invoice.stale");
    let found = invoices::get(&world.handle, &invoice.row.id).await?;
    assert_eq!(found.open, d("3.33"));
    Ok(())
}

/// Names an account on the withheld line of each profile given.
async fn withheld_to(world: &World, account: &str, profiles: &[&str]) -> Result<()> {
    xlarge_module_accounting::ledger::add_account(
        &world.ctx,
        xlarge_module_accounting::model::NewAccount {
            code: account.into(),
            name: "Withheld for a test".into(),
            kind: "asset".into(),
        },
    )
    .await?;
    post_withheld_to(world, account, profiles).await
}

/// Points the withheld line of each profile given at an account the chart has.
async fn post_withheld_to(world: &World, account: &str, profiles: &[&str]) -> Result<()> {
    for id in profiles {
        let profile = posting::profile(&world.handle, id).await?;
        let position = profile
            .lines
            .iter()
            .find(|line| line.amount == "withheld")
            .expect("the withheld line")
            .position;
        posting::update_profile(
            &world.ctx,
            posting::ProfileChange {
                id: (*id).into(),
                version: Some(profile.version),
                position,
                account: account.into(),
            },
        )
        .await?;
    }
    Ok(())
}

// A dollar invoice at 0.5 of two 0.10 lines under 20 % VAT, the second half
// withheld, paid twelve cents a kurus each while an older build ran. Its
// second line returned takes the signed rest off 120, one kurus back, and its
// withholding of one kurus makes its gross nought. The return still posts:
// 120 is debited the kurus, the VAT and the withholding stand on their own
// lines, and the check finds nothing.
#[tokio::test]
async fn a_return_whose_withholding_cancels_a_negative_share_is_posted() -> Result<()> {
    let world = ready().await?;
    usd_rate(&world, "2026-09-30", "0.5").await?;
    world
        .handle
        .conn()
        .query(
            "CREATE invoice_withholding SET code = '604', name = 'half for a test', fraction = 0.5dec",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    withheld_to(
        &world,
        "136.01",
        &["sale.home", "return.invoice", "return.slip"],
    )
    .await?;
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: Some("USD".into()),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    for withholding in [None, Some("604")] {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d("1"),
                unit: None,
                unit_price: d("0.10"),
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code: withholding.map(str::to_string),
            },
        )
        .await?;
    }
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let invoice = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id.clone(),
            version: draft.row.version,
            rate: Some(d("0.5")),
        },
    )
    .await?;
    for _ in 0..12 {
        pay(&world, &invoice.row.id, "0.01").await?;
    }
    as_an_older_build_wrote_them(&world).await?;
    twice(&world).await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: invoice.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position: 2,
            qty: d("1"),
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE [base_settled, base_vat, base_withheld]
             FROM type::record('invoice_return', $id)",
        )
        .bind(("id", back.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let stored: Vec<Vec<Option<i64>>> = response.take(0).map_err(AppError::from)?;
    assert_eq!(
        stored,
        vec![vec![Some(-1), Some(1), Some(1)]],
        "settled, VAT and withheld"
    );
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0), "{ran:?}");
    let document = format!("return:{}", back.row.id);
    assert_eq!(
        posted(&world.handle, &document).await?,
        vec![
            ("610".into(), d("0"), d("0.01"), None),
            ("391".into(), d("0.01"), d("0"), None),
            (
                "120".into(),
                d("0.01"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("136.01".into(), d("0"), d("0.01"), None),
        ]
    );
    closed_at_zero(&world, &invoice.row.id).await?;
    let findings = xlarge_module_accounting::check::findings(&world.ctx).await?;
    assert!(
        findings.iter().all(|found| found.document != document),
        "{findings:?}"
    );
    Ok(())
}

/// Every entry of both ledgers as (day, ledger), sorted.
async fn written(world: &World) -> Result<Vec<(String, String)>> {
    let mut response = world
        .handle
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

/// A legacy dollar payment whose exchange gain of one kurus stands, posted
/// on 30 September: the invoice and the payment's document.
async fn a_legacy_gain(world: &World) -> Result<(Invoice, String)> {
    usd_rate(world, "2026-09-30", "41.501").await?;
    let invoice = usd_invoice(world, ("1", "10", "KDV0"), "41.5").await?;
    let paid = pay(world, &invoice.row.id, "10").await?;
    as_an_older_build_wrote_them(world).await?;
    twice(world).await?;
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        gained("0.01")
    );
    Ok((invoice, paid))
}

// A rate edit alone no longer changes a posted receipt. Simulate an older
// build returning USD 4 without adjusting the journal. The remaining USD 6
// at 41.499 changes both the principal and the sign of the one-kurus FX.
async fn lower_receipt(world: &World, paid: &str) -> Result<()> {
    world.handle.conn().query(
        "OPTION IMPORT; UPDATE type::record('invoice_payment', $id) SET amount = 6dec, version += 1,
         base_settled = NONE, base_cash = NONE, cash_rate = NONE;"
    ).bind(("id", paid.to_string())).await?.check()?;
    usd_rate(world, "2026-09-30", "41.499").await?;
    xlarge_module_invoice::migrate(&world.handle).await?;
    Ok(())
}

async fn four_open(world: &World, invoice: &str) -> Result<Books> {
    let found = invoices::get(&world.handle, invoice).await?;
    assert_eq!(found.open, d("4"));
    assert_eq!(found.credit, d("0"));
    let books = books(world).await?;
    assert_eq!(books.receivable, d("166"));
    assert_eq!(books.bank, d("248.99"));
    Ok(books)
}

// T8: the run's own month is closed: a document that has to change writes
// nothing and waits, as many runs as it takes; reopened, the reversal and
// the replacement are written together.
#[tokio::test]
async fn a_change_waits_whole_while_the_run_month_is_closed() -> Result<()> {
    let world = ready().await?;
    let (invoice, paid) = a_legacy_gain(&world).await?;
    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    lower_receipt(&world, &paid).await?;
    let before = written(&world).await?;
    for _ in 0..2 {
        let ran = posting::run(&world.ctx).await?;
        assert_eq!(
            (ran.posted, ran.reversed, ran.waiting),
            (0, 0, 2),
            "{ran:?}"
        );
        assert_eq!(written(&world).await?, before, "nothing is written");
    }
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        gained("0.01")
    );
    ledger::reopen(
        &world.ctx,
        Reopening {
            id: "2026-09".into(),
            reopen_reason: "Correct a lowered receipt".into(),
        },
    )
    .await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (2, 2), "{ran:?}");
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        lost("0.01")
    );
    let mut grown = before.clone();
    for ledger in ["TFRS_IFRS", "VUK"].into_iter().cycle().take(8) {
        grown.push(("2026-09-30".to_string(), ledger.to_string()));
    }
    grown.sort();
    assert_eq!(written(&world).await?, grown);
    four_open(&world, &invoice.row.id).await?;
    Ok(())
}

// T14: a one-kurus gain that becomes a one-kurus loss after its month
// closed is reposted: the reversal and the loss both on the run's day, in
// both ledgers; September keeps what it had.
#[tokio::test]
async fn a_gain_that_turns_into_a_loss_after_its_month_closed_is_reposted_on_the_run_day()
-> Result<()> {
    let world = ready().await?;
    let (invoice, paid) = a_legacy_gain(&world).await?;
    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    world
        .ctx
        .db()
        .set_clock(Clock::fixed("2026-10-05T09:00:00Z").expect("October"));
    lower_receipt(&world, &paid).await?;
    let before = written(&world).await?;
    let ran = twice(&world).await?;
    assert_eq!(
        (ran.posted, ran.reversed, ran.waiting),
        (2, 2, 0),
        "{ran:?}"
    );
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        lost("0.01")
    );
    let mut grown = before.clone();
    for ledger in ["TFRS_IFRS", "VUK"].into_iter().cycle().take(8) {
        grown.push(("2026-10-05".to_string(), ledger.to_string()));
    }
    grown.sort();
    assert_eq!(written(&world).await?, grown);
    let books = four_open(&world, &invoice.row.id).await?;
    assert_eq!((books.gain, books.loss), (d("0"), d("0.01")));
    Ok(())
}

// Runs started together over one lowered payment: every one ends well, and
// the books hold one replacement per document in each ledger.
#[tokio::test]
async fn runs_at_once_change_a_document_once() -> Result<()> {
    let world = ready().await?;
    let (invoice, paid) = a_legacy_gain(&world).await?;
    lower_receipt(&world, &paid).await?;
    let before = written(&world).await?.len();
    let run = || posting::run(&world.ctx);
    let (a, b, c, d_) = tokio::join!(run(), run(), run(), run());
    let (mut posted_now, mut reversed_now) = (0, 0);
    for ran in [a?, b?, c?, d_?] {
        assert!(ran.refused.is_empty(), "{:?}", ran.refused);
        posted_now += ran.posted;
        reversed_now += ran.reversed;
    }
    assert_eq!((posted_now, reversed_now), (2, 2));
    assert_eq!(written(&world).await?.len(), before + 8);
    assert_eq!(
        posted(&world.handle, &format!("fx:{paid}")).await?,
        lost("0.01")
    );
    four_open(&world, &invoice.row.id).await?;
    Ok(())
}

async fn withheld_sale(
    world: &World,
    currency: &str,
    net: &str,
    rate: Option<&str>,
) -> Result<Invoice> {
    prepare_withholding(world, currency).await?;
    issue_withheld(world, currency, rate, &[("1", net)]).await
}

async fn prepare_withholding(world: &World, currency: &str) -> Result<()> {
    world
        .handle
        .conn()
        .query("CREATE invoice_withholding SET code = '604', name = 'Half', fraction = 0.5dec")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    if matches!(currency, "JPY" | "KWD") {
        world
            .handle
            .conn()
            .query("UPDATE currency SET in_use = true, version += 1 WHERE code = $code")
            .bind(("code", currency.to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    if currency == "USD" {
        usd_rate(world, "2026-09-30", "41.5").await?;
    }
    Ok(())
}

async fn issue_withheld(
    world: &World,
    currency: &str,
    rate: Option<&str>,
    lines: &[(&str, &str)],
) -> Result<Invoice> {
    issue_lines(world, currency, rate, lines, lines.len()).await
}

/// A dinar invoice as a version before the file's two places
/// issued it: counted in thousandths, with the figures it kept then and no
/// mark of the file's rules. A new one is counted at two from its draft on.
async fn issued_in_thousandths(
    world: &World,
    id: &str,
    rate: Decimal,
    lines: &[(&str, &str)],
) -> Result<Invoice> {
    let prices: Vec<&str> = lines.iter().map(|line| line.1).collect();
    // The lines keep nothing, so they are worked out at three places.
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
             UPDATE type::record('invoice', $id) SET places = 3, file_rules = NONE;
             UPDATE invoice_line SET unit_price = type::decimal($prices[position - 1]),
                     issued_net = NONE, issued_vat = NONE, issued_withheld = NONE
                 WHERE invoice = type::record('invoice', $id);",
        )
        .bind(("id", id.to_string()))
        .bind(("prices", prices))
        .await?
        .check()?;
    let then = invoices::get(&world.handle, id).await?;
    let lira = |amount: Decimal| {
        xlarge_platform::money::Rounding::HalfUp.apply(amount * rate * d("100"), 0)
    };
    let (gross, vat) = (lira(then.gross), lira(then.vat));
    let figures: Vec<serde_json::Value> = then
        .lines
        .iter()
        .map(|line| json!([line.net, line.vat, line.withheld]))
        .collect();
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
             UPDATE type::record('invoice', $id) SET base_net = <int> $net,
                 base_vat = <int> $vat, base_owed = <int> $owed;
             UPDATE invoice_line SET issued_net = type::decimal($figures[position - 1][0]),
                     issued_vat = type::decimal($figures[position - 1][1]),
                     issued_withheld = type::decimal($figures[position - 1][2])
                 WHERE invoice = type::record('invoice', $id);",
        )
        .bind(("id", id.to_string()))
        .bind(("net", gross - vat))
        .bind(("vat", vat))
        .bind(("owed", gross - lira(then.withheld)))
        .bind(("figures", figures))
        .await?
        .check()?;
    let now = invoices::get(&world.handle, id).await?;
    assert_eq!((now.row.places, now.gross), (3, then.gross));
    Ok(now)
}

async fn issue_lines(
    world: &World,
    currency: &str,
    rate: Option<&str>,
    lines: &[(&str, &str)],
    withheld_lines: usize,
) -> Result<Invoice> {
    let thousandths = currency == "KWD";
    let draft = invoices::create(
        &world.ctx,
        NewInvoice {
            partner: world.customer.clone(),
            currency: Some(currency.into()),
            payment_days: None,
            note: None,
        },
    )
    .await?;
    for (index, &(qty, net)) in lines.iter().enumerate() {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: draft.row.id.clone(),
                product: None,
                description: Some("Analysis".into()),
                qty: d(qty),
                unit: None,
                unit_price: if thousandths { d("100") } else { d(net) },
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code: (index < withheld_lines).then(|| "604".into()),
            },
        )
        .await?;
    }
    let draft = invoices::get(&world.handle, &draft.row.id).await?;
    let sale = invoices::issue(
        &world.ctx,
        Issuing {
            id: draft.row.id,
            version: draft.row.version,
            rate: rate.map(d),
        },
    )
    .await?;
    if thousandths {
        let rate = d(rate.expect("a dinar's rate"));
        return issued_in_thousandths(world, &sale.row.id, rate, lines).await;
    }
    Ok(sale)
}

async fn half_withheld_sale(world: &World, usd: bool) -> Result<Invoice> {
    let sale = withheld_sale(
        world,
        if usd { "USD" } else { "TRY" },
        "1000",
        usd.then_some("41.5"),
    )
    .await?;
    assert_eq!(
        (sale.net, sale.vat, sale.withheld, sale.open),
        (d("1000"), d("200"), d("100"), d("1100"))
    );
    Ok(sale)
}

async fn check_note_balance(world: &World, invoice: &str, open: Decimal) -> Result<()> {
    let current = invoices::get(&world.handle, invoice).await?;
    assert_eq!((current.open, current.credit), (open, d("0")));
    let mut result = world
        .handle
        .conn()
        .query("SELECT VALUE owed FROM type::record('invoice', $id)")
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    let owed: Option<Decimal> = result.take(0).map_err(AppError::from)?;
    assert_eq!(owed, Some(open));
    let list = collections::receivables(
        &world.ctx,
        xlarge_module_invoice::model::ReceivableFilter {
            show: Some("all".into()),
        },
        None,
    )
    .await?;
    let row = list
        .rows
        .iter()
        .find(|row| row.id == invoice)
        .expect("the sale");
    assert_eq!((row.open, row.credit), (open, d("0")));
    Ok(())
}

async fn check_withheld_price(
    debiting: bool,
    usd: bool,
    net: &str,
    held: &str,
    payable: &str,
    open: &str,
) -> Result<()> {
    let world = ready().await?;
    let sale = half_withheld_sale(&world, usd).await?;
    let id = &sale.row.id;
    let note_id = if debiting {
        debit(&world, id, net).await?
    } else {
        credit(&world, id, net).await?
    };
    check_note_balance(&world, id, d(open)).await?;
    let note = notes::get(&world.handle, &note_id).await?;
    let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
    let xml = xlarge_module_invoice::ubl::note_document(&note, &sale, &seller);
    let currency = &note.currency;
    let total = format!(
        r#"<cac:WithholdingTaxTotal><cbc:TaxAmount currencyID="{currency}">{held}</cbc:TaxAmount>"#
    );
    assert_eq!(xml.matches(&total).count(), 2, "{xml}");
    // The authority takes a withholding total on IADE and refuses it on
    // TEVKIFATIADE, so a credit that shows what it withholds is an IADE.
    let kind = if debiting { "TEVKIFAT" } else { "IADE" };
    assert!(xml.contains(&format!(
        "<cbc:InvoiceTypeCode>{kind}</cbc:InvoiceTypeCode>"
    )));
    assert_eq!(
        xml.matches("<cbc:TaxTypeCode>604</cbc:TaxTypeCode>")
            .count(),
        2
    );
    assert_eq!(xml.matches("<cbc:Percent>50</cbc:Percent>").count(), 2);
    assert!(
        xml.contains(&format!(
            r#"<cbc:PayableAmount currencyID="{currency}">{payable}</cbc:PayableAmount>"#
        )),
        "{xml}"
    );

    withheld_to(
        &world,
        "136.01",
        &[
            "sale.home",
            "credit.price",
            "debit.note",
            "credit.price.abroad",
            "debit.note.abroad",
        ],
    )
    .await?;
    twice(&world).await?;
    let rate = sale.row.rate.unwrap_or(Decimal::ONE);
    let entry = posted(&world.handle, &format!("note:{note_id}")).await?;
    assert_eq!(entry.len(), 4);
    for (account, value) in [
        ("120", d(payable)),
        ("136.01", d(held)),
        ("600", -d(net)),
        ("391", -note.vat),
    ] {
        let line = entry
            .iter()
            .find(|line| line.0 == account)
            .expect("posted account");
        assert_eq!(
            line.1 - line.2,
            if debiting { value } else { -value } * rate,
            "{account}"
        );
    }
    let totals = books(&world).await?;
    assert_eq!(totals.receivable, d(open) * rate);
    if d(open).is_zero() {
        assert_eq!(totals.withheld, d("0"));
    } else {
        pay(&world, id, open).await?;
        twice(&world).await?;
        closed_at_zero(&world, id).await?;
    }
    Ok(())
}

#[tokio::test]
async fn withheld_price_full_credit() -> Result<()> {
    check_withheld_price(false, false, "1000", "100.00", "1100.00", "0").await
}

#[tokio::test]
async fn withheld_price_partial_credit_in_dollars() -> Result<()> {
    check_withheld_price(false, true, "250", "25.00", "275.00", "825").await
}

#[tokio::test]
async fn withheld_price_debit() -> Result<()> {
    check_withheld_price(true, false, "250", "25.00", "275.00", "1375").await
}

async fn legacy_credit(world: &World) -> Result<Invoice> {
    let sale = half_withheld_sale(world, false).await?;
    withheld_to(world, "136.01", &["sale.home", "credit.price"]).await?;
    // Schema 35 stored the gross share of 120 and VAT, even on a withheld sale.
    world.handle.conn().query(
        "CREATE invoice_note:old SET invoice = type::record('invoice',$sale),
         partner = type::record('partner',$partner), direction = 'credit',
         number = 'EAR2026000000009', profile = 'earsiv', issued_on = '2026-09-30',
         base_settled = 30000, base_vat = 5000, created_by = app_user:owner;
         CREATE invoice_note_line SET document = invoice_note:old,
         invoice = type::record('invoice',$sale), line = type::record('invoice_line',$line), net = 250dec;"
    )
    .bind(("sale", sale.row.id.clone()))
    .bind(("partner", world.customer.clone()))
    .bind(("line", sale.lines[0].row.id.clone()))
    .await
    .map_err(AppError::from)?
    .check()
    .map_err(AppError::from)?;
    check_note_balance(world, &sale.row.id, d("800")).await?;
    Ok(sale)
}

#[tokio::test]
async fn split_withheld_after_a_legacy_credit() -> Result<()> {
    let world = ready().await?;
    let sale = legacy_credit(&world).await?;
    twice(&world).await?;
    let before = standing(&world, "note:old").await?;
    // Each note gives back half the VAT of its own net. The old one gave back
    // none of its 25, and the last note closes that beside it.
    let mut last = String::new();
    for (net, held) in [("250", "25"), ("500", "50")] {
        last = credit(&world, &sale.row.id, net).await?;
        assert_eq!(
            notes::get(&world.handle, &last).await?.withheld,
            d(held),
            "{net}"
        );
    }
    let closing = format!("closing:note:{last}:1");
    assert_eq!(
        notes::get(&world.handle, "old").await?.withheld,
        Decimal::ZERO
    );
    twice(&world).await?;
    assert_eq!(standing(&world, "note:old").await?, before);
    assert_eq!(
        posted(&world.handle, &closing).await?,
        vec![
            ("120".into(), d("25"), d("0"), Some(world.customer.clone())),
            ("136.01".into(), d("0"), d("25"), None),
        ]
    );
    let totals = closed_at_zero(&world, &sale.row.id).await?;
    assert_eq!(
        (totals.output_vat, totals.withheld),
        (Decimal::ZERO, Decimal::ZERO)
    );
    Ok(())
}

#[tokio::test]
async fn withheld_price_legacy_credit_keeps_its_entry() -> Result<()> {
    let world = ready().await?;
    let sale = legacy_credit(&world).await?;
    twice(&world).await?;
    let before = standing(&world, "note:old").await?;
    assert!(before.is_some());
    assert_eq!(
        posted(&world.handle, "note:old").await?,
        vec![
            ("600".into(), d("250"), d("0"), None),
            ("391".into(), d("50"), d("0"), None),
            ("120".into(), d("0"), d("300"), Some(world.customer.clone())),
        ]
    );
    posting::seed(&world.handle).await?;
    pay(&world, &sale.row.id, "800").await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 0));
    assert_eq!(standing(&world, "note:old").await?, before);
    closed_at_zero(&world, &sale.row.id).await?;
    Ok(())
}

async fn split_withheld(
    currency: &str,
    rate: Option<&str>,
    net: &str,
    parts: &[(&str, &str)],
) -> Result<()> {
    let world = ready().await?;
    let sale = withheld_sale(&world, currency, net, rate).await?;
    let id = &sale.row.id;
    withheld_to(
        &world,
        "136.01",
        &["sale.home", "credit.price", "return.slip"],
    )
    .await?;
    let mut shares = Vec::new();
    for &(part, expected) in parts {
        let held = if part == "return" {
            let back = collections::start_return(
                &world.ctx,
                NewReturn {
                    id: id.clone(),
                    document_kind: "return_form".into(),
                    document_number: None,
                    document_on: "2026-09-30".into(),
                    note: None,
                },
            )
            .await?;
            collections::add_return_line(
                &world.ctx,
                NewReturnLine {
                    id: back.row.id,
                    position: 1,
                    qty: d("0.5"),
                },
            )
            .await?
            .withheld
        } else {
            let key = credit(&world, id, part).await?;
            notes::get(&world.handle, &key).await?.withheld
        };
        shares.push((held, d(expected)));
    }
    twice(&world).await?;
    let totals = books(&world).await?;
    let now = invoices::get(&world.handle, id).await?;
    assert_eq!(
        [
            now.open,
            now.credit,
            totals.receivable,
            totals.withheld,
            totals.output_vat
        ],
        [Decimal::ZERO; 5],
        "open, credit, 120, withholding and 391 in {currency}, shares {shares:?}"
    );
    check_note_balance(&world, id, Decimal::ZERO).await?;
    for (actual, expected) in shares {
        assert_eq!(actual, expected);
    }
    Ok(())
}

#[tokio::test]
async fn split_withheld_lira() -> Result<()> {
    split_withheld(
        "TRY",
        None,
        "100.50",
        &[("50.25", "5.03"), ("50.25", "5.02")],
    )
    .await
}

#[tokio::test]
async fn split_withheld_dollars() -> Result<()> {
    split_withheld(
        "USD",
        Some("41.5"),
        "100.50",
        &[("50.25", "5.03"), ("50.25", "5.02")],
    )
    .await
}

#[tokio::test]
async fn split_withheld_yen() -> Result<()> {
    split_withheld("JPY", Some("0.26"), "110", &[("55", "6"), ("55", "5")]).await
}

#[tokio::test]
async fn split_withheld_dinars() -> Result<()> {
    split_withheld(
        "KWD",
        Some("135.5"),
        "100.050",
        &[("50.03", "5.01"), ("50.02", "5.00")],
    )
    .await
}

#[tokio::test]
async fn split_withheld_uneven_parts() -> Result<()> {
    split_withheld(
        "TRY",
        None,
        "100.50",
        &[("33.33", "3.34"), ("33.34", "3.33"), ("33.83", "3.38")],
    )
    .await
}

#[tokio::test]
async fn split_withheld_return_then_credit() -> Result<()> {
    split_withheld(
        "USD",
        Some("41.5"),
        "100.50",
        &[("return", "5.03"), ("50.25", "5.02")],
    )
    .await
}

#[tokio::test]
async fn split_withheld_credit_then_return() -> Result<()> {
    split_withheld(
        "USD",
        Some("41.5"),
        "100.50",
        &[("50.25", "5.03"), ("return", "5.02")],
    )
    .await
}

async fn closing_world(currency: &str) -> Result<World> {
    let world = ready().await?;
    prepare_withholding(&world, currency).await?;
    withheld_to(
        &world,
        "136.01",
        &["sale.home", "credit.price", "return.slip"],
    )
    .await?;
    Ok(world)
}

async fn return_units(
    world: &World,
    id: &str,
    position: i64,
    qty: &str,
) -> Result<xlarge_module_invoice::model::ReturnLine> {
    Ok(return_part(world, id, position, qty).await?.0)
}

async fn return_part(
    world: &World,
    id: &str,
    position: i64,
    qty: &str,
) -> Result<(xlarge_module_invoice::model::ReturnLine, Voiding)> {
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: id.into(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    let line = collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id.clone(),
            position,
            qty: d(qty),
        },
    )
    .await?;
    assert!(
        line.net >= Decimal::ZERO && line.vat >= Decimal::ZERO && line.withheld >= Decimal::ZERO
    );
    let read = collections::get_return(&world.handle, &back.row.id).await?;
    assert_eq!(
        (read.net, read.vat, read.lines[0].withheld),
        (line.net, line.vat, line.withheld)
    );
    Ok((
        line,
        Voiding {
            id: read.row.id,
            version: read.row.version,
            void_reason: Some("Correction".into()),
        },
    ))
}

async fn check_reversed(world: &World, id: &str) -> Result<()> {
    twice(world).await?;
    let totals = books(world).await?;
    let now = invoices::get(&world.handle, id).await?;
    assert_eq!(
        [
            now.open,
            now.credit,
            totals.receivable,
            totals.withheld,
            totals.output_vat
        ],
        [Decimal::ZERO; 5],
        "open, credit, 120, withholding, 391 for {}",
        now.row.currency
    );
    check_note_balance(world, id, Decimal::ZERO).await?;
    let mut result = world
        .handle
        .conn()
        .query("SELECT VALUE total FROM type::record('invoice',$id)")
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let total: Option<Decimal> = result.take(0).map_err(AppError::from)?;
    assert_eq!(total, Some(Decimal::ZERO));
    assert_profit(world, Decimal::ZERO).await
}

#[tokio::test]
async fn credit_cannot_borrow_net_or_withholding_from_another_line() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("1", "100"), ("1", "100")], 1).await?;
    let id = &sale.row.id;
    assert_eq!(sale.withheld, d("10"));
    let err = credit_at(&world, id, 1, "150").await.unwrap_err();
    assert_eq!(err.code, "invoice.credit_exceeds_line");
    let unchanged = invoices::get(&world.handle, id).await?;
    assert_eq!(unchanged.row.version, sale.row.version);
    check_note_balance(&world, id, d("230")).await?;
    credit_at(&world, id, 1, "50").await?;
    let err = credit_at(&world, id, 1, "50.01").await.unwrap_err();
    assert_eq!(err.code, "invoice.credit_exceeds_line");
    credit_at(&world, id, 2, "100").await?;
    credit_at(&world, id, 1, "50").await?;
    check_reversed(&world, id).await
}

#[tokio::test]
async fn credit_after_two_units_cannot_take_the_rounding_cent() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("3", "33.333")]).await?;
    let id = &sale.row.id;
    return_units(&world, id, 1, "2").await?;
    let before = invoices::get(&world.handle, id).await?;
    let err = credit_at(&world, id, 1, "33.34").await.unwrap_err();
    assert_eq!(err.code, "invoice.credit_exceeds_line");
    let after = invoices::get(&world.handle, id).await?;
    assert_eq!(after.row.version, before.row.version);
    credit_at(&world, id, 1, "33.33").await?;
    check_reversed(&world, id).await
}

#[tokio::test]
async fn void_return_waits_for_the_later_zero_return() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("3", "33.333")]).await?;
    let id = &sale.row.id;
    credit(&world, id, "33.34").await?;
    let (_, two) = return_part(&world, id, 1, "2").await?;
    let (zero, one) = return_part(&world, id, 1, "1").await?;
    assert_eq!(zero.net, Decimal::ZERO);
    let err = collections::void_return(&world.ctx, two.clone())
        .await
        .unwrap_err();
    assert_eq!(err.code, "invoice.return_has_later_reversal");
    check_reversed(&world, id).await?;
    collections::void_return(&world.ctx, one).await?;
    collections::void_return(&world.ctx, two).await?;
    check_note_balance(&world, id, d("73.33")).await
}

#[tokio::test]
async fn only_a_later_credit_on_the_same_line_blocks_voiding() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("3", "33.333"), ("1", "100")]).await?;
    let id = &sale.row.id;
    let (_, first) = return_part(&world, id, 1, "1").await?;
    let (_, second) = return_part(&world, id, 2, "1").await?;
    credit(&world, id, "66.67").await?;
    let err = collections::void_return(&world.ctx, first)
        .await
        .unwrap_err();
    assert_eq!(err.code, "invoice.return_has_later_reversal");
    collections::void_return(&world.ctx, second).await?;
    check_note_balance(&world, id, d("110")).await
}

async fn refund_payment(world: &World, payment: &str, amount: &str) -> Result<()> {
    let write = published::payment_refunded(&world.ctx, payment, d(amount)).await?;
    let (open, companies) = xlarge_platform::company::bound(&world.handle);
    world
        .handle
        .guarded(write.statement)
        .bind(write.bind, write.values)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .run()
        .await?;
    Ok(())
}

#[tokio::test]
async fn withheld_credits_and_refunds_settle_in_either_order() -> Result<()> {
    let world = closing_world("TRY").await?;
    let cases = [
        ("55", "50", false),
        ("110", "100", false),
        ("55", "50", true),
    ];
    for (refund, net, credit_first) in cases {
        let sale = issue_withheld(&world, "TRY", None, &[("1", "100")]).await?;
        let id = &sale.row.id;
        let paid = pay(&world, id, "110").await?;
        twice(&world).await?;
        if credit_first {
            credit(&world, id, net).await?;
        } else {
            refund_payment(&world, &paid, refund).await?;
        }
        twice(&world).await?;
        if credit_first {
            refund_payment(&world, &paid, refund).await?;
        } else {
            credit(&world, id, net).await?;
        }
        twice(&world).await?;
        check_note_balance(&world, id, Decimal::ZERO).await?;
        closed_at_zero(&world, id).await?;
    }
    Ok(())
}

#[tokio::test]
async fn closing_parts_goods_after_an_excess_price_credit() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("1", "100"), ("1", "100")]).await?;
    let id = &sale.row.id;
    // Restore a credit written when only the invoice-wide cap applied.
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
         CREATE invoice_note:old SET invoice = type::record('invoice',$sale),
         partner = type::record('partner',$partner), direction = 'credit',
         number = 'EAR2026000000009', profile = 'earsiv', issued_on = '2026-09-30',
         base_settled = 16500, base_vat = 3000, base_withheld = 1500, created_by = app_user:owner;
         CREATE invoice_note_line SET document = invoice_note:old,
         invoice = type::record('invoice',$sale), line = type::record('invoice_line',$line),
         net = 150dec, vat = 30dec, withheld = 15dec;",
        )
        .bind(("sale", id.clone()))
        .bind(("partner", world.customer.clone()))
        .bind(("line", sale.lines[0].row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    twice(&world).await?;
    let entry = standing(&world, "note:old").await?;
    assert!(entry.is_some());
    let err = credit_at(&world, id, 1, "0.01").await.unwrap_err();
    assert_eq!(err.code, "invoice.credit_exceeds_line");
    let first = return_units(&world, id, 1, "1").await?;
    let second = return_units(&world, id, 2, "1").await?;
    check_reversed(&world, id).await?;
    assert_eq!(standing(&world, "note:old").await?, entry);
    assert_eq!(
        (first.net, first.vat, first.withheld),
        (d("0"), d("0"), d("0"))
    );
    assert_eq!(
        (second.net, second.vat, second.withheld),
        (d("50"), d("10"), d("5"))
    );
    Ok(())
}

async fn return_every_unit(
    currency: &str,
    rate: Option<&str>,
    count: i64,
    price: &str,
) -> Result<()> {
    let world = closing_world(currency).await?;
    let sale = issue_withheld(&world, currency, rate, &[(&count.to_string(), price)]).await?;
    for _ in 0..count {
        return_units(&world, &sale.row.id, 1, "1").await?;
    }
    check_reversed(&world, &sale.row.id).await
}

#[tokio::test]
async fn closing_parts_three_lira_returns() -> Result<()> {
    return_every_unit("TRY", None, 3, "33.333").await
}

#[tokio::test]
async fn closing_parts_two_lira_returns() -> Result<()> {
    return_every_unit("TRY", None, 2, "50.025").await
}

#[tokio::test]
async fn closing_parts_three_yen_returns() -> Result<()> {
    return_every_unit("JPY", Some("0.26"), 3, "33.4").await
}

#[tokio::test]
async fn closing_parts_dollar_credit_and_two_units() -> Result<()> {
    let world = closing_world("USD").await?;
    let sale = issue_withheld(&world, "USD", Some("41.5"), &[("3", "33.333")]).await?;
    credit(&world, &sale.row.id, "33.34").await?;
    return_units(&world, &sale.row.id, 1, "2").await?;
    check_reversed(&world, &sale.row.id).await
}

async fn every_order(currency: &str, rate: Option<&str>, price: &str, rest: &str) -> Result<()> {
    let world = closing_world(currency).await?;
    for credit_index in 0..3 {
        let sale = issue_withheld(&world, currency, rate, &[("3", price)]).await?;
        for index in 0..3 {
            if index == credit_index {
                credit(&world, &sale.row.id, rest).await?;
            } else {
                return_units(&world, &sale.row.id, 1, "1").await?;
            }
        }
        check_reversed(&world, &sale.row.id).await?;
    }
    Ok(())
}

#[tokio::test]
async fn closing_parts_try_orders() -> Result<()> {
    every_order("TRY", None, "33.333", "33.34").await
}

#[tokio::test]
async fn closing_parts_usd_orders() -> Result<()> {
    every_order("USD", Some("41.5"), "33.333", "33.34").await
}

#[tokio::test]
async fn closing_parts_jpy_orders() -> Result<()> {
    every_order("JPY", Some("0.26"), "33.4", "34").await
}

#[tokio::test]
async fn closing_parts_kwd_orders() -> Result<()> {
    every_order("KWD", Some("135.5"), "33.333333", "33.33").await
}

#[tokio::test]
async fn closing_parts_kwd_return_credit_return() -> Result<()> {
    let world = closing_world("KWD").await?;
    let sale = issue_withheld(&world, "KWD", Some("135.5"), &[("3", "33.3337")]).await?;
    assert_eq!(sale.net, d("100.001"));
    return_units(&world, &sale.row.id, 1, "1").await?;
    credit(&world, &sale.row.id, "33.33").await?;
    return_units(&world, &sale.row.id, 1, "1").await?;
    check_reversed(&world, &sale.row.id).await
}

#[tokio::test]
async fn closing_parts_keeps_a_return_without_stored_net() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("3", "33.333")]).await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: sale.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    // A restored row with only the quantity and no allocated amounts.
    world
        .handle
        .conn()
        .query(
            "CREATE invoice_return_line SET document = type::record('invoice_return', $id),
           invoice = type::record('invoice', $invoice), line = type::record('invoice_line', $line),
           qty = 1dec",
        )
        .bind(("id", back.row.id.clone()))
        .bind(("invoice", sale.row.id.clone()))
        .bind(("line", sale.lines[0].row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let doc = format!("return:{}", back.row.id);
    twice(&world).await?;
    let entry = standing(&world, &doc).await?;
    assert!(entry.is_some());
    // The VAT of the line so far goes 6.67, 13.33, 20.00, and half of each
    // is withheld: 3.33 on the old row, then 6.67 and 10.00.
    let second = return_units(&world, &sale.row.id, 1, "1").await?;
    assert_eq!(
        (second.net, second.vat, second.withheld),
        (d("33.33"), d("6.66"), d("3.34"))
    );
    let last = return_units(&world, &sale.row.id, 1, "1").await?;
    assert_eq!(
        (last.net, last.vat, last.withheld),
        (d("33.34"), d("6.67"), d("3.33"))
    );
    check_reversed(&world, &sale.row.id).await?;
    let old = collections::get_return(&world.handle, &back.row.id).await?;
    assert_eq!(
        (old.net, old.vat, old.lines[0].withheld),
        (d("33.33"), d("6.67"), d("3.33"))
    );
    assert_eq!(standing(&world, &doc).await?, entry);
    Ok(())
}
