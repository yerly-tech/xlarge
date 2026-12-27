//! Invoices whose first returns and price credits an older build recorded,
//! each rounded on its own (before invoice schema 43). What those took stays
//! as it was. The document that ends such a line says the tax of its own net
//! and posts what they left as an entry of its own, once, so 120, the withheld
//! account and 391 end at nought.

use super::*;

/// A return as the older build stored it: the quantity alone on its line, and
/// on its head what it took off 120, its VAT and its withholding.
async fn old_return(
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
async fn old_credit(world: &World, sale: &Invoice, net: &str, base: (i64, i64)) -> Result<()> {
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
        assert_eq!(version, Some(43));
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
