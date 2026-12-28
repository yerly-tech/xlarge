//! The cash rows also run through the invoice actions and the posting run.
use super::*;
use xlarge_module_invoice::model::At;
use xlarge_module_invoice::rounding::{self, RoundingChange};

#[path = "../../../invoice/src/allocation/every_order/cash.rs"]
mod cash;

async fn cancel(world: &World, id: &str) -> Result<()> {
    let version = invoices::get(&world.handle, id).await?.row.version;
    invoices::cancel(
        &world.ctx,
        At {
            id: id.into(),
            version,
        },
    )
    .await?;
    Ok(())
}

pub(super) async fn void(world: &World, id: String) -> Result<()> {
    collections::void_payment(
        &world.ctx,
        Voiding {
            version: collections::payment(&world.handle, &id).await?.version,
            id,
            void_reason: Some("Correction".into()),
        },
    )
    .await?;
    Ok(())
}

fn cents(n: i64) -> Decimal {
    Decimal::new(n, 2)
}

async fn row(seed: u64) -> Result<()> {
    use cash::Action::*;
    let draw = cash::draw(seed);
    let world = &ready().await?;
    let (currency, rate, paid, refunded) = if draw.foreign {
        usd_rate(world, "2026-09-29", "42").await?;
        usd_rate(world, "2026-09-30", "43").await?;
        ("USD", 40, 42, 43)
    } else {
        ("TRY", 1, 1, 1)
    };
    rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: cents(draw.step).to_string(),
            account: Some("689".into()),
        },
    )
    .await?;
    let sale = an_invoice(
        world,
        &world.customer,
        Some(currency),
        ("1", &cents(draw.price).to_string(), "KDV0"),
        draw.foreign.then_some("40"),
    )
    .await?;
    let id = &sale.row.id;
    let gross = (draw.price + draw.step / 2) / draw.step * draw.step;
    assert_eq!(sale.gross, cents(gross), "seed {seed}");
    let mut receipts: Vec<(String, i64)> = vec![];
    let mut collected = 0;
    let mut back = 0;
    let mut credited = 0;
    let mut debited = 0;
    let mut returned = None;
    let mut cancelled = false;
    let mut bill = gross;
    for (at, &act) in draw.acts.iter().enumerate() {
        let expected = match act {
            Pay(n) => n <= bill - collected + back,
            Refund(n) => n <= receipts[0].1 - back,
            Cancel => collected == back && returned.is_none() && credited + debited == 0,
            Credit(n) => returned.is_none() && credited + n <= draw.price.min(gross),
            _ => true,
        };
        let result = match act {
            Pay(n) => collections::record_payment(
                &world.ctx,
                NewPayment {
                    id: id.clone(),
                    paid_on: "2026-09-29".into(),
                    amount: cents(n),
                    method: "transfer".into(),
                    reference: None,
                },
            )
            .await
            .map(|payment| {
                receipts.push((payment.id, n));
                collected += n;
            }),
            Refund(n) => refund_payment(world, &receipts[0].0, &cents(n).to_string())
                .await
                .map(|_| back += n),
            VoidSecond => {
                let (id, n) = receipts.pop().expect("the second payment");
                void(world, id).await.map(|_| collected -= n)
            }
            Return => return_part(world, id, 1, "1")
                .await
                .map(|(_, back)| returned = Some(back)),
            VoidReturn => {
                collections::void_return(&world.ctx, returned.take().expect("the live return"))
                    .await
                    .map(|_| ())
            }
            Debit(n) => debit(world, id, &cents(n).to_string())
                .await
                .map(|_| debited += n),
            Credit(n) => credit(world, id, &cents(n).to_string())
                .await
                .map(|_| credited += n),
            Cancel => cancel(world, id).await.map(|_| cancelled = true),
        };
        assert_eq!(
            result.is_ok(),
            expected,
            "seed {seed} {draw:?} at {at}: {result:?}"
        );
        if let Err(err) = result {
            let code = match act {
                Cancel if collected > back || returned.is_some() => "invoice.has_payments",
                Cancel => "invoice.has_a_price_note",
                Refund(_) => "invoice.refund_more_than_payment",
                Credit(n) if returned.is_some() || credited + n > draw.price => {
                    "invoice.credit_exceeds_line"
                }
                Credit(_) => "invoice.credit_exceeds_invoice",
                _ => unreachable!(),
            };
            assert_eq!(err.code, code, "seed {seed}");
        }
        bill = debited
            + if returned.is_some() || cancelled || credited == draw.price {
                0
            } else {
                gross - credited
            };
        let now = invoices::get(&world.handle, id).await?;
        assert_eq!(now.issued, !cancelled, "seed {seed} at {at}");
        if now.issued {
            assert_eq!(
                now.open - now.credit,
                cents(bill - collected + back),
                "seed {seed} at {at}"
            );
        }
        if at + 1 == draw.acts.len() || matches!(act, Refund(_)) && back < collected {
            twice(world).await?;
            let on = books(world).await?;
            let bank = paid * collected - refunded * back;
            assert_eq!(on.bank, cents(bank), "seed {seed} {draw:?} at {at}");
            assert_eq!(
                on.gain - on.loss,
                cents(bank - rate * (collected - back)),
                "seed {seed} {draw:?} at {at}"
            );
            assert_eq!(
                on.receivable,
                cents(rate * (bill - collected + back)),
                "seed {seed} {draw:?} at {at}"
            );
            if !draw.foreign {
                assert_eq!((on.gain, on.loss), (Decimal::ZERO, Decimal::ZERO));
            }
        }
    }
    Ok(())
}

async fn rows(start: u64, count: u64) -> Result<()> {
    for seed in start..start + count {
        row(seed)
            .await
            .unwrap_or_else(|err| panic!("seed {seed}: {err:?}"));
    }
    Ok(())
}

#[tokio::test]
async fn cash_histories_0() -> Result<()> {
    rows(0, 60).await
}
#[tokio::test]
async fn cash_histories_1() -> Result<()> {
    rows(60, 60).await
}
#[tokio::test]
async fn cash_histories_2() -> Result<()> {
    rows(120, 60).await
}
#[tokio::test]
async fn cash_histories_3() -> Result<()> {
    rows(180, 60).await
}

#[tokio::test]
#[ignore = "more cash sales through the journal"]
async fn long_histories_0() -> Result<()> {
    rows(85_000_000, 90).await
}
#[tokio::test]
#[ignore = "more cash sales through the journal"]
async fn long_histories_1() -> Result<()> {
    rows(85_000_090, 90).await
}
#[tokio::test]
#[ignore = "more cash sales through the journal"]
async fn long_histories_2() -> Result<()> {
    rows(85_000_180, 90).await
}
#[tokio::test]
#[ignore = "more cash sales through the journal"]
async fn long_histories_3() -> Result<()> {
    rows(85_000_270, 90).await
}

async fn begin(world: &World, id: &str) -> Result<String> {
    Ok(collections::start_return(
        &world.ctx,
        NewReturn {
            id: id.into(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?
    .row
    .id)
}

async fn fill(world: &World, id: &str, position: i64) -> Result<()> {
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: id.into(),
            position,
            qty: Decimal::ONE,
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn cancellation_histories() -> Result<()> {
    for seed in 0..4 {
        let world = &closing_world("USD").await?;
        let sale = usd_invoice(world, ("1", "10", "KDV0"), "41.5").await?;
        let id = &sale.row.id;
        let amount = cents(2 * seed + 1).to_string();
        let first = pay(world, id, &amount).await?;
        let second = pay(world, id, "0.01").await?;
        refund_payment(world, &first, &amount).await?;
        // Before voids cleared the difference, this left one kurus on 120.
        world
            .handle
            .conn()
            .query(
                "UPDATE type::record('invoice_payment',$id) SET voided_at=time::now(),
             voided_by=app_user:owner, void_reason='Correction', version+=1;",
            )
            .bind(("id", second))
            .await?
            .check()?;
        twice(world).await?;
        assert_eq!(
            books(world).await?.receivable,
            sale.gross * d("41.5") - cents(1)
        );
        cancel(world, id).await?;
        twice(world).await?;
        let on = books(world).await?;
        assert_eq!(
            (on.receivable, on.bank, on.gain - on.loss),
            (d("0"), d("0"), d("0")),
            "seed {seed}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn delayed_histories() -> Result<()> {
    for seed in 0..4 {
        let world = &closing_world("USD").await?;
        let sale = two_line_invoice(world, "0.01", "9.99", "41.5").await?;
        let id = &sale.row.id;
        let back = begin(world, id).await?;
        if seed % 2 == 1 {
            debit(world, id, "0.02").await?;
        }
        pay(world, id, "0.01").await?;
        fill(world, &back, 1).await?;
        if seed < 2 {
            // These builds stored the version and a random line id.
            world
                .handle
                .conn()
                .query(
                    "OPTION IMPORT;
                 LET $row=(SELECT * FROM invoice_return_line)[0];
                 DELETE invoice_return_line;
                 CREATE invoice_return_line:random CONTENT object::remove($row,'id');",
                )
                .await?
                .check()?;
        }
        for _ in 0..2 {
            let last = pay(world, id, "0.01").await?;
            void(world, last).await?;
            twice(world).await?;
        }
        let on = books(world).await?;
        assert_eq!(
            (on.gain, on.loss),
            (Decimal::ZERO, Decimal::ZERO),
            "seed {seed}"
        );
        assert_eq!(
            on.receivable,
            d("414.17") + cents(83 * (seed % 2)),
            "seed {seed}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn upgrade_histories() -> Result<()> {
    for seed in 0..8 {
        let currency = if seed % 2 == 0 { "TRY" } else { "USD" };
        let world = &closing_world(currency).await?;
        let price = 100 + seed;
        let sale =
            old_rounding::mixed_sale(world, currency, &[(1, price, 20); 4], None, false).await?;
        let id = &sale.row.id;
        let factor = if currency == "TRY" { 100 } else { 4150 };
        let vat = price * factor / 5;
        let back =
            old_rounding::old_return(world, &sale, 3, "1", (price * factor + vat, vat, 0)).await?;
        old_rounding::old_credit(world, &sale, "10", (12 * factor, 2 * factor)).await?;
        pay(world, id, "1").await?;
        if seed % 4 < 2 {
            as_an_older_build_wrote_them(world).await?;
        }
        if seed >= 4 {
            twice(world).await?;
        }
        fill(world, &back.id, 2).await?;
        let payment = pay(world, id, "1").await?;
        void(world, payment).await?;
        twice(world).await?;
        let on = books(world).await?;
        let left = cents(2 * price * 120 - 1300);
        let now = invoices::get(&world.handle, id).await?;
        assert_eq!(now.open - now.credit, left, "seed {seed}");
        assert_eq!(on.receivable, left * cents(factor), "seed {seed}");
        assert_eq!(on.gain - on.loss, d("0"), "seed {seed}");
        assert_eq!(on.output_vat, cents(2 * vat - 2 * factor), "seed {seed}");
    }
    Ok(())
}

#[tokio::test]
async fn several_lines_histories() -> Result<()> {
    for seed in 0..12 {
        let world = &closing_world("TRY").await?;
        let advance = 100 + seed;
        let sale =
            old_rounding::mixed_sale(world, "TRY", &[(1, 100, 20); 4], Some((advance, 0)), false)
                .await?;
        let id = &sale.row.id;
        let back = begin(world, id).await?;
        fill(world, &back, 1).await?;
        if seed % 2 == 0 {
            pay(world, id, "1").await?;
        } else {
            debit(world, id, "5").await?;
        }
        fill(world, &back, 2).await?;
        let left = 400 - advance;
        let note = |n: i64| notes::NewNote {
            invoice: id.clone(),
            lines: [4, 3]
                .map(|position| notes::NewNoteLine {
                    position,
                    net: Decimal::from(if position == 4 { n } else { 100 }),
                })
                .into(),
            note: None,
            day: None,
            credit_note: None,
            id: None,
        };
        let err = notes::credit_note(&world.ctx, note(101)).await.unwrap_err();
        assert_eq!(err.code, "invoice.credit_exceeds_line", "seed {seed}");
        let credit = notes::credit_note(&world.ctx, note(100)).await?;
        assert_eq!(credit.net, d("200"));
        twice(world).await?;
        let now = invoices::get(&world.handle, id).await?;
        let balance = if seed % 2 == 0 { d("-1") } else { d("6") };
        assert_eq!(now.open - now.credit, balance, "seed {seed}");
        let on = books(world).await?;
        assert_eq!(on.receivable, balance, "seed {seed}");
        assert_eq!(
            on.revenue,
            Decimal::from(left - 200 + if seed % 2 == 0 { 0 } else { 5 })
        );
        assert_eq!(on.output_vat, if seed % 2 == 0 { d("0") } else { d("1") });
    }
    Ok(())
}

// A two-place credit on a three-place invoice took more withholding
// than its own line. The next return must respect the invoice limit.
#[tokio::test]
async fn withholding_histories() -> Result<()> {
    for seed in 0..3 {
        let world = &closing_world("KWD").await?;
        let price = Decimal::new(65 + seed, 3).to_string();
        let sale =
            issue_withheld(world, "KWD", Some("100"), &[("1", &price), ("1", "0.100")]).await?;
        let id = &sale.row.id;
        world.handle.conn().query(
            "OPTION IMPORT;
             CREATE invoice_note:old SET invoice = type::record('invoice', $sale),
                 partner = type::record('partner', $partner), direction = 'credit',
                 number = 'EAR2026000000099', profile = 'earsiv', issued_on = '2026-09-30',
                 base_settled = 500, base_vat = 100, base_withheld = 100, created_by = app_user:owner;
             CREATE invoice_note_line SET document = invoice_note:old,
                 invoice = type::record('invoice', $sale),
                 line = type::record('invoice_line', $line), net = 0.05dec, vat=0.01dec,
                 withheld=0.01dec, allocation_version=1;"
        ).bind(("sale",id.clone())).bind(("partner",world.customer.clone()))
        .bind(("line",sale.lines[0].row.id.clone())).await?.check()?;
        return_units(world, id, 2, "1").await?;
        twice(world).await?;
        let on = books(world).await?;
        assert_eq!(on.withheld, d("0"), "seed {seed}");
        assert_eq!(
            on.receivable,
            (sale.gross - d("0.18")) * d("100"),
            "seed {seed}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn fractional_histories() -> Result<()> {
    for seed in 0..2 {
        let world = &closing_world("KWD").await?;
        let sale = issue_lines(
            world,
            "KWD",
            Some("100"),
            &[("1", "0.065"), ("1", "0.100")],
            0,
        )
        .await?;
        let id = &sale.row.id;
        world
            .handle
            .conn()
            .query(
                "OPTION IMPORT;
             CREATE invoice_line SET invoice=type::record('invoice',$id),
                position=3, description='Down payment', qty=1dec, line_kind='down_payment',
                unit_price=-0.005dec, discount=0dec, vat_code='KDV0', vat_rate=0dec,
                signed_gross=-0.005dec, issued_net=-0.005dec, issued_vat=0dec, issued_withheld=0dec;
             UPDATE type::record('invoice',$id) SET base_net=1600, base_vat=330, base_owed=1930;",
            )
            .bind(("id", id.clone()))
            .await?
            .check()?;
        let now = invoices::get(&world.handle, id).await?;
        assert_eq!((now.net, now.gross), (d("0.160"), d("0.193")));
        if seed == 0 {
            let note = notes::NewNote {
                invoice: id.clone(),
                lines: vec![
                    notes::NewNoteLine {
                        position: 1,
                        net: d("0.06"),
                    },
                    notes::NewNoteLine {
                        position: 2,
                        net: d("0.10"),
                    },
                ],
                note: None,
                day: None,
                credit_note: None,
                id: None,
            };
            let credit = notes::credit_note(&world.ctx, note).await?;
            assert_eq!(credit.net, now.net);
        } else {
            credit_at(world, id, 1, "0.06").await?;
            credit_at(world, id, 2, "0.10").await?;
        }
        check_reversed(world, id).await?;
    }
    Ok(())
}
