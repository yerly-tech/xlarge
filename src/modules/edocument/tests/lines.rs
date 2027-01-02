//! What a line of the file says adds up: the quantity times the price, less
//! the discount, is the line's amount, and the totals are the lines'. Each kind
//! of document, in a workspace whose prices exclude the tax and in one whose
//! prices include it.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_edocument::check;
use xlarge_module_edocument::rules::broken;
use xlarge_module_invoice::model::{Invoice, NewLine};
use xlarge_module_invoice::notes::{self, NewNote, NewNoteLine};
use xlarge_module_invoice::{identity, invoices, rounding, ubl};
use xlarge_platform::error::Result;
use xlarge_platform::money::Rounding;

use super::gib::{
    World, company, d, draft, file, issue, leave, partner, position, raw, ready, receives,
    sent_back, whole_seller,
};
use super::places::{policy, step};

/// A line's quantity, price, discount in per cent, and VAT.
type Typed = (&'static str, &'static str, &'static str, &'static str);

/// Prices and discounts that do not come out even.
const ODD: [Typed; 4] = [
    ("3", "10.99", "7.5", "KDV20"),
    ("7", "0.333", "0", "KDV20"),
    ("2.5", "1234.56", "12.25", "KDV10"),
    ("10", "12", "0", "KDV20"),
];

async fn sale(
    world: &World,
    buyer: &str,
    product: Option<&str>,
    lines: &[Typed],
    withholding: Option<&str>,
) -> Result<Invoice> {
    let sale = draft(world, buyer, None, &[]).await?;
    for (qty, price, discount, vat) in lines {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: sale.row.id.clone(),
                product: product.map(str::to_string),
                description: Some("Press".into()),
                qty: d(qty),
                unit: None,
                unit_price: d(price),
                discount: Some(d(discount)),
                vat_code: (*vat).into(),
                withholding_code: withholding.map(str::to_string),
            },
        )
        .await?;
    }
    invoices::get(&world.handle, &sale.row.id).await
}

/// The first amount with this name, or nought.
fn amount(xml: &str, tag: &str) -> Decimal {
    let Some(at) = xml.find(&format!("<cbc:{tag} ")) else {
        return Decimal::ZERO;
    };
    let text = &xml[at + xml[at..].find('>').expect("a value") + 1..];
    d(&text[..text.find('<').expect("its end")])
}

fn between<'a>(xml: &'a str, start: &str, end: &str) -> Option<&'a str> {
    Some(xml.split_once(start)?.1.split_once(end)?.0)
}

/// Every line as it is written, and the document's totals.
fn parts(xml: &str) -> (Vec<&str>, &str) {
    let lines = xml.split("<cac:InvoiceLine>").skip(1).collect();
    let totals =
        between(xml, "<cac:LegalMonetaryTotal>", "</cac:LegalMonetaryTotal>").expect("the totals");
    (lines, totals)
}

/// What of the file does not add up, for a reader who knows nothing else.
fn off(name: &str, xml: &str) -> Vec<String> {
    let (lines, totals) = parts(xml);
    let (mut net, mut taken) = (Decimal::ZERO, Decimal::ZERO);
    let mut wrong = Vec::new();
    for line in lines {
        let own = amount(line, "LineExtensionAmount");
        let allowance = between(line, "<cac:AllowanceCharge>", "</cac:AllowanceCharge>");
        let discount = allowance.map_or(Decimal::ZERO, |part| amount(part, "Amount"));
        let (qty, price) = (
            amount(line, "InvoicedQuantity"),
            amount(line, "PriceAmount"),
        );
        let worth = Rounding::HalfUp.apply(qty * price, 2);
        if worth - discount != own {
            wrong.push(format!("{name}: {qty} x {price} - {discount} is not {own}"));
        }
        if let Some(part) = allowance
            && (amount(part, "BaseAmount") != worth || discount <= Decimal::ZERO)
        {
            wrong.push(format!("{name}: {part} is not of {worth}"));
        }
        if let Some(rate) = allowance
            .and_then(|part| between(part, "<cbc:MultiplierFactorNumeric>", "<"))
            .map(d)
            && Rounding::HalfUp.apply(worth * rate, 2) != discount
        {
            wrong.push(format!("{name}: {rate} of {worth} is not {discount}"));
        }
        net += own;
        taken += discount;
    }
    for (tag, sum) in [
        ("LineExtensionAmount", net + taken),
        ("TaxExclusiveAmount", net),
        ("AllowanceTotalAmount", taken),
    ] {
        if amount(totals, tag) != sum {
            wrong.push(format!("{name}: {tag} is not {sum} in {totals}"));
        }
    }
    wrong
}

/// Rounding on the document's total leaves a cent on the last line. A line with
/// a discount says it in the discount; where prices exclude the tax, one
/// without keeps the price that was typed, as it always did.
#[tokio::test]
async fn what_rounding_on_the_total_leaves_is_in_the_discount() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    policy(&world, false, "total").await?;
    let cent = ("1", "10.004", "0", "KDV20");
    let less = [cent, cent, ("1", "10.00", "10", "KDV20")];
    let less = sale(&world, &buyer, None, &less, None).await?;
    let less = issue(&world, &less, None).await?;
    assert_eq!(less.lines[2].net, d("9.01"));
    let xml = file(&world, &less).await?;
    assert!(off("less", &xml).is_empty(), "{:?}", off("less", &xml));
    let (lines, _) = parts(&xml);
    assert_eq!(amount(lines[2], "Amount"), d("0.99"), "{xml}");
    // A tenth of ten is not what was taken off, so no rate is said.
    assert!(!xml.contains("MultiplierFactorNumeric"), "{xml}");

    let typed = sale(&world, &buyer, None, &[cent, cent, cent], None).await?;
    let typed = issue(&world, &typed, None).await?;
    assert_eq!(typed.lines[2].net, d("10.01"));
    let xml = file(&world, &typed).await?;
    let (lines, _) = parts(&xml);
    assert_eq!(amount(lines[2], "PriceAmount"), d("10.004"), "{xml}");
    assert!(!xml.contains("Allowance"), "{xml}");
    Ok(())
}

/// Ten at 10.00 less a tenth, and ten at 12.00 with the tax in it: the two
/// files the authority's reader could not add up.
#[tokio::test]
async fn a_line_says_its_discount_and_its_price_before_tax() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;

    let less = sale(
        &world,
        &buyer,
        None,
        &[("10", "10.00", "10", "KDV20")],
        None,
    )
    .await?;
    let less = issue(&world, &less, None).await?;
    let xml = file(&world, &less).await?;
    let (lines, totals) = parts(&xml);
    for part in [
        // Where the schema has it: after the amount, before the taxes.
        concat!(
            r#"<cbc:LineExtensionAmount currencyID="TRY">90.00</cbc:LineExtensionAmount>"#,
            "<cac:AllowanceCharge><cbc:ChargeIndicator>false</cbc:ChargeIndicator>",
            "<cbc:MultiplierFactorNumeric>0.1</cbc:MultiplierFactorNumeric>",
            r#"<cbc:Amount currencyID="TRY">10.00</cbc:Amount>"#,
            r#"<cbc:BaseAmount currencyID="TRY">100.00</cbc:BaseAmount></cac:AllowanceCharge>"#,
            "<cac:TaxTotal>",
        ),
        r#"<cbc:PriceAmount currencyID="TRY">10"#,
    ] {
        assert!(lines[0].contains(part), "{part}\n{xml}");
    }
    assert_eq!(
        totals,
        concat!(
            r#"<cbc:LineExtensionAmount currencyID="TRY">100.00</cbc:LineExtensionAmount>"#,
            r#"<cbc:TaxExclusiveAmount currencyID="TRY">90.00</cbc:TaxExclusiveAmount>"#,
            r#"<cbc:TaxInclusiveAmount currencyID="TRY">108.00</cbc:TaxInclusiveAmount>"#,
            r#"<cbc:AllowanceTotalAmount currencyID="TRY">10.00</cbc:AllowanceTotalAmount>"#,
            r#"<cbc:PayableAmount currencyID="TRY">108.00</cbc:PayableAmount>"#,
        )
    );
    assert!(off("less", &xml).is_empty(), "{:?}", off("less", &xml));

    policy(&world, true, "line").await?;
    let inside = [("10", "12.00", "0", "KDV20"), ("3", "10.00", "0", "KDV20")];
    let inside = sale(&world, &buyer, None, &inside, None).await?;
    let inside = issue(&world, &inside, None).await?;
    let xml = file(&world, &inside).await?;
    let (lines, totals) = parts(&xml);
    // No more places than the amount needs: 3 x 8.33 is 24.99, 3 x 8.333 is 25.00.
    for (line, price) in lines.iter().zip(["10.00", "8.333"]) {
        assert!(
            line.ends_with(&format!(
                r#"<cbc:PriceAmount currencyID="TRY">{price}</cbc:PriceAmount></cac:Price></cac:InvoiceLine>{}"#,
                if price == "8.333" { "</Invoice>" } else { "" }
            )),
            "{price}\n{line}"
        );
    }
    assert!(!xml.contains("Allowance"), "{xml}");
    assert_eq!(amount(totals, "LineExtensionAmount"), d("125.00"));
    assert!(off("inside", &xml).is_empty(), "{:?}", off("inside", &xml));

    // What was typed is how the file was issued: the workspace's choice of
    // today is not asked.
    policy(&world, false, "line").await?;
    let now = invoices::get(&world.handle, &inside.row.id).await?;
    assert_eq!(file(&world, &now).await?, xml);
    Ok(())
}

/// Each kind of document adds up, keeps the authority's rules, and is read
/// back to the amounts the invoice has.
#[tokio::test]
async fn every_kind_of_document_adds_up() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("ticari"), None, None).await?;
    let paper = partner(
        &world,
        json!({ "name": "Kuzey Ltd", "kind": "customer", "taxNumber": "2222222224" }),
    )
    .await?;
    let exempt = company(&world, "Diplomat", "3333333339").await?;
    let free = position(&world, "Diplomatic", "KDV0", "302").await?;
    receives(&world, &exempt, Some("temel"), Some(&free), None).await?;
    let abroad = partner(
        &world,
        json!({ "name": "Rhein Labor", "kind": "customer", "city": "Cologne" }),
    )
    .await?;
    receives(&world, &abroad, None, None, Some("DE")).await?;
    raw(
        &world,
        "CREATE invoice_withholding SET code = $id, name = 'works', fraction = 0.4dec;",
        "601",
    )
    .await?;
    let own = identity::get(&world.handle).await?;
    let untaxed = ODD.map(|(qty, price, discount, _)| (qty, price, discount, "KDV0"));

    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut wrong = Vec::new();
    for (included, rounded) in [(false, "line"), (true, "line"), (true, "total")] {
        policy(&world, included, rounded).await?;
        let mut made: Vec<(&'static str, Invoice)> = Vec::new();

        let plain = sale(&world, &buyer, None, &ODD, None).await?;
        made.push(("line_sale", issue(&world, &plain, None).await?));
        let archive = sale(&world, &paper, None, &ODD, None).await?;
        made.push(("line_archive", issue(&world, &archive, None).await?));
        let withheld = sale(&world, &buyer, None, &ODD, Some("601")).await?;
        made.push(("line_withheld", issue(&world, &withheld, None).await?));
        let zero = sale(&world, &exempt, None, &ODD, None).await?;
        made.push(("line_exempt", issue(&world, &zero, None).await?));

        let goods = sale(&world, &abroad, Some("BUFFER"), &untaxed, None).await?;
        rounding::set_incoterm(
            &world.ctx,
            serde_json::from_value(json!({
                "id": goods.row.id, "version": goods.row.version,
                "incoterm": "CIF", "transportMode": "3",
            }))
            .expect("the terms"),
        )
        .await?;
        made.push(("line_export", issue(&world, &goods, None).await?));

        for (name, change) in [
            (
                "line_loyalty",
                "UPDATE invoice_line SET loyalty_discount = 317
                     WHERE invoice = type::record('invoice', $id) AND position IN [1, 4];",
            ),
            (
                "line_formula",
                "UPDATE invoice_line SET vat_formula = 'quantity * 1.0055'
                     WHERE invoice = type::record('invoice', $id) AND position IN [1, 2];",
            ),
            (
                "line_advance",
                "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 5,
                     product = NONE, description = 'Advance', qty = 1dec, unit = NONE,
                     line_kind = 'down_payment', unit_price = -9.98dec, discount = 0dec,
                     vat_code = 'KDV20', vat_rate = 20dec, signed_gross = -11.97dec,
                     withholding_code = NONE, withholding_fraction = NONE;",
            ),
        ] {
            let sale = sale(&world, &buyer, None, &ODD, None).await?;
            raw(&world, change, &sale.row.id).await?;
            made.push((name, issue(&world, &sale, None).await?));
        }

        step(&world, Some("0.50")).await?;
        let cash = sale(&world, &buyer, None, &ODD, None).await?;
        made.push(("line_rounding", issue(&world, &cash, None).await?));
        step(&world, None).await?;

        let back = sent_back(&world, &buyer, "SUP2026000000001").await?;
        made.push(("line_return", issue(&world, &back, None).await?));

        for (name, invoice) in &made {
            let xml = file(&world, invoice).await?;
            let told = format!("{name}, included {included}, by {rounded}");
            wrong.extend(off(&told, &xml));
            assert!(
                broken(&xml)?.is_empty(),
                "{told}: {:?}\n{xml}",
                broken(&xml)?
            );
            // A program's own line may be below nought, which nobody sends us.
            if !matches!(*name, "line_advance" | "line_rounding") {
                let read = check::read_incoming(&xml, "2026-10-02".parse().expect("a day"))?;
                let kurus = |amount: Decimal| amount * d("100");
                assert_eq!(Decimal::from(read.net_kurus), kurus(invoice.net), "{told}");
                assert_eq!(Decimal::from(read.vat_kurus), kurus(invoice.vat), "{told}");
                for (line, kept) in read.lines.iter().zip(&invoice.lines) {
                    assert_eq!(line.name, kept.row.description, "{told}");
                    assert_eq!(line.qty, kept.row.qty, "{told}");
                    assert_eq!(Decimal::from(line.net_kurus), kurus(kept.net), "{told}");
                    assert_eq!(Decimal::from(line.vat_kurus), kurus(kept.vat), "{told}");
                }
            }
            if included && rounded == "line" {
                out.push((name, xml));
            }
        }

        // A price note says an amount of its own, whatever the sale's price was.
        let sold = &made[0].1;
        for credit in [true, false] {
            let asked = NewNote {
                invoice: sold.row.id.clone(),
                id: None,
                lines: vec![NewNoteLine {
                    position: 1,
                    net: d("3.33"),
                }],
                note: None,
                day: None,
                credit_note: None,
            };
            let note = if credit {
                notes::credit_note(&world.ctx, asked).await?
            } else {
                notes::debit_note(&world.ctx, asked).await?
            };
            let xml = ubl::note_document(&note, sold, &own);
            wrong.extend(off("note", &xml));
            assert!(!xml.contains("Allowance"), "{xml}");
            assert!(
                xml.contains(r#"<cbc:PriceAmount currencyID="TRY">3.33</cbc:PriceAmount>"#),
                "{xml}"
            );
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    leave(&out);
    Ok(())
}

/// The program's own lines say what they said: an advance its net, and the
/// rounding itself, with the tax in the workspace's prices too.
#[tokio::test]
async fn the_program_s_own_lines_keep_what_they_say() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    policy(&world, true, "line").await?;
    step(&world, Some("0.50")).await?;
    let sale = sale(&world, &buyer, None, &[("10", "12", "0", "KDV20")], None).await?;
    raw(
        &world,
        "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 2,
             product = NONE, description = 'Advance', qty = 1dec, unit = NONE,
             line_kind = 'down_payment', unit_price = -9.98dec, discount = 0dec,
             vat_code = 'KDV20', vat_rate = 20dec, signed_gross = -11.97dec,
             withholding_code = NONE, withholding_fraction = NONE;",
        &sale.row.id,
    )
    .await?;
    let sold = issue(&world, &sale, None).await?;
    assert_eq!(sold.row.rounding, d("-0.03"));
    let xml = file(&world, &sold).await?;
    let (lines, _) = parts(&xml);
    let prices: Vec<Decimal> = lines
        .iter()
        .map(|line| amount(line, "PriceAmount"))
        .collect();
    assert_eq!(prices, [d("10"), d("-9.98"), d("-0.03")]);
    assert!(off("own", &xml).is_empty(), "{:?}", off("own", &xml));
    Ok(())
}

/// An invoice issued under the rules of December 2026 is written from its
/// record as it was then. One with no discount and no tax in its prices is the
/// same bytes under both.
#[tokio::test]
async fn a_file_issued_under_the_rules_before_keeps_its_lines() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    for (included, line, price, same) in [
        (false, ("10", "10", "10", "KDV20"), "10", false),
        (true, ("10", "12", "0", "KDV20"), "12", false),
        (false, ("7", "0.333", "0", "KDV20"), "0.333", true),
    ] {
        policy(&world, included, "line").await?;
        let sold = sale(&world, &buyer, None, &[line], None).await?;
        let sold = issue(&world, &sold, None).await?;
        let now = file(&world, &sold).await?;
        raw(
            &world,
            "REMOVE EVENT IF EXISTS invoice_is_frozen_once_issued ON TABLE invoice;
             UPDATE type::record('invoice', $id) SET file_rules = '2026-12',
                 version = version + 1;",
            &sold.row.id,
        )
        .await?;
        let older = invoices::get(&world.handle, &sold.row.id).await?;
        let kept = file(&world, &older).await?;
        assert_eq!(kept == now, same, "{line:?}\n{kept}");
        let (lines, totals) = parts(&kept);
        assert_eq!(amount(lines[0], "PriceAmount"), d(price), "{kept}");
        assert_eq!(amount(totals, "LineExtensionAmount"), sold.net, "{kept}");
        assert!(!kept.contains("Allowance"), "{kept}");
    }
    Ok(())
}
