//! A currency the file cannot print whole. The tax authority's file holds two
//! decimals; a dinar has three. What the file prints is what the invoice keeps
//! and what the books post, in the invoice's currency and in lira.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_edocument::check;
use xlarge_module_invoice::model::{Invoice, NewLine};
use xlarge_module_invoice::{invoices, published, rounding, tax_engine};
use xlarge_platform::error::Result;

use super::gib::{World, company, d, draft, file, issue, position, raw, ready, receives};

const RATE: &str = "47.5";

/// An amount of the file's totals, by the name of its element: the first one.
fn printed(xml: &str, tag: &str) -> Option<Decimal> {
    let at = xml.find(&format!("<cbc:{tag} "))?;
    let text = &xml[at + xml[at..].find('>')? + 1..];
    Some(d(&text[..text.find('<')?]))
}

/// The VAT of the file: the first amount after the first `TaxTotal` opens.
fn printed_vat(xml: &str) -> Decimal {
    let at = xml.find("<cac:TaxTotal>").expect("a tax total");
    printed(&xml[at..], "TaxAmount").expect("its amount")
}

fn lira(amount: Decimal) -> Decimal {
    xlarge_platform::money::Rounding::HalfUp.apply(amount * d(RATE), 2)
}

/// What the seller's books are given of this invoice, in lira: the VAT, and
/// what the customer owes.
async fn posted(world: &World, invoice: &str) -> Result<(Decimal, Decimal)> {
    let (mut vat, mut owed) = (Decimal::ZERO, Decimal::ZERO);
    for one in published::to_post(&world.ctx, "Europe/Istanbul").await? {
        if one.document == format!("invoice:{invoice}") {
            vat += one.vat;
            owed += one.gross - one.withheld;
        }
        if one.document == format!("rounding:{invoice}") {
            owed += if one.profile == "sale.rounding.up" {
                one.gross
            } else {
                -one.gross
            };
        }
    }
    Ok((vat, owed))
}

async fn in_use(world: &World, code: &str) -> Result<()> {
    raw(
        world,
        "UPDATE currency SET in_use = true, version = version + 1 WHERE code = $id",
        code,
    )
    .await
}

pub(super) async fn step(world: &World, step: Option<&str>) -> Result<()> {
    rounding::set(
        &world.ctx,
        serde_json::from_value(json!({
            "enabled": step.is_some(), "step": step.unwrap_or("0.01"), "account": "679",
        }))
        .expect("a setting"),
    )
    .await
    .map(|_| ())
}

/// Half of the VAT is the buyer's to pay.
async fn withholding(world: &World) -> Result<()> {
    raw(
        world,
        "CREATE invoice_withholding SET code = $id, name = 'catering', fraction = 0.5dec;",
        "604",
    )
    .await
}

pub(super) async fn policy(world: &World, included: bool, rounded: &str) -> Result<()> {
    tax_engine::set_policy(
        &world.ctx,
        tax_engine::PolicyChange {
            price_included: included,
            rounding: rounded.into(),
        },
    )
    .await
    .map(|_| ())
}

async fn sale(
    world: &World,
    buyer: &str,
    currency: &str,
    prices: &[&str],
    withholding: Option<&str>,
) -> Result<Invoice> {
    let sale = draft(world, buyer, Some(currency), &[]).await?;
    for price in prices {
        invoices::add_line(
            &world.ctx,
            NewLine {
                id: sale.row.id.clone(),
                product: None,
                description: Some("Press".into()),
                qty: d("1"),
                unit: None,
                unit_price: d(price),
                discount: None,
                vat_code: "KDV20".into(),
                withholding_code: withholding.map(str::to_string),
            },
        )
        .await?;
    }
    invoices::get(&world.handle, &sale.row.id).await
}

/// 10.125 dinars with 20% VAT: the file says 2.03 of VAT, and the books take
/// 96.43 lira of it, not the 96.19 of 2.025.
#[tokio::test]
async fn the_vat_the_file_prints_in_dinars_is_the_vat_the_books_take() -> Result<()> {
    let world = ready().await?;
    super::gib::whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    let asset = position(&world, "Fixed assets", "KDV20", "555").await?;
    receives(&world, &buyer, Some("ticari"), Some(&asset), None).await?;
    step(&world, Some("1.00")).await?;
    in_use(&world, "KWD").await?;
    let dinars = sale(&world, &buyer, "KWD", &["10.125"], None).await?;
    assert_eq!(dinars.gross, d("12.16"), "the draft shows it already");
    let sold = issue(&world, &dinars, Some(RATE)).await?;
    let xml = file(&world, &sold).await?;
    assert_eq!(printed_vat(&xml), d("2.03"));
    assert_eq!(printed(&xml, "TaxExclusiveAmount"), Some(d("10.13")));
    assert_eq!(printed(&xml, "PayableRoundingAmount"), Some(d("-0.16")));
    assert_eq!(printed(&xml, "PayableAmount"), Some(d("12.00")));
    assert_eq!(
        (sold.net, sold.vat, sold.row.rounding, sold.gross),
        (d("10.13"), d("2.03"), d("-0.16"), d("12.00"))
    );
    assert_eq!(
        posted(&world, &sold.row.id).await?,
        (d("96.43"), d("570.00"))
    );

    // A card is charged in the currency's own minor units: 12.00 dinars are
    // 12000 fils, so the places of the currency are told and not the file's.
    let to_pay = published::invoice_to_pay(&world.handle, &sold.row.id).await?;
    assert_eq!((to_pay.places, to_pay.open), (3, d("12.00")));
    Ok(())
}

/// One way an invoice comes to its figures.
struct Setting {
    name: &'static str,
    included: bool,
    rounded: &'static str,
    step: Option<&'static str>,
    code_555: bool,
    withholding: Option<&'static str>,
    lines: &'static str,
}

const PLAIN: Setting = Setting {
    name: "by line",
    included: false,
    rounded: "line",
    step: None,
    code_555: false,
    withholding: None,
    lines: "",
};

/// Three odd prices, whose third decimals do not cancel each other out.
const PRICES: [&str; 3] = ["10.125", "7.337", "13.333"];

const SETTINGS: &[Setting] = &[
    // Read by the test of every currency too.
    Setting {
        name: "prices with VAT, by document, 555 and a cash step",
        included: true,
        rounded: "total",
        step: Some("1.00"),
        code_555: true,
        ..PLAIN
    },
    PLAIN,
    Setting {
        name: "prices with VAT, by line",
        included: true,
        ..PLAIN
    },
    Setting {
        name: "by document",
        rounded: "total",
        ..PLAIN
    },
    Setting {
        name: "a discount of the document",
        lines: "UPDATE invoice_line SET loyalty_discount = 3
                    WHERE invoice = type::record('invoice', $id) AND position = 1;",
        ..PLAIN
    },
    Setting {
        name: "a discount on a line and a VAT that is a formula",
        lines: "UPDATE invoice_line SET discount = 7dec
                    WHERE invoice = type::record('invoice', $id) AND position = 1;
                UPDATE invoice_line SET vat_formula = 'quantity * 1.0055'
                    WHERE invoice = type::record('invoice', $id) AND position = 2;",
        ..PLAIN
    },
    Setting {
        name: "withheld VAT",
        withholding: Some("604"),
        ..PLAIN
    },
    Setting {
        name: "555 and a cash step",
        step: Some("1.00"),
        code_555: true,
        ..PLAIN
    },
    Setting {
        name: "a cash step on its own line",
        step: Some("0.50"),
        ..PLAIN
    },
];

struct Buyers {
    ordinary: String,
    /// At the fiscal position whose code is 555.
    of_assets: String,
}

async fn buyers(world: &World) -> Result<Buyers> {
    super::gib::whole_seller(world).await?;
    let ordinary = company(world, "Deniz Su", "1111111114").await?;
    receives(world, &ordinary, Some("ticari"), None, None).await?;
    let of_assets = company(world, "Gemi Su", "2222222224").await?;
    let asset = position(world, "Fixed assets", "KDV20", "555").await?;
    receives(world, &of_assets, Some("ticari"), Some(&asset), None).await?;
    Ok(Buyers {
        ordinary,
        of_assets,
    })
}

/// Issues one invoice, and says what of its file is not what was kept or
/// posted.
async fn differs(
    world: &World,
    buyers: &Buyers,
    currency: &str,
    setting: &Setting,
) -> Result<Vec<String>> {
    policy(world, setting.included, setting.rounded).await?;
    step(world, setting.step).await?;
    let buyer = if setting.code_555 {
        &buyers.of_assets
    } else {
        &buyers.ordinary
    };
    let sale = sale(world, buyer, currency, &PRICES, setting.withholding).await?;
    if !setting.lines.is_empty() {
        raw(world, setting.lines, &sale.row.id).await?;
    }
    let name = format!("{currency}, {}", setting.name);
    let sold = match issue(world, &sale, Some(RATE)).await {
        Ok(sold) => sold,
        Err(err) => {
            return Ok(vec![format!(
                "{name}: not issued, {} {:?}",
                err.code, err.params
            )]);
        }
    };
    let xml = file(world, &sold).await?;
    check::check(&xml)?;
    let file_vat = printed_vat(&xml);
    let payable = printed(&xml, "PayableAmount").expect("a payable");
    let (vat, owed) = posted(world, &sold.row.id).await?;
    let mut wrong = Vec::new();
    if file_vat != sold.vat || payable != sold.gross - sold.withheld {
        wrong.push(format!(
            "{name}: the file says {file_vat} and {payable}, the invoice keeps {} and {}",
            sold.vat,
            sold.gross - sold.withheld
        ));
    }
    if payable != sold.open {
        wrong.push(format!("{name}: {} is open of {payable}", sold.open));
    }
    if lira(file_vat) != vat {
        wrong.push(format!(
            "{name}: the file's VAT is {} lira, the books take {vat}",
            lira(file_vat)
        ));
    }
    // The books convert the total, what is withheld and the rounding, each
    // once, so the sum may be a kurus from the payable converted whole.
    if (lira(payable) - owed).abs() > d("0.01") {
        wrong.push(format!(
            "{name}: the file's payable is {} lira, the books are owed {owed}",
            lira(payable)
        ));
    }
    Ok(wrong)
}

/// Every setting, in a currency of no places and in one of three: the two there
/// are beside two.
#[tokio::test]
async fn the_file_and_the_books_agree_whatever_the_setting() -> Result<()> {
    let world = ready().await?;
    let buyers = buyers(&world).await?;
    withholding(&world).await?;
    let mut wrong = Vec::new();
    for currency in ["JPY", "KWD"] {
        in_use(&world, currency).await?;
        for setting in SETTINGS {
            wrong.extend(differs(&world, &buyers, currency, setting).await?);
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// Every currency the product has whose places are not two, at the setting
/// that rounds the most.
#[tokio::test]
async fn the_file_and_the_books_agree_in_every_currency() -> Result<()> {
    let world = ready().await?;
    let buyers = buyers(&world).await?;
    let mut response = world
        .handle
        .conn()
        .query("SELECT VALUE code FROM currency WHERE places != 2 ORDER BY code")
        .await?;
    let codes: Vec<String> = response.take(0)?;
    assert!(codes.len() > 10, "{codes:?}");
    let mut response = world
        .handle
        .conn()
        .query("RETURN array::distinct(SELECT VALUE places FROM currency).sort()")
        .await?;
    let places: Vec<i64> = response.take(0)?;
    assert_eq!(places, [0, 2, 3], "the test above takes one of each");
    let mut wrong = Vec::new();
    for code in &codes {
        in_use(&world, code).await?;
        wrong.extend(differs(&world, &buyers, code, &SETTINGS[0]).await?);
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

/// A draft an earlier version wrote counts in thousandths. It takes the file's
/// two places when the module is next seeded, once; an invoice that was issued
/// keeps what it was issued with.
#[tokio::test]
async fn an_earlier_draft_in_dinars_takes_the_file_s_places() -> Result<()> {
    let world = ready().await?;
    super::gib::whole_seller(&world).await?;
    let buyer = company(&world, "Deniz Su", "1111111114").await?;
    receives(&world, &buyer, Some("temel"), None, None).await?;
    in_use(&world, "KWD").await?;
    let issued = sale(&world, &buyer, "KWD", &["10.125"], None).await?;
    let issued = issue(&world, &issued, Some(RATE)).await?;
    raw(
        &world,
        "OPTION IMPORT; UPDATE type::record('invoice', $id) SET places = 3;
         UPDATE invoice_line SET issued_net = 10.125dec, issued_vat = 2.025dec
             WHERE invoice = type::record('invoice', $id);",
        &issued.row.id,
    )
    .await?;
    let kept = file(&world, &invoices::get(&world.handle, &issued.row.id).await?).await?;
    let fits = sale(&world, &buyer, "KWD", &["10.125"], None).await?;
    let odd = sale(&world, &buyer, "KWD", &["10.125"], None).await?;
    for (id, loyalty) in [(&fits.row.id, 1010), (&odd.row.id, 1005)] {
        raw(
            &world,
            &format!(
                "UPDATE type::record('invoice', $id) SET places = 3, version = version + 1;
                 UPDATE invoice_line SET loyalty_discount = {loyalty}
                     WHERE invoice = type::record('invoice', $id);"
            ),
            id,
        )
        .await?;
    }
    for _ in 0..2 {
        xlarge_module_invoice::seed(&world.handle).await?;
    }
    let now = invoices::get(&world.handle, &fits.row.id).await?;
    assert_eq!((now.row.places, now.row.version), (2, fits.row.version + 2));
    assert_eq!(now.lines[0].row.loyalty_discount, 101);
    assert_eq!(now.gross, d("11.15"));
    issue(&world, &now, Some(RATE)).await?;

    // 1.005 off has no two decimals, so nothing is guessed: it says so.
    let left = invoices::get(&world.handle, &odd.row.id).await?;
    assert_eq!(
        (left.row.places, left.row.version),
        (3, odd.row.version + 1)
    );
    let err = issue(&world, &left, Some(RATE))
        .await
        .expect_err("more than the file holds");
    assert_eq!(err.code, "invoice.file_has_two_places");
    assert_eq!(err.params["line"], "Press");
    assert_eq!(err.params["currency"], "KWD");
    let left = invoices::get(&world.handle, &odd.row.id).await?;
    assert_eq!((left.row.state.as_str(), left.row.number), ("draft", None));

    let after = invoices::get(&world.handle, &issued.row.id).await?;
    assert_eq!((after.row.places, after.vat), (3, d("2.025")));
    assert_eq!(file(&world, &after).await?, kept);
    Ok(())
}

async fn edit(world: &World, sale: &Invoice, change: serde_json::Value) -> Result<Invoice> {
    let now = invoices::get(&world.handle, &sale.row.id).await?;
    let mut change = change;
    change["id"] = json!(now.row.id);
    change["version"] = json!(now.row.version);
    invoices::update(
        &world.ctx,
        serde_json::from_value(change).expect("a change"),
    )
    .await
}

/// A draft with one line of 100 and 20% VAT, and this many minor units off.
async fn discounted(world: &World, buyer: &str, currency: &str, off: i64) -> Result<Invoice> {
    let sale = sale(world, buyer, currency, &["100"], None).await?;
    raw(
        world,
        &format!(
            "UPDATE invoice_line SET loyalty_discount = {off}
                 WHERE invoice = type::record('invoice', $id);"
        ),
        &sale.row.id,
    )
    .await?;
    invoices::get(&world.handle, &sale.row.id).await
}

/// The currency sent again as it is moves no amount: a draft left in
/// thousandths, with 1.005 dinars off, is still 118.995 and still refused.
#[tokio::test]
async fn the_same_currency_sent_again_moves_no_amount() -> Result<()> {
    let world = ready().await?;
    let buyers = buyers(&world).await?;
    in_use(&world, "KWD").await?;
    let sale = discounted(&world, &buyers.ordinary, "KWD", 1005).await?;
    raw(
        &world,
        "UPDATE type::record('invoice', $id) SET places = 3, version = version + 1;",
        &sale.row.id,
    )
    .await?;
    for currency in ["KWD", " kwd "] {
        let after = edit(&world, &sale, json!({ "currency": currency })).await?;
        assert_eq!(
            (
                after.row.places,
                after.lines[0].row.loyalty_discount,
                after.gross
            ),
            (3, 1005, d("118.995"))
        );
        let err = issue(&world, &after, Some(RATE))
            .await
            .expect_err("more than the file holds");
        assert_eq!(err.code, "invoice.file_has_two_places");
    }
    // Another currency has no thousandths either: refused, and nothing moved.
    let before = invoices::get(&world.handle, &sale.row.id).await?;
    let err = edit(&world, &sale, json!({ "currency": "TRY", "note": "x" }))
        .await
        .expect_err("1.005 is not kurus");
    assert_eq!(err.code, "invoice.currency_does_not_fit");
    assert_eq!(err.params["amount"], "1.005");
    assert_eq!(err.params["currency"], "TRY");
    let left = invoices::get(&world.handle, &sale.row.id).await?;
    assert_eq!(
        serde_json::to_value(&left).expect("one"),
        serde_json::to_value(&before).expect("one")
    );
    Ok(())
}

/// A new currency keeps each amount that is written in minor units, whatever
/// its places are, or is refused before anything is written.
#[tokio::test]
async fn a_new_currency_keeps_what_was_taken_off() -> Result<()> {
    let world = ready().await?;
    let buyers = buyers(&world).await?;
    in_use(&world, "KWD").await?;
    in_use(&world, "JPY").await?;
    // 10 yen off stay 10 dinars off, and 10 yen again.
    let sale = discounted(&world, &buyers.ordinary, "JPY", 10).await?;
    assert_eq!(sale.gross, d("110"));
    for (currency, places, kept) in [("KWD", 2, 1000), ("TRY", 2, 1000), ("JPY", 0, 10)] {
        let after = edit(&world, &sale, json!({ "currency": currency })).await?;
        assert_eq!(
            (after.row.places, after.lines[0].row.loyalty_discount),
            (places, kept),
            "{currency}"
        );
        assert_eq!(after.gross, d("110"), "{currency}");
    }
    let dinars = edit(&world, &sale, json!({ "currency": "KWD" })).await?;
    let sold = issue(&world, &dinars, Some(RATE)).await?;
    let xml = file(&world, &sold).await?;
    assert_eq!(printed(&xml, "PayableAmount"), Some(d("110.00")));

    // 10.50 is no whole yen; an advance of 5.01 taken off is none either.
    let half = discounted(&world, &buyers.ordinary, "TRY", 1050).await?;
    let advance = discounted(&world, &buyers.ordinary, "TRY", 0).await?;
    raw(
        &world,
        "CREATE invoice_line SET invoice = type::record('invoice', $id), position = 2,
             description = 'Advance', qty = 1dec, unit_price = -4.18dec, discount = 0dec,
             vat_code = 'KDV20', vat_rate = 20dec, line_kind = 'down_payment',
             signed_gross = -5.01dec;",
        &advance.row.id,
    )
    .await?;
    for (sale, amount, line) in [(&half, "10.5", "Press"), (&advance, "5.01", "Advance")] {
        let before = invoices::get(&world.handle, &sale.row.id).await?;
        let err = edit(&world, sale, json!({ "currency": "JPY" }))
            .await
            .expect_err("no whole yen");
        assert_eq!(err.code, "invoice.currency_does_not_fit");
        assert_eq!(
            (&*err.params["amount"], &*err.params["line"]),
            (amount, line)
        );
        let left = invoices::get(&world.handle, &sale.row.id).await?;
        assert_eq!(
            (left.row.version, left.gross),
            (before.row.version, before.gross)
        );
    }
    Ok(())
}
