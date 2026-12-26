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

/// The file's totals are the note's own, and so are its lines added up.
async fn check_file(world: &World, sale: &Invoice, note: &notes::Note) -> Result<()> {
    let seller = xlarge_module_invoice::identity::get(&world.handle).await?;
    let xml = ubl::note_document(note, sale, &seller);
    let (head, lines) = xml.split_once("<cac:InvoiceLine>").expect("a line");
    let sum = |of: &[Decimal]| of.iter().copied().sum::<Decimal>();

    let vat = amounts(element(head, "TaxTotal"), "TaxAmount");
    assert_eq!((vat[0], sum(&vat[1..])), (note.vat, note.vat), "{xml}");
    let held = amounts(element(head, "WithholdingTaxTotal"), "TaxAmount");
    if note
        .lines
        .iter()
        .any(|line| line.withholding_code.is_some())
    {
        assert_eq!(
            (held[0], sum(&held[1..])),
            (note.withheld, note.withheld),
            "{xml}"
        );
    } else {
        assert_eq!((held.len(), note.withheld), (0, d("0")));
    }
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
        ("PayableAmount", note.net + note.vat - note.withheld),
    ] {
        assert_eq!(amounts(totals, tag), vec![value], "{tag} in {xml}");
    }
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

/// Two lines whose VAT is rounded on the total: the second holds one unit
/// less than its rate gives.
struct Short {
    currency: &'static str,
    rate: Option<&'static str>,
    /// The net and the VAT of each line.
    first: (&'static str, &'static str),
    second: (&'static str, &'static str),
    /// The smallest amount of the currency, which is what the lines differ by.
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
    unit: "0.001",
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
            let most = credit_at(&world, id, 2, of.first.0).await?;
            assert_eq!(most.vat, d(of.second.1), "all the VAT the line has");
            check_file(&world, &sale, &most).await?;
            let rest = credit_at(&world, id, 2, of.unit).await?;
            assert_eq!(rest.vat, d("0"), "none is left for the last unit");
            assert_eq!(most.withheld + rest.withheld, sale.lines[1].withheld);
            check_file(&world, &sale, &rest).await?;
            if !returned_first {
                let whole = credit_at(&world, id, 1, of.first.0).await?;
                assert_eq!(
                    (whole.vat, whole.withheld),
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
        Some("135.5"),
        &[("1", "0.030"), ("1", "0.040")],
        0,
    )
    .await?;
    let id = &sale.row.id;
    let (_, voiding) = return_part(&world, id, 1, "1").await?;
    credit_at(&world, id, 2, "0.030").await?;
    collections::void_return(&world.ctx, voiding).await?;
    let small = credit_at(&world, id, 2, "0.001").await?;
    twice(&world).await?;
    let entry = posted(&world.handle, &format!("note:{}", small.id)).await?;
    let vat = entry.iter().find(|line| line.0 == "391").expect("the VAT");
    assert_eq!((vat.1, vat.2), (d("0"), d("0.01")));
    credit_at(&world, id, 2, "0.009").await?;
    credit_at(&world, id, 1, "0.030").await?;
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

struct Order<'a> {
    world: &'a World,
    sale: Invoice,
    /// What the invoice put on 120, 391 and the withheld account.
    posted: [Decimal; 3],
    /// Per line, less what the live documents say they took.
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
            self.check_taxes(at, took);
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
        self.check_taxes(at, took);
        self.goods[at] -= qty;
        self.live.push((at, qty, took, voiding));
        self.check().await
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
    /// amount. Its running total then lies between that and the line's own
    /// difference, and is off only where meeting the rate would put this
    /// document, or the rest of the line in one piece, further than the
    /// smallest amount from its own net's tax.
    fn check_taxes(&self, at: usize, took: Part) {
        let told = || format!("{took:?} after {}", self.told);
        assert!(
            Decimal::ZERO <= took.held && took.held <= took.vat,
            "{}",
            told()
        );
        let line = &self.sale.lines[at];
        let left = self.left[at];
        if left.net.is_zero() {
            return;
        }
        let unit = Decimal::new(1, line.net.scale());
        let room = self.traded();
        let traded = !room.is_zero();
        let vat_taken = line.vat - left.vat;
        for (rate, base, tax, capped) in [
            (
                line.row.vat_rate / Decimal::ONE_HUNDRED,
                [line.net, line.net - left.net, took.net],
                [line.vat, vat_taken, took.vat],
                false,
            ),
            (
                line.row.withholding_fraction.unwrap_or_default(),
                [line.vat, vat_taken, took.vat],
                [line.withheld, line.withheld - left.held, took.held],
                true,
            ),
        ] {
            let exact = base[1] * rate;
            let wanted = exact.round_dp_with_strategy(
                line.net.scale(),
                rust_decimal::RoundingStrategy::MidpointAwayFromZero,
            );
            let own = tax[0] - base[0] * rate;
            if !traded && own.abs() <= unit {
                assert!((tax[2] - base[2] * rate).abs() <= unit, "{}", told());
            }
            if tax[1] == wanted {
                continue;
            }
            let leaning = exact + own;
            assert!(
                tax[1] >= wanted.min(leaning) - room && tax[1] <= wanted.max(leaning) + room,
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
    let unit = Decimal::new(1, places);
    for _ in 0..dice.between(2, 8) {
        let at = usize::try_from(dice.below(order.left.len() as i64)).expect("a line");
        match dice.below(7) {
            6 => order.pay_and_refund(dice).await?,
            0..=2 => {
                let mut taking = Vec::new();
                let both = dice.below(4) == 0;
                for (line, part) in order.left.iter().enumerate() {
                    let left = part.net;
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
            order.credit(&[(at, order.left[at].net)]).await?;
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
