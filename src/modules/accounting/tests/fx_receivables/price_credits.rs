//! A price credit takes no more VAT or withholding than its line has left.
//! With taxes rounded on the total, the last line can hold less than its rate
//! gives, so the fixed cases use two lines where it does. The random orders
//! mix credits, returns and voids, and post after every step.

use xlarge_module_invoice::tax_engine::{self, PolicyChange};
use xlarge_module_invoice::ubl;

use super::*;

async fn round_at(world: &World, rounding: &str) -> Result<()> {
    tax_engine::set_policy(
        &world.ctx,
        PolicyChange {
            price_included: false,
            rounding: rounding.into(),
        },
    )
    .await?;
    Ok(())
}

/// Every amount of one tag in a piece of a UBL file, in its order.
fn amounts(xml: &str, tag: &str) -> Vec<Decimal> {
    xml.split(&format!("<cbc:{tag} "))
        .skip(1)
        .map(|rest| {
            let (_, value) = rest.split_once('>').expect("an amount");
            d(value.split_once('<').expect("a closed amount").0)
        })
        .collect()
}

/// The first element of a name in a UBL file, or nothing.
fn element<'a>(xml: &'a str, name: &str) -> &'a str {
    xml.split_once(&format!("<cac:{name}>"))
        .and_then(|(_, rest)| rest.split_once(&format!("</cac:{name}>")))
        .map_or("", |(inside, _)| inside)
}

/// Every tax a file prints is within the smallest amount of its currency from
/// its own base times its own per cent, and no withholding is above its VAT.
/// Read from the file alone: neither the note nor the invoice is asked.
fn check_range(xml: &str) {
    let mut seen = 0;
    for total in xml.split("<cac:WithholdingTaxTotal>").enumerate().flat_map(
        // What follows a withholding's end is VAT again.
        |(at, piece)| {
            let (held, vat) = if at == 0 {
                ("", piece)
            } else {
                piece
                    .split_once("</cac:WithholdingTaxTotal>")
                    .expect("a closed total")
            };
            [(true, held), (false, vat)]
        },
    ) {
        let (withheld, piece) = total;
        for subtotal in piece.split("<cac:TaxSubtotal>").skip(1) {
            let (base, tax) = (
                amounts(subtotal, "TaxableAmount")[0],
                amounts(subtotal, "TaxAmount")[0],
            );
            let (_, percent) = subtotal.split_once("<cbc:Percent>").expect("a rate");
            let percent = d(percent.split_once('<').expect("a closed rate").0);
            let away = tax - base * percent / Decimal::ONE_HUNDRED;
            assert!(
                away.abs() <= Decimal::new(1, tax.scale()) && tax >= Decimal::ZERO,
                "{tax} on {base} at {percent} is {away} off: {xml}"
            );
            assert!(!withheld || tax <= base, "{tax} withheld of {base}: {xml}");
            seen += 1;
        }
    }
    assert!(seen >= 2, "{xml}");
}

/// The file's totals are the note's own, and so are its lines added up. The
/// authority takes at most two decimals and the note must fit as issued.
pub(super) async fn check_file(world: &World, sale: &Invoice, note: &notes::Note) -> Result<()> {
    let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
    let xml = ubl::note_document(note, sale, &seller);
    let refused = xlarge_module_invoice::rules::broken(&xml)?;
    assert!(refused.is_empty(), "{refused:?} in {xml}");
    check_range(&xml);
    let (head, lines) = xml.split_once("<cac:InvoiceLine>").expect("a line");
    let sum = |of: &[Decimal]| of.iter().copied().sum::<Decimal>();
    let payable = note.net + note.vat - note.withheld;
    for total in [note.net, note.vat, note.withheld, payable] {
        assert!(total.scale() <= 2, "{xml}");
    }

    let vat = amounts(element(head, "TaxTotal"), "TaxAmount");
    assert_eq!((vat[0], sum(&vat[1..])), (note.vat, note.vat), "{xml}");
    let held = amounts(element(head, "WithholdingTaxTotal"), "TaxAmount");
    if note
        .lines
        .iter()
        .any(|line| line.withholding_code.is_some())
    {
        assert_eq!(held[0], sum(&held[1..]), "{xml}");
        assert!(held.iter().all(|part| part.scale() <= 2), "{xml}");
        assert_eq!(held[0], note.withheld, "{xml}");
        let printed = lines.split("<cac:InvoiceLine>").map(|line| {
            amounts(element(line, "WithholdingTaxTotal"), "TaxAmount")
                .first()
                .copied()
                .unwrap_or_default()
        });
        assert_eq!(printed.sum::<Decimal>(), held[0], "{xml}");
    } else {
        assert_eq!((held.len(), note.withheld), (0, d("0")));
    }
    let held = held.first().copied().unwrap_or_default();
    for line in &note.lines {
        assert!(
            Decimal::ZERO <= line.withheld && line.withheld <= line.vat,
            "{line:?}"
        );
    }
    let totals = element(head, "LegalMonetaryTotal");
    for (tag, value) in [
        ("LineExtensionAmount", note.net),
        ("TaxExclusiveAmount", note.net),
        ("TaxInclusiveAmount", note.net + note.vat),
        ("PayableAmount", payable),
    ] {
        assert_eq!(amounts(totals, tag), vec![value], "{tag} in {xml}");
    }
    assert!(amounts(totals, "PayableRoundingAmount").is_empty(), "{xml}");
    assert_eq!(note.net + note.vat - held, payable, "{xml}");
    assert_eq!(sum(&amounts(lines, "LineExtensionAmount")), note.net);
    assert_eq!(
        note.lines.iter().map(|line| line.vat).sum::<Decimal>(),
        note.vat
    );
    assert_eq!(
        note.lines.iter().map(|line| line.withheld).sum::<Decimal>(),
        note.withheld
    );
    Ok(())
}

/// Four lines of 0.02 with half the VAT withheld, rounded on the total: the
/// invoice's 0.02 of VAT is all on the last line, whose own 0.02 carries 0.004.
/// Its file may say 0.01 at most, so the rest is an entry of its own.
#[tokio::test]
async fn a_new_line_with_more_vat_than_a_file_may_carry_is_closed_on_its_own() -> Result<()> {
    let world = closing_world("TRY").await?;
    round_at(&world, "total").await?;
    let sale = issue_lines(&world, "TRY", None, &[("1", "0.02"); 4], 4).await?;
    let id = &sale.row.id;
    let vat: Vec<Decimal> = sale.lines.iter().map(|line| line.vat).collect();
    assert_eq!(vat, [d("0"), d("0"), d("0"), d("0.02")]);
    assert_eq!(sale.lines[3].withheld, d("0.01"));
    twice(&world).await?;
    let start = books(&world).await?;
    // The goods first: their return closes it too, and its void undoes that.
    let (line, voiding) = return_part(&world, id, 4, "1").await?;
    assert_eq!((line.vat, line.withheld), (d("0.01"), d("0.01")));
    let document = format!("return:{}", voiding.id);
    let closed = closed_by(&world, &sale, &document, 3).await?;
    let left = Part {
        net: d("0"),
        vat: d("0.01"),
        held: d("0"),
    };
    assert_eq!(closed, Some(left));
    twice(&world).await?;
    let entry = posted(&world.handle, &format!("closing:{document}:4")).await?;
    let entry: Vec<_> = entry
        .iter()
        .map(|line| (line.0.as_str(), line.1, line.2))
        .collect();
    assert_eq!(
        entry,
        [("391", d("0.01"), d("0")), ("120", d("0"), d("0.01"))]
    );
    collections::void_return(&world.ctx, voiding).await?;
    twice(&world).await?;
    check_note_balance(&world, id, d("0.09")).await?;
    let back = books(&world).await?;
    assert_eq!(
        [back.receivable, back.output_vat, back.withheld],
        [start.receivable, start.output_vat, start.withheld]
    );
    let note = credit_at(&world, id, 4, "0.02").await?;
    check_file(&world, &sale, &note).await?;
    assert_eq!((note.vat, note.withheld), (d("0.01"), d("0.01")));
    twice(&world).await?;
    // The line is back in the books whole: the other three have no tax.
    let now = books(&world).await?;
    assert_eq!(
        (now.receivable, now.output_vat, now.withheld),
        (d("0.06"), d("0"), d("0"))
    );
    check_note_balance(&world, id, d("0.06")).await?;
    for position in 1..=3 {
        let note = credit_at(&world, id, position, "0.02").await?;
        check_file(&world, &sale, &note).await?;
    }
    check_reversed(&world, id).await
}

/// Five lines of 0.05, each with 0.01 of VAT and, rounded up, 0.01 of it
/// withheld. Added up, half of 0.05 would be 0.05: the file says it in as many
/// subtotals as keep each within a kurus.
#[tokio::test]
async fn the_withholding_of_many_rounded_lines_stays_in_the_file_s_range() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("1", "0.05"); 5], 5).await?;
    let note = notes::credit_note(
        &world.ctx,
        notes::NewNote {
            invoice: sale.row.id.clone(),
            lines: (1..=5)
                .map(|position| notes::NewNoteLine {
                    position,
                    net: d("0.05"),
                })
                .collect(),
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    assert_eq!((note.vat, note.withheld), (d("0.05"), d("0.05")));
    check_file(&world, &sale, &note).await?;
    check_reversed(&world, &sale.row.id).await
}

/// Five lines of 0.03, each with 0.006 of VAT rounded up to 0.01: together 0.05
/// on 0.15, where the rate gives 0.03. The VAT is said in as many subtotals too.
#[tokio::test]
async fn the_vat_of_many_rounded_lines_stays_in_the_file_s_range() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("1", "0.03"); 5], 0).await?;
    let lines = (1..=5)
        .map(|position| notes::NewNoteLine {
            position,
            net: d("0.03"),
        })
        .collect();
    let note = notes::credit_note(
        &world.ctx,
        notes::NewNote {
            invoice: sale.row.id.clone(),
            lines,
            note: None,
            day: None,
            credit_note: None,
            id: None,
        },
    )
    .await?;
    assert_eq!(note.vat, d("0.05"));
    check_file(&world, &sale, &note).await?;
    check_reversed(&world, &sale.row.id).await
}

/// Each half cent rounds up on its own line, including two lines of code 604.
async fn dinar_notes(count: usize) -> Result<()> {
    let world = ready().await?;
    prepare_withholding(&world, "KWD").await?;
    post_withheld_to(&world, "360", &["sale.home", "credit.price", "debit.note"]).await?;
    let sale = issue_withheld(&world, "KWD", Some("100"), &[("1", "1.000"); 2]).await?;
    let id = &sale.row.id;
    let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
    let start = invoices::get(&world.handle, id).await?.open;
    let units = Decimal::from(count as u32);
    let payable = units * d("0.05");
    let tax = units * d("0.01");
    for debiting in [false, true] {
        let input = notes::NewNote {
            invoice: id.clone(),
            lines: sale
                .lines
                .iter()
                .take(count)
                .map(|line| notes::NewNoteLine {
                    position: line.row.position,
                    net: d("0.050"),
                })
                .collect(),
            note: None,
            day: None,
            credit_note: None,
            id: None,
        };
        let issued = if debiting {
            notes::debit_note(&world.ctx, input).await?
        } else {
            notes::credit_note(&world.ctx, input).await?
        };
        let note = notes::get(&world.handle, &issued.id).await?;
        assert_eq!((note.net, note.vat, note.withheld), (payable, tax, tax));
        for line in &note.lines {
            assert_eq!(
                (line.net, line.vat, line.withheld),
                (d("0.05"), d("0.01"), d("0.01"))
            );
            assert_eq!(
                [line.net.scale(), line.vat.scale(), line.withheld.scale()],
                [2; 3]
            );
        }
        twice(&world).await?;
        let entry = posted(&world.handle, &format!("note:{}", note.id)).await?;
        let sign = if debiting {
            Decimal::ONE
        } else {
            -Decimal::ONE
        };
        for (account, amount) in [("120", payable), ("360", tax), ("391", -tax)] {
            let moved = entry
                .iter()
                .find(|line| line.0 == account)
                .map(|line| line.1 - line.2);
            assert_eq!(moved, Some(sign * amount * d("100")), "{entry:?}");
        }
        let now = invoices::get(&world.handle, id).await?.open;
        assert_eq!(now, if debiting { start } else { start - payable });
        let xml = ubl::note_document(&note, &sale, &seller);
        let mut pieces = xml.split("<cac:InvoiceLine>");
        let head = pieces.next().expect("header");
        let totals = element(head, "LegalMonetaryTotal");
        assert_eq!(amounts(totals, "TaxInclusiveAmount"), [payable + tax]);
        assert_eq!(amounts(totals, "PayableAmount"), [payable]);
        assert_eq!(
            amounts(element(head, "WithholdingTaxTotal"), "TaxAmount"),
            [tax, tax]
        );
        assert_eq!(pieces.clone().count(), count);
        for line in pieces {
            let held = element(line, "WithholdingTaxTotal");
            assert_eq!(amounts(held, "TaxableAmount"), [d("0.01")]);
            assert_eq!(amounts(held, "TaxAmount"), [d("0.01"); 2]);
        }
        check_file(&world, &sale, &note).await?;
    }
    Ok(())
}

#[tokio::test]
async fn a_note_of_thousandths_pays_what_its_entry_says_at_two_decimals() -> Result<()> {
    dinar_notes(1).await
}

#[tokio::test]
async fn two_dinar_lines_withhold_what_the_header_says() -> Result<()> {
    dinar_notes(2).await
}

#[tokio::test]
async fn two_notes_and_a_return_close_a_dinar_sale_in_either_order() -> Result<()> {
    let world = ready().await?;
    prepare_withholding(&world, "KWD").await?;
    post_withheld_to(&world, "360", &["sale.home", "credit.price", "return.slip"]).await?;
    for last_return in [false, true] {
        let sale = issue_withheld(
            &world,
            "KWD",
            Some("100"),
            &[("1", "0.153"), ("1", "0.057")],
        )
        .await?;
        let id = &sale.row.id;
        let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
        let before = ubl::document(&sale, &seller);
        credit_at(&world, id, 1, "0.05").await?;
        if !last_return {
            let (line, back) = return_part(&world, id, 2, "1").await?;
            assert_eq!(line.net, d("0.057"));
            let sheet = collections::return_sheet(&world.handle, &back.id).await?;
            assert_eq!(sheet["printed"]["closing"][0]["value"], "0.057 KWD");
        }
        let note = credit_at(&world, id, 1, "0.10").await?;
        check_file(&world, &sale, &note).await?;
        if last_return {
            return_units(&world, id, 2, "1").await?;
        }
        check_reversed(&world, id).await?;
        let read = invoices::get(&world.handle, id).await?;
        assert_eq!(read.lines[0].net, d("0.153"));
        assert_eq!(ubl::document(&read, &seller), before);
    }
    Ok(())
}

#[tokio::test]
async fn the_last_whole_cent_closes_a_dinar_line_and_a_finer_net_is_refused() -> Result<()> {
    let world = closing_world("KWD").await?;
    let sale = issue_withheld(&world, "KWD", Some("100"), &[("1", "0.157")]).await?;
    let id = &sale.row.id;
    for result in [
        credit(&world, id, "0.157").await,
        debit(&world, id, "0.157").await,
    ] {
        let err = result.expect_err("the net must fit the file");
        assert_eq!(err.code, "invoice.amount_places");
        assert_eq!(err.params["places"], "2");
    }
    let err = credit_at(&world, id, 1, "0.16")
        .await
        .expect_err("past the line");
    assert_eq!(err.code, "invoice.credit_exceeds_line");
    assert_eq!(err.params["left"], "0.15");
    let note = credit_at(&world, id, 1, "0.15").await?;
    check_file(&world, &sale, &note).await?;
    let closed = closed_by(&world, &sale, &format!("note:{}", note.id), 0)
        .await?
        .expect("a closing");
    assert_eq!(closed.net, d("0.007"));
    check_reversed(&world, id).await
}

/// What the file of a withheld note says, read back from the file alone, is
/// what its entry takes: the net, the VAT, the withheld part and what is
/// payable, each in lira at the rate the file names.
async fn the_file_is_what_is_posted(currency: &str, rate: Option<&str>) -> Result<()> {
    let world = ready().await?;
    let sale = withheld_sale(&world, currency, "1000.35", rate).await?;
    withheld_to(
        &world,
        "136.01",
        &["sale.home", "credit.price", "debit.note"],
    )
    .await?;
    let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
    let mut raised = [Decimal::ZERO; 3];
    for (debiting, net) in [(false, "100.07"), (true, "50.13"), (false, "900.28")] {
        let id = if debiting {
            debit(&world, &sale.row.id, net).await?
        } else {
            credit(&world, &sale.row.id, net).await?
        };
        let note = notes::get(&world.handle, &id).await?;
        check_file(&world, &sale, &note).await?;
        let xml = ubl::note_document(&note, &sale, &seller);
        let kind = if debiting { "TEVKIFAT" } else { "IADE" };
        assert!(
            xml.contains(&format!("<cbc:InvoiceTypeCode>{kind}<")),
            "{xml}"
        );
        let (head, line) = xml.split_once("<cac:InvoiceLine>").expect("a line");
        let said = |part: &str, of: &str, tag: &str| amounts(element(part, of), tag)[0];
        for total in ["TaxTotal", "WithholdingTaxTotal"] {
            assert_eq!(
                said(head, total, "TaxAmount"),
                said(line, total, "TaxAmount")
            );
        }
        let at = xml
            .split_once("<cbc:CalculationRate>")
            .map_or(Decimal::ONE, |(_, rest)| {
                d(rest.split_once('<').expect("a closed rate").0)
            });
        assert_eq!(Some(at), rate.map(d).or(Some(Decimal::ONE)));
        let lira = |amount: Decimal| xlarge_platform::money::Rounding::HalfUp.apply(amount * at, 2);
        let vat = lira(said(head, "TaxTotal", "TaxAmount"));
        let held = lira(said(head, "WithholdingTaxTotal", "TaxAmount"));
        let gross = lira(said(head, "LegalMonetaryTotal", "TaxInclusiveAmount"));
        let payable = lira(said(head, "LegalMonetaryTotal", "PayableAmount"));
        twice(&world).await?;
        let entry = posted(&world.handle, &format!("note:{id}")).await?;
        let on = |account: &str| {
            let line = entry
                .iter()
                .find(|line| line.0 == account)
                .unwrap_or_else(|| panic!("{account} in {entry:?}"));
            if debiting {
                line.1 - line.2
            } else {
                line.2 - line.1
            }
        };
        // A debit puts its gross on 120 less what is withheld, a credit takes
        // its payable off it. The credit that ends the invoice takes what is
        // left on each account, a kurus more or less than its own amount comes
        // to: the totals below are exact.
        let owed = if debiting { gross - held } else { payable };
        let ends = !debiting && net == "900.28";
        for (account, posted, said) in [
            ("120", on("120"), owed),
            ("136.01", on("136.01"), held),
            ("391", -on("391"), vat),
        ] {
            let away = (posted - said).abs();
            assert!(
                away.is_zero() || (ends && away <= d("0.01")),
                "{currency} {net} on {account}: {posted}, and {said} in {xml}"
            );
        }
        assert_eq!(
            -on("600"),
            on("120") + on("136.01") + on("391"),
            "{entry:?}"
        );
        if debiting {
            raised = [gross - held, held, vat];
        }
    }
    // What is left is the debit's own, to the kurus.
    let left = books(&world).await?;
    assert_eq!([left.receivable, left.withheld, left.output_vat], raised);
    let left = invoices::get(&world.handle, &sale.row.id).await?.open;
    pay(&world, &sale.row.id, &left.to_string()).await?;
    twice(&world).await?;
    closed_at_zero(&world, &sale.row.id).await?;
    Ok(())
}

#[tokio::test]
async fn a_withheld_note_s_file_is_what_is_posted_in_lira() -> Result<()> {
    the_file_is_what_is_posted("TRY", None).await
}

#[tokio::test]
async fn a_withheld_note_s_file_is_what_is_posted_in_dollars() -> Result<()> {
    the_file_is_what_is_posted("USD", Some("41.5")).await
}

/// Two lines whose VAT is rounded on the total: the second holds one unit
/// less than its rate gives.
struct Short {
    currency: &'static str,
    rate: Option<&'static str>,
    /// The net and the VAT of each line.
    first: (&'static str, &'static str),
    second: (&'static str, &'static str),
    /// The smallest amount a note can carry.
    unit: &'static str,
}

const LIRA: Short = Short {
    currency: "TRY",
    rate: None,
    first: ("100.03", "20.01"),
    second: ("100.04", "20.00"),
    unit: "0.01",
};
const DOLLARS: Short = Short {
    currency: "USD",
    rate: Some("41.5"),
    ..LIRA
};
const YEN: Short = Short {
    currency: "JPY",
    rate: Some("0.26"),
    first: ("103", "21"),
    second: ("104", "20"),
    unit: "1",
};
const DINARS: Short = Short {
    currency: "KWD",
    rate: Some("135.5"),
    first: ("100.003", "20.001"),
    second: ("100.004", "20.000"),
    unit: "0.01",
};

/// The second line in two credits, before or after the whole first line,
/// which comes back as goods or as a price credit. Plain, then half withheld.
async fn short_last_line(of: Short) -> Result<()> {
    let world = closing_world(of.currency).await?;
    round_at(&world, "total").await?;
    for withheld_lines in [0, 2] {
        for returned_first in [true, false] {
            let sale = issue_lines(
                &world,
                of.currency,
                of.rate,
                &[("1", of.first.0), ("1", of.second.0)],
                withheld_lines,
            )
            .await?;
            let id = &sale.row.id;
            assert_eq!(
                (sale.lines[0].vat, sale.lines[1].vat),
                (d(of.first.1), d(of.second.1))
            );
            if returned_first {
                return_units(&world, id, 1, "1").await?;
            }
            let rounded = |net: &str| xlarge_platform::money::Rounding::HalfUp.apply(d(net), 2);
            let most = rounded(of.second.0) - d(of.unit);
            let most = credit_at(&world, id, 2, &most.to_string()).await?;
            assert_eq!(most.vat, d(of.second.1), "all the VAT the line has");
            check_file(&world, &sale, &most).await?;
            let rest = credit_at(&world, id, 2, of.unit).await?;
            assert_eq!(rest.vat, d("0"), "none is left for the last unit");
            let closed = closed_by(&world, &sale, &format!("note:{}", rest.id), 1)
                .await?
                .unwrap_or(sum_of(&[]));
            assert_eq!(most.net + rest.net + closed.net, sale.lines[1].net);
            assert_eq!(
                most.withheld + rest.withheld + closed.held,
                sale.lines[1].withheld
            );
            assert_eq!(closed.vat, Decimal::ZERO);
            check_file(&world, &sale, &rest).await?;
            if !returned_first {
                let whole = credit_at(&world, id, 1, &rounded(of.first.0).to_string()).await?;
                let closed = closed_by(&world, &sale, &format!("note:{}", whole.id), 0)
                    .await?
                    .unwrap_or(sum_of(&[]));
                assert_eq!(whole.net + closed.net, sale.lines[0].net);
                assert_eq!(
                    (whole.vat + closed.vat, whole.withheld + closed.held),
                    (sale.lines[0].vat, sale.lines[0].withheld)
                );
                check_file(&world, &sale, &whole).await?;
            }
            check_reversed(&world, id).await?;
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_credit_stays_within_a_short_last_line_in_lira() -> Result<()> {
    short_last_line(LIRA).await
}

#[tokio::test]
async fn a_credit_stays_within_a_short_last_line_in_dollars() -> Result<()> {
    short_last_line(DOLLARS).await
}

#[tokio::test]
async fn a_credit_stays_within_a_short_last_line_in_yen() -> Result<()> {
    short_last_line(YEN).await
}

#[tokio::test]
async fn a_credit_stays_within_a_short_last_line_in_dinars() -> Result<()> {
    short_last_line(DINARS).await
}

/// Ten rounded shares of a small line take more VAT and less withholding than
/// their part of it. The withholding that stays never passes what stays open.
#[tokio::test]
async fn returns_leave_no_more_withholding_than_the_rest_of_the_line() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("10.1", "0.13")]).await?;
    let id = &sale.row.id;
    assert_eq!(
        (sale.net, sale.vat, sale.withheld),
        (d("1.31"), d("0.26"), d("0.13"))
    );
    for _ in 0..10 {
        return_units(&world, id, 1, "1").await?;
        let now = invoices::get(&world.handle, id).await?;
        assert_eq!(now.credit, d("0"), "the customer is owed nothing");
    }
    return_units(&world, id, 1, "0.1").await?;
    check_reversed(&world, id).await
}

/// The credit after eight returns of a small line takes the taxes of its own
/// net, so the customer pays no less for it and the file asks for nothing back.
#[tokio::test]
async fn a_credit_after_small_returns_never_pays_the_customer_twice() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_withheld(&world, "TRY", None, &[("10.1", "0.13")]).await?;
    let id = &sale.row.id;
    for _ in 0..8 {
        return_units(&world, id, 1, "1").await?;
    }
    let before = invoices::get(&world.handle, id).await?.open;
    let small = credit_at(&world, id, 1, "0.01").await?;
    check_file(&world, &sale, &small).await?;
    assert!(
        small.withheld <= small.vat,
        "{} withheld of {}",
        small.withheld,
        small.vat
    );
    let after = invoices::get(&world.handle, id).await?.open;
    assert_eq!(before - after, small.gross - small.withheld);
    assert!(after <= before, "the open balance rose to {after}");
    credit_at(&world, id, 1, "0.26").await?;
    check_reversed(&world, id).await
}

/// Six returns of 0.03 carry 0.04 of VAT, not a rounded kurus each, so the
/// rest of the line still has the VAT its net owes.
#[tokio::test]
async fn small_returns_leave_the_rest_of_the_line_its_vat() -> Result<()> {
    let world = closing_world("TRY").await?;
    let sale = issue_lines(&world, "TRY", None, &[("10", "0.03")], 0).await?;
    let id = &sale.row.id;
    let mut taken = Decimal::ZERO;
    for _ in 0..6 {
        taken += return_part(&world, id, 1, "1").await?.0.vat;
    }
    assert_eq!(taken, d("0.04"));
    let rest = credit_at(&world, id, 1, "0.12").await?;
    assert_eq!(rest.vat, d("0.02"));
    check_file(&world, &sale, &rest).await?;
    check_reversed(&world, id).await
}

/// The void leaves a kurus of rounding between the VAT the live credit posted
/// and what the invoice's VAT now converts to. The next credit takes it: its
/// VAT is a kurus below nought beside a gross above it, and the run that
/// posted it finds it right.
#[tokio::test]
async fn a_small_credit_after_a_void_is_posted_once() -> Result<()> {
    let world = closing_world("KWD").await?;
    let sale = issue_lines(
        &world,
        "KWD",
        Some("13.55"),
        &[("1", "0.30"), ("1", "0.40")],
        0,
    )
    .await?;
    let id = &sale.row.id;
    let (_, voiding) = return_part(&world, id, 1, "1").await?;
    credit_at(&world, id, 2, "0.30").await?;
    collections::void_return(&world.ctx, voiding).await?;
    let small = credit_at(&world, id, 2, "0.01").await?;
    twice(&world).await?;
    let entry = posted(&world.handle, &format!("note:{}", small.id)).await?;
    let vat = entry.iter().find(|line| line.0 == "391").expect("the VAT");
    assert_eq!((vat.1, vat.2), (d("0"), d("0.01")));
    credit_at(&world, id, 2, "0.09").await?;
    credit_at(&world, id, 1, "0.30").await?;
    check_reversed(&world, id).await
}

/// A small generator (splitmix64), so an order is told again by its seed.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: i64) -> i64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        let limit = u64::try_from(limit).expect("a positive limit");
        i64::try_from(mixed % limit).expect("below the limit")
    }

    fn between(&mut self, low: i64, high: i64) -> i64 {
        low + self.below(high - low + 1)
    }
}

/// What a line has left, or what a document took of it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Part {
    net: Decimal,
    vat: Decimal,
    held: Decimal,
}

impl Part {
    fn less(self, other: Part) -> Part {
        Part {
            net: self.net - other.net,
            vat: self.vat - other.vat,
            held: self.held - other.held,
        }
    }

    fn owed(self) -> Decimal {
        self.net + self.vat - self.held
    }
}

fn sum_of(parts: &[Part]) -> Part {
    let none = Part {
        net: Decimal::ZERO,
        vat: Decimal::ZERO,
        held: Decimal::ZERO,
    };
    parts.iter().fold(none, |sum, part| Part {
        net: sum.net + part.net,
        vat: sum.vat + part.vat,
        held: sum.held + part.held,
    })
}

/// What the invoice keeps as closed beside a document on one of its lines.
async fn closed_by(
    world: &World,
    sale: &Invoice,
    document: &str,
    at: usize,
) -> Result<Option<Part>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE (reversal_closings ?? [])[WHERE document = $document AND position = $position]
                .map(|$of| [$of.net, $of.vat, $of.withheld])
             FROM type::record('invoice', $id)",
        )
        .bind(("id", sale.row.id.clone()))
        .bind(("document", document.to_string()))
        .bind(("position", sale.lines[at].row.position))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Vec<Vec<i64>>> = response.take(0).map_err(AppError::from)?;
    let found: Vec<Vec<i64>> = found.into_iter().flatten().collect();
    assert!(found.len() <= 1, "closed once: {found:?}");
    let places = sale.lines[at].net.scale();
    Ok(found.first().map(|of| Part {
        net: Decimal::new(of[0], places),
        vat: Decimal::new(of[1], places),
        held: Decimal::new(of[2], places),
    }))
}

struct Order<'a> {
    world: &'a World,
    sale: Invoice,
    /// What the invoice put on 120, 391 and the withheld account.
    posted: [Decimal; 3],
    /// Per line, less what the live documents say they took and what was
    /// closed beside them.
    left: Vec<Part>,
    goods: Vec<Decimal>,
    live: Vec<(usize, Decimal, Part, Voiding)>,
    told: String,
}

impl Order<'_> {
    async fn credit(&mut self, lines: &[(usize, Decimal)]) -> Result<()> {
        self.told += &format!("credit {lines:?}; ");
        let note = notes::credit_note(
            &self.world.ctx,
            notes::NewNote {
                invoice: self.sale.row.id.clone(),
                lines: lines
                    .iter()
                    .map(|&(at, net)| notes::NewNoteLine {
                        position: self.sale.lines[at].row.position,
                        net,
                    })
                    .collect(),
                note: None,
                day: None,
                credit_note: None,
                id: None,
            },
        )
        .await;
        let note = note.unwrap_or_else(|err| panic!("{err:?} after {}", self.told));
        check_file(self.world, &self.sale, &note).await?;
        for &(at, _) in lines {
            let position = self.sale.lines[at].row.position;
            let took = note
                .lines
                .iter()
                .find(|line| line.position == position)
                .expect("the credited line");
            let took = Part {
                net: took.net,
                vat: took.vat,
                held: took.withheld,
            };
            self.left[at] = self.left[at].less(took);
            let closed = self.closed_by(&format!("note:{}", note.id), at).await?;
            self.check_taxes(at, took, closed, note.net.scale());
        }
        self.check().await
    }

    async fn give_back(&mut self, at: usize, qty: Decimal) -> Result<()> {
        self.told += &format!("return {qty} of {at}; ");
        let position = self.sale.lines[at].row.position;
        let (line, voiding) =
            return_part(self.world, &self.sale.row.id, position, &qty.to_string()).await?;
        let took = Part {
            net: line.net,
            vat: line.vat,
            held: line.withheld,
        };
        self.left[at] = self.left[at].less(took);
        let closed = self
            .closed_by(&format!("return:{}", voiding.id), at)
            .await?;
        self.check_taxes(at, took, closed, self.sale.lines[at].net.scale());
        let took = sum_of(&[took, closed.unwrap_or(sum_of(&[]))]);
        self.goods[at] -= qty;
        self.live.push((at, qty, took, voiding));
        self.check().await
    }

    /// What was closed beside a document that ended this line, stored once.
    async fn closed_by(&mut self, document: &str, at: usize) -> Result<Option<Part>> {
        let closed = closed_by(self.world, &self.sale, document, at).await?;
        if let Some(part) = closed {
            self.left[at] = self.left[at].less(part);
        }
        Ok(closed)
    }

    /// Pays a part of what is open and gives it back in two refunds, which
    /// leaves the invoice where it was.
    async fn pay_and_refund(&mut self, dice: &mut Dice) -> Result<()> {
        let open = sum_of(&self.left).owed();
        let unit = Decimal::new(1, open.scale());
        let units = i64::try_from((open / unit).trunc().mantissa()).expect("units");
        if units < 1 {
            return Ok(());
        }
        let paying = dice.between(1, units);
        let first = dice.between(1, paying);
        self.told += &format!("pay {paying} and refund {first} first; ");
        let id = &self.sale.row.id;
        let paid = pay(self.world, id, &(Decimal::from(paying) * unit).to_string()).await?;
        let ran = posting::run(&self.world.ctx).await?;
        assert!(ran.refused.is_empty(), "{:?}", ran.refused);
        for part in [first, paying - first] {
            if part > 0 {
                let part = Decimal::from(part) * unit;
                refund_payment(self.world, &paid, &part.to_string()).await?;
            }
        }
        self.check().await
    }

    /// Voids one live return. One a later reversal of its line depends on
    /// is refused and changes nothing.
    async fn void(&mut self, which: usize) -> Result<bool> {
        let (at, qty, took, voiding) = self.live[which].clone();
        self.told += &format!("void {qty} of {at}; ");
        let voided = match collections::void_return(&self.world.ctx, voiding).await {
            Ok(_) => {
                self.live.remove(which);
                self.goods[at] += qty;
                self.left[at] = sum_of(&[self.left[at], took]);
                true
            }
            Err(err) => {
                assert_eq!(
                    err.code, "invoice.return_has_later_reversal",
                    "{}",
                    self.told
                );
                false
            }
        };
        self.check().await?;
        Ok(voided)
    }

    /// How far a line of this invoice can come back from its own figures.
    /// Rounding on the total can leave a line no document can carry (a VAT below
    /// nought, a withholding above its VAT), and its smallest amounts then come
    /// back with the invoice's other lines. Nought for every other invoice.
    fn traded(&self) -> Decimal {
        let lines = &self.sale.lines;
        if lines
            .iter()
            .any(|line| line.withheld < Decimal::ZERO || line.withheld > line.vat)
        {
            Decimal::new(lines.len() as i64, lines[0].net.scale())
        } else {
            Decimal::ZERO
        }
    }

    /// A document's taxes are its own net's, and its line's running total is
    /// what the rate gives for all the net taken back, rounded once. Rounding
    /// on the total can put a line further from its rate than half the smallest
    /// amount. Its running total is then never further off than the line itself or
    /// than that half, and is off only where meeting the rate would put this
    /// document, or the rest of the line in one piece, further than the
    /// smallest amount from its own net's tax. `closed` is what was closed
    /// beside a document that ended the line.
    fn check_taxes(&self, at: usize, took: Part, closed: Option<Part>, places: u32) {
        let told = || format!("{took:?} and {closed:?} after {}", self.told);
        let line = &self.sale.lines[at];
        let left = self.left[at];
        let unit = Decimal::new(1, places);
        let rate = line.row.vat_rate / Decimal::ONE_HUNDRED;
        let fraction = line.row.withholding_fraction.unwrap_or_default();
        let in_range = |of: Part| {
            Decimal::ZERO <= of.held
                && of.held <= of.vat
                && (of.vat - of.net * rate).abs() <= unit
                && (of.held - of.vat * fraction).abs() <= unit
        };
        // Of every document: a last one, and one of an invoice whose smallest
        // amounts moved between its lines, too.
        assert!(in_range(took), "{}", told());
        let room = self.traded();
        let traded = !room.is_zero();
        if left.net.is_zero() {
            // The line ends where the invoice put it, and has an entry beside
            // it only when its rest was more or less than a file may say.
            let rest = sum_of(&[took, closed.unwrap_or(sum_of(&[]))]);
            if traded {
                assert!(
                    left.vat.abs() <= room && left.held.abs() <= room,
                    "{}",
                    told()
                );
            } else {
                assert_eq!(left, sum_of(&[]), "{}", told());
                let finer = [rest.net, rest.vat, rest.held]
                    .iter()
                    .any(|x| x.normalize().scale() > places);
                let net_difference = rest.net - took.net;
                if !net_difference.is_zero() {
                    assert_eq!(line.net.scale(), 3, "{}", told());
                    assert!(
                        net_difference > Decimal::ZERO && net_difference < d("0.01"),
                        "{}",
                        told()
                    );
                }
                assert_eq!(
                    closed.is_some(),
                    finer || !net_difference.is_zero() || !in_range(rest),
                    "{}",
                    told()
                );
            }
            return;
        }
        assert_eq!(closed, None, "{}", told());
        let vat_taken = line.vat - left.vat;
        for (rate, base, tax, capped) in [
            (
                rate,
                [line.net, line.net - left.net, took.net],
                [line.vat, vat_taken, took.vat],
                false,
            ),
            (
                fraction,
                [line.vat, vat_taken, took.vat],
                [line.withheld, line.withheld - left.held, took.held],
                true,
            ),
        ] {
            let exact = base[1] * rate;
            let wanted = exact.round_dp_with_strategy(
                places,
                rust_decimal::RoundingStrategy::MidpointAwayFromZero,
            );
            if tax[1] == wanted {
                continue;
            }
            // A document that cannot reach the rate rounds its own tax towards
            // it, so it never leaves the total further off than it found it. Past
            // the line's own VAT its withholding is all there is to take.
            let (off, half) = (tax[1] - exact, unit / Decimal::TWO);
            let most = tax[0] - base[0] * rate;
            let least = tax[0] - base[0].max(base[1]) * rate;
            assert!(
                off <= most.max(half) + room && off >= least.min(-half) - room,
                "{} is further from {exact} than the line: {}",
                tax[1],
                told()
            );
            let reaches = |base: Decimal, tax: Decimal| {
                tax >= Decimal::ZERO
                    && (tax - base * rate).abs() <= unit
                    && !(capped && tax > base)
                    && !(base.is_zero() && !tax.is_zero())
            };
            let instead = wanted - (tax[1] - tax[2]);
            assert!(
                traded
                    || !reaches(base[2], instead)
                    || !reaches(base[0] - base[1], tax[0] - wanted),
                "{} where {wanted} was in reach: {}",
                tax[1],
                told()
            );
        }
    }

    /// Nothing is past nought: not a line, the invoice or an account.
    async fn check(&self) -> Result<()> {
        let whole = sum_of(&self.left);
        let room = self.traded();
        for (line, left) in self.sale.lines.iter().zip(&self.left) {
            assert!(
                left.net >= Decimal::ZERO
                    && left.vat >= line.vat.min(Decimal::ZERO) - room
                    && left.held >= line.withheld.min(Decimal::ZERO) - room,
                "line {left:?} after {}",
                self.told
            );
        }
        assert!(
            whole.vat >= Decimal::ZERO && whole.held >= Decimal::ZERO,
            "invoice {whole:?} after {}",
            self.told
        );
        let now = invoices::get(&self.world.handle, &self.sale.row.id).await?;
        assert_eq!(
            (now.open, now.credit),
            (whole.owed(), Decimal::ZERO),
            "open and credit after {}",
            self.told
        );
        let ran = posting::run(&self.world.ctx).await?;
        assert!(ran.refused.is_empty(), "{:?}", ran.refused);
        let books = self.books().await?;
        for (name, now, first) in [
            ("120", books[0], self.posted[0]),
            ("391", books[1], self.posted[1]),
            ("withheld", books[2], self.posted[2]),
        ] {
            assert!(
                now >= Decimal::ZERO && now <= first,
                "{name} at {now} of {first} after {}",
                self.told
            );
        }
        if whole == sum_of(&whole_lines(&self.sale)) {
            assert_eq!(books, self.posted, "back at the start after {}", self.told);
        }
        Ok(())
    }

    async fn books(&self) -> Result<[Decimal; 3]> {
        let books = books(self.world).await?;
        Ok([books.receivable, books.output_vat, books.withheld])
    }
}

fn whole_lines(sale: &Invoice) -> Vec<Part> {
    sale.lines
        .iter()
        .map(|line| Part {
            net: line.net,
            vat: line.vat,
            held: line.withheld,
        })
        .collect()
}

/// One invoice of two or three lines, reversed in a random order: some steps
/// first, then every return that can be voided, then what is left.
async fn one_order(world: &World, currency: &str, rate: Option<&str>, seed: u64) -> Result<()> {
    let dice = &mut Dice(seed);
    let places = match currency {
        "JPY" => 0,
        "KWD" => 3,
        _ => 2,
    };
    let small = dice.below(3) == 0;
    let lines: Vec<(String, String)> = (0..dice.between(2, 3))
        .map(|_| {
            let price = if small {
                Decimal::new(dice.between(1, 9), places)
            } else {
                Decimal::new(dice.between(1_000, 200_000), places + 1)
            };
            (dice.between(1, 4).to_string(), price.to_string())
        })
        .collect();
    let lines: Vec<(&str, &str)> = lines
        .iter()
        .map(|(qty, price)| (qty.as_str(), price.as_str()))
        .collect();
    let withheld = usize::try_from(dice.between(0, 3)).expect("a count");
    let sale = issue_lines(world, currency, rate, &lines, withheld).await?;
    let ran = posting::run(&world.ctx).await?;
    assert!(ran.refused.is_empty(), "{:?}", ran.refused);
    let mut order = Order {
        world,
        posted: [Decimal::ZERO; 3],
        left: whole_lines(&sale),
        goods: sale.lines.iter().map(|line| line.row.qty).collect(),
        live: Vec::new(),
        told: format!("{currency} seed {seed} lines {lines:?}, {withheld} withheld: "),
        sale,
    };
    order.posted = order.books().await?;
    order.check().await?;
    // The sale and its returns still count thousandths. The notes cannot.
    let note_net = |left: Decimal| left.trunc_with_scale(places.min(2));
    let unit = Decimal::new(1, places.min(2));
    for _ in 0..dice.between(2, 8) {
        let at = usize::try_from(dice.below(order.left.len() as i64)).expect("a line");
        match dice.below(7) {
            6 => order.pay_and_refund(dice).await?,
            0..=2 => {
                let mut taking = Vec::new();
                let both = dice.below(4) == 0;
                for (line, part) in order.left.iter().enumerate() {
                    let left = note_net(part.net);
                    if (line != at && !both) || left <= Decimal::ZERO {
                        continue;
                    }
                    let units = i64::try_from((left / unit).trunc().mantissa()).expect("units");
                    let net = match dice.below(4) {
                        0 => unit,
                        1 => left,
                        2 if left > unit => left - unit,
                        _ => Decimal::from(dice.between(1, units)) * unit,
                    };
                    taking.push((line, net));
                }
                if !taking.is_empty() {
                    order.credit(&taking).await?;
                }
            }
            3 | 4 if order.goods[at] > Decimal::ZERO => {
                let half = Decimal::new(5, 1);
                let qty = match dice.below(3) {
                    0 => order.goods[at],
                    1 => half,
                    _ => order.goods[at].min(Decimal::ONE),
                };
                order.give_back(at, qty).await?;
            }
            _ if !order.live.is_empty() => {
                let which = dice.below(order.live.len() as i64);
                order
                    .void(usize::try_from(which).expect("a return"))
                    .await?;
            }
            _ => {}
        }
    }
    if dice.below(3) == 0 {
        for which in (0..order.live.len()).rev() {
            order.void(which).await?;
        }
    }
    let first = usize::try_from(dice.below(order.left.len() as i64)).expect("a line");
    for step in 0..order.left.len() {
        let at = (first + step) % order.left.len();
        if order.goods[at] > Decimal::ZERO && dice.below(3) == 0 {
            order.give_back(at, order.goods[at]).await?;
        }
        if order.left[at].net > Decimal::ZERO {
            let net = note_net(order.left[at].net);
            if net.is_zero() {
                order.give_back(at, order.goods[at]).await?;
            } else {
                order.credit(&[(at, net)]).await?;
            }
        }
    }
    check_reversed(world, &order.sale.row.id).await
}

/// `invoices` in each of `worlds` workspaces, for each way of rounding.
async fn random_orders(
    currency: &str,
    rate: Option<&str>,
    mut seed: u64,
    roundings: &[&str],
    (worlds, invoices): (u64, u64),
) -> Result<()> {
    for rounding in roundings {
        for number in 0..worlds {
            let world = ready().await?;
            prepare_withholding(&world, currency).await?;
            if let Some(rate) = rate {
                day_rate(&world, currency, "2026-09-30", rate).await?;
            }
            let profiles = ["sale.home", "credit.price", "return.slip"];
            // A company may keep what is withheld on an account of its own or
            // on 360, taxes payable.
            if number % 2 == 0 {
                withheld_to(&world, "136.01", &profiles).await?;
            } else {
                post_withheld_to(&world, "360", &profiles).await?;
            }
            round_at(&world, rounding).await?;
            for _ in 0..invoices {
                one_order(&world, currency, rate, seed).await?;
                seed += 1;
            }
            println!(
                "{currency} {rounding}: {} invoices",
                (number + 1) * invoices
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn any_order_of_reversals_ends_at_zero_in_lira() -> Result<()> {
    random_orders("TRY", None, 0, &["line", "total"], (2, 2)).await
}

#[tokio::test]
async fn any_order_of_reversals_ends_at_zero_in_dollars() -> Result<()> {
    random_orders("USD", Some("41.5"), 100, &["line", "total"], (2, 2)).await
}

#[tokio::test]
async fn any_order_of_reversals_ends_at_zero_in_yen() -> Result<()> {
    random_orders("JPY", Some("0.26"), 200, &["line", "total"], (2, 2)).await
}

#[tokio::test]
async fn any_order_of_reversals_ends_at_zero_in_dinars() -> Result<()> {
    random_orders("KWD", Some("135.5"), 300, &["line", "total"], (2, 2)).await
}

/// A hundred invoices of a currency and a way of rounding, posted after every
/// step: two hundred of each currency.
const MANY: (u64, u64) = (25, 4);

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_lira_rounded_on_the_line() -> Result<()> {
    random_orders("TRY", None, 10000, &["line"], MANY).await
}

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_lira_rounded_on_the_total() -> Result<()> {
    random_orders("TRY", None, 11000, &["total"], MANY).await
}

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_dollars_rounded_on_the_line() -> Result<()> {
    random_orders("USD", Some("41.5"), 20000, &["line"], MANY).await
}

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_dollars_rounded_on_the_total() -> Result<()> {
    random_orders("USD", Some("41.5"), 21000, &["total"], MANY).await
}

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_yen_rounded_on_the_line() -> Result<()> {
    random_orders("JPY", Some("0.26"), 30000, &["line"], MANY).await
}

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_yen_rounded_on_the_total() -> Result<()> {
    random_orders("JPY", Some("0.26"), 31000, &["total"], MANY).await
}

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_dinars_rounded_on_the_line() -> Result<()> {
    random_orders("KWD", Some("135.5"), 40000, &["line"], MANY).await
}

#[tokio::test]
#[ignore = "takes long: run it by name when the running total changes"]
async fn a_hundred_invoices_end_at_zero_in_dinars_rounded_on_the_total() -> Result<()> {
    random_orders("KWD", Some("135.5"), 41000, &["total"], MANY).await
}

/// Both directions on a withheld sale. Only the randomly assigned id is fixed.
#[tokio::test]
async fn two_place_note_files_keep_their_bytes() -> Result<()> {
    use sha2::{Digest, Sha256};

    let mut files = Vec::new();
    for (currency, rate) in [("TRY", None), ("USD", Some("41.5")), ("EUR", Some("44"))] {
        let world = ready().await?;
        let sale = withheld_sale(&world, currency, "1000.35", rate).await?;
        let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
        for id in [
            credit(&world, &sale.row.id, "100.07").await?,
            debit(&world, &sale.row.id, "50.13").await?,
        ] {
            let mut note = notes::get(&world.handle, &id).await?;
            note.id = "01ARZ3NDEKTSV4RRFFQ69G5FAV".into();
            let xml = ubl::note_document(&note, &sale, &seller);
            files.push(hex::encode(Sha256::digest(xml.as_bytes())));
        }
    }
    // SHA-256 of the complete files at 6adb5e6a, in the order above.
    assert_eq!(
        files,
        [
            "d923b0878606b843972b8eb55b8e5a1819726a29c02c5f6ab21fe6b6f1996eb6",
            "8632d255a1f6d9a0583bfaf0fd8eb2e02bef916b7fe187a3f4a1fbbdcd7eac09",
            "88d0abc8672505d769be29af4dfffe8556206a6d1b57f5f598cb6d09cdc76c88",
            "0e96bc79541281f0eac29bfb4448af853a51236a288182e8dccf87360e1e73b5",
            "ca0579103ec4df11ff4c0022734cc7433a0038fd73befbe8a054793d601bfe8d",
            "348579143647e4f2062dc027ae884da9734fda9cb602a71d0015bfc1f7d1a7e3",
        ]
    );
    Ok(())
}
