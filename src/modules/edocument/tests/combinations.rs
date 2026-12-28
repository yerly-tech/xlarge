//! No number is taken for a file the rules refuse.
//!
//! The combinations of who buys, what kind of invoice it is, its exemption
//! code, its rates, its withholding and its cash rounding are walked, a few
//! hundred of them. Each draft is saved whatever is wrong with it. One that is
//! issued has the next number of its series and a file that keeps every rule;
//! one that is refused took no number and says what to do in this product's
//! words. Which of the two it is, is worked out here from the authority's rules
//! a second time, so that what they allow still passes.

use std::collections::BTreeMap;

use serde_json::json;
use xlarge_module_edocument::check;
use xlarge_module_edocument::rules::broken;
use xlarge_module_invoice::model::Invoice;
use xlarge_module_invoice::{invoices, published, rounding};
use xlarge_platform::error::Result;

use crate::gib::{
    World, bare, company, d, draft, file, for_export, issue, partner, position, raw, ready,
    receives, whole_seller,
};

/// The codes walked: none, an exemption of goods and of a service, one that is
/// not an exemption, the fixed-asset one, a registered export's, a special
/// base's.
const CODES: [Option<&str>; 7] = [
    None,
    Some("301"),
    Some("302"),
    Some("351"),
    Some("555"),
    Some("701"),
    Some("801"),
];

fn exempts(code: Option<&str>) -> bool {
    matches!(code, Some("301" | "302"))
}

#[derive(Default)]
struct Walk {
    /// The last number taken of each series, by its letters.
    taken: BTreeMap<String, u32>,
    issued: u32,
    refused: BTreeMap<String, u32>,
}

impl Walk {
    /// Issue this draft, and hold what comes of it to `allowed`.
    async fn ask(
        &mut self,
        world: &World,
        draft: &Invoice,
        rate: Option<&str>,
        allowed: bool,
        what: &str,
    ) -> Result<()> {
        match issue(world, draft, rate).await {
            Ok(issued) => {
                let number = issued.row.number.clone().expect("a number");
                let xml = file(world, &issued).await?;
                let found = broken(&xml)?;
                assert!(
                    found.is_empty(),
                    "{what}: {number} was taken and its file breaks {}: {found:?}\n{xml}",
                    found[0].rule.name
                );
                check::check(&xml)?;
                assert!(allowed, "{what}: issued, and the rules refuse it\n{xml}");
                let last = self.taken.entry(number[..3].to_string()).or_default();
                *last += 1;
                assert_eq!(
                    number[7..],
                    format!("{last:09}"),
                    "{what}: a refusal before it took a number"
                );
                self.issued += 1;
            }
            Err(refused) => {
                assert!(
                    !allowed,
                    "{what}: the rules allow it, and it is refused: {refused:?}"
                );
                assert!(refused.code.starts_with("invoice."), "{what}: {refused:?}");
                assert_ne!(
                    refused.code, "invoice.file_refused",
                    "{what}: no words of its own: {refused:?}"
                );
                let now = invoices::get(&world.handle, &draft.row.id).await?;
                assert_eq!(now.row.state, "draft", "{what}");
                assert_eq!(now.row.number, None, "{what}");
                *self.refused.entry(refused.code).or_default() += 1;
            }
        }
        Ok(())
    }

    /// Both ways out were walked, and how often.
    async fn walked(&self, world: &World, expected: u32) -> Result<()> {
        let refused: u32 = self.refused.values().sum();
        println!(
            "{} issued, {refused} refused: {:?}",
            self.issued, self.refused
        );
        assert!(self.issued > 0 && refused > 0);
        assert_eq!(self.issued + refused, expected);
        // A refusal at the end of a part has no later issue to expose a gap.
        // The series stores the last number taken, including any lost number.
        let taken: i64 = xlarge_platform::series::list(&world.handle)
            .await?
            .iter()
            .filter(|row| row.key.starts_with("invoice."))
            .map(|row| row.next)
            .sum();
        assert_eq!(taken, i64::from(self.issued));
        Ok(())
    }
}

async fn rounded(world: &World, on: bool) -> Result<()> {
    rounding::set(
        &world.ctx,
        serde_json::from_value(if on {
            json!({ "enabled": true, "step": "1.00", "account": "679" })
        } else {
            json!({ "enabled": false, "step": "0.01" })
        })
        .expect("a setting"),
    )
    .await
    .map(|_| ())
}

async fn withholds(world: &World) -> Result<()> {
    raw(
        world,
        "CREATE invoice_withholding SET code = '601', name = 'works', fraction = 0.4dec;",
        "",
    )
    .await
}

/// Who buys at home.
struct Home {
    kind: &'static str,
    id: String,
    /// The customer can be named on a file.
    known: bool,
}

async fn at_home(world: &World, pair: [usize; 2]) -> Result<Vec<Home>> {
    let mut out = Vec::new();
    for (kind, tax, profile) in [
        ("temel", "1111111114", Some("temel")),
        ("ticari", "2222222224", Some("ticari")),
        ("kamu", "5555555553", Some("kamu")),
        ("archive", "3333333339", None),
    ] {
        let id = company(world, kind, tax).await?;
        receives(world, &id, profile, None, None).await?;
        out.push(Home {
            kind,
            id,
            known: true,
        });
    }
    let named = json!({
        "name": "Ada Kaya", "firstName": "Ada", "familyName": "Kaya", "kind": "both",
    });
    out.push(Home {
        kind: "a person who gave no number",
        id: partner(world, named).await?,
        known: true,
    });
    out.push(Home {
        kind: "nobody known",
        id: bare(world, "Walk-in").await?,
        known: false,
    });
    assert_eq!(out.len(), 6);
    Ok(out
        .into_iter()
        .enumerate()
        .filter_map(|(i, buyer)| pair.contains(&i).then_some(buyer))
        .collect())
}

/// Write the exemption onto the lines at these positions of a draft.
async fn coded(world: &World, draft: &Invoice, code: Option<&str>, on: &[i64]) -> Result<()> {
    let Some(code) = code else { return Ok(()) };

    raw(
        world,
        &format!(
            "UPDATE invoice_line SET exemption_code = '{code}'
                 WHERE invoice = type::record('invoice', $id) AND position IN {on:?}"
        ),
        &draft.row.id,
    )
    .await
}

/// The rates of a draft's lines, and the lines its exemption code is on.
const RATES: [(&[&str], &[i64]); 5] = [
    (&["KDV20"], &[1]),
    (&["KDV0"], &[1]),
    (&["KDV20", "KDV10"], &[1]),
    (&["KDV20", "KDV0"], &[2]),
    (&["KDV20", "KDV0"], &[1, 2]),
];

/// Every line without VAT that says nothing about it.
fn unexplained(rates: &[&str], code: Option<&str>, on: &[i64]) -> bool {
    rates
        .iter()
        .zip(1..)
        .any(|(rate, at)| *rate == "KDV0" && (code.is_none() || !on.contains(&at)))
}

/// Rounded to cash or not: the totals say the rounding beside 555.
fn takes_555(kind: &str, rates: &[&str]) -> bool {
    kind != "kamu" && !rates.contains(&"KDV0")
}

// Each pair gets its own series and a bounded set of drafts. Keep the
// unnamed buyer with a known one so every part sees issues and refusals.
macro_rules! buyer_pairs {
    ($($name:ident => $pair:expr),+ $(,)?) => {
        $(
            mod $name {
                use super::*;

                #[tokio::test]
                async fn sale_at_home() -> Result<()> {
                    home_sale($pair, false).await
                }

                #[tokio::test]
                async fn rounded_sale_at_home() -> Result<()> {
                    home_sale($pair, true).await
                }

                #[tokio::test]
                async fn registered_export() -> Result<()> {
                    registered($pair).await
                }

                #[tokio::test]
                async fn withheld_sale() -> Result<()> {
                    withheld($pair).await
                }

                #[tokio::test]
                async fn return_to_supplier() -> Result<()> {
                    returned($pair).await
                }
            }
        )+

        #[test]
        fn every_buyer_and_case_exactly_once() {
            let mut buyers = [$($pair),+].concat();
            buyers.sort_unstable();
            assert_eq!(buyers, [0, 1, 2, 3, 4, 5]);
            let rates = RATES.len() * CODES.len();
            let cases = buyers.len() * (2 * rates + rates + 1
                + 2 * 2 * CODES.len() + 2 * 2 * CODES.len());
            assert_eq!(cases, 420 + 216 + 168 + 168);
        }
    };
}

buyer_pairs! {
    temel_and_ticari => [0, 1],
    kamu_and_archive => [2, 3],
    people => [4, 5],
}

async fn home_sale(pair: [usize; 2], round: bool) -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let buyers = at_home(&world, pair).await?;
    let mut walk = Walk::default();
    rounded(&world, round).await?;
    for buyer in &buyers {
        for (rates, on) in RATES {
            for code in CODES {
                let what = format!(
                    "{}, {rates:?}, {code:?} on {on:?}, rounded {round}",
                    buyer.kind
                );
                let lines: Vec<_> = rates.iter().map(|rate| (None, *rate, None)).collect();
                let sale = draft(&world, &buyer.id, None, &lines).await?;
                coded(&world, &sale, code, on).await?;
                let allowed = buyer.known
                    && !unexplained(rates, code, on)
                    && match code {
                        Some("555") => takes_555(buyer.kind, rates),
                        Some("701" | "801") => false,
                        _ => true,
                    };
                walk.ask(&world, &sale, None, allowed, &what).await?;
            }
        }
    }
    walk.walked(&world, 70).await
}

async fn registered(pair: [usize; 2]) -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    withholds(&world).await?;
    let mut walk = Walk::default();
    for buyer in at_home(&world, pair).await? {
        for (rates, on) in RATES {
            for code in CODES {
                let what = format!("registered, {}, {rates:?}, {code:?} on {on:?}", buyer.kind);
                let lines: Vec<_> = rates.iter().map(|rate| (None, *rate, None)).collect();
                let sale = draft(&world, &buyer.id, None, &lines).await?;
                let sale = for_export(&world, &sale).await?;
                coded(&world, &sale, code, on).await?;
                let allowed = buyer.known && !matches!(code, Some("555" | "801"));
                walk.ask(&world, &sale, None, allowed, &what).await?;
            }
        }
        let held = draft(&world, &buyer.id, None, &[(None, "KDV20", Some("601"))]).await?;
        let held = for_export(&world, &held).await?;
        walk.ask(&world, &held, None, false, "registered and withheld")
            .await?;
    }
    walk.walked(&world, 72).await
}

async fn withheld(pair: [usize; 2]) -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    withholds(&world).await?;
    let buyers = at_home(&world, pair).await?;
    let mut walk = Walk::default();
    for round in [false, true] {
        rounded(&world, round).await?;
        for buyer in &buyers {
            for second in ["KDV10", "KDV0"] {
                for code in CODES {
                    let what = format!(
                        "withheld, {}, beside {second}, {code:?}, rounded {round}",
                        buyer.kind
                    );
                    let rates = ["KDV20", second];
                    let sale = draft(
                        &world,
                        &buyer.id,
                        None,
                        &[(None, "KDV20", Some("601")), (None, second, None)],
                    )
                    .await?;
                    coded(&world, &sale, code, &[2]).await?;
                    let allowed = buyer.known
                        && !unexplained(&rates, code, &[2])
                        && match code {
                            Some("555") => takes_555(buyer.kind, &rates),
                            Some("701" | "801") => false,
                            code => !exempts(code),
                        };
                    walk.ask(&world, &sale, None, allowed, &what).await?;
                }
            }
        }
    }
    walk.walked(&world, 56).await
}

/// Goods and a service, to a company abroad and to one in a free zone that
/// receives e-invoices. The code is the one its fiscal position names.
#[tokio::test]
async fn a_sale_abroad_takes_a_number_only_for_a_file_that_keeps_the_rules() -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    let mut walk = Walk::default();
    for (zone, tax) in [(false, None), (true, Some("1111111114"))] {
        let buyer = partner(
            &world,
            json!({ "name": "Rhein Labor", "kind": "customer", "city": "Cologne",
                    "district": "Mitte", "taxNumber": tax }),
        )
        .await?;
        for code in CODES {
            let named = match code {
                Some(code) => {
                    Some(position(&world, &format!("{code} {zone}"), "KDV0", code).await?)
                }
                None => None,
            };
            receives(
                &world,
                &buyer,
                zone.then_some("temel"),
                named.as_deref(),
                Some("DE"),
            )
            .await?;
            for round in [false, true] {
                rounded(&world, round).await?;
                for (product, currency) in [
                    ("BUFFER", None),
                    ("BUFFER", Some("EUR")),
                    ("ADVICE", None),
                    ("ADVICE", Some("EUR")),
                ] {
                    let what =
                        format!("{product} abroad, zone {zone}, {code:?}, {currency:?}, {round}");
                    let sale =
                        draft(&world, &buyer, currency, &[(Some(product), "KDV0", None)]).await?;
                    // A position's 555 is not written on a line without VAT:
                    // here it is there all the same.
                    if code == Some("555") {
                        coded(&world, &sale, code, &[1]).await?;
                    }
                    if product == "BUFFER" {
                        rounding::set_incoterm(
                            &world.ctx,
                            serde_json::from_value(json!({
                                "id": sale.row.id, "version": sale.row.version,
                                "incoterm": "FOB", "transportMode": "1",
                            }))
                            .expect("the terms"),
                        )
                        .await?;
                    }
                    let allowed = !matches!(code, Some("555" | "701" | "801"));
                    walk.ask(&world, &sale, currency.map(|_| "47.5"), allowed, &what)
                        .await?;
                }
            }
        }
    }
    walk.walked(&world, 112).await
}

/// Two lines sent back to a supplier.
async fn sent_back(world: &World, supplier: &str, number: &str) -> Result<Invoice> {
    let line = |rate: &str| published::ReturnLine {
        sku: "BUFFER".into(),
        description: "Returned stock".into(),
        qty: d("2"),
        unit: None,
        unit_price: d("10"),
        vat_code: format!("KDV{rate}"),
        vat_rate: d(rate),
    };
    let (id, written) = published::return_to_supplier(
        &world.ctx,
        published::ReturnToSupplier {
            partner: supplier.into(),
            currency: "TRY".into(),
            refers_to_number: number.into(),
            refers_to_date: "2026-09-15".into(),
            note: None,
            lines: vec![line("20"), line("10")],
        },
    )
    .await?;
    world
        .handle
        .guarded(written.statement)
        .bind(written.bind, written.values)
        .bind("return_code", "TIA-1".to_string())
        .bind("xl_open", true)
        .bind("xl_companies", Vec::<String>::new())
        .run()
        .await?;
    invoices::get(&world.handle, &id).await
}

async fn returned(pair: [usize; 2]) -> Result<()> {
    let world = ready().await?;
    whole_seller(&world).await?;
    // No screen withholds on a purchase's return yet, and the database keeps
    // its lines. The day one does, the file is asked the same.
    raw(
        &world,
        "REMOVE EVENT invoice_line_of_a_return_is_the_purchase_s ON TABLE invoice_line",
        "",
    )
    .await?;
    withholds(&world).await?;
    let suppliers = at_home(&world, pair).await?;
    raw(
        &world,
        "UPDATE partner SET kind = 'both', version = version + 1 WHERE kind = 'customer'",
        "",
    )
    .await?;
    let mut walk = Walk::default();
    for buyer in suppliers {
        for number in ["SUP2026000000001", "A-17"] {
            for held in [false, true] {
                for code in CODES {
                    let what = format!(
                        "return to {}, {number}, withheld {held}, {code:?}",
                        buyer.kind
                    );
                    let back = sent_back(&world, &buyer.id, number).await?;
                    if held {
                        raw(
                            &world,
                            "UPDATE invoice_line SET withholding_code = '601',
                                 withholding_fraction = 0.4dec
                             WHERE invoice = type::record('invoice', $id) AND position = 1",
                            &back.row.id,
                        )
                        .await?;
                    }
                    coded(&world, &back, code, &[2]).await?;
                    let allowed = buyer.known
                        && number.len() == 16
                        && match code {
                            Some("555") => buyer.kind != "kamu",
                            Some("701" | "801") => !held,
                            code => !(held && exempts(code)),
                        };
                    walk.ask(&world, &back, None, allowed, &what).await?;
                }
            }
        }
    }
    walk.walked(&world, 56).await
}
