use super::*;
use xlarge_module_invoice::rounding::{self, RoundingChange};

async fn prepaid(world: &World, currency: &str) -> Result<Invoice> {
    let sale = old_rounding::sale_with_prices(
        world,
        currency,
        &[(2, d("50"), 20), (1, d("0.01"), 0)],
        Some((d("110.01"), 20)),
        true,
        "41.5",
    )
    .await?;
    assert_eq!((sale.open, sale.credit), (d("0"), d("0")));
    Ok(sale)
}

// d9e37f0c kept line amounts, allocation versions and taxes. With zero
// due it stored a zero share, and return lines still had random ids.
async fn parent_return(world: &World) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
        UPDATE invoice_return SET base_settled=0;
        LET $line=(SELECT * FROM invoice_return_line)[0];
        DELETE invoice_return_line;
        CREATE invoice_return_line CONTENT object::remove($line,'id');",
        )
        .await?
        .check()?;
    Ok(())
}

async fn parent_credit(world: &World) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
        LET $old=(SELECT *, 0 AS base_settled FROM invoice_note)[0];
        DELETE invoice_note;
        CREATE invoice_note CONTENT $old;",
        )
        .await?
        .check()?;
    Ok(())
}

async fn parent_payment(world: &World, total: Decimal, difference: Decimal) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
        UPDATE invoice_payment SET base_cash=$total + $difference, base_settled=$total;",
        )
        .bind((
            "total",
            i64::try_from(total * d("100")).expect("whole minor units"),
        ))
        .bind((
            "difference",
            i64::try_from(difference * d("100")).expect("whole minor units"),
        ))
        .await?
        .check()?;
    Ok(())
}

async fn after_return(currency: &str, old_return: bool, old_payment: bool) -> Result<()> {
    let world = &closing_world(currency).await?;
    let sale = prepaid(world, currency).await?;
    let id = &sale.row.id;
    let (part, _) = return_part(world, id, 1, "1").await?;
    assert_eq!(
        (part.net, part.vat, part.withheld),
        (d("8.33"), d("1.67"), d("0.84"))
    );
    assert_eq!(invoices::get(&world.handle, id).await?.credit, d("9.16"));
    if old_return {
        parent_return(world).await?;
    }
    debit_at(world, id, 2, "20").await?;
    pay(world, id, "10.84").await?;
    let local = currency == "TRY";
    if old_payment {
        parent_payment(world, if local { d("20") } else { d("830") }, d("0")).await?;
    }
    twice(world).await?;
    let now = invoices::get(&world.handle, id).await?;
    assert_eq!((now.open, now.credit), (d("0"), d("0")));
    let on = books(world).await?;
    if local {
        assert_eq!(
            [
                on.receivable,
                on.bank,
                on.returns,
                on.output_vat,
                on.gain,
                on.loss
            ],
            [d("0"), d("10.84"), d("8.33"), d("0"), d("0"), d("0")]
        );
        assert_profit(world, d("20")).await?;
    } else {
        assert_eq!((on.receivable, on.bank), (d("0"), d("449.86")));
    }
    if old_return {
        let kept: Vec<i64> = world
            .handle
            .conn()
            .query("SELECT VALUE base_settled FROM invoice_return")
            .await?
            .take(0)?;
        assert_eq!(kept, [0]);
    }
    Ok(())
}

#[tokio::test]
async fn local_return_across_upgrade() -> Result<()> {
    after_return("TRY", true, false).await?;
    after_return("TRY", true, true).await?;
    after_return("TRY", false, false).await
}

#[tokio::test]
async fn dollars_received_after_an_old_return() -> Result<()> {
    after_return("USD", true, false).await?;
    after_return("USD", true, true).await?;
    after_return("USD", false, false).await
}

#[tokio::test]
async fn local_credit_across_upgrade() -> Result<()> {
    let world = &closing_world("TRY").await?;
    let sale = prepaid(world, "TRY").await?;
    let id = &sale.row.id;
    credit(world, id, "5").await?;
    parent_credit(world).await?;
    debit_at(world, id, 2, "20").await?;
    pay(world, id, "14.50").await?;
    twice(world).await?;
    let on = books(world).await?;
    assert_eq!(
        [
            on.receivable,
            on.bank,
            on.revenue,
            on.output_vat,
            on.gain,
            on.loss
        ],
        [d("0"), d("14.50"), d("23.33"), d("0.67"), d("0"), d("0")]
    );
    assert_profit(world, d("23.33")).await?;
    Ok(())
}

#[tokio::test]
async fn local_rounding_ignores_a_stored_rate() -> Result<()> {
    let world = &closing_world("TRY").await?;
    rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "1.00".into(),
            account: Some("689".into()),
        },
    )
    .await?;
    let sale = an_invoice(
        world,
        &world.customer,
        Some("TRY"),
        ("1", "10.50", "KDV0"),
        None,
    )
    .await?;
    let id = &sale.row.id;
    world
        .handle
        .conn()
        .query("OPTION IMPORT; UPDATE invoice SET rate=2dec;")
        .await?
        .check()?;
    pay(world, id, "5").await?;
    let second = pay(world, id, "2").await?;
    return_units(world, id, 1, "1").await?;
    histories::void(world, second).await?;
    twice(world).await?;
    let on = books(world).await?;
    assert_eq!(
        [on.receivable, on.bank, on.returns, on.gain, on.loss],
        [d("-5"), d("5"), d("10.50"), d("0"), d("0")]
    );
    Ok(())
}

#[tokio::test]
async fn a_posted_return_waits_for_an_open_month() -> Result<()> {
    let world = &closing_world("TRY").await?;
    let sale = prepaid(world, "TRY").await?;
    twice(world).await?;
    let (_, back) = return_part(world, &sale.row.id, 1, "1").await?;
    let document = format!("return:{}", back.id);
    world.handle.conn().query("OPTION IMPORT;
        UPDATE invoice_return SET base_settled=0;
        LET $lines=[
            {account:(SELECT VALUE id FROM account WHERE code='610')[0],debit:0dec,credit:0.83dec},
            {account:(SELECT VALUE id FROM account WHERE code='391')[0],debit:1.67dec,credit:0dec},
            {account:(SELECT VALUE id FROM account WHERE code='136.01')[0],debit:0dec,credit:0.84dec}
        ];
        CREATE journal_entry:old SET ledger='VUK',number='OLD',day='2026-09-30',period='2026-09',
            document=$document,posting=$document+'#1',description='Return',source='posting',journal='sales',
            lines=$lines,company=company:the,created_at=d'2026-09-30T09:00:00Z',created_by='posting';
        CREATE journal_entry:mirror SET ledger='TFRS_IFRS',base=journal_entry:old,number='OLD',
            day='2026-09-30',period='2026-09',document=$document,posting=$document+'#1',
            description='Return',source='posting',journal='sales',lines=$lines,company=company:the,created_at=d'2026-09-30T09:00:00Z',created_by='posting';")
        .bind(("document",document)).await?.check()?;
    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-09".into(),
        },
    )
    .await?;
    assert_eq!(books(world).await?.returns, d("-0.83"));
    let before = written(world).await?;
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.reversed, ran.waiting), (0, 0, 1));
    assert_eq!(written(world).await?, before);
    world
        .ctx
        .db()
        .set_clock(Clock::fixed("2026-10-05T09:00:00Z").expect("October"));
    let ran = twice(world).await?;
    assert_eq!((ran.posted, ran.reversed, ran.waiting), (1, 1, 0));
    let mut expected = before;
    for ledger in ["TFRS_IFRS", "TFRS_IFRS", "VUK", "VUK"] {
        expected.push(("2026-10-05".into(), ledger.into()));
    }
    assert_eq!(written(world).await?, expected);
    let on = books(world).await?;
    assert_eq!(
        (on.receivable, on.returns, on.output_vat),
        (d("-9.16"), d("8.33"), d("0"))
    );
    Ok(())
}

// The advance leaves net 8.33, VAT 1.67 and withholding 10.
// Use multiples of 20 cents so every tax and conversion is exact.
async fn history(seed: u64) -> Result<()> {
    let mut bits = seed;
    let mut draw = |n| {
        bits = bits
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (bits >> 24) as i64 % n
    };
    let local = seed.is_multiple_of(2);
    let currency = if local { "TRY" } else { "USD" };
    let rate = if local { Decimal::ONE } else { d("41.5") };
    let world = &closing_world(currency).await?;
    let sale = prepaid(world, currency).await?;
    let id = &sale.row.id;
    let goods = Decimal::new(2 * (1 + draw(10)), 1);
    let discount = Decimal::new(2 * (1 + draw(15)), 1);
    let charge = Decimal::from(10 + draw(20));
    let credit_first = draw(2) == 1;
    let upgrade = 1 + draw(4);
    let day_rate = if local {
        rate
    } else {
        Decimal::from(40 + draw(4))
    };
    // A later reversal can come after the debit or after the receipt.
    let second = if upgrade == 1 { 1 + draw(3) } else { 1 };
    let mut returned = Decimal::ZERO;
    let mut credited = Decimal::ZERO;
    let mut billed = Decimal::ZERO;
    let mut received = Decimal::ZERO;
    let mut paid = None;
    let mut refunded = Decimal::ZERO;
    for at in 0..5 {
        match at {
            n if (n == 0 || n == second) && (n == 0) == credit_first => {
                credit(world, id, &discount.to_string()).await?;
                credited = discount;
                if at < upgrade {
                    parent_credit(world).await?;
                }
            }
            n if n == 0 || n == second => {
                return_units(world, id, 1, &(goods / d("50")).to_string()).await?;
                returned = goods;
                if at < upgrade {
                    parent_return(world).await?;
                }
            }
            1 | 2 if billed.is_zero() => {
                debit_at(world, id, 2, &charge.to_string()).await?;
                billed = charge;
            }
            2 | 3 => {
                if !local {
                    usd_rate(world, "2026-09-30", &day_rate.to_string()).await?;
                }
                received = charge - (returned + credited) * d("1.1");
                paid = Some(pay(world, id, &received.to_string()).await?);
                if at < upgrade {
                    // Both shares were zero. The final payment took the entire debit.
                    parent_payment(world, charge * rate, received * (day_rate - rate)).await?;
                }
            }
            _ => {
                let refund = Decimal::new(2 * (1 + draw(10)), 2);
                refund_payment(
                    world,
                    paid.as_ref().expect("a receipt"),
                    &refund.to_string(),
                )
                .await?;
                refunded = refund;
            }
        }
        if at + 1 < upgrade {
            continue;
        }
        twice(world).await?;
        let on = books(world).await?;
        let net = returned + credited;
        let vat = if local { d("1.67") } else { d("69.31") };
        let balance = billed - net * d("1.1") - received + refunded;
        let gain = (day_rate - rate).max(Decimal::ZERO);
        let loss = (rate - day_rate).max(Decimal::ZERO);
        let now = invoices::get(&world.handle, id).await?;
        assert_eq!(now.open - now.credit, balance, "seed {seed} at {at}");
        assert_eq!(
            [
                on.receivable,
                on.bank,
                on.returns,
                on.revenue,
                on.output_vat,
                on.withheld,
                on.gain,
                on.loss
            ],
            [
                balance * rate,
                (received - refunded) * day_rate,
                returned * rate,
                (d("10") + billed - credited) * rate - vat,
                vat - net * d("0.2") * rate,
                (d("10") - net * d("0.1")) * rate,
                received * gain + refunded * loss,
                received * loss + refunded * gain
            ],
            "seed {seed} at {at}, upgrade {upgrade}"
        );
    }
    Ok(())
}

async fn histories(start: u64) {
    for seed in start..start + 16 {
        history(seed)
            .await
            .unwrap_or_else(|e| panic!("seed {seed}: {e:?}"));
    }
}

#[tokio::test]
async fn mixed_build_histories_0() {
    histories(41_300).await;
}
#[tokio::test]
async fn mixed_build_histories_1() {
    histories(41_316).await;
}
#[tokio::test]
async fn mixed_build_histories_2() {
    histories(41_332).await;
}
#[tokio::test]
async fn mixed_build_histories_3() {
    histories(41_348).await;
}

#[tokio::test]
async fn a_receipt_after_a_return_rounds_at_the_payment_rate() -> Result<()> {
    let world = &closing_world("USD").await?;
    let sale = usd_invoice(world, ("10", "1", "KDV0"), "41.5").await?;
    return_units(world, &sale.row.id, 1, "1").await?;
    usd_rate(world, "2026-09-30", "41.80").await?;
    let paid = pay(world, &sale.row.id, "3.33").await?;
    twice(world).await?;
    let on = books(world).await?;
    assert_eq!(
        (on.bank, on.gain, on.loss),
        (d("139.19"), d("0.99"), d("0"))
    );
    refund_payment(world, &paid, "3.33").await?;
    twice(world).await?;
    let on = books(world).await?;
    assert_eq!((on.bank, on.gain - on.loss), (d("0"), d("0")));
    Ok(())
}

#[tokio::test]
async fn an_old_refund_gives_back_only_the_receipt() -> Result<()> {
    for currency in ["TRY", "USD"] {
        let world = &closing_world(currency).await?;
        let sale = prepaid(world, currency).await?;
        let id = &sale.row.id;
        return_units(world, id, 1, "1").await?;
        parent_return(world).await?;
        debit_at(world, id, 2, "20").await?;
        let paid = pay(world, id, "10.84").await?;
        let rate = if currency == "TRY" {
            Decimal::ONE
        } else {
            d("41.5")
        };
        parent_payment(world, d("20") * rate, Decimal::ZERO).await?;
        refund_payment(world, &paid, "10.84").await?;
        // The parent gave back all the cash it thought had arrived.
        world
            .handle
            .conn()
            .query(
                "OPTION IMPORT;
            UPDATE invoice_refund SET base_cash=payment.base_cash;",
            )
            .await?
            .check()?;
        twice(world).await?;
        let on = books(world).await?;
        assert_eq!(
            (on.receivable, on.bank, on.gain, on.loss),
            (d("10.84") * rate, d("0"), d("0"), d("0"))
        );
    }
    Ok(())
}
