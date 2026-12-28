//! The other company's books take the figures the invoice was issued with
//! (spec 189, ADR 0050). Whatever setting worked them out, what the seller is
//! owed is what the buyer owes, and the VAT is the same VAT.

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::model::{Invoice, Issuing};
use xlarge_module_invoice::{
    fiscal, identity as papers, invoices, notes, published, rounding, tax_engine,
};
use xlarge_module_purchase::intercompany;
use xlarge_module_purchase::model::At;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::{identity, schema};

use crate::intercompany::{World, d, lines_of, post_due, ready};
use crate::intercompany_issued::{
    an_ordinary_customer, change, draft, issue, line, meanwhile_cancelled, north, run, south,
};

/// The bill of an invoice, with the figures it stores.
#[derive(Debug, Clone, PartialEq, Deserialize, SurrealValue)]
struct Stored {
    id: String,
    company: String,
    state: String,
    version: i64,
    net: Option<Decimal>,
    vat: Option<Decimal>,
    withheld: Option<Decimal>,
    rounding: Option<Decimal>,
    payable: Option<Decimal>,
}

async fn stored(world: &World, source: &str) -> Result<Vec<Stored>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(company) AS company, state, version,
                 net, vat, withheld, rounding, payable
             FROM intercompany_bill WHERE source = $source",
        )
        .bind(("source", source.to_string()))
        .await?;
    response.take(0).map_err(Into::into)
}

async fn the_bill(world: &World, source: &str) -> Result<Stored> {
    let mut found = stored(world, source).await?;
    assert_eq!(found.len(), 1, "one bill: {found:?}");
    Ok(found.remove(0))
}

/// One side of the same invoice in the books, in the workspace's currency.
#[derive(Debug, Default, PartialEq)]
struct Side {
    total: Decimal,
    vat: Decimal,
    rounding: Decimal,
}

/// What the seller posts of this invoice: the receivable, the VAT and the
/// rounding.
async fn sold(world: &World, invoice: &str) -> Result<Side> {
    let mut side = Side::default();
    for document in
        xlarge_module_invoice::published::to_post(&world.handle, "Europe/Istanbul").await?
    {
        if document.document == format!("invoice:{invoice}") {
            side.total += document.gross - document.withheld;
            side.vat += document.vat;
        }
        if document.document == format!("rounding:{invoice}") {
            let signed = if document.profile == "sale.rounding.up" {
                document.gross
            } else {
                -document.gross
            };
            side.total += signed;
            side.rounding += signed;
        }
    }
    Ok(side)
}

/// The events the buyer's bill told the books: each one's kind and amount.
async fn told(world: &World, bill: &str) -> Result<Vec<(String, Decimal)>> {
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'
                 AND string::contains(payload.document, $bill)",
        )
        .bind(("bill", bill.to_string()))
        .await?;
    let due: Vec<serde_json::Value> = response.take(0)?;
    Ok(due
        .iter()
        .map(|one| {
            assert_eq!(one["company"], json!("south"));
            (
                one["kind"].as_str().expect("a kind").to_string(),
                d(one["amount"].as_str().expect("an amount")),
            )
        })
        .collect())
}

/// What the buyer posts of this invoice.
async fn bought(world: &World, bill: &str) -> Result<Side> {
    let mut side = Side::default();
    for (kind, amount) in told(world, bill).await? {
        let signed = if kind == "supplier.rounding.down" {
            -amount
        } else {
            amount
        };
        side.total += signed;
        match kind.as_str() {
            "supplier.vat" => side.vat += signed,
            "supplier.rounding.up" | "supplier.rounding.down" => side.rounding += signed,
            "receipt.stock" | "dropship.cost" => {}
            other => panic!("{other} is not a bill's"),
        }
    }
    Ok(side)
}

/// Post the bill of this issued invoice as it is.
async fn post(world: &World, source: &str) -> Result<intercompany::Bill> {
    let bill = the_bill(world, source).await?;
    intercompany::post(
        &world.owner,
        At {
            id: bill.id,
            version: bill.version,
        },
    )
    .await
}

async fn policy(world: &World, included: bool, rounded: &str) -> Result<()> {
    tax_engine::set_policy(
        &world.owner,
        tax_engine::PolicyChange {
            price_included: included,
            rounding: rounded.into(),
        },
    )
    .await
    .map(|_| ())
}

async fn cash_step(world: &World, step: Option<&str>) -> Result<()> {
    rounding::set(
        &world.owner,
        serde_json::from_value(json!({
            "enabled": step.is_some(), "step": step.unwrap_or("0.01"), "account": "679",
        }))
        .expect("a setting"),
    )
    .await
    .map(|_| ())
}

/// A fiscal position that keeps 20% VAT and names this code.
async fn position(world: &World, code: &str) -> Result<String> {
    let made = fiscal::save(
        &world.handle,
        serde_json::from_value(json!({ "name": code, "exemptionCode": code })).expect("one"),
    )
    .await?;
    fiscal::map_tax(
        &world.handle,
        serde_json::from_value(json!({
            "position": made.id, "fromCode": "KDV20", "toCode": "KDV20", "exemptionCode": code,
        }))
        .expect("a map"),
    )
    .await?;
    Ok(made.id)
}

async fn south_is_at(world: &World, position: Option<&str>) -> Result<()> {
    let partner = south(world).await?;
    let now = papers::partner_fiscal(&world.handle, &partner).await?;
    papers::set_partner_fiscal(
        &world.owner,
        serde_json::from_value(json!({
            "id": partner, "version": now.version, "fiscalPosition": position,
        }))
        .expect("a change"),
    )
    .await
    .map(|_| ())
}

/// Prices that include the VAT: the VAT is not added a second time.
#[tokio::test]
async fn a_price_with_its_vat_is_not_taxed_again() -> Result<()> {
    let world = ready().await?;
    policy(&world, true, "line").await?;
    let (id, _) = draft(&world).await?;
    let issued = issue(&world, &id).await?;
    assert_eq!(
        (issued.net, issued.vat, issued.gross),
        (d("120.00"), d("24.00"), d("144.00"))
    );
    post(&world, &id).await?;
    let bill = the_bill(&world, &id).await?;
    let theirs = bought(&world, &bill.id).await?;
    assert_eq!(theirs.total, d("144.00"), "what the buyer owes");
    assert_eq!(theirs.vat, d("24.00"));
    assert_eq!(sold(&world, &id).await?, theirs);
    assert_eq!(bill.net, Some(d("120")));
    assert_eq!(bill.vat, Some(d("24")));
    assert_eq!(bill.payable, Some(d("144")));
    Ok(())
}

/// Code 555 with a cash step of one lira, through both ledgers: 144.00 net,
/// 28.80 VAT and 0.20 rounding are 173.00 on 120 and on 320.
#[tokio::test]
async fn a_cash_total_is_owed_with_its_rounding() -> Result<()> {
    let world = ready().await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "accounting", None, None).await?;
    xlarge_module_accounting::migrate(&world.handle).await?;
    xlarge_module_accounting::extend(&world.handle).await?;
    xlarge_module_accounting::ledger::seed(&world.handle).await?;
    xlarge_module_accounting::posting::seed(&world.handle).await?;
    let asset = position(&world, "555").await?;
    south_is_at(&world, Some(&asset)).await?;
    cash_step(&world, Some("1.00")).await?;
    let (id, _) = draft(&world).await?;
    let issued = issue(&world, &id).await?;
    assert_eq!(issued.lines[0].row.exemption_code.as_deref(), Some("555"));
    assert_eq!(issued.row.rounding, d("0.20"));
    assert_eq!(issued.gross, d("173.00"));
    post(&world, &id).await?;
    let bill = the_bill(&world, &id).await?;
    let theirs = bought(&world, &bill.id).await?;
    assert_eq!(theirs.total, d("173.00"), "what the buyer owes");
    assert_eq!((theirs.vat, theirs.rounding), (d("28.80"), d("0.20")));
    assert_eq!(sold(&world, &id).await?, theirs);

    post_due(&world).await?;
    let mut owed = Decimal::ZERO;
    for document in ["invoice", "rounding"] {
        for (account, debit, credit, _) in
            lines_of(&world.handle, &format!("{document}:{id}")).await?
        {
            if account == "120" {
                owed += debit - credit;
            }
        }
    }
    let mut owing = Decimal::ZERO;
    let mut own = Decimal::ZERO;
    for part in [":cost", ":rounding", ""] {
        let document = format!("supplier_invoice:{}{part}", bill.id);
        for (account, debit, credit, partner) in lines_of(&world.handle, &document).await? {
            match account.as_str() {
                "320" => {
                    assert!(partner.is_some(), "{document} names the supplier");
                    owing += credit - debit;
                }
                "679" => own += debit - credit,
                _ => {}
            }
        }
    }
    assert_eq!((owed, owing), (d("173.00"), d("173.00")));
    assert_eq!(own, d("0.20"), "the rounding is on its own account");
    Ok(())
}

/// The same with the cash step down: one line of 10.13 is 12.16 with its VAT
/// and 12.00 to pay, and the VAT stays 2.03.
#[tokio::test]
async fn a_rounding_down_is_apart_from_the_cost_and_the_vat() -> Result<()> {
    let world = ready().await?;
    let asset = position(&world, "555").await?;
    south_is_at(&world, Some(&asset)).await?;
    cash_step(&world, Some("1.00")).await?;
    let (id, _) = draft(&world).await?;
    run(
        &world.handle,
        "DELETE invoice_line WHERE invoice = type::record('invoice', $id) AND position = 2;
         UPDATE invoice_line SET qty = 1dec, unit_price = 10.13dec, discount = 0dec
             WHERE invoice = type::record('invoice', $id);",
        &id,
    )
    .await?;
    let issued = issue(&world, &id).await?;
    assert_eq!(issued.gross, d("12.00"));
    post(&world, &id).await?;
    let bill = the_bill(&world, &id).await?;
    let mut told = told(&world, &bill.id).await?;
    told.sort();
    let expected = [
        ("dropship.cost", "10.13"),
        ("supplier.rounding.down", "0.16"),
        ("supplier.vat", "2.03"),
    ]
    .map(|(kind, amount)| (kind.to_string(), d(amount)));
    assert_eq!(told, expected);
    let theirs = bought(&world, &bill.id).await?;
    assert_eq!((theirs.total, theirs.rounding), (d("12.00"), d("-0.16")));
    assert_eq!(sold(&world, &id).await?, theirs);
    Ok(())
}

/// One way an invoice can come to its figures.
struct Setting {
    name: &'static str,
    /// The price includes the VAT.
    included: bool,
    /// `line` or `total`.
    rounded: &'static str,
    step: Option<&'static str>,
    code_555: bool,
    currency: Option<&'static str>,
    /// Run on the draft's lines before it is issued.
    lines: &'static str,
    /// What the seller is owed, in the invoice's currency.
    owed: &'static str,
}

const PLAIN: Setting = Setting {
    name: "a price without VAT, rounded by line",
    included: false,
    rounded: "line",
    step: None,
    code_555: false,
    currency: None,
    lines: "",
    owed: "172.80",
};

/// Three lines of 0.33, whose VAT is 0.21 by line and 0.20 by document.
const THIRDS: &str = "
    UPDATE invoice_line SET qty = 1dec, unit_price = 0.33dec, discount = 0dec
        WHERE invoice = type::record('invoice', $id);
    CREATE invoice_line SET invoice = type::record('invoice', $id), position = 3,
        description = 'Third', qty = 1dec, unit_price = 0.33dec, discount = 0dec,
        vat_code = 'KDV20', vat_rate = 20dec;";

/// Two lines of 10.125, each 10.13 with 2.03 of VAT.
const DINARS: &str = "
    UPDATE invoice_line SET qty = 1dec, unit_price = 10.125dec, discount = 0dec
        WHERE invoice = type::record('invoice', $id);";

/// The first line is goods, the second a charge beside them.
const GOODS_AND_FREIGHT: &str = "
    UPDATE invoice_line SET description = 'Acid', unit_price = 33.33dec,
        product = (SELECT VALUE id FROM product WHERE sku = 'ACID')[0]
        WHERE invoice = type::record('invoice', $id) AND position = 1;
    UPDATE invoice_line SET description = 'Freight', qty = 1dec, discount = 0dec
        WHERE invoice = type::record('invoice', $id) AND position = 2;";

const SETTINGS: &[Setting] = &[
    PLAIN,
    Setting {
        name: "a price with VAT, rounded by line",
        included: true,
        owed: "144.00",
        ..PLAIN
    },
    Setting {
        name: "rounded by line, thirds",
        lines: THIRDS,
        owed: "1.20",
        ..PLAIN
    },
    Setting {
        name: "rounded by document",
        rounded: "total",
        lines: THIRDS,
        owed: "1.19",
        ..PLAIN
    },
    Setting {
        name: "a price with VAT, rounded by document",
        included: true,
        rounded: "total",
        lines: THIRDS,
        // Net 0.825 and VAT 0.165, each rounded half up once.
        owed: "1.00",
        ..PLAIN
    },
    Setting {
        name: "a discount of the document",
        lines: "UPDATE invoice_line SET loyalty_discount = 1001
                    WHERE invoice = type::record('invoice', $id) AND position = 1;",
        owed: "162.79",
        ..PLAIN
    },
    Setting {
        name: "goods and an extra charge",
        lines: GOODS_AND_FREIGHT,
        owed: "107.99",
        ..PLAIN
    },
    Setting {
        name: "goods and an extra charge, prices with VAT",
        included: true,
        lines: GOODS_AND_FREIGHT,
        owed: "89.99",
        ..PLAIN
    },
    Setting {
        name: "a VAT that is a formula",
        lines: "UPDATE invoice_line SET vat_formula = 'quantity * 1.005'
                    WHERE invoice = type::record('invoice', $id) AND position = 1;",
        owed: "156.81",
        ..PLAIN
    },
    Setting {
        name: "an advance taken off",
        lines: "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 3,
                    description = 'Advance', qty = 1dec, unit_price = -20dec, discount = 0dec,
                    vat_code = 'KDV20', vat_rate = 20dec, line_kind = 'down_payment',
                    signed_gross = -24dec;",
        owed: "148.80",
        ..PLAIN
    },
    Setting {
        name: "code 555, no cash step",
        code_555: true,
        ..PLAIN
    },
    Setting {
        name: "a cash step, up",
        step: Some("1.00"),
        code_555: true,
        owed: "173.00",
        ..PLAIN
    },
    Setting {
        name: "a cash step, down",
        step: Some("1.00"),
        code_555: true,
        lines: "UPDATE invoice_line SET qty = 1dec, unit_price = 53.5dec, discount = 0dec
                    WHERE invoice = type::record('invoice', $id) AND position = 2;",
        owed: "172.00",
        ..PLAIN
    },
    Setting {
        name: "a cash step without code 555",
        step: Some("0.50"),
        owed: "173.00",
        ..PLAIN
    },
    Setting {
        name: "a cash step, prices with VAT, rounded by document",
        included: true,
        rounded: "total",
        step: Some("0.10"),
        code_555: true,
        lines: GOODS_AND_FREIGHT,
        owed: "90.00",
        ..PLAIN
    },
    Setting {
        name: "dinars, whose third place the file does not print",
        currency: Some("KWD"),
        lines: DINARS,
        owed: "24.32",
        ..PLAIN
    },
    Setting {
        name: "dinars, a cash step",
        step: Some("1.00"),
        code_555: true,
        currency: Some("KWD"),
        lines: DINARS,
        owed: "24.00",
        ..PLAIN
    },
    Setting {
        name: "euros",
        currency: Some("EUR"),
        ..PLAIN
    },
    Setting {
        name: "euros, prices with VAT, a cash step",
        included: true,
        step: Some("1.00"),
        code_555: true,
        currency: Some("EUR"),
        lines: GOODS_AND_FREIGHT,
        owed: "90.00",
        ..PLAIN
    },
];

/// Dinars in use, at the rate both companies read.
async fn dinar_rate(world: &World, day: &str) -> Result<()> {
    run(
        &world.handle,
        &format!(
            "UPDATE currency SET in_use = true, version = version + 1 WHERE code = 'KWD';
             CREATE exchange_rate SET day = '{day}', rate = 40dec,
                 currency = (SELECT VALUE id FROM currency WHERE code = 'KWD')[0],
                 source = 'manual', entered_by = 'test';"
        ),
        "",
    )
    .await
}

/// An exchange rate the buyer's books read.
async fn euro_rate(world: &World, day: &str, rate: &str) -> Result<()> {
    run(
        &world.handle,
        &format!(
            "CREATE exchange_rate SET day = '{day}', rate = {rate}dec,
                 currency = (SELECT VALUE id FROM currency WHERE code = 'EUR')[0],
                 source = 'manual', entered_by = 'test';"
        ),
        "",
    )
    .await
}

async fn acid(world: &World) -> Result<()> {
    xlarge_module_products::actions::create(
        &world.handle,
        serde_json::from_value(json!({ "sku": "ACID", "name": "Sulphuric acid", "unit": "KG" }))
            .expect("a product"),
    )
    .await
    .map(|_| ())
}

/// Every setting that moves a figure when an invoice is issued: the seller's
/// receivable is the buyer's payable, and the VAT is the same.
#[tokio::test]
async fn whatever_worked_it_out_both_companies_post_the_same() -> Result<()> {
    let world = ready().await?;
    acid(&world).await?;
    euro_rate(&world, "2026-11-16", "40").await?;
    dinar_rate(&world, "2026-11-16").await?;
    let asset = position(&world, "555").await?;
    let mut wrong = Vec::new();
    for setting in SETTINGS {
        let name = setting.name;
        policy(&world, setting.included, setting.rounded).await?;
        cash_step(&world, setting.step).await?;
        south_is_at(&world, setting.code_555.then_some(asset.as_str())).await?;
        let (id, _) = draft(&world).await?;
        if let Some(currency) = setting.currency {
            change(&world, &id, json!({ "currency": currency })).await?;
        }
        if !setting.lines.is_empty() {
            run(&world.handle, setting.lines, &id).await?;
        }
        let issued = match issue(&world, &id).await {
            Ok(issued) => issued,
            Err(err) => {
                wrong.push(format!("{name}: not issued, {} {:?}", err.code, err.params));
                continue;
            }
        };
        if issued.gross - issued.withheld != d(setting.owed) {
            wrong.push(format!("{name}: issued at {}", issued.gross));
        }
        // The workspace's settings change afterwards; the bill does not.
        policy(&world, !setting.included, "line").await?;
        if let Err(err) = post(&world, &id).await {
            wrong.push(format!("{name}: not posted, {}", err.code));
            continue;
        }
        let bill = the_bill(&world, &id).await?;
        let (ours, theirs) = (sold(&world, &id).await?, bought(&world, &bill.id).await?);
        if ours != theirs {
            wrong.push(format!(
                "{name}: the seller posts {ours:?}, the buyer {theirs:?}"
            ));
        }
        let kept = [
            bill.net,
            bill.vat,
            bill.withheld,
            bill.rounding,
            bill.payable,
        ];
        let said = [
            issued.net,
            issued.vat,
            issued.withheld,
            issued.row.rounding,
            issued.gross - issued.withheld,
        ]
        .map(Some);
        if kept != said {
            wrong.push(format!(
                "{name}: the bill keeps {kept:?}, the invoice {said:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// The withheld part is the invoice's, with nothing worked out again. The bill
/// still waits for its account.
#[tokio::test]
async fn a_withheld_part_is_the_invoice_s() -> Result<()> {
    let world = ready().await?;
    policy(&world, true, "line").await?;
    let (id, _) = draft(&world).await?;
    line(&world, &id, "Advice", "1000", true).await?;
    let issued = issue(&world, &id).await?;
    let bill = the_bill(&world, &id).await?;
    assert_eq!(bill.withheld, Some(issued.withheld));
    assert_eq!(bill.payable, Some(issued.gross - issued.withheld));
    assert_eq!(bill.vat, Some(issued.vat));
    let read = intercompany::get(world.owner.handle(), &bill.id).await?;
    assert_eq!(read.withheld, issued.withheld);
    let err = post(&world, &id).await.expect_err("it has no account");
    assert_eq!(err.code, "purchase.intercompany_withholding");
    assert!(told(&world, &bill.id).await?.is_empty());
    Ok(())
}

/// A special base (801) is refused before the number, so there is no bill
/// that could carry it wrongly.
#[tokio::test]
async fn a_special_base_leaves_no_number_and_no_bill() -> Result<()> {
    let world = ready().await?;
    let special = position(&world, "801").await?;
    south_is_at(&world, Some(&special)).await?;
    let (id, _) = draft(&world).await?;
    let err = issue(&world, &id).await.expect_err("it has no file");
    assert_eq!(err.params.get("code").map(String::as_str), Some("801"));
    assert_eq!(invoices::get(&world.handle, &id).await?.row.number, None);
    assert!(stored(&world, &id).await?.is_empty());
    Ok(())
}

/// The buyer's goods, its cost and its VAT, in the workspace's currency.
async fn parts(world: &World, bill: &str) -> Result<[Decimal; 3]> {
    let told = told(world, bill).await?;
    let of = |kind: &str| told.iter().filter(|(k, _)| k == kind).map(|(_, a)| a).sum();
    Ok([of("receipt.stock"), of("dropship.cost"), of("supplier.vat")])
}

async fn issue_at(world: &World, id: &str, rate: &str) -> Result<Invoice> {
    let now = invoices::get(&world.handle, id).await?;
    invoices::issue(
        &world.owner,
        Issuing {
            id: id.to_string(),
            version: now.row.version,
            rate: Some(d(rate)),
        },
    )
    .await
}

/// At one rate the two companies' books of one invoice are the same to the
/// kurus. The VAT and the rounding are converted as the seller converts them,
/// and the goods and the cost take what is left of the total: a kurus that
/// their own roundings leave over is on the larger of the two.
#[tokio::test]
async fn at_one_rate_the_books_are_the_same() -> Result<()> {
    let world = ready().await?;
    acid(&world).await?;
    let mut left_over = 0;
    for (day, rate) in [
        ("2026-11-16", "41.123457"),
        ("2026-11-17", "39.98765"),
        ("2026-11-18", "40.555551"),
        ("2026-11-19", "38.123456"),
        ("2026-11-20", "42.000123"),
        ("2026-11-21", "40.333333"),
    ] {
        euro_rate(&world, day, rate).await?;
        world
            .db
            .set_clock(Clock::fixed(&format!("{day}T09:00:00Z")).expect("an instant"));
        let (id, _) = draft(&world).await?;
        change(&world, &id, json!({ "currency": "EUR" })).await?;
        run(&world.handle, GOODS_AND_FREIGHT, &id).await?;
        let issued = issue_at(&world, &id, rate).await?;
        post(&world, &id).await?;
        let bill = the_bill(&world, &id).await?;
        assert_eq!(bill.payable, Some(issued.gross));
        assert_eq!(
            sold(&world, &id).await?,
            bought(&world, &bill.id).await?,
            "{rate}"
        );
        let alone = |net: Decimal| xlarge_platform::money::Rounding::HalfUp.apply(net * d(rate), 2);
        let [goods, freight, _] = parts(&world, &bill.id).await?;
        assert_eq!(freight, alone(issued.lines[1].net), "{rate}: the smaller");
        left_over += i32::from(goods != alone(issued.lines[0].net));
    }
    assert!(left_over > 0, "no kurus was ever left over here");
    Ok(())
}

/// 12.00 dinars at 47.500001 are 570.00 lira on 120 and on 320: 96.43 of VAT,
/// 7.60 of rounding down, and 481.17 of cost, not the 481.18 of 10.13 alone.
#[tokio::test]
async fn dinars_rounded_to_cash_are_one_amount_in_both_books() -> Result<()> {
    let world = ready().await?;
    dinar_rate(&world, "2026-11-16").await?;
    run(
        &world.handle,
        "UPDATE exchange_rate SET rate = 47.500001dec;",
        "",
    )
    .await?;
    let asset = position(&world, "555").await?;
    south_is_at(&world, Some(&asset)).await?;
    cash_step(&world, Some("1.00")).await?;
    let (id, _) = draft(&world).await?;
    change(&world, &id, json!({ "currency": "KWD" })).await?;
    run(
        &world.handle,
        "DELETE invoice_line WHERE invoice = type::record('invoice', $id) AND position = 2;",
        &id,
    )
    .await?;
    run(&world.handle, DINARS, &id).await?;
    let issued = issue_at(&world, &id, "47.500001").await?;
    assert_eq!(issued.gross, d("12.00"));
    post(&world, &id).await?;
    let bill = the_bill(&world, &id).await?;
    let ours = sold(&world, &id).await?;
    assert_eq!(ours.total, d("570.00"));
    assert_eq!(bought(&world, &bill.id).await?, ours);
    assert_eq!(
        parts(&world, &bill.id).await?,
        [d("0"), d("481.17"), d("96.43")]
    );
    Ok(())
}

/// A bill as an earlier version wrote it, in South, with the two lines of
/// [`draft`] at these prices.
async fn earlier(
    world: &World,
    source: &str,
    days: (&str, &str),
    prices: (&str, &str),
    state: &str,
) -> Result<()> {
    run(
        &world.handle,
        &format!(
            "LET $bill = type::record('intercompany_bill', 'before' + $id);
             CREATE $bill SET
                 company = type::record('company', 'south'), source = $id,
                 supplier = (SELECT VALUE partner FROM type::record('company', 'the'))[0],
                 currency = 'TRY', issued_on = '{}', due_on = '{}', state = 'draft';
             CREATE intercompany_bill_line SET bill = $bill, position = 1,
                 qty = 2dec, unit_price = {}dec, vat_rate = 20dec, discount = 10dec;
             CREATE intercompany_bill_line SET bill = $bill, position = 2,
                 qty = 2dec, unit_price = {}dec, vat_rate = 20dec, discount = 10dec;
             UPDATE $bill SET state = '{state}', version = version + 1
                 WHERE '{state}' != 'draft';",
            days.0, days.1, prices.0, prices.1
        ),
        source,
    )
    .await
}

/// One somebody posted ahead of its invoice's number.
async fn posted_before(world: &World, source: &str, second: &str) -> Result<()> {
    earlier(
        world,
        source,
        ("2026-11-02", "2026-11-16"),
        ("50", second),
        "posted",
    )
    .await
}

/// Refused with the company's name, no number is taken and nothing moves.
async fn refused_for_south(world: &World, id: &str) -> Result<()> {
    let before = stored(world, id).await?;
    let err = issue(world, id)
        .await
        .expect_err("South posted another bill");
    assert_eq!(err.code, "purchase.intercompany_posted_otherwise");
    assert_eq!(err.params.get("company").map(String::as_str), Some("South"));
    let left = invoices::get(&world.handle, id).await?.row;
    assert_eq!((left.state.as_str(), left.number), ("draft", None));
    assert_eq!(stored(world, id).await?, before);
    Ok(())
}

/// South has posted the bill, and the customer is North now.
#[tokio::test]
async fn a_bill_another_company_posted_stops_the_issue() -> Result<()> {
    let world = ready().await?;
    let north = north(&world).await?;
    let (id, _) = draft(&world).await?;
    posted_before(&world, &id, "30").await?;
    change(&world, &id, json!({ "partner": north })).await?;
    refused_for_south(&world, &id).await?;
    // Somebody who is no company at all is another customer too.
    let customer = an_ordinary_customer(&world).await?;
    change(&world, &id, json!({ "partner": customer })).await?;
    refused_for_south(&world, &id).await?;
    // The next invoice takes the first number.
    let (next, _) = draft(&world).await?;
    let next = issue(&world, &next).await?;
    assert_eq!(next.row.number.as_deref(), Some("EAR2026000000001"));
    Ok(())
}

/// The company is the same and the figures are not, by a line or by a setting.
#[tokio::test]
async fn a_bill_posted_with_other_figures_stops_the_issue() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    posted_before(&world, &id, "31").await?;
    refused_for_south(&world, &id).await?;

    let (id, _) = draft(&world).await?;
    posted_before(&world, &id, "30").await?;
    cash_step(&world, Some("1.00")).await?;
    refused_for_south(&world, &id).await?;
    cash_step(&world, None).await?;
    policy(&world, true, "line").await?;
    refused_for_south(&world, &id).await?;

    // The same bill lets it be issued, and stays as it was posted.
    policy(&world, false, "line").await?;
    let before = stored(&world, &id).await?;
    let issued = issue(&world, &id).await?;
    assert_eq!(issued.row.state, "issued");
    assert_eq!(
        issued.intercompany_warning.as_deref(),
        Some("purchase.intercompany_posted")
    );
    assert_eq!(stored(&world, &id).await?, before);
    Ok(())
}

/// The daily job leaves such a draft with the reason, and does not count it.
#[tokio::test]
async fn the_daily_job_leaves_a_draft_another_company_has_posted() -> Result<()> {
    let world = ready().await?;
    let north = north(&world).await?;
    let (stuck, _) = draft(&world).await?;
    posted_before(&world, &stuck, "30").await?;
    change(&world, &stuck, json!({ "partner": north })).await?;
    let (fine, _) = draft(&world).await?;
    for id in [&stuck, &fine] {
        run(
            &world.handle,
            "UPDATE type::record('invoice', $id) SET auto_post = 'at_date',
                 post_on = '2026-11-16', version = version + 1;",
            id,
        )
        .await?;
    }
    run(
        &world.handle,
        "UPDATE partner SET auto_post = true, version = version + 1;",
        "",
    )
    .await?;
    assert_eq!(invoices::autopost_due(&world.owner).await?, 1);
    let left = invoices::get(&world.handle, &stuck).await?.row;
    assert_eq!((left.state.as_str(), left.number), ("draft", None));
    assert_eq!(
        left.post_refused.as_deref(),
        Some("purchase.intercompany_posted_otherwise")
    );
    let params = left.post_refused_params.expect("what it was refused with");
    assert_eq!(params.get("company").map(String::as_str), Some("South"));
    let issued = invoices::get(&world.handle, &fine).await?.row;
    assert_eq!(issued.state, "issued");
    Ok(())
}

async fn cancel(world: &World, id: &str) -> Result<Invoice> {
    let now = invoices::get(&world.handle, id).await?;
    invoices::cancel(
        &world.owner,
        xlarge_module_invoice::model::At {
            id: id.to_string(),
            version: now.row.version,
        },
    )
    .await
}

/// A cancel that is refused leaves the invoice issued and its bill a draft.
#[tokio::test]
async fn a_refused_cancel_leaves_the_bill() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    issue(&world, &id).await?;
    let before = the_bill(&world, &id).await?;
    meanwhile_cancelled(
        &id,
        "UPDATE type::record('invoice', $id) SET version = version + 1;",
    );
    let err = cancel(&world, &id).await.expect_err("it moved meanwhile");
    assert_eq!(err.code, "invoice.stale");
    let left = invoices::get(&world.handle, &id).await?;
    assert_eq!(left.row.state, "issued");
    assert_eq!(the_bill(&world, &id).await?, before);

    // Asked again, both go.
    let cancelled = cancel(&world, &id).await?;
    assert_eq!(cancelled.row.state, "cancelled");
    assert!(cancelled.intercompany_warning.is_none());
    assert_eq!(the_bill(&world, &id).await?.state, "cancelled");
    Ok(())
}

/// The buyer posts the bill while its invoice is being cancelled: nothing is
/// cancelled, and the next try says the bill is posted.
#[tokio::test]
async fn a_bill_posted_during_the_cancel_is_said() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    issue(&world, &id).await?;
    let before = the_bill(&world, &id).await?;
    // The first read sees a draft; the buyer posts before the write.
    meanwhile_cancelled(
        &id,
        "UPDATE intercompany_bill SET state = 'posted', version = version + 1
             WHERE source = $id AND state = 'draft';",
    );
    let err = cancel(&world, &id)
        .await
        .expect_err("it was posted meanwhile");
    assert_eq!(err.code, "purchase.stale");
    let left = invoices::get(&world.handle, &id).await?;
    assert_eq!(left.row.state, "issued");
    let bill = the_bill(&world, &id).await?;
    assert_eq!(
        (bill.state.as_str(), bill.version),
        ("posted", before.version + 1)
    );
    let cancelled = cancel(&world, &id).await?;
    assert_eq!(
        cancelled.intercompany_warning.as_deref(),
        Some("purchase.intercompany_posted")
    );
    assert_eq!(the_bill(&world, &id).await?, bill);
    Ok(())
}

/// The schema as version 28 or 29 had it before the bill kept figures, on a
/// workspace that already carries today's.
async fn back_to(world: &World, version: u32) -> Result<()> {
    let begins = "-- The figures of the issued invoice";
    let ends = "-- The end of the figures.\n";
    let mut old = String::new();
    let mut rest = xlarge_module_purchase::SCHEMA;
    let mut cut = 0;
    while let Some(from) = rest.find(begins) {
        old.push_str(&rest[..from]);
        let after = &rest[from..];
        rest = &after[after.find(ends).expect("the end of the figures") + ends.len()..];
        cut += 1;
    }
    old.push_str(rest);
    assert_eq!(cut, 2, "the bill's figures and its line's");
    if version == 28 {
        let kept = "WHEN ($event = \"DELETE\" AND $before.state = 'posted') OR ($event";
        assert!(old.contains(kept));
        old = old.replace(kept, "WHEN $event = \"DELETE\" OR ($event");
    }
    run(
        &world.handle,
        "DELETE _schema_version WHERE module = 'purchase';
         REMOVE EVENT intercompany_bill_figures ON intercompany_bill;
         REMOVE EVENT intercompany_bill_line_figures ON intercompany_bill_line;
         REMOVE FIELD net ON intercompany_bill;
         REMOVE FIELD vat ON intercompany_bill;
         REMOVE FIELD withheld ON intercompany_bill;
         REMOVE FIELD rounding ON intercompany_bill;
         REMOVE FIELD rounding_account ON intercompany_bill;
         REMOVE FIELD payable ON intercompany_bill;
         REMOVE FIELD net ON intercompany_bill_line;
         REMOVE FIELD vat ON intercompany_bill_line;
         REMOVE FIELD withheld ON intercompany_bill_line;",
        "",
    )
    .await?;
    assert!(
        schema::one_shot(schema::apply(&world.handle, "purchase", version, &old)).await?,
        "version {version} is applied"
    );
    Ok(())
}

/// Every bill and every line as they are in the database.
async fn everything(world: &World) -> Result<String> {
    let mut response = world
        .handle
        .conn()
        .query(
            "RETURN <string> (SELECT * FROM intercompany_bill ORDER BY id);
             RETURN <string> (SELECT * FROM intercompany_bill_line ORDER BY id);",
        )
        .await?;
    let bills: Option<String> = response.take(0)?;
    let lines: Option<String> = response.take(1)?;
    Ok(format!("{bills:?}\n{lines:?}"))
}

/// A boot: the schema, and what is given again every time.
async fn upgrade(world: &World) -> Result<()> {
    schema::one_shot(xlarge_module_purchase::migrate(&world.handle)).await?;
    xlarge_module_purchase::seed(&world.handle).await?;
    Ok(())
}

/// The README's second query: posted bills whose sums are not the invoice's.
async fn posted_with_other_sums(world: &World) -> Result<Vec<serde_json::Value>> {
    let query = include_str!("../README.md")
        .split("```surql")
        .nth(2)
        .and_then(|rest| rest.split("```").next())
        .expect("the README's second query");
    let mut response = world.handle.conn().query(query).await?.check()?;
    response.take(0).map_err(Into::into)
}

/// The lines of an issued invoice as a version left them that kept no figures.
async fn lost(world: &World, invoice: &str) -> Result<()> {
    run(
        &world.handle,
        "REMOVE EVENT IF EXISTS invoice_line_only_on_a_draft ON invoice_line;
         UPDATE invoice_line UNSET issued_net, issued_vat, issued_withheld
             WHERE invoice = type::record('invoice', $id);",
        invoice,
    )
    .await
}

/// An invoice whose figures cannot be established, because what its screen
/// works out now is not what its own books took at issue: nothing is guessed.
/// The bill is not posted, stays a draft and says why. Once they can be, it
/// takes them.
#[tokio::test]
async fn a_bill_without_its_invoice_s_figures_is_not_posted() -> Result<()> {
    let world = ready().await?;
    policy(&world, true, "line").await?;
    let (id, _) = draft(&world).await?;
    issue(&world, &id).await?;
    run(
        &world.handle,
        "DELETE intercompany_bill_line; DELETE intercompany_bill;",
        "",
    )
    .await?;
    let days = ("2026-11-16", "2026-11-30");
    earlier(&world, &id, days, ("50", "30"), "draft").await?;
    lost(&world, &id).await?;
    policy(&world, false, "line").await?;
    for _ in 0..2 {
        upgrade(&world).await?;
        let bill = the_bill(&world, &id).await?;
        assert_eq!((bill.version, bill.net), (1, None), "nothing is guessed");
        let err = post(&world, &id).await.expect_err("no figures");
        assert_eq!(err.code, "purchase.intercompany_no_figures");
        assert_eq!(the_bill(&world, &id).await?, bill);
        assert!(told(&world, &bill.id).await?.is_empty());
        let read = json!(intercompany::get(world.owner.handle(), &bill.id).await?);
        assert_eq!(read["state"], json!("draft"));
        assert_eq!(read["warning"], json!("purchase.intercompany_no_figures"));
    }
    policy(&world, true, "line").await?;
    upgrade(&world).await?;
    post(&world, &id).await?;
    let theirs = bought(&world, &format!("before{id}")).await?;
    assert_eq!((theirs.total, theirs.vat), (d("144.00"), d("24.00")));
    Ok(())
}

/// The bill an earlier version left for this issued invoice, whose lines kept
/// nothing; `books` is whether it stored what its own books took.
async fn left_behind(world: &World, id: &str, books: bool) -> Result<()> {
    run(
        &world.handle,
        "DELETE intercompany_bill_line; DELETE intercompany_bill;",
        "",
    )
    .await?;
    earlier(
        world,
        id,
        ("2026-11-16", "2026-11-30"),
        ("50", "30"),
        "draft",
    )
    .await?;
    if !books {
        run(
            &world.handle,
            "OPTION IMPORT;
             UPDATE type::record('invoice', $id) SET
                 base_net = NONE, base_vat = NONE, base_owed = NONE;",
            id,
        )
        .await?;
    }
    lost(world, id).await
}

/// A line of one, with half its 20% VAT withheld.
async fn half_withheld(world: &World, id: &str, name: &str, price: &str) -> Result<()> {
    invoices::add_line(
        &world.owner,
        xlarge_module_invoice::model::NewLine {
            id: id.to_string(),
            product: None,
            description: Some(name.into()),
            qty: d("1"),
            unit: None,
            unit_price: d(price),
            discount: None,
            vat_code: "KDV20".into(),
            withholding_code: Some("604".into()),
        },
    )
    .await?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Deserialize, SurrealValue)]
struct Books {
    base_net: Option<i64>,
    base_vat: Option<i64>,
    base_owed: Option<i64>,
}

/// What the invoice stored at issue of what its own books took.
async fn books(world: &World, id: &str) -> Result<Books> {
    let mut response = world
        .handle
        .conn()
        .query("SELECT base_net, base_vat, base_owed FROM type::record('invoice', $id)")
        .bind(("id", id.to_string()))
        .await?;
    let found: Option<Books> = response.take(0)?;
    Ok(found.expect("the invoice"))
}

/// The bill stays a draft without figures, says why and is not posted.
async fn gives_none(world: &World, id: &str, when: &str) -> Result<()> {
    upgrade(world).await?;
    let bill = the_bill(world, id).await?;
    assert_eq!(
        (bill.state.as_str(), bill.version, bill.net, bill.payable),
        ("draft", 1, None, None),
        "{when}"
    );
    let read = json!(intercompany::get(world.owner.handle(), &bill.id).await?);
    assert_eq!(read["warning"], json!("purchase.intercompany_no_figures"));
    let err = post(world, id).await.expect_err("no proven figures");
    assert_eq!(err.code, "purchase.intercompany_no_figures", "{when}");
    assert_eq!(the_bill(world, id).await?, bill);
    assert!(told(world, &bill.id).await?.is_empty());
    Ok(())
}

/// None before the invoice's own upgrade, none after it, and none when the
/// lines hold today's figures all the same. The upgrade fills the lines of an
/// invoice that stored nothing, and leaves one alone whose amounts say otherwise.
async fn gives_no_figures(world: &World, id: &str) -> Result<()> {
    // As in a workspace the invoice's upgrade has not been to.
    run(&world.handle, "DELETE invoice_figures_backfill;", "").await?;
    gives_none(world, id, "before the backfill").await?;
    let stored = books(world, id).await?;
    let filled = u32::from(stored.base_net.is_none());
    assert_eq!(invoices::backfill_figures(&world.handle).await?, filled);
    gives_none(world, id, "after the backfill").await?;
    assert_eq!(invoices::backfill_figures(&world.handle).await?, 0, "once");
    if filled == 0 {
        run(
            &world.handle,
            "DELETE invoice_figures_backfill;
             OPTION IMPORT;
             UPDATE type::record('invoice', $id) SET
                 base_net = NONE, base_vat = NONE, base_owed = NONE;",
            id,
        )
        .await?;
        assert_eq!(invoices::backfill_figures(&world.handle).await?, 1);
        world
            .handle
            .conn()
            .query(
                "OPTION IMPORT;
                 UPDATE type::record('invoice', $id) SET base_net = $books.base_net,
                     base_vat = $books.base_vat, base_owed = $books.base_owed;",
            )
            .bind(("id", id.to_string()))
            .bind(("books", stored.clone()))
            .await?
            .check()?;
        assert_eq!(books(world, id).await?, stored);
        gives_none(world, id, "with the lines filled").await?;
    }
    Ok(())
}

/// What the seller's invoice asks for once the upgrade has run under another
/// setting, then once the one it was issued with is back, and how many invoices
/// the upgrade wrote. `forgotten` clears what the invoice stored at issue.
async fn asked_after_the_backfill(
    (inside, withheld): (bool, bool),
    changed: &str,
    forgotten: &str,
) -> Result<(u32, Decimal, Decimal)> {
    let world = ready().await?;
    policy(&world, inside, "line").await?;
    let (id, _) = draft(&world).await?;
    if withheld {
        half_withheld(&world, &id, "Advice", "1000.04").await?;
    }
    issue(&world, &id).await?;
    let asked = d(if withheld { "1272.84" } else { "144.00" });
    assert_eq!(invoices::get(&world.handle, &id).await?.open, asked);
    lost(&world, &id).await?;
    if !forgotten.is_empty() {
        let body = format!("OPTION IMPORT; UPDATE type::record('invoice', $id) SET {forgotten};");
        run(&world.handle, &body, &id).await?;
    }
    run(&world.handle, "DELETE invoice_figures_backfill;", "").await?;
    policy(&world, false, changed).await?;
    let written = invoices::backfill_figures(&world.handle).await?;
    assert_eq!(invoices::backfill_figures(&world.handle).await?, 0, "once");
    let then = invoices::get(&world.handle, &id).await?.open;
    policy(&world, inside, "line").await?;
    let back = invoices::get(&world.handle, &id).await?.open;
    Ok((written, then, back))
}

/// The upgrade writes nothing the invoice's own stored amounts contradict, all
/// three of them or those that are there: the line reads as before, and once
/// the setting is back the customer owes what they owed.
#[tokio::test]
async fn the_backfill_writes_nothing_the_stored_amounts_contradict() -> Result<()> {
    let included = (true, false);
    let withheld = (false, true);
    let mut seen = Vec::new();
    for (sale, changed, forgotten) in [
        (included, "line", ""),
        (withheld, "total", ""),
        (included, "line", "base_owed = NONE"),
    ] {
        seen.push(asked_after_the_backfill(sale, changed, forgotten).await?);
    }
    assert_eq!(
        seen,
        [
            (0, d("172.80"), d("144.00")),
            (0, d("1272.85"), d("1272.84")),
            (0, d("172.80"), d("144.00")),
        ]
    );
    Ok(())
}

/// What agrees is written, and so is an invoice that stored nothing, as it
/// always was: there is nothing to compare it with.
#[tokio::test]
async fn the_backfill_writes_what_nothing_contradicts() -> Result<()> {
    let nothing = "base_net = NONE, base_vat = NONE, base_owed = NONE";
    for forgotten in ["", "base_owed = NONE", nothing] {
        let same = asked_after_the_backfill((false, true), "line", forgotten).await?;
        assert_eq!(same, (1, d("1272.84"), d("1272.84")), "{forgotten}");
    }
    let old = asked_after_the_backfill((true, false), "line", nothing).await?;
    assert_eq!(old, (1, d("172.80"), d("172.80")));
    Ok(())
}

/// An invoice older than the amounts its books took proves nothing. It was
/// 144.00 with the VAT inside, and its screen says 172.80 once prices are
/// without VAT: neither that nor what the upgrade then keeps goes on the bill.
#[tokio::test]
async fn an_invoice_that_proves_nothing_gives_no_figures() -> Result<()> {
    let world = ready().await?;
    policy(&world, true, "line").await?;
    let (id, _) = draft(&world).await?;
    assert_eq!(issue(&world, &id).await?.gross, d("144.00"));
    left_behind(&world, &id, false).await?;
    policy(&world, false, "line").await?;
    let shown = invoices::get(&world.handle, &id).await?;
    assert_eq!(shown.gross, d("172.80"), "what the screen says now");
    gives_no_figures(&world, &id).await
}

/// The same with the amounts stored: its books took 144.00 and its screen says
/// 172.80, also on lines an earlier version filled by the setting of today.
#[tokio::test]
async fn lines_filled_by_another_setting_give_no_figures() -> Result<()> {
    let world = ready().await?;
    policy(&world, true, "line").await?;
    let (id, _) = draft(&world).await?;
    assert_eq!(issue(&world, &id).await?.gross, d("144.00"));
    left_behind(&world, &id, true).await?;
    policy(&world, false, "line").await?;
    gives_no_figures(&world, &id).await
}

/// Two lines of 1,000.05 with code 604: rounded per line 200.02 is withheld and
/// 2,200.10 owed, per document 200.01 and 2,200.11. The net and the VAT are the
/// same, so only what is owed tells.
#[tokio::test]
async fn a_withheld_part_that_moved_gives_no_figures() -> Result<()> {
    let world = ready().await?;
    policy(&world, false, "line").await?;
    let (id, small) = draft(&world).await?;
    for name in ["Advice", "More advice"] {
        half_withheld(&world, &id, name, "1000.05").await?;
    }
    for line in small {
        invoices::remove_line(&world.owner, &line).await?;
    }
    let issued = issue(&world, &id).await?;
    assert_eq!(
        (issued.net, issued.vat, issued.withheld),
        (d("2000.10"), d("400.02"), d("200.02"))
    );
    left_behind(&world, &id, true).await?;

    // The setting it was issued with proves the figures.
    let kept = the_bill(&world, &id).await?;
    policy(&world, false, "total").await?;
    let shown = invoices::get(&world.handle, &id).await?;
    assert_eq!((shown.net, shown.vat), (issued.net, issued.vat));
    assert_eq!(shown.withheld, d("200.01"));
    upgrade(&world).await?;
    assert_eq!(the_bill(&world, &id).await?, kept);
    policy(&world, false, "line").await?;
    upgrade(&world).await?;
    assert_eq!(the_bill(&world, &id).await?.payable, Some(d("2200.1")));

    left_behind(&world, &id, true).await?;
    policy(&world, false, "total").await?;
    gives_no_figures(&world, &id).await
}

/// Two lines without withholding and one of 1,000.04 with half of it: 100.01 is
/// withheld and 1,272.84 owed per line, 100.00 and 1,272.85 per document.
#[tokio::test]
async fn one_withheld_line_among_others_is_proven_too() -> Result<()> {
    let world = ready().await?;
    policy(&world, false, "line").await?;
    let (id, _) = draft(&world).await?;
    half_withheld(&world, &id, "Advice", "1000.04").await?;
    let issued = issue(&world, &id).await?;
    assert_eq!(
        (issued.net, issued.vat, issued.withheld),
        (d("1144.04"), d("228.81"), d("100.01"))
    );
    left_behind(&world, &id, true).await?;
    upgrade(&world).await?;
    assert_eq!(the_bill(&world, &id).await?.payable, Some(d("1272.84")));

    left_behind(&world, &id, true).await?;
    policy(&world, false, "total").await?;
    let shown = invoices::get(&world.handle, &id).await?;
    assert_eq!(
        (shown.net, shown.vat, shown.withheld),
        (d("1144.04"), d("228.81"), d("100.00"))
    );
    gives_no_figures(&world, &id).await
}

/// Price notes on the invoice, and what is closed beside the one that ends a
/// line, are not the invoice's own figures: what proves those stays what it
/// was, and the bill takes the invoice as it was issued.
#[tokio::test]
async fn a_withheld_price_note_and_its_closing_change_no_proof() -> Result<()> {
    let world = ready().await?;
    policy(&world, false, "total").await?;
    let (id, _) = draft(&world).await?;
    half_withheld(&world, &id, "Advice", "1000").await?;
    // Of these four the last has the invoice's rounded VAT, more than a note's
    // file may say on its net.
    for name in ["First", "Second", "Third", "Fourth"] {
        half_withheld(&world, &id, name, "0.02").await?;
    }
    let issued = issue(&world, &id).await?;
    let took = books(&world, &id).await?;
    let seller = sold(&world, &id).await?;
    for (debiting, position, net) in [
        (false, 3, "250"),
        (true, 3, "100"),
        (false, 7, "0.02"),
        (false, 3, "750"),
    ] {
        let note = notes::NewNote {
            invoice: id.clone(),
            lines: vec![notes::NewNoteLine {
                position,
                net: d(net),
            }],
            note: None,
            day: None,
            credit_note: None,
            id: None,
        };
        if debiting {
            notes::debit_note(&world.owner, note).await?;
        } else {
            notes::credit_note(&world.owner, note).await?;
        }
    }
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE array::len(reversal_closings ?? []) FROM type::record('invoice', $id)")
        .bind(("id", id.clone()))
        .await?;
    let closed: Option<i64> = response.take(0)?;
    assert!(closed > Some(0), "a line was closed on its own: {closed:?}");

    let proven = async || -> Result<bool> {
        Ok(published::intercompany_standing(&world.handle, &id)
            .await?
            .expect("the invoice")
            .proven)
    };
    assert!(proven().await?, "with its lines' figures as they were kept");
    assert_eq!(books(&world, &id).await?, took);
    // The same for an invoice whose lines kept nothing: they are proven by what
    // its books took at issue.
    left_behind(&world, &id, true).await?;
    upgrade(&world).await?;
    assert!(proven().await?, "with the figures worked out again");
    let bill = the_bill(&world, &id).await?;
    assert_eq!(
        (bill.net, bill.vat, bill.withheld, bill.payable),
        (
            Some(issued.net),
            Some(issued.vat),
            Some(issued.withheld),
            Some(issued.gross - issued.withheld)
        )
    );
    // A withheld bill is not posted in this version, whatever its invoice: that
    // is what it is refused for, not for figures nothing proves.
    let err = post(&world, &id).await.expect_err("a withheld bill");
    assert_eq!(err.code, "purchase.intercompany_withholding");
    assert_eq!(sold(&world, &id).await?, seller);
    assert_eq!(books(&world, &id).await?, took);
    Ok(())
}

/// From 28 and from 29: a draft takes the figures its invoice kept, a
/// cancelled and a posted bill stay as they are, and a second boot changes
/// nothing.
#[tokio::test]
async fn an_upgrade_gives_a_draft_its_invoice_s_figures() -> Result<()> {
    for version in [28, 29] {
        let world = ready().await?;
        policy(&world, true, "line").await?;
        let mut ids = Vec::new();
        for _ in 0..5 {
            let (id, _) = draft(&world).await?;
            issue(&world, &id).await?;
            ids.push(id);
        }
        run(
            &world.handle,
            "DELETE intercompany_bill_line; DELETE intercompany_bill;",
            "",
        )
        .await?;
        back_to(&world, version).await?;
        let [waiting, other, older, gone, done] = ids.as_slice() else {
            unreachable!("five invoices");
        };
        for (id, second, state) in [
            (waiting, "30", "draft"),
            // Written before a line of its invoice was changed.
            (other, "99", "draft"),
            (older, "30", "draft"),
            (gone, "30", "cancelled"),
            (done, "30", "posted"),
        ] {
            let days = ("2026-11-16", "2026-11-30");
            earlier(&world, id, days, ("50", second), state).await?;
        }
        // An invoice so old that its lines kept nothing.
        lost(&world, older).await?;
        let finished = async || {
            Ok::<_, xlarge_platform::error::AppError>((
                stored(&world, gone).await?,
                stored(&world, done).await?,
            ))
        };
        let before = finished().await?;

        upgrade(&world).await?;
        for id in [waiting, other, older] {
            let bill = the_bill(&world, id).await?;
            assert_eq!(bill.id, format!("before{id}"));
            assert_eq!((bill.state.as_str(), bill.version), ("draft", 2));
            assert_eq!(bill.net, Some(d("120")), "{version}");
            assert_eq!(bill.vat, Some(d("24")), "{version}");
            assert_eq!(bill.payable, Some(d("144")), "{version}");
            let read = json!(intercompany::get(world.owner.handle(), &bill.id).await?);
            assert_eq!(read["lines"][1]["unitPrice"], json!("30"), "{read}");
            assert!(read["warning"].is_null(), "{read}");
        }
        assert_eq!(finished().await?, before);

        let once = everything(&world).await?;
        upgrade(&world).await?;
        assert_eq!(
            everything(&world).await?,
            once,
            "a second boot, from {version}"
        );

        // Posted, each draft is the invoice's 144.00, and so is the one whose
        // invoice had kept nothing: it kept what its screen shows first.
        for id in [waiting, older] {
            post(&world, id).await?;
            let theirs = bought(&world, &format!("before{id}")).await?;
            assert_eq!(theirs, sold(&world, id).await?);
            assert_eq!((theirs.total, theirs.vat), (d("144.00"), d("24.00")));
        }

        // The posted bill that taxed the price twice is found.
        let found = posted_with_other_sums(&world).await?;
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["source"], json!(done));
        let sum = |field: &str| d(found[0][field].as_str().expect("a sum"));
        assert_eq!(
            (sum("payable"), sum("invoice_payable")),
            (d("172.8"), d("144"))
        );
    }
    Ok(())
}

/// A draft bill of a company that is not its invoice's customer any more is
/// neither filled nor posted.
#[tokio::test]
async fn a_bill_of_another_customer_s_invoice_is_not_posted() -> Result<()> {
    let world = ready().await?;
    let customer = an_ordinary_customer(&world).await?;
    let (id, _) = draft(&world).await?;
    change(&world, &id, json!({ "partner": customer })).await?;
    issue(&world, &id).await?;
    let days = ("2026-11-16", "2026-11-30");
    earlier(&world, &id, days, ("50", "30"), "draft").await?;
    upgrade(&world).await?;
    assert_eq!(the_bill(&world, &id).await?.net, None);
    let err = post(&world, &id).await.expect_err("it is not South's");
    assert_eq!(err.code, "purchase.intercompany_other_customer");
    Ok(())
}

/// What a bill stores is not written over, by whatever writes to the table.
#[tokio::test]
async fn the_database_keeps_the_figures() -> Result<()> {
    let world = ready().await?;
    let (id, _) = draft(&world).await?;
    issue(&world, &id).await?;
    for sql in [
        "UPDATE intercompany_bill SET vat = 1dec, payable = 145dec, version = version + 1;",
        "UPDATE intercompany_bill SET net = NONE, vat = NONE, withheld = NONE, rounding = NONE,
             payable = NONE, version = version + 1;",
        "UPDATE intercompany_bill_line SET net = 1dec;",
        "CREATE intercompany_bill SET company = type::record('company', 'south'), source = 'x',
             supplier = (SELECT VALUE partner FROM type::record('company', 'the'))[0],
             currency = 'TRY', issued_on = '2026-11-02', due_on = '2026-11-16',
             net = 1dec, vat = 1dec, withheld = 0dec, rounding = 0dec, payable = 3dec;",
    ] {
        let err = run(&world.handle, sql, "").await.expect_err(sql);
        assert_eq!(err.code, "purchase.intercompany_figures", "{sql}");
    }
    Ok(())
}

/// Somebody who is a member of this one company.
async fn only_in(world: &World, company: &str) -> Result<Ctx> {
    let email = format!("{company}@example.com");
    let user = identity::create_user(
        &world.handle,
        identity::NewUser {
            email: email.clone(),
            name: company.into(),
            role: identity::Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, company, &user.id).await?;
    let grant = identity::sign_in(&world.handle, &email, "a long enough password").await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await
}

/// The bill crosses two companies: the issue and the cancel write it in the
/// buyer's, and posting asks after the seller's invoice. Neither side is told
/// anything of the other's. The buyer has what the invoice says to its customer.
#[tokio::test]
async fn neither_company_is_told_the_other_s_figures() -> Result<()> {
    let world = ready().await?;
    let seller = only_in(&world, "the").await?;
    let buyer = only_in(&world, "south").await?;
    let no_invoice = async |id: &str| {
        let err = invoices::get(buyer.handle(), id).await;
        assert_eq!(
            err.expect_err("the seller's").code,
            "invoice.no_such_invoice"
        );
    };
    let no_bill = async |id: &str| {
        let err = intercompany::get(seller.handle(), id).await;
        assert_eq!(
            err.expect_err("the buyer's").code,
            "purchase.no_such_intercompany"
        );
    };

    // Issued by the seller. The answer names no bill, and the bill has no note.
    let (id, _) = draft(&world).await?;
    change(&world, &id, json!({ "note": "our margin is 41" })).await?;
    let now = invoices::get(seller.handle(), &id).await?;
    let issued = invoices::issue(
        &seller,
        Issuing {
            id: id.clone(),
            version: now.row.version,
            rate: None,
        },
    )
    .await?;
    let bill = the_bill(&world, &id).await?;
    assert!(!json!(issued).to_string().contains(&bill.id));
    no_bill(&bill.id).await;
    no_invoice(&id).await;
    let read = json!(intercompany::get(buyer.handle(), &bill.id).await?).to_string();
    assert!(!read.contains("margin"), "{read}");

    // The buyer's own post reads the seller's invoice, and says a word of it at
    // most: first a bill that takes its figures, then one that cannot.
    let days = ("2026-11-16", "2026-11-30");
    let at = |id: &str| At {
        id: format!("before{id}"),
        version: 1,
    };
    for (kept, code) in [
        (true, "purchase.stale"),
        (false, "purchase.intercompany_no_figures"),
    ] {
        let (id, _) = draft(&world).await?;
        issue(&world, &id).await?;
        run(
            &world.handle,
            "LET $bill = (SELECT VALUE id FROM intercompany_bill WHERE source = $id)[0];
             DELETE intercompany_bill_line WHERE bill = $bill; DELETE $bill;",
            &id,
        )
        .await?;
        earlier(&world, &id, days, ("50", "30"), "draft").await?;
        if !kept {
            lost(&world, &id).await?;
        }
        let err = intercompany::post(&buyer, at(&id)).await.expect_err(code);
        assert_eq!((err.code.as_str(), err.params.len()), (code, 0));
        no_invoice(&id).await;
        no_bill(&at(&id).id).await;
    }

    // Refused for a posted bill, the seller hears the company's name alone.
    let (other, _) = draft(&world).await?;
    posted_before(&world, &other, "99").await?;
    let now = invoices::get(seller.handle(), &other).await?;
    let err = invoices::issue(
        &seller,
        Issuing {
            id: other.clone(),
            version: now.row.version,
            rate: None,
        },
    )
    .await
    .expect_err("South posted another");
    assert_eq!(json!(err.params), json!({ "company": "South" }));

    // Cancelled by the seller, whose answer names no bill either.
    let cancelled = invoices::cancel(
        &seller,
        xlarge_module_invoice::model::At {
            id: id.clone(),
            version: issued.row.version,
        },
    )
    .await?;
    assert_eq!(the_bill(&world, &id).await?.state, "cancelled");
    assert!(!json!(cancelled).to_string().contains(&bill.id));
    no_bill(&bill.id).await;
    Ok(())
}
