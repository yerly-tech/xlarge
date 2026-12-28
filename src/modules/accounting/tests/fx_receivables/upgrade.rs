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

async fn parent_payment(world: &World, total: i64, gain: i64) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
        UPDATE invoice_payment SET base_cash=$total + $gain, base_settled=$total;",
        )
        .bind(("total", total))
        .bind(("gain", gain))
        .await?
        .check()?;
    Ok(())
}

// Restore the old receipt and its journal entries before the first run.
async fn posted_receipt(world: &World, total: i64, gain: i64) -> Result<()> {
    parent_payment(world, total, gain).await?;
    for (kind, code, value) in [("payment", "120", total), ("fx", "646", gain)] {
        if value == 0 {
            continue;
        }
        world.handle.conn().query("OPTION IMPORT;
            LET $p = (SELECT * FROM invoice_payment)[0];
            LET $doc = $kind + ':' + record::id($p.id);
            LET $partner = IF $code = '120' THEN $p.invoice.partner ELSE NONE END;
            LET $amount = type::decimal($value) / 100dec;
            LET $lines = [
                {account:(SELECT VALUE id FROM account WHERE code='102')[0],debit:$amount,credit:0dec},
                {account:(SELECT VALUE id FROM account WHERE code=$code)[0],debit:0dec,credit:$amount,partner:$partner}
            ];
            LET $entry = {number:$kind,day:'2026-09-30',period:'2026-09',document:$doc,
                posting:$doc+'#1',description:'Receipt',source:'posting',journal:'bank',lines:$lines,
                company:company:the,created_at:d'2026-09-30T09:00:00Z',created_by:'posting'};
            LET $base = type::record('journal_entry',$kind);
            CREATE $base CONTENT object::extend($entry,{ledger:'VUK'});
            CREATE journal_entry CONTENT object::extend($entry,{base:$base,ledger:'TFRS_IFRS'});")
            .bind(("kind", kind)).bind(("code", code)).bind(("value", value)).await?.check()?;
    }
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
    let paid = pay(world, id, "10.84").await?;
    let local = currency == "TRY";
    if old_payment {
        parent_payment(world, if local { 2000 } else { 83000 }, 0).await?;
    }
    let on = settled(world, id).await?;
    if local {
        assert_eq!(
            [on.bank, on.returns, on.output_vat, on.gain, on.loss],
            [d("10.84"), d("8.33"), d("0"), d("0"), d("0")]
        );
        assert_profit(world, d("20")).await?;
    } else {
        assert_eq!(on.bank, if old_payment { d("830") } else { d("449.86") });
        assert_profit(world, on.revenue - on.returns).await?;
    }
    if old_payment {
        refund_payment(world, &paid, "10.84").await?;
        assert_eq!(twice(world).await?.reversed, 0);
        let on = books(world).await?;
        assert_eq!(on.bank, d("0"));
        assert_eq!(on.receivable, if local { d("10.84") } else { d("449.86") });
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
    let on = closed_at_zero(world, id).await?;
    assert_eq!(
        [on.bank, on.revenue, on.output_vat],
        [d("14.50"), d("23.33"), d("0.67")]
    );
    assert_eq!((on.gain, on.loss), (d("0"), d("0")));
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
    let units = 10 + draw(20);
    let charge = Decimal::from(units);
    let credit_first = draw(2) == 1;
    // Restore old local shares. Record the foreign rows at their actual amounts.
    let upgrade = if local { 1 + draw(4) } else { 0 };
    let day_rate = if local {
        rate
    } else {
        Decimal::from(40 + draw(4))
    };
    // A later reversal can come after the debit or after the receipt.
    let second = if upgrade <= 1 { 1 + draw(3) } else { 1 };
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
                    parent_payment(world, units * 100, 0).await?;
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

async fn covered(world: &World, rate: &str, advance: &str) -> Result<String> {
    usd_rate(world, "2026-09-30", rate).await?;
    let lines = [(100, d("10"), 20), (10, d("5"), 0)];
    let down = Some((d(advance), 20));
    let sale = old_rounding::sale_with_prices(world, "USD", &lines, down, true, rate).await?;
    assert_eq!((sale.open, sale.credit), (d("0"), d("0")));
    Ok(sale.row.id)
}

async fn settled(world: &World, id: &str) -> Result<Books> {
    assert_eq!(twice(world).await?.reversed, 0);
    closed_at_zero(world, id).await
}

#[tokio::test]
async fn rounding_keeps_the_old_receipt_whole() -> Result<()> {
    let world = &closing_world("USD").await?;
    let id = &covered(world, "41.5385", "1150").await?;
    return_units(world, id, 1, "1").await?; // 11.00
    parent_return(world).await?;
    debit_at(world, id, 2, "30.30").await?;
    pay(world, id, "19.30").await?;
    posted_receipt(world, 125862, 0).await?;
    let on = settled(world, id).await?;
    assert_eq!((on.bank, on.gain, on.loss), (d("1258.62"), d("0"), d("0")));
    Ok(())
}

#[tokio::test]
async fn old_return_voided_before_the_upgrade() -> Result<()> {
    let world = &closing_world("USD").await?;
    let id = &covered(world, "41.5", "1150").await?;
    let (_, voiding) = return_part(world, id, 1, "1").await?;
    parent_return(world).await?;
    debit_at(world, id, 2, "30").await?;
    pay(world, id, "19").await?;
    posted_receipt(world, 124500, 0).await?;
    collections::void_return(&world.ctx, voiding).await?;
    pay(world, id, "11").await?;
    // The old void left 11 open and wrote no exchange difference.
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
        UPDATE invoice SET settlement_fx=[];
        UPDATE invoice_payment SET base_settled=0, base_cash=0 WHERE amount=11dec;",
        )
        .await?
        .check()?;
    let on = settled(world, id).await?;
    assert_eq!((on.bank, on.gain, on.loss), (d("1245"), d("0"), d("0")));
    Ok(())
}

#[tokio::test]
async fn second_line_added_after_the_upgrade() -> Result<()> {
    let world = &closing_world("USD").await?;
    let id = &covered(world, "41.5", "1150").await?;
    let (_, back) = return_part(world, id, 1, "1").await?;
    parent_return(world).await?;
    debit_at(world, id, 2, "30").await?;
    let paid = pay(world, id, "19").await?;
    posted_receipt(world, 124500, 0).await?;
    let on = settled(world, id).await?;
    assert_eq!(on.bank, d("1245"));
    let receipt = format!("payment:{paid}");
    let before = standing(world, &receipt).await?;
    let line = NewReturnLine {
        id: back.id,
        position: 2,
        qty: d("4"),
    };
    collections::add_return_line(&world.ctx, line).await?; // 20.00
    let ran = twice(world).await?;
    assert_eq!((ran.posted, ran.reversed), (1, 1)); // Only the edited return.
    assert_eq!(standing(world, &receipt).await?, before);
    let on = books(world).await?;
    assert_eq!((on.receivable, on.bank), (d("-830"), d("1245")));
    Ok(())
}

#[tokio::test]
async fn cash_rounding_leaves_nothing_due() -> Result<()> {
    let world = &closing_world("USD").await?;
    let step = RoundingChange {
        enabled: true,
        step: "1.00".into(),
        account: Some("689".into()),
    };
    rounding::set(&world.ctx, step).await?;
    let id = &covered(world, "41.5", "1149.52").await?; // 100.48, rounded to 100
    return_units(world, id, 1, "1").await?;
    parent_return(world).await?;
    debit_at(world, id, 2, "30").await?;
    pay(world, id, "19").await?; // recorded by this build
    let on = settled(world, id).await?;
    assert_eq!(
        (on.bank, on.returns, on.loss),
        (d("788.50"), d("-41.50"), d("456.50"))
    );
    Ok(())
}

#[tokio::test]
async fn four_small_credits_leave_120_at_zero() -> Result<()> {
    let world = &closing_world("USD").await?;
    let id = &covered(world, "0.48", "1150").await?;
    for share in [0, 1, 0, 1] {
        let note = credit_at(world, id, 2, "0.01").await?;
        let stored: Option<i64> = world
            .handle
            .conn()
            .query("SELECT VALUE base_settled FROM type::record('invoice_note', $id)")
            .bind(("id", note.id))
            .await?
            .take(0)?;
        assert_eq!(stored, Some(share));
    }
    debit_at(world, id, 2, "10").await?;
    pay(world, id, "9.96").await?;
    let on = settled(world, id).await?;
    assert_eq!(on.bank, d("4.78"));
    assert_profit(world, on.revenue).await?;
    Ok(())
}

#[tokio::test]
async fn an_old_receipt_keeps_its_rounded_gain() -> Result<()> {
    let world = &closing_world("USD").await?;
    let id = &covered(world, "41.5385", "1150").await?;
    debit_at(world, id, 2, "30.30").await?;
    usd_rate(world, "2026-09-30", "41.7925").await?;
    pay(world, id, "30.30").await?;
    posted_receipt(world, 125862, 770).await?;
    let on = settled(world, id).await?;
    assert_eq!((on.bank, on.gain), (d("1266.32"), d("7.70")));
    Ok(())
}

#[tokio::test]
async fn a_replacement_receipt_rounds_like_the_first() -> Result<()> {
    let world = &ready().await?;
    let sale = usd_invoice(world, ("1", "10.01", "KDV0"), "41.5").await?;
    usd_rate(world, "2026-09-30", "42.333").await?;
    let id = &sale.row.id;
    let first = pay(world, id, "10.01").await?;
    assert_eq!(settled(world, id).await?.bank, d("423.75"));
    histories::void(world, first).await?;
    pay(world, id, "10.01").await?;
    twice(world).await?;
    let on = closed_at_zero(world, id).await?;
    assert_eq!((on.bank, on.gain), (d("423.75"), d("8.33")));
    Ok(())
}

async fn check_receivable(world: &World, id: &str, rate: &str) -> Result<Books> {
    twice(world).await?;
    let now = invoices::get(&world.handle, id).await?;
    let on = books(world).await?;
    let by_hand = (now.open - now.credit) * d(rate);
    assert!(
        (on.receivable - by_hand).abs() <= d("0.01"),
        "120 {}, by hand {by_hand}",
        on.receivable
    );
    assert_profit(world, on.revenue - on.returns).await?;
    Ok(on)
}

#[tokio::test]
async fn review_a_cent_left_by_the_advance() -> Result<()> {
    let world = &closing_world("USD").await?;
    // 100 x 10 at 20 percent, half withheld, and 10 x 5 at nought leave 1150 to pay.
    let lines = [(100, d("10"), 20), (10, d("5"), 0)];
    let down = Some((d("1149.99"), 20));
    let sale = old_rounding::sale_with_prices(world, "USD", &lines, down, true, "41.5").await?;
    assert_eq!(sale.open, d("0.01"));
    return_units(world, &sale.row.id, 1, "10").await?;
    let on = check_receivable(world, &sale.row.id, "41.5").await?;
    assert_eq!(on.receivable, d("-3769.45")); // USD 90.83 in credit
    // 610 takes the settlement plus withholding less VAT.
    assert_eq!(on.returns, d("3769.87") + d("380.56") - d("346.11"));
    Ok(())
}

#[tokio::test]
async fn review_b_debit_of_a_cent_before_the_return() -> Result<()> {
    let world = &closing_world("USD").await?;
    let id = &covered(world, "41.5385", "1150").await?;
    debit_at(world, id, 2, "0.01").await?;
    return_units(world, id, 1, "10").await?;
    debit_at(world, id, 2, "120").await?;
    let open = invoices::get(&world.handle, id).await?.open;
    pay(world, id, &open.to_string()).await?; // the same rate
    let on = check_receivable(world, id, "41.5385").await?;
    assert_eq!(on.receivable, Decimal::ZERO);
    assert_eq!((on.gain, on.loss), (Decimal::ZERO, Decimal::ZERO));
    Ok(())
}
