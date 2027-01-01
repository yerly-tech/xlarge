//! Invoices whose first returns and price credits an older build recorded,
//! each rounded on its own (before invoice schema 43). What those took stays
//! as it was. The document that ends such a line says the tax of its own net
//! and posts what they left as an entry of its own, once, so 120, the withheld
//! account and 391 end at nought.

use surrealdb::types::SurrealValue;

use super::*;

/// A return as the older build stored it: the quantity alone on its line, and
/// on its head what it took off 120, its VAT and its withholding.
pub(super) async fn old_return(
    world: &World,
    sale: &Invoice,
    position: i64,
    qty: &str,
    base: (i64, i64, i64),
) -> Result<Voiding> {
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
    let line = sale
        .lines
        .iter()
        .find(|line| line.row.position == position)
        .expect("the line");
    world
        .handle
        .conn()
        .query(
            "CREATE invoice_return_line SET document = type::record('invoice_return', $id),
                 invoice = type::record('invoice', $invoice),
                 line = type::record('invoice_line', $line), qty = type::decimal($qty);
             UPDATE type::record('invoice_return', $id) SET base_settled = $settled,
                 base_vat = $vat, base_withheld = $held;",
        )
        .bind(("id", back.row.id.clone()))
        .bind(("invoice", sale.row.id.clone()))
        .bind(("line", line.row.id.clone()))
        .bind(("qty", qty.to_string()))
        .bind(("settled", base.0))
        .bind(("vat", base.1))
        .bind(("held", base.2))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let read = collections::get_return(&world.handle, &back.row.id).await?;
    Ok(Voiding {
        id: read.row.id,
        version: read.row.version,
        void_reason: Some("Correction".into()),
    })
}

/// A price credit as the older build stored it: the net alone on its line and
/// no withholding, even where the sale had some.
pub(super) async fn old_credit(
    world: &World,
    sale: &Invoice,
    net: &str,
    base: (i64, i64),
) -> Result<()> {
    world
        .handle
        .conn()
        .query(
            "OPTION IMPORT;
             CREATE invoice_note:old SET invoice = type::record('invoice', $sale),
                 partner = type::record('partner', $partner), direction = 'credit',
                 number = 'EAR2026000000099', profile = 'earsiv', issued_on = '2026-09-30',
                 base_settled = $settled, base_vat = $vat, created_by = app_user:owner;
             CREATE invoice_note_line SET document = invoice_note:old,
                 invoice = type::record('invoice', $sale),
                 line = type::record('invoice_line', $line), net = type::decimal($net);",
        )
        .bind(("sale", sale.row.id.clone()))
        .bind(("partner", world.customer.clone()))
        .bind(("line", sale.lines[0].row.id.clone()))
        .bind(("net", net.to_string()))
        .bind(("settled", base.0))
        .bind(("vat", base.1))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(())
}

/// Every entry of the VUK journal: its document, its words and its lines.
async fn journal(world: &World) -> Result<Vec<(String, String, String)>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE [record::id(id), document ?? '', description] FROM journal_entry
             WHERE (ledger ?? 'VUK') = 'VUK' ORDER BY number",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Vec<String>> = response.take(0).map_err(AppError::from)?;
    let mut out = Vec::new();
    for row in rows {
        let entry = ledger::entry(&world.handle, &row[0]).await?;
        let lines: Vec<String> = entry
            .lines
            .iter()
            .map(|line| format!("{} {} {}", line.account, line.debit, line.credit))
            .collect();
        out.push((row[1].clone(), row[2].clone(), lines.join("; ")));
    }
    Ok(out)
}

/// The entries of the differences closed on their own.
fn closings(entries: &[(String, String, String)]) -> Vec<&(String, String, String)> {
    entries
        .iter()
        .filter(|(document, _, _)| document.starts_with("closing:"))
        .collect()
}

/// Five at 0.03 with half the VAT withheld: 0.15, 0.03 and 0.02. Two old
/// returns took 0.03, 0.01 and 0.00 each, so 0.09, 0.01 and 0.02 are left and
/// 0.08 is open. A note cannot withhold more than its VAT.
async fn two_old_returns(world: &World) -> Result<Invoice> {
    let sale = issue_withheld(world, "TRY", None, &[("5", "0.03")]).await?;
    assert_eq!(
        (sale.net, sale.vat, sale.withheld),
        (d("0.15"), d("0.03"), d("0.02"))
    );
    for _ in 0..2 {
        old_return(world, &sale, 1, "1", (4, 1, 0)).await?;
    }
    twice(world).await?;
    check_note_balance(world, &sale.row.id, d("0.08")).await?;
    Ok(sale)
}

#[tokio::test]
async fn the_note_that_ends_an_old_line_closes_its_rounding_once() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = two_old_returns(&world).await?;
    let before = journal(&world).await?;
    let note = credit_at(&world, &sale.row.id, 1, "0.09").await?;
    assert_eq!(
        (note.net, note.vat, note.withheld),
        (d("0.09"), d("0.01"), d("0.01"))
    );
    check_reversed(&world, &sale.row.id).await?;
    let after = journal(&world).await?;
    assert_eq!(after[..before.len()], before[..], "no old entry moved");
    // The note and the difference, and nothing else.
    assert_eq!(after.len(), before.len() + 2);
    let closed = closings(&after);
    assert_eq!(closed.len(), 1);
    let (document, words, lines) = closed[0];
    assert_eq!(document, &format!("closing:note:{}:1", note.id));
    assert_eq!(
        words,
        &format!(
            "{}: closes an old rounding or withholding difference left by earlier returns and credits",
            sale.row.number.as_deref().expect("a number")
        )
    );
    assert_eq!(lines, "120 0.01 0; 136.01 0 0.01");
    // The note keeps what it said, on the screen and in the books.
    let read = notes::get(&world.handle, &note.id).await?;
    assert_eq!((read.vat, read.withheld), (note.vat, note.withheld));
    Ok(())
}

/// The last goods end the line as well as a note does, and voiding that return
/// opens again exactly what it closed.
#[tokio::test]
async fn a_voided_return_opens_the_old_rounding_again() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = two_old_returns(&world).await?;
    let (line, voiding) = return_part(&world, &sale.row.id, 1, "3").await?;
    assert_eq!(
        (line.net, line.vat, line.withheld),
        (d("0.09"), d("0.01"), d("0.01"))
    );
    check_reversed(&world, &sale.row.id).await?;
    collections::void_return(&world.ctx, voiding).await?;
    twice(&world).await?;
    check_note_balance(&world, &sale.row.id, d("0.08")).await?;
    let now = books(&world).await?;
    assert_eq!(
        (now.receivable, now.withheld, now.output_vat),
        (d("0.08"), d("0.02"), d("0.01"))
    );
    credit_at(&world, &sale.row.id, 1, "0.04").await?;
    credit_at(&world, &sale.row.id, 1, "0.05").await?;
    check_reversed(&world, &sale.row.id).await
}

/// Seven old returns of 0.03 took 0.07 of a line's 0.06 of VAT.
#[tokio::test]
async fn vat_taken_past_the_line_comes_back_to_391() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("10", "0.03")], 0).await?;
    for _ in 0..7 {
        old_return(&world, &sale, 1, "1", (4, 1, 0)).await?;
    }
    let note = credit_at(&world, &sale.row.id, 1, "0.09").await?;
    // Its own net carries 0.018 and a file may not say 0.00 of it.
    assert_eq!((note.vat, note.withheld), (d("0.01"), d("0")));
    check_reversed(&world, &sale.row.id).await?;
    let entries = journal(&world).await?;
    let closed = closings(&entries);
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].2, "391 0 0.02; 120 0.02 0");
    Ok(())
}

/// Ten at 0.03 with half withheld: 0.30, 0.06 and 0.03. Seven old returns took
/// 0.03, 0.01 and 0.00 each, so the line has given back 0.01 too much VAT. The
/// note for the last 0.09 owes 0.018 by its own net and may not say 0.00.
#[tokio::test]
async fn a_note_after_too_much_old_vat_still_says_the_vat_of_its_own_net() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("10", "0.03")]).await?;
    let id = &sale.row.id;
    assert_eq!(
        (sale.net, sale.vat, sale.withheld),
        (d("0.30"), d("0.06"), d("0.03"))
    );
    for _ in 0..7 {
        old_return(&world, &sale, 1, "1", (4, 1, 0)).await?;
    }
    twice(&world).await?;
    check_note_balance(&world, id, d("0.05")).await?;
    let start = books(&world).await?;
    let (line, voiding) = return_part(&world, id, 1, "3").await?;
    assert!(
        (line.vat - line.net * d("0.2")).abs() <= d("0.01"),
        "{line:?}"
    );
    check_reversed(&world, id).await?;
    collections::void_return(&world.ctx, voiding).await?;
    twice(&world).await?;
    check_note_balance(&world, id, d("0.05")).await?;
    let back = books(&world).await?;
    assert_eq!(
        [back.receivable, back.output_vat, back.withheld],
        [start.receivable, start.output_vat, start.withheld]
    );
    let note = credit_at(&world, id, 1, "0.09").await?;
    super::price_credits::check_file(&world, &sale, &note).await?;
    assert_eq!((note.vat, note.withheld), (d("0.01"), d("0.01")));
    check_reversed(&world, id).await
}

/// Ten at half a kurus came to 0.05, and seven old returns took a kurus each.
#[tokio::test]
async fn net_taken_past_the_line_comes_back_with_the_last_goods() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("10", "0.005")], 0).await?;
    assert_eq!((sale.net, sale.vat), (d("0.05"), d("0.01")));
    for _ in 0..7 {
        old_return(&world, &sale, 1, "1", (1, 0, 0)).await?;
    }
    return_units(&world, &sale.row.id, 1, "3").await?;
    check_reversed(&world, &sale.row.id).await
}

/// An old credit gave back VAT and no withholding: 80 of 100 took 16 of VAT.
/// The last 20 has 4 of VAT and gives back the 2 withheld of it, and the 8 the
/// old credit left out are an entry of their own.
#[tokio::test]
async fn withholding_an_old_credit_left_out_is_closed_too() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("1", "100")]).await?;
    old_credit(&world, &sale, "80", (9600, 1600)).await?;
    let note = credit_at(&world, &sale.row.id, 1, "20").await?;
    super::price_credits::check_file(&world, &sale, &note).await?;
    assert_eq!((note.vat, note.withheld), (d("4"), d("2")));
    check_reversed(&world, &sale.row.id).await?;
    let entries = journal(&world).await?;
    let closed = closings(&entries);
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].2, "120 8 0; 136.01 0 8");
    Ok(())
}

/// What was closed on an invoice: each document's own, in kurus, and its day.
async fn stored_closings(world: &World, sale: &Invoice) -> Result<Vec<(i64, i64, i64, String)>> {
    #[derive(SurrealValue)]
    struct Row {
        net: i64,
        vat: i64,
        withheld: i64,
        day: String,
    }
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE reversal_closings ?? [] FROM type::record('invoice', $id)")
        .bind(("id", sale.row.id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Vec<Row>> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .flatten()
        .map(|row| (row.net, row.vat, row.withheld, row.day))
        .collect())
}

/// Two of 100. An old credit took 20 of the first and an old return all of its
/// goods, so the second came back for the 80 the invoice had left. The first
/// return was a mistake: voided and made again it takes 80 too, and every line
/// is back. The old void settles the missing 24 once.
#[tokio::test]
async fn a_return_made_again_leaves_nothing_open_for_goods_that_came_back() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("1", "100"), ("1", "100")], 0).await?;
    let id = &sale.row.id;
    old_credit(&world, &sale, "20", (2_400, 400)).await?;
    let old = old_return(&world, &sale, 1, "1", (12_000, 2_000, 0)).await?;
    let second = return_units(&world, id, 2, "1").await?;
    assert_eq!((second.net, second.vat), (d("80"), d("16")));
    check_reversed(&world, id).await?;
    collections::void_return(&world.ctx, old).await?;
    check_left(&world, &sale, 96, 16, 0).await?;
    let (first, voiding) = return_part(&world, id, 1, "1").await?;
    assert_eq!((first.net, first.vat), (d("80"), d("16")));
    check_reversed(&world, id).await?;
    collections::void_return(&world.ctx, voiding).await?;
    check_left(&world, &sale, 96, 16, 0).await?;
    let again = return_units(&world, id, 1, "1").await?;
    assert_eq!((again.net, again.vat), (first.net, first.vat));
    check_reversed(&world, id).await?;
    assert_eq!(
        stored_closings(&world, &sale).await?,
        [(2000, 400, 0, "2026-09-30".into())]
    );
    // Nobody can take anything of it any more, not even on the line whose
    // return had less left than its price.
    let refused = credit_at(&world, id, 2, "0.01").await.unwrap_err();
    assert_eq!(refused.code, "invoice.credit_exceeds_line");
    Ok(())
}

/// Voiding the second return also reverses the 24 restored by the old void.
#[tokio::test]
async fn a_void_opens_the_difference_from_an_earlier_void() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("1", "100"), ("1", "100")], 0).await?;
    let id = &sale.row.id;
    old_credit(&world, &sale, "20", (2_400, 400)).await?;
    let old = old_return(&world, &sale, 1, "1", (12_000, 2_000, 0)).await?;
    let (second, of_second) = return_part(&world, id, 2, "1").await?;
    assert_eq!((second.net, second.vat), (d("80"), d("16")));
    collections::void_return(&world.ctx, old).await?;
    let (first, of_first) = return_part(&world, id, 1, "1").await?;
    assert_eq!((first.net, first.vat), (d("80"), d("16")));
    check_reversed(&world, id).await?;
    collections::void_return(&world.ctx, of_second).await?;
    twice(&world).await?;
    check_note_balance(&world, id, d("120")).await?;
    let on = books(&world).await?;
    assert_eq!((on.receivable, on.output_vat), (d("120"), d("20")));
    assert_profit(&world, d("100")).await?;
    // The first return stands, and voiding it has nothing more to open.
    collections::void_return(&world.ctx, of_first).await?;
    twice(&world).await?;
    check_note_balance(&world, id, d("216")).await?;
    assert_eq!(stored_closings(&world, &sale).await?.len(), 2);
    // Whichever line comes back last now, the invoice ends and closes once.
    assert_eq!(return_units(&world, id, 2, "1").await?.net, d("100"));
    assert_eq!(return_units(&world, id, 1, "1").await?.net, d("80"));
    check_reversed(&world, id).await?;
    assert_eq!(stored_closings(&world, &sale).await?.len(), 2);
    Ok(())
}

/// A return of one line on a day of its own.
async fn return_on(world: &World, sale: &Invoice, position: i64, day: &str) -> Result<()> {
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: sale.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: day.into(),
            note: None,
        },
    )
    .await?;
    let line = NewReturnLine {
        id: back.row.id,
        position,
        qty: d("1"),
    };
    collections::add_return_line(&world.ctx, line).await?;
    Ok(())
}

/// The void restores 24 to the second return. A later price credit
/// and a void of the third return both leave that entry alone.
#[tokio::test]
async fn a_price_credit_keeps_the_difference_on_the_return() -> Result<()> {
    let world = closing_world("USD").await?;
    let lines = [("1", "100"), ("1", "100"), ("1", "100")];
    let sale = issue_lines(&world, "USD", Some("41.5"), &lines, 0).await?;
    let id = &sale.row.id;
    old_credit(&world, &sale, "20", (99_600, 16_600)).await?;
    let old = old_return(&world, &sale, 1, "1", (498_000, 83_000, 0)).await?;
    let (_, third) = return_part(&world, id, 3, "1").await?;
    let (second, of_second) = return_part(&world, id, 2, "1").await?;
    assert_eq!(second.net, d("80"));
    let difference = format!("closing:void_return:{}:return.slip:2", old.id);
    collections::void_return(&world.ctx, old).await?;
    check_left(&world, &sale, 96, 16, 0).await?;
    let note = credit_at(&world, id, 1, "80").await?;
    check_reversed(&world, id).await?;
    let closed = stored_closings(&world, &sale).await?;
    assert_eq!((closed.len(), closed[0].0, closed[0].1), (1, 2_000, 400));
    let entries = journal(&world).await?;
    assert_eq!(closings(&entries)[0].0, difference);

    collections::void_return(&world.ctx, third).await?;
    twice(&world).await?;
    check_note_balance(&world, id, d("120")).await?;
    let on = books(&world).await?;
    assert_eq!((on.receivable, on.output_vat), (d("4980"), d("830")));
    assert_eq!(stored_closings(&world, &sale).await?.len(), 1);
    collections::void_return(&world.ctx, of_second).await?;
    twice(&world).await?;
    check_note_balance(&world, id, d("240")).await?;
    let on = books(&world).await?;
    assert_eq!((on.receivable, on.output_vat), (d("9960"), d("1660")));
    assert_profit(&world, d("8300")).await?;
    let read = notes::get(&world.handle, &note.id).await?;
    assert_eq!((read.net, read.vat), (note.net, note.vat));

    credit_at(&world, id, 3, "60").await?;
    credit_at(&world, id, 2, "100").await?;
    credit_at(&world, id, 3, "40").await?;
    check_reversed(&world, id).await?;
    let closed = stored_closings(&world, &sale).await?;
    let nets: Vec<i64> = closed.iter().map(|row| row.0).collect();
    assert_eq!(nets, [2_000, -2_000], "opened once");
    Ok(())
}

/// The void settles 24 in September. In October it either reverses
/// with the return or, if still waiting, never posts.
#[tokio::test]
async fn a_void_opens_what_stood_in_a_closed_month_on_its_own_day() -> Result<()> {
    for posted_before in [true, false] {
        let world = closing_world("TRY").await?;
        let sale = issue_lines(&world, "TRY", None, &[("1", "100"), ("1", "100")], 0).await?;
        let id = &sale.row.id;
        old_credit(&world, &sale, "20", (2_400, 400)).await?;
        let old = old_return(&world, &sale, 1, "1", (12_000, 2_000, 0)).await?;
        let (_, second) = return_part(&world, id, 2, "1").await?;
        collections::void_return(&world.ctx, old).await?;
        let september = || "2026-09".to_string();
        if posted_before {
            twice(&world).await?;
        }
        ledger::close(&world.ctx, Closing { id: september() }).await?;
        world
            .ctx
            .db()
            .set_clock(Clock::fixed("2026-10-05T09:00:00Z").expect("October"));
        return_on(&world, &sale, 1, "2026-10-05").await?;
        let ran = posting::run(&world.ctx).await?;
        assert_eq!(
            (ran.posted, ran.waiting),
            (1, if posted_before { 0 } else { 4 }),
            "{ran:?}"
        );
        check_note_balance(&world, id, d("0")).await?;
        let of_september = async || -> Result<Vec<String>> {
            let mut found = world
                .handle
                .conn()
                .query(
                    "SELECT VALUE document FROM journal_entry WHERE (ledger ?? 'VUK') = 'VUK'
                     AND day < '2026-10-01' ORDER BY document",
                )
                .await
                .map_err(AppError::from)?;
            found.take(0).map_err(AppError::from)
        };
        let before = of_september().await?;
        assert_eq!(before.len(), if posted_before { 4 } else { 0 });

        collections::void_return(&world.ctx, second).await?;
        let ran = posting::run(&world.ctx).await?;
        assert_eq!(
            (ran.posted, ran.reversed, ran.waiting),
            if posted_before { (0, 2, 0) } else { (0, 0, 2) },
            "{ran:?}"
        );
        assert_eq!(
            of_september().await?,
            before,
            "a closed month keeps its own"
        );
        check_note_balance(&world, id, d("120")).await?;
        if !posted_before {
            let reopening = Reopening {
                id: september(),
                reopen_reason: "The return belongs to it".into(),
            };
            ledger::reopen(&world.ctx, reopening).await?;
        }
        twice(&world).await?;
        let on = books(&world).await?;
        assert_eq!((on.receivable, on.output_vat), (d("120"), d("20")));
        return_on(&world, &sale, 2, "2026-10-05").await?;
        twice(&world).await?;
        check_note_balance(&world, id, d("0")).await?;
        let on = books(&world).await?;
        assert_eq!((on.receivable, on.output_vat), (d("0"), d("0")));
    }
    Ok(())
}

/// Two people void the second line's return at one moment, while a third voids
/// another. Who comes late is refused, and a stale one asks again. What stands
/// beside the first line's return is opened once.
#[tokio::test]
async fn two_voids_at_one_moment_open_a_difference_once() -> Result<()> {
    let world = closing_world("TRY").await?;
    let lines = [("1", "100"), ("1", "100"), ("1", "100")];
    let sale = issue_lines(&world, "TRY", None, &lines, 0).await?;
    let id = &sale.row.id;
    old_credit(&world, &sale, "20", (2_400, 400)).await?;
    let old = old_return(&world, &sale, 1, "1", (12_000, 2_000, 0)).await?;
    let (_, second) = return_part(&world, id, 2, "1").await?;
    let (_, third) = return_part(&world, id, 3, "1").await?;
    collections::void_return(&world.ctx, old).await?;
    return_units(&world, id, 1, "1").await?;
    check_reversed(&world, id).await?;
    let void = |of: &Voiding| collections::void_return(&world.ctx, of.clone());
    let (one, again, other) = tokio::join!(void(&second), void(&second), void(&third));
    assert!(one.is_err() || again.is_err(), "one return is voided once");
    let voided = [one.is_ok() || again.is_ok(), other.is_ok()];
    for refused in [one, again, other].into_iter().filter_map(Result::err) {
        println!("refused: {}", refused.code);
        let late = ["invoice.stale", "invoice.already_voided"];
        assert!(late.contains(&refused.code.as_str()), "{refused:?}");
    }
    for (done, of) in voided.into_iter().zip([&second, &third]) {
        if !done {
            void(of).await?;
        }
    }
    twice(&world).await?;
    check_note_balance(&world, id, d("240")).await?;
    let nets = stored_closings(&world, &sale).await?;
    let nets: Vec<i64> = nets.iter().map(|row| row.0).collect();
    assert_eq!(nets, [2_000, -2_000]);
    return_units(&world, id, 3, "1").await?;
    return_units(&world, id, 2, "1").await?;
    check_reversed(&world, id).await
}

/// 3 x 1.006 is 3.02. Three old returns took 1.01 each, so the 100 beside it
/// came back for 99.99. The last of the three is made again for the 1.00 left.
#[tokio::test]
async fn a_kurus_an_old_return_took_from_another_line_is_closed_when_it_is_made_again() -> Result<()>
{
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("3", "1.006"), ("1", "100")], 0).await?;
    let id = &sale.row.id;
    for _ in 0..2 {
        old_return(&world, &sale, 1, "1", (121, 20, 0)).await?;
    }
    let last = old_return(&world, &sale, 1, "1", (121, 20, 0)).await?;
    assert_eq!(return_units(&world, id, 2, "1").await?.net, d("99.99"));
    check_reversed(&world, id).await?;
    collections::void_return(&world.ctx, last).await?;
    assert_eq!(return_units(&world, id, 1, "1").await?.net, d("1"));
    check_reversed(&world, id).await?;
    assert_eq!(stored_closings(&world, &sale).await?.len(), 1);
    Ok(())
}

/// 3 x 1.014 is 3.04 with 0.61 of VAT, and three old returns took 3.03 and
/// 0.60 of it. The return of the other line ends the invoice and closes both,
/// on its own day.
#[tokio::test]
async fn what_old_returns_took_too_little_is_closed_with_the_last_line() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("3", "1.014"), ("1", "100")], 0).await?;
    let id = &sale.row.id;
    assert_eq!((sale.net, sale.vat), (d("103.04"), d("20.61")));
    for _ in 0..3 {
        old_return(&world, &sale, 1, "1", (121, 20, 0)).await?;
    }
    let line = return_units(&world, id, 2, "1").await?;
    assert_eq!((line.net, line.vat), (d("100"), d("20")));
    check_reversed(&world, id).await?;
    assert_eq!(
        stored_closings(&world, &sale).await?,
        [(1, 1, 0, "2026-09-30".to_string())]
    );
    // Posted in the month of the return, beside it.
    let mut days = world
        .handle
        .conn()
        .query(
            "SELECT VALUE day FROM journal_entry
             WHERE string::starts_with(document ?? '', 'closing:') AND (ledger ?? 'VUK') = 'VUK'",
        )
        .await
        .map_err(AppError::from)?;
    let days: Vec<String> = days.take(0).map_err(AppError::from)?;
    assert_eq!(days, ["2026-09-30"]);
    Ok(())
}

/// A return dated in a month that is closed waits for it, and so does what it
/// closed. Voided before the month opens, neither is ever posted.
#[tokio::test]
async fn what_a_return_of_a_closed_month_closes_waits_with_it() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("3", "1.014"), ("1", "100")], 0).await?;
    for _ in 0..3 {
        old_return(&world, &sale, 1, "1", (121, 20, 0)).await?;
    }
    twice(&world).await?;
    ledger::close(
        &world.ctx,
        Closing {
            id: "2026-08".into(),
        },
    )
    .await?;
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: sale.row.id.clone(),
            document_kind: "return_form".into(),
            document_number: None,
            document_on: "2026-08-31".into(),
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
    assert_eq!(
        stored_closings(&world, &sale).await?,
        [(1, 1, 0, "2026-08-31".to_string())]
    );
    let ran = posting::run(&world.ctx).await?;
    assert_eq!((ran.posted, ran.waiting), (0, 2), "{ran:?}");
    let back = collections::get_return(&world.handle, &back.row.id).await?;
    collections::void_return(
        &world.ctx,
        Voiding {
            id: back.row.id,
            version: back.row.version,
            void_reason: Some("Correction".into()),
        },
    )
    .await?;
    twice(&world).await?;
    check_note_balance(&world, &sale.row.id, d("120.02")).await?;
    let now = books(&world).await?;
    assert_eq!((now.receivable, now.output_vat), (d("120.02"), d("20.01")));
    Ok(())
}

/// The last two lines come back at one moment. One of them is refused as stale,
/// asked again it ends the invoice, and what old returns left is closed once.
#[tokio::test]
async fn two_returns_at_one_moment_close_a_difference_once() -> Result<()> {
    let world = closing_world("TRY").await?;
    let lines = [("3", "1.014"), ("1", "100"), ("1", "100")];
    let sale = issue_lines(&world, "TRY", None, &lines, 0).await?;
    for _ in 0..3 {
        old_return(&world, &sale, 1, "1", (121, 20, 0)).await?;
    }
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
    let (first, second) = tokio::join!(line(2), line(3));
    collections::meet_for_test(None);
    let (refused, again) = match (first, second) {
        (Ok(_), Err(err)) => (err.code, 3),
        (Err(err), Ok(_)) => (err.code, 2),
        both => panic!("one of the two is refused: {both:?}"),
    };
    assert_eq!(refused, "invoice.stale");
    line(again).await?;
    check_reversed(&world, &sale.row.id).await?;
    let closed = stored_closings(&world, &sale).await?;
    assert_eq!(closed, [(1, 1, 0, "2026-09-30".to_string())]);
    Ok(())
}

/// One note that ends the first line and credits the kurus old returns left on
/// the second. What the first line's end closes leaves the second its own.
#[tokio::test]
async fn a_note_of_two_lines_closes_only_after_its_last() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("1", "100"), ("3", "1.014")], 0).await?;
    let id = &sale.row.id;
    for _ in 0..3 {
        old_return(&world, &sale, 2, "1", (121, 20, 0)).await?;
    }
    let lines = [(1, "100"), (2, "0.01")]
        .into_iter()
        .map(|(position, net)| notes::NewNoteLine {
            position,
            net: d(net),
        })
        .collect();
    let note = notes::credit_note(
        &world.ctx,
        notes::NewNote {
            invoice: id.clone(),
            lines,
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    super::price_credits::check_file(&world, &sale, &note).await?;
    assert_eq!(note.net, d("100.01"));
    check_reversed(&world, id).await
}

/// Two of 100. A person credited 100.01 and one came back for its exact 100.
/// The kurus past the invoice is what they typed, so the last one, which comes
/// back for nothing, does not take it from the customer.
#[tokio::test]
async fn a_credit_a_person_typed_past_the_invoice_stays_the_customer_s() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("2", "100")], 0).await?;
    let id = &sale.row.id;
    old_credit(&world, &sale, "100.01", (12_001, 2_000)).await?;
    old_return(&world, &sale, 1, "1", (12_000, 2_000, 0)).await?;
    let last = return_units(&world, id, 1, "1").await?;
    assert_eq!((last.net, last.vat), (d("0"), d("0")));
    twice(&world).await?;
    let now = invoices::get(&world.handle, id).await?;
    let on = books(&world).await?;
    assert_eq!((now.open, now.credit), (d("0"), d("0.01")));
    assert_eq!((on.receivable, on.output_vat), (d("-0.01"), d("0")));
    assert!(stored_closings(&world, &sale).await?.is_empty());
    Ok(())
}

/// A person credited 0.02 of 3 x 1.006 and three old returns took 3.03 of its
/// 3.02. The note that ends the invoice closes the kurus the returns rounded
/// up, and leaves the two that were typed.
#[tokio::test]
async fn only_what_old_returns_rounded_up_is_closed_beside_a_typed_credit() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("3", "1.006"), ("1", "100")], 0).await?;
    let id = &sale.row.id;
    old_credit(&world, &sale, "0.02", (2, 0)).await?;
    for _ in 0..3 {
        old_return(&world, &sale, 1, "1", (121, 20, 0)).await?;
    }
    credit_at(&world, id, 2, "100").await?;
    twice(&world).await?;
    let now = invoices::get(&world.handle, id).await?;
    let on = books(&world).await?;
    assert_eq!((now.open, now.credit), (d("0"), d("0.02")));
    assert_eq!((on.receivable, on.output_vat), (d("-0.02"), d("0")));
    let closed = stored_closings(&world, &sale).await?;
    assert_eq!((closed.len(), closed[0].0, closed[0].1), (1, -1, 0));
    Ok(())
}

/// Two old lines of one invoice in dollars, one ended by a note and one by a
/// return, with a payment and its refund between.
#[tokio::test]
async fn old_lines_in_dollars_end_at_zero_in_lira() -> Result<()> {
    let world = closing_world("USD").await?;
    let sale = issue_withheld(&world, "USD", Some("41.5"), &[("5", "0.03"), ("5", "0.03")]).await?;
    let id = &sale.row.id;
    old_return(&world, &sale, 1, "1", (166, 42, 0)).await?;
    old_return(&world, &sale, 2, "1", (166, 42, 0)).await?;
    old_return(&world, &sale, 1, "1", (166, 42, 0)).await?;
    old_return(&world, &sale, 2, "1", (166, 42, 0)).await?;
    twice(&world).await?;
    credit_at(&world, id, 1, "0.09").await?;
    twice(&world).await?;
    check_note_balance(&world, id, d("0.08")).await?;
    return_units(&world, id, 2, "3").await?;
    check_reversed(&world, id).await
}

/// Nothing is stored and nothing extra is posted when every reversal was
/// recorded by this build.
#[tokio::test]
async fn an_invoice_with_no_old_reversal_closes_no_difference() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("5", "0.03"), ("10.1", "0.13")]).await?;
    let id = &sale.row.id;
    for _ in 0..2 {
        return_units(&world, id, 1, "1").await?;
        return_units(&world, id, 2, "1").await?;
    }
    credit_at(&world, id, 1, "0.09").await?;
    credit_at(&world, id, 2, "1.05").await?;
    check_reversed(&world, id).await?;
    assert!(closings(&journal(&world).await?).is_empty());
    let mut found = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM invoice WHERE reversal_closings != NONE")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = found.take(0).map_err(AppError::from)?;
    assert!(ids.is_empty(), "{ids:?}");
    Ok(())
}

/// The upgrade to schema 43 is applied once, from the version before it and
/// from an older one, which has none of the file's fields either. Offered again
/// it does nothing, and neither time touches an old document, an old entry or
/// what is open.
#[tokio::test]
async fn the_upgrade_runs_once_and_moves_nothing_old() -> Result<()> {
    upgraded_from(42, "").await?;
    upgraded_from(
        38,
        "REMOVE FIELD file_rules ON invoice;
         REMOVE FIELD sold_abroad ON invoice;
         REMOVE FIELD post_refused ON invoice;
         REMOVE FIELD file_rules ON invoice_note;
         REMOVE FIELD seller_party ON invoice_note;",
    )
    .await
}

async fn upgraded_from(older: i64, without: &str) -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = two_old_returns(&world).await?;
    let conn = world.handle.conn();
    conn.query(format!(
        "REMOVE EVENT invoice_keeps_reversal_closings ON invoice;
         REMOVE FIELD reversal_closings.* ON invoice;
         REMOVE FIELD reversal_closings ON invoice;
         REMOVE FIELD withheld ON invoice_note_line;
         REMOVE FIELD base_withheld ON invoice_note;
         {without}
         UPDATE type::record('_schema_version', 'invoice') SET version = $older,
             definitions_version = NONE, fingerprint = 'an older build';",
    ))
    .bind(("older", older))
    .await
    .map_err(AppError::from)?
    .check()
    .map_err(AppError::from)?;
    let stored = async || -> Result<String> {
        let mut response = conn
            .query(
                "SELECT VALUE <string> $this FROM invoice_return ORDER BY id;
                 SELECT VALUE <string> $this FROM invoice_return_line ORDER BY id;
                 SELECT VALUE <string> $this FROM invoice_line ORDER BY id;",
            )
            .await
            .map_err(AppError::from)?;
        let mut out = String::new();
        for at in 0..3 {
            let rows: Vec<String> = response.take(at).map_err(AppError::from)?;
            assert!(!rows.is_empty(), "statement {at}");
            out += &rows.join("\n");
        }
        Ok(out)
    };
    let (rows, entries) = (stored().await?, journal(&world).await?);
    for applied in [true, false] {
        assert_eq!(
            xlarge_module_invoice::migrate(&world.handle).await?,
            applied
        );
        let version = xlarge_platform::schema::current_version(&world.handle, "invoice").await?;
        assert_eq!(version, Some(44));
        let mut fields = conn
            .query(
                "RETURN object::keys((INFO FOR TABLE invoice).fields);
                 RETURN object::keys((INFO FOR TABLE invoice_note).fields);
                 RETURN object::keys((INFO FOR TABLE invoice_note_line).fields);",
            )
            .await?;
        for (at, names) in [
            (
                0,
                &[
                    "reversal_closings",
                    "file_rules",
                    "sold_abroad",
                    "post_refused",
                ][..],
            ),
            (1, &["base_withheld", "file_rules", "seller_party"]),
            (2, &["withheld", "vat"]),
        ] {
            let there: Vec<String> = fields.take(at)?;
            for name in names {
                assert!(
                    there.iter().any(|field| field == name),
                    "{name} from {older}"
                );
            }
        }
        twice(&world).await?;
        assert_eq!(stored().await?, rows);
        assert_eq!(journal(&world).await?, entries);
        check_note_balance(&world, &sale.row.id, d("0.08")).await?;
    }
    credit_at(&world, &sale.row.id, 1, "0.09").await?;
    check_reversed(&world, &sale.row.id).await
}

/// The last old return is gone before the new return is voided.
#[tokio::test]
async fn a_void_after_all_old_returns_are_gone_opens_the_full_price() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("3", "1.006"), ("1", "100")], 0).await?;
    let id = &sale.row.id;
    let mut old = Vec::new();
    for _ in 0..3 {
        old.push(old_return(&world, &sale, 1, "1", (121, 20, 0)).await?);
    }
    let (second, void) = return_part(&world, id, 2, "1").await?;
    assert_eq!(second.net, d("99.99"));
    for back in old.into_iter().rev() {
        collections::void_return(&world.ctx, back).await?;
    }
    assert_eq!(return_units(&world, id, 1, "3").await?.net, d("3.02"));
    check_reversed(&world, id).await?;
    assert_eq!(stored_closings(&world, &sale).await?[0].0, 1);
    collections::void_return(&world.ctx, void).await?;
    check_left(&world, &sale, 120, 20, 0).await?;
    return_units(&world, id, 2, "1").await?;
    check_reversed(&world, id).await?;
    assert_eq!(stored_closings(&world, &sale).await?.len(), 2);
    Ok(())
}

/// A negative balance is the customer's credit. The books are in lira.
async fn check_left(
    world: &World,
    sale: &Invoice,
    balance: i64,
    vat: i64,
    held: i64,
) -> Result<()> {
    twice(world).await?;
    let now = invoices::get(&world.handle, &sale.row.id).await?;
    let on = books(world).await?;
    let base = |n: i64| Decimal::from(n) * sale.row.rate.unwrap_or(Decimal::ONE);
    assert_eq!(
        [
            now.open,
            now.credit,
            on.receivable,
            on.output_vat,
            on.withheld
        ],
        [
            Decimal::from(balance.max(0)),
            Decimal::from((-balance).max(0)),
            base(balance),
            base(vat),
            base(held)
        ],
        "open, credit, 120, 391, 136.01 in {}",
        sale.row.currency
    );
    Ok(())
}

/// A sale with a choice of VAT on each line and an optional gross deduction.
pub(super) async fn mixed_sale(
    world: &World,
    currency: &str,
    lines: &[(i64, i64, i64)],
    down: Option<(i64, i64)>,
    held: bool,
) -> Result<Invoice> {
    sale_at(world, currency, lines, down, held, "41.5").await
}

async fn sale_at(
    world: &World,
    currency: &str,
    lines: &[(i64, i64, i64)],
    down: Option<(i64, i64)>,
    held: bool,
    rate: &str,
) -> Result<Invoice> {
    let lines: Vec<_> = lines
        .iter()
        .map(|&(qty, price, vat)| (qty, Decimal::from(price), vat))
        .collect();
    sale_with_prices(
        world,
        currency,
        &lines,
        down.map(|(n, vat)| (Decimal::from(n), vat)),
        held,
        rate,
    )
    .await
}

pub(super) async fn sale_with_prices(
    world: &World,
    currency: &str,
    lines: &[(i64, Decimal, i64)],
    down: Option<(Decimal, i64)>,
    held: bool,
    rate: &str,
) -> Result<Invoice> {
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
    let id = draft.row.id;
    for &(qty, net, rate) in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: id.clone(),
                product: None,
                description: Some("Goods".into()),
                qty: Decimal::from(qty),
                unit: None,
                unit_price: net,
                discount: None,
                vat_code: format!("KDV{rate}"),
                withholding_code: (held && rate == 20).then(|| "604".into()),
            },
        )
        .await?;
    }
    if let Some((gross, rate)) = down {
        world
            .handle
            .conn()
            .query(
                "CREATE invoice_line SET invoice = type::record('invoice', $sale),
                 position = $position, description = 'Down payment', qty = 1dec,
                 line_kind = 'down_payment', unit_price = type::decimal($net), discount = 0dec,
                 vat_code = $code, vat_rate = type::decimal($rate),
                 signed_gross = type::decimal($down);",
            )
            .bind((
                "net",
                (-gross * Decimal::ONE_HUNDRED / Decimal::from(100 + rate))
                    .round_dp(2)
                    .to_string(),
            ))
            .bind(("down", (-gross).to_string()))
            .bind(("sale", id.clone()))
            .bind(("position", lines.len() as i64 + 1))
            .bind(("code", format!("KDV{rate}")))
            .bind(("rate", rate))
            .await?
            .check()?;
    }
    let version = invoices::get(&world.handle, &id).await?.row.version;
    invoices::issue(
        &world.ctx,
        Issuing {
            id,
            version,
            rate: (currency == "USD").then(|| d(rate)),
        },
    )
    .await
}

async fn down_payment(first: i64, second: i64, held: bool) -> Result<()> {
    let lines = if held {
        vec![(2, 100, 20)]
    } else {
        vec![(1, 100, first), (1, 100, second)]
    };
    for currency in ["TRY", "USD"] {
        let world = closing_world(currency).await?;
        for reverse in [false, true] {
            let (start, end) = if held {
                (1, 1)
            } else if reverse {
                (1, 2)
            } else {
                (2, 1)
            };
            let vat = if reverse { 0 } else { (first - second).max(0) };
            let withheld = if held { 10 } else { 0 };
            for credit_last in [false, true] {
                let sale = mixed_sale(&world, currency, &lines, Some((100 + second, second)), held)
                    .await?;
                let id = &sale.row.id;
                if held && reverse {
                    credit_at(&world, id, start, "100").await?;
                } else {
                    return_units(&world, id, start, "1").await?;
                }
                check_left(&world, &sale, vat - withheld, vat, withheld).await?;
                assert_eq!(
                    stored_closings(&world, &sale).await?.len(),
                    usize::from(!reverse && first < second)
                );
                if credit_last {
                    if held && reverse {
                        assert_eq!(
                            credit_at(&world, id, end, "100")
                                .await
                                .expect_err("past the invoice")
                                .code,
                            "invoice.credit_exceeds_invoice_net"
                        );
                    } else {
                        credit_at(&world, id, end, "100").await?;
                    }
                    if held {
                        check_left(&world, &sale, -10, 0, 10).await?;
                        return_units(&world, id, end, if reverse { "2" } else { "1" }).await?;
                    }
                } else {
                    return_units(&world, id, end, if held && reverse { "2" } else { "1" }).await?;
                }
                check_left(&world, &sale, 0, 0, 0).await?;
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn down_payment_leaves_ten_due() -> Result<()> {
    down_payment(20, 10, false).await
}

#[tokio::test]
async fn down_payment_caps_the_vat_on_a_return() -> Result<()> {
    down_payment(10, 20, false).await
}

#[tokio::test]
async fn down_payment_leaves_half_the_withholding() -> Result<()> {
    down_payment(20, 20, true).await
}

async fn old_mixed(first: i64, second: i64, multi: bool) -> Result<()> {
    for currency in ["TRY", "USD"] {
        for reverse in [false, true] {
            let world = closing_world(currency).await?;
            let mut lines = vec![(1, 100, first), (1, 100, second)];
            if multi {
                lines[1].1 = 200;
                lines.push((1, 100, second));
            }
            let sale = mixed_sale(&world, currency, &lines, None, false).await?;
            let id = &sale.row.id;
            let scale = if currency == "TRY" { 100 } else { 4150 };
            let net = if multi { 100 } else { 20 };
            let vat = first * net / 100;
            old_credit(
                &world,
                &sale,
                &net.to_string(),
                ((net + vat) * scale, vat * scale),
            )
            .await?;
            old_return(
                &world,
                &sale,
                1,
                "1",
                ((100 + first) * scale, first * scale, 0),
            )
            .await?;
            if multi {
                let mut lines = vec![
                    notes::NewNoteLine {
                        position: 2,
                        net: d("200"),
                    },
                    notes::NewNoteLine {
                        position: 3,
                        net: d("50"),
                    },
                ];
                if reverse {
                    lines.reverse();
                }
                notes::credit_note(
                    &world.ctx,
                    notes::NewNote {
                        invoice: id.clone(),
                        lines,
                        note: None,
                        day: None,
                        credit_note: None,
                        id: None,
                    },
                )
                .await?;
                let vat = second / 2 - first;
                check_left(&world, &sale, -50 + vat, vat, 0).await?;
                return_units(&world, id, 3, "1").await?;
                check_left(&world, &sale, -50 + vat.min(0), vat.min(0), 0).await?;
            } else {
                if reverse {
                    return_units(&world, id, 2, "0.8").await?;
                } else {
                    credit_at(&world, id, 2, "80").await?;
                }
                let vat = (second - first) / 5;
                check_left(&world, &sale, vat, vat, 0).await?;
                if reverse {
                    // Crediting the rest leaves the old credit of 20 on line one.
                    credit_at(&world, id, 2, "20").await?;
                    check_left(&world, &sale, -20 - first / 5, -first / 5, 0).await?;
                } else {
                    return_units(&world, id, 2, "1").await?;
                    check_left(&world, &sale, 0, 0, 0).await?;
                }
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn old_mixed_rates_leave_two_due() -> Result<()> {
    old_mixed(10, 20, false).await
}

#[tokio::test]
async fn old_mixed_rates_leave_two_in_credit() -> Result<()> {
    old_mixed(20, 10, false).await
}

#[tokio::test]
async fn old_mixed_rates_leave_fifty_in_credit_on_a_two_line_note() -> Result<()> {
    old_mixed(10, 20, true).await
}

#[tokio::test]
async fn old_mixed_rates_leave_sixty_five_in_credit_on_a_two_line_note() -> Result<()> {
    old_mixed(20, 10, true).await
}

#[tokio::test]
async fn a_down_payment_keeps_a_credit_above_the_price_of_one_line() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(&world, "TRY", &[(1, 100, 20); 2], Some((120, 20)), false).await?;
    old_credit(&world, &sale, "20", (2400, 400)).await?;
    old_return(&world, &sale, 1, "1", (12000, 2000, 0)).await?;
    return_units(&world, &sale.row.id, 2, "1").await?;
    check_left(&world, &sale, -24, -4, 0).await
}

#[tokio::test]
async fn a_void_keeps_the_down_payment_on_the_sale() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(
        &world,
        "TRY",
        &[(1, 100, 20), (1, 100, 10)],
        Some((110, 10)),
        false,
    )
    .await?;
    let id = &sale.row.id;
    let (_, back) = return_part(&world, id, 2, "1").await?;
    credit_at(&world, id, 1, "100").await?;
    check_left(&world, &sale, 0, 0, 0).await?;
    collections::void_return(&world.ctx, back).await?;
    check_left(&world, &sale, 0, 0, 0).await?;
    return_units(&world, id, 2, "1").await?;
    check_left(&world, &sale, 0, 0, 0).await?;
    assert_eq!(stored_closings(&world, &sale).await?.len(), 4);
    Ok(())
}

#[tokio::test]
async fn cash_rounding_ends_with_the_last_line() -> Result<()> {
    use xlarge_module_invoice::rounding::{self, RoundingChange};
    for currency in ["TRY", "USD"] {
        let world = closing_world(currency).await?;
        let rate = (currency == "USD").then_some("41.5");
        for (price, plug) in [("10.04", "0.02"), ("10.01", "-0.02")] {
            rounding::set(
                &world.ctx,
                RoundingChange {
                    enabled: true,
                    step: "0.05".into(),
                    account: Some("689".into()),
                },
            )
            .await?;
            let sale = an_invoice(
                &world,
                &world.customer,
                Some(currency),
                ("2", price, "KDV0"),
                rate,
            )
            .await?;
            assert_eq!(sale.row.rounding, d(plug));
            let id = &sale.row.id;
            rounding::set(
                &world.ctx,
                RoundingChange {
                    enabled: false,
                    step: "0.01".into(),
                    account: None,
                },
            )
            .await?;
            return_units(&world, id, 1, "1").await?;
            twice(&world).await?;
            assert!(stored_closings(&world, &sale).await?.is_empty());
            let partial = invoices::get(&world.handle, id).await?;
            assert_eq!(partial.open, d(price) + d(plug));
            let before = books(&world).await?.receivable;
            let (_, last) = return_part(&world, id, 1, "1").await?;
            check_left(&world, &sale, 0, 0, 0).await?;
            let entry = format!("closing:return:{}:0", last.id);
            let lines = posted(&world.handle, &entry).await?;
            let amount = d(plug) * sale.row.rate.unwrap_or(Decimal::ONE);
            assert_eq!(lines.len(), 2);
            for (account, debit, credit, _) in lines {
                assert!(matches!(account.as_str(), "120" | "689"));
                assert_eq!(
                    debit - credit,
                    if account == "120" { -amount } else { amount }
                );
            }
            collections::void_return(&world.ctx, last).await?;
            twice(&world).await?;
            assert_eq!(invoices::get(&world.handle, id).await?.open, partial.open);
            assert_eq!(books(&world).await?.receivable, before);
            if d(plug).is_sign_positive() {
                let note = credit_at(&world, id, 1, price).await?;
                assert_eq!(note.gross, d(price));
            } else {
                return_units(&world, id, 1, "1").await?;
            }
            check_left(&world, &sale, 0, 0, 0).await?;
            assert_eq!(stored_closings(&world, &sale).await?.len(), 3);
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_fully_prepaid_sale_posts_the_credit_at_its_rate() -> Result<()> {
    for currency in ["TRY", "USD"] {
        let world = closing_world(currency).await?;
        let sale = mixed_sale(&world, currency, &[(1, 100, 20); 2], Some((220, 20)), true).await?;
        let id = &sale.row.id;
        assert_eq!(sale.open, Decimal::ZERO);
        return_units(&world, id, 1, "1").await?;
        twice(&world).await?;
        let now = invoices::get(&world.handle, id).await?;
        assert_eq!(now.credit, d("10"));
        let on = books(&world).await?;
        assert_eq!(
            on.receivable,
            if currency == "USD" {
                d("-415")
            } else {
                d("-10")
            }
        );
        let (_, last) = return_part(&world, id, 2, "1").await?;
        check_left(&world, &sale, 0, 0, 0).await?;
        collections::void_return(&world.ctx, last).await?;
        twice(&world).await?;
        assert_eq!(books(&world).await?.receivable, on.receivable);
        assert_eq!(invoices::get(&world.handle, id).await?.credit, now.credit);
        return_units(&world, id, 2, "1").await?;
        check_left(&world, &sale, 0, 0, 0).await?;

        // A single line of two units has no line closing yet.
        let sale = mixed_sale(&world, currency, &[(2, 100, 20)], Some((220, 20)), true).await?;
        let part = return_units(&world, &sale.row.id, 1, "1").await?;
        twice(&world).await?;
        let now = invoices::get(&world.handle, &sale.row.id).await?;
        assert_eq!(now.credit, part.gross - part.withheld);
        assert_eq!(
            books(&world).await?.receivable,
            if currency == "USD" {
                d("-760.70")
            } else {
                d("-18.33")
            }
        );
        if currency == "USD" {
            post_withheld_to(&world, "136.01", &["debit.note"]).await?;
            let id = &sale.row.id;
            let note = debit(&world, id, "9.10").await?;
            twice(&world).await?;
            assert_eq!(invoices::get(&world.handle, id).await?.credit, d("8.32"));
            assert!(
                posted(&world.handle, &format!("fx:note:{note}"))
                    .await?
                    .is_empty()
            );
            return_units(&world, id, 1, "1").await?;
            pay(&world, id, "10.01").await?;
            twice(&world).await?;
            closed_at_zero(&world, id).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_void_leaves_the_goods_kept_less_the_down_payment() -> Result<()> {
    for currency in ["TRY", "USD"] {
        let world = closing_world(currency).await?;
        for (first, second) in [(20_i64, 10), (10, 20)] {
            for (start, end, due) in [(1, 2, (first - second).max(0)), (2, 1, 0)] {
                let sale = mixed_sale(
                    &world,
                    currency,
                    &[(1, 100, first), (1, 100, second)],
                    Some((100 + second, second)),
                    false,
                )
                .await?;
                let id = &sale.row.id;
                let (_, one) = return_part(&world, id, start, "1").await?;
                let (cut, two) = return_part(&world, id, end, "1").await?;
                assert_eq!(cut.net, Decimal::ZERO);
                check_left(&world, &sale, 0, 0, 0).await?;
                collections::void_return(&world.ctx, one).await?;
                check_left(&world, &sale, due, due, 0).await?;
                assert_eq!(
                    collections::get_return(&world.handle, &two.id).await?.gross,
                    Decimal::ZERO
                );
                collections::void_return(&world.ctx, two).await?;
                check_left(&world, &sale, 100 + first, first, 0).await?;
                for at in [start, end] {
                    return_units(&world, id, at, "1").await?;
                }
                check_left(&world, &sale, 0, 0, 0).await?;
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_prepaid_partial_return_counts_after_a_void() -> Result<()> {
    for currency in ["TRY", "USD"] {
        let world = closing_world(currency).await?;
        let sale = mixed_sale(
            &world,
            currency,
            &[(1, 100, 20), (2, 50, 10)],
            Some((110, 10)),
            false,
        )
        .await?;
        let id = &sale.row.id;
        let (_, first) = return_part(&world, id, 1, "1").await?;
        let (cut, second) = return_part(&world, id, 2, "1").await?;
        assert_eq!(cut.net, Decimal::ZERO);
        check_left(&world, &sale, 0, 0, 0).await?;
        collections::void_return(&world.ctx, first).await?;
        check_left(&world, &sale, 65, 15, 0).await?;
        assert_eq!(
            collections::get_return(&world.handle, &second.id)
                .await?
                .gross,
            Decimal::ZERO
        );
        return_units(&world, id, 2, "1").await?;
        check_left(&world, &sale, 10, 10, 0).await?;
    }
    Ok(())
}

#[tokio::test]
async fn two_prepaid_returns_take_the_remaining_vat_after_a_void() -> Result<()> {
    for currency in ["TRY", "USD"] {
        for held in [false, true] {
            let world = closing_world(currency).await?;
            let sale = mixed_sale(
                &world,
                currency,
                &[(1, 100, 20), (1, 100, 10), (1, 100, 20)],
                Some((220, 10)),
                held,
            )
            .await?;
            let id = &sale.row.id;
            let (_, first) = return_part(&world, id, 1, "1").await?;
            return_units(&world, id, 2, "1").await?;
            return_units(&world, id, 3, "1").await?;
            check_left(&world, &sale, 0, 0, 0).await?;
            collections::void_return(&world.ctx, first).await?;
            let remaining = if held { 10 } else { 0 };
            check_left(&world, &sale, -remaining, 0, remaining).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_prepaid_debit_settles_the_exchange_difference_on_120() -> Result<()> {
    let world = closing_world("USD").await?;
    post_withheld_to(&world, "136.01", &["debit.note"]).await?;
    let sale = sale_at(
        &world,
        "USD",
        &[(1, 100, 20); 2],
        Some((220, 20)),
        true,
        "41.5005",
    )
    .await?;
    let id = &sale.row.id;
    return_units(&world, id, 1, "1").await?;
    twice(&world).await?;
    assert_eq!(invoices::get(&world.handle, id).await?.credit, d("10.00"));
    assert_eq!(books(&world).await?.receivable, d("-415.01"));
    let note = debit(&world, id, "9.09").await?;
    twice(&world).await?;
    let after_note = books(&world).await?;
    return_units(&world, id, 2, "1").await?;
    pay(&world, id, "10.00").await?;
    twice(&world).await?;
    let paid = books(&world).await?;
    assert_eq!(
        [after_note.receivable, paid.receivable],
        [Decimal::ZERO; 2],
        "{paid:?}"
    );
    assert_eq!(paid.withheld, d("37.77"));
    assert_eq!(
        posted(&world.handle, &format!("fx:note:{note}")).await?,
        vec![
            (
                "120".into(),
                d("0.01"),
                d("0"),
                Some(world.customer.clone())
            ),
            ("646".into(), d("0"), d("0.01"), None),
        ]
    );
    closed_at_zero(&world, id).await?;
    Ok(())
}

#[tokio::test]
async fn a_prepaid_void_keeps_each_returns_vat_account() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(
        &world,
        "TRY",
        &[(1, 100, 20), (1, 100, 10), (1, 100, 20)],
        Some((220, 10)),
        false,
    )
    .await?;
    let id = &sale.row.id;
    let (_, first) = return_part(&world, id, 1, "1").await?;
    customer_invoice(&world, id).await?;
    return_units(&world, id, 3, "1").await?;
    twice(&world).await?;
    collections::void_return(&world.ctx, first).await?;
    check_left(&world, &sale, 0, 10, 0).await?;
    assert_eq!(books(&world).await?.input_vat, d("10"));
    Ok(())
}

#[tokio::test]
async fn rounding_and_goods_reverse_on_the_same_day() -> Result<()> {
    use xlarge_module_invoice::rounding::{self, RoundingChange};
    let world = closing_world("TRY").await?;
    rounding::set(
        &world.ctx,
        RoundingChange {
            enabled: true,
            step: "0.05".into(),
            account: Some("689".into()),
        },
    )
    .await?;
    let sale = an_invoice(
        &world,
        &world.customer,
        Some("TRY"),
        ("1", "100.02", "KDV0"),
        None,
    )
    .await?;
    let (_, last) = return_part(&world, &sale.row.id, 1, "1").await?;
    twice(&world).await?;
    let before = written(&world).await?;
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
    collections::void_return(&world.ctx, last).await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.reversed, ran.posted), (2, 0));
    let after = written(&world).await?;
    assert!(after.starts_with(&before));
    assert!(
        after[before.len()..]
            .iter()
            .all(|(day, _)| day == "2026-10-05")
    );
    assert_eq!(books(&world).await?.receivable, d("100"));
    Ok(())
}

async fn customer_invoice(world: &World, id: &str) -> Result<()> {
    let back = collections::start_return(
        &world.ctx,
        NewReturn {
            id: id.into(),
            document_kind: "return_invoice".into(),
            document_number: Some("DEN2026000000001".into()),
            document_on: "2026-09-30".into(),
            note: None,
        },
    )
    .await?;
    collections::add_return_line(
        &world.ctx,
        NewReturnLine {
            id: back.row.id,
            position: 2,
            qty: Decimal::ONE,
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn a_void_splits_the_last_kurus_between_vat_accounts() -> Result<()> {
    let world = closing_world("USD").await?;
    let sale = issue_lines(&world, "USD", Some("41.5"), &[("1", "0.03"); 3], 0).await?;
    let id = &sale.row.id;
    let (_, first) = return_part(&world, id, 1, "1").await?;
    customer_invoice(&world, id).await?;
    return_units(&world, id, 3, "1").await?;
    twice(&world).await?;
    collections::void_return(&world.ctx, first).await?;
    twice(&world).await?;
    let on = books(&world).await?;
    assert_eq!((on.input_vat, on.output_vat), (d("0.42"), d("0.84")));
    Ok(())
}

#[tokio::test]
async fn a_void_leaves_room_for_a_later_credit_on_the_partial_return() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(
        &world,
        "TRY",
        &[(1, 100, 10), (2, 50, 20)],
        Some((120, 20)),
        false,
    )
    .await?;
    let id = &sale.row.id;
    let (_, first) = return_part(&world, id, 1, "1").await?;
    return_units(&world, id, 2, "1").await?;
    let note = credit_at(&world, id, 2, "75").await?;
    collections::void_return(&world.ctx, first).await?;
    check_left(&world, &sale, 0, 0, 0).await?;
    assert_eq!(notes::get(&world.handle, &note.id).await?.net, d("75"));
    assert_eq!(
        credit_at(&world, id, 2, "0.01")
            .await
            .expect_err("past the invoice")
            .code,
        "invoice.credit_exceeds_line"
    );
    return_units(&world, id, 1, "1").await?;
    check_left(&world, &sale, 0, 0, 0).await
}

#[tokio::test]
async fn a_void_keeps_the_credit_after_a_full_return() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(&world, "TRY", &[(1, 100, 20); 3], Some((240, 20)), false).await?;
    let id = &sale.row.id;
    let (_, first) = return_part(&world, id, 1, "1").await?;
    customer_invoice(&world, id).await?;
    let note = credit_at(&world, id, 2, "75").await?;
    twice(&world).await?;
    collections::void_return(&world.ctx, first).await?;
    twice(&world).await?;
    let on = books(&world).await?;
    assert_eq!(
        (on.revenue, on.output_vat, on.input_vat),
        (d("25"), d("5"), d("5"))
    );
    assert_eq!(notes::get(&world.handle, &note.id).await?.gross, d("90"));
    closed_at_zero(&world, id).await?;
    Ok(())
}

async fn payment_difference(rate: &str, first: i64, post_first: bool) -> Result<Decimal> {
    let world = closing_world("USD").await?;
    post_withheld_to(&world, "136.01", &["debit.note"]).await?;
    usd_rate(&world, "2026-09-30", rate).await?;
    let sale = sale_at(
        &world,
        "USD",
        &[(1, 100, 20); 2],
        Some((220, 20)),
        true,
        rate,
    )
    .await?;
    let id = &sale.row.id;
    assert_eq!(sale.open, d("0"));
    debit(&world, id, "9.10").await?;
    pay(&world, id, &Decimal::new(first, 2).to_string()).await?;
    let second = pay(&world, id, "0.01").await?;
    pay(&world, id, &Decimal::new(1000 - first, 2).to_string()).await?;
    credit(&world, id, "0.01").await?;
    if post_first {
        twice(&world).await?;
    }
    collections::void_payment(
        &world.ctx,
        Voiding {
            version: collections::payment(&world.handle, &second).await?.version,
            id: second.clone(),
            void_reason: Some("Correction".into()),
        },
    )
    .await?;
    twice(&world).await?;
    let lines = posted(&world.handle, &format!("fx:void_payment:{second}")).await?;
    let mut difference = Decimal::ZERO;
    for (account, debit, credit, partner) in lines {
        if account != "646" && account != "656" {
            assert_eq!(account, "120");
            assert_eq!(partner.as_ref(), Some(&world.customer));
            difference += debit - credit;
        }
    }
    let on = closed_at_zero(&world, id).await?;
    assert_eq!(
        on.withheld,
        d("20") * d(rate) + (d("0.91") * d(rate)).round_dp(2)
    );
    Ok(difference)
}

#[tokio::test]
async fn a_void_keeps_the_payment_difference_on_120() -> Result<()> {
    assert_eq!(payment_difference("41.33", 1, true).await?, d("-0.01"));
    Ok(())
}

#[tokio::test]
#[ignore = "posts each payment split twice"]
async fn prepaid_histories_in_the_journal() -> Result<()> {
    let mut differences = 0;
    for seed in 0..16 {
        let rate = Decimal::new(4133 + seed * 7, 2);
        let fx = payment_difference(&rate.to_string(), 1 + 53 * seed, seed % 2 == 0).await?;
        differences += usize::from(!fx.is_zero());
    }
    println!("16 payment voids, {differences} exchange differences");
    assert!(differences > 0);
    Ok(())
}

#[tokio::test]
async fn a_void_keeps_the_same_line_of_a_two_line_note() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(&world, "TRY", &[(1, 100, 20); 3], Some((120, 20)), false).await?;
    let id = &sale.row.id;
    return_units(&world, id, 3, "1").await?;
    notes::credit_note(
        &world.ctx,
        notes::NewNote {
            invoice: id.clone(),
            lines: [2, 1]
                .map(|position| notes::NewNoteLine {
                    position,
                    net: d("100"),
                })
                .into(),
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    let (zero, last) = return_part(&world, id, 1, "1").await?;
    assert_eq!(zero.gross, d("0"));
    twice(&world).await?;
    let before = journal(&world).await?;
    assert_eq!(closings(&before).len(), 2);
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
    collections::void_return(&world.ctx, last).await?;
    let ran = twice(&world).await?;
    assert_eq!((ran.reversed, ran.posted), (0, 0));
    assert_eq!(journal(&world).await?, before);
    Ok(())
}

#[tokio::test]
async fn a_void_reserves_the_credit_on_the_whole_invoice() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(&world, "TRY", &[(1, 100, 20); 3], Some((264, 20)), false).await?;
    let id = &sale.row.id;
    let (_, first) = return_part(&world, id, 1, "1").await?;
    customer_invoice(&world, id).await?;
    let note = credit_at(&world, id, 2, "70").await?;
    twice(&world).await?;
    closed_at_zero(&world, id).await?;
    collections::void_return(&world.ctx, first).await?;
    twice(&world).await?;
    let on = closed_at_zero(&world, id).await?;
    assert_eq!(
        (on.revenue, on.output_vat, on.input_vat),
        (d("10"), d("2"), d("2"))
    );
    assert_eq!(notes::get(&world.handle, &note.id).await?.gross, d("84"));
    for position in [1, 3] {
        return_units(&world, id, position, "1").await?;
    }
    twice(&world).await?;
    let on = closed_at_zero(&world, id).await?;
    assert_eq!((on.output_vat, on.input_vat), (d("2"), d("2")));
    Ok(())
}

#[tokio::test]
async fn a_difference_follows_the_debit_that_stands() -> Result<()> {
    let world = closing_world("USD").await?;
    post_withheld_to(&world, "136.01", &["debit.note"]).await?;
    usd_rate(&world, "2026-09-30", "41.33").await?;
    let sale = sale_at(
        &world,
        "USD",
        &[(1, 100, 20); 2],
        Some((220, 20)),
        true,
        "41.33",
    )
    .await?;
    let id = &sale.row.id;
    twice(&world).await?;
    let first = debit(&world, id, "4").await?;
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
        .set_clock(Clock::fixed("2026-10-05T09:00:00Z").unwrap());
    let world = &world;
    let account = |code: &'static str| async move {
        let profile = posting::profile(&world.handle, "debit.note").await?;
        let position = profile
            .lines
            .iter()
            .find(|l| l.amount == "owed")
            .unwrap()
            .position;
        posting::update_profile(
            &world.ctx,
            posting::ProfileChange {
                id: "debit.note".into(),
                version: Some(profile.version),
                position,
                account: code.into(),
            },
        )
        .await
    };
    account("121").await?;
    let second = debit(world, id, "5.10").await?;
    assert_eq!(posting::run(&world.ctx).await?.waiting, 1);
    assert!(standing(world, &format!("note:{first}")).await?.is_none());
    assert!(standing(world, &format!("note:{second}")).await?.is_some());
    account("120").await?;
    pay(world, id, "0.01").await?;
    let payment = pay(world, id, "0.01").await?;
    pay(world, id, "9.99").await?;
    credit(world, id, "0.01").await?;
    collections::void_payment(
        &world.ctx,
        Voiding {
            id: payment.clone(),
            version: collections::payment(&world.handle, &payment).await?.version,
            void_reason: Some("Correction".into()),
        },
    )
    .await?;
    for _ in 0..2 {
        let ran = posting::run(&world.ctx).await?;
        assert!(ran.refused.is_empty(), "{ran:?}");
        let lines = posted(&world.handle, &format!("fx:void_payment:{payment}")).await?;
        assert!(
            lines.contains(&(
                "121".into(),
                d("0"),
                d("0.01"),
                Some(world.customer.clone())
            )),
            "{lines:?}"
        );
    }
    ledger::reopen(
        &world.ctx,
        Reopening {
            id: "2026-09".into(),
            reopen_reason: "Correction".into(),
        },
    )
    .await?;
    let ran = twice(world).await?;
    assert_eq!(ran.waiting, 0);
    let lines = posted(&world.handle, &format!("fx:void_payment:{payment}")).await?;
    assert!(lines.iter().any(|line| line.0 == "120"));
    Ok(())
}

#[tokio::test]
async fn cash_rounding_survives_a_payment_void() -> Result<()> {
    use xlarge_module_invoice::rounding::{self, RoundingChange};
    for price in ["10.50", "10.49"] {
        let world = closing_world("TRY").await?;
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
            &world,
            &world.customer,
            Some("TRY"),
            ("1", price, "KDV0"),
            None,
        )
        .await?;
        let id = &sale.row.id;
        let first = pay(&world, id, "5").await?;
        let second = pay(&world, id, "2").await?;
        return_units(&world, id, 1, "1").await?;
        twice(&world).await?;
        collections::void_payment(
            &world.ctx,
            Voiding {
                version: collections::payment(&world.handle, &second).await?.version,
                id: second,
                void_reason: Some("Correction".into()),
            },
        )
        .await?;
        check_left(&world, &sale, -5, 0, 0).await?;
        let on = books(&world).await?;
        assert_eq!((on.gain, on.loss), (d("0"), d("0")));
        assert!(
            journal(&world)
                .await?
                .iter()
                .all(|row| !row.0.starts_with("fx:"))
        );

        // A restored invoice may already carry the old difference.
        world
            .handle
            .conn()
            .query(
                "OPTION IMPORT;
             UPDATE type::record('invoice',$id) SET settlement_fx = [
                 {document:'void_payment:old',day:'2026-09-30',amount:$gap}
             ];",
            )
            .bind(("id", id.clone()))
            .bind(("gap", if price == "10.50" { 50 } else { -49 }))
            .await?
            .check()?;
        refund_payment(&world, &first, "5").await?;
        let settled: Vec<i64> = world
            .handle
            .conn()
            .query("SELECT VALUE base_settled FROM invoice_refund")
            .await?
            .take(0)?;
        assert_eq!(settled, [500]);
        // A refund made before the fix also absorbed the old difference.
        world
            .handle
            .conn()
            .query("OPTION IMPORT; UPDATE invoice_refund SET base_settled = $back;")
            .bind(("back", if price == "10.50" { 450 } else { 549 }))
            .await?
            .check()?;
        check_left(&world, &sale, 0, 0, 0).await?;
        assert_eq!(books(&world).await?.bank, d("0"));
        assert!(
            journal(&world)
                .await?
                .iter()
                .all(|row| !row.0.starts_with("fx:"))
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_credit_can_fit_the_line_but_exceed_the_invoice_net() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = mixed_sale(
        &world,
        "TRY",
        &[(1, 100, 0), (1, 100, 20)],
        Some((150, 0)),
        false,
    )
    .await?;
    let err = credit_at(&world, &sale.row.id, 2, "55")
        .await
        .expect_err("only 50 left");
    check_left(&world, &sale, 70, 20, 0).await?;
    assert_eq!(err.code, "invoice.credit_exceeds_invoice_net");
    assert_eq!(err.params["left"], "50");
    for lang in ["en", "tr", "de"] {
        let text = xlarge_platform::i18n::say_from(
            xlarge_module_invoice::dictionary,
            lang,
            &err.code,
            &[("left", err.params["left"].as_str())],
        );
        assert!(text.contains("50") && !text.contains('{'), "{lang}: {text}");
    }
    credit_at(&world, &sale.row.id, 2, "50").await?;
    check_left(&world, &sale, 10, 10, 0).await
}
