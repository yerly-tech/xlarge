//! A shelf a late till sale took below zero, and what becomes of it: counted,
//! filled at another price, sold out, sent back, moved. The stock account and
//! the stock list stay equal at every step and end at nothing.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use xlarge_module_stock::model::Moving;
use xlarge_module_stock::published::{self, Selling};
use xlarge_module_stock::{actions, counts, landed, levels, transfers, worth};
use xlarge_platform::books;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle};
use xlarge_platform::error::Result;

use crate::counts::{approve_everything, december, new_product};

fn d(text: &str) -> Decimal {
    text.parse().expect("a number")
}

/// One thing that happens to the goods on a shelf.
enum Step<'a> {
    /// Entered from the supplier: how many, for how much.
    Enter(&'a str, &'a str),
    /// Sold without a connection, and sent when it came back.
    Late(&'a str),
    /// A stocktake finds this many, and a manager approves the difference.
    Count(&'a str),
    /// Sold with a connection.
    Sold(&'a str),
    /// Thrown away.
    Scrap(&'a str),
    /// Sent back to the supplier, who takes this much off what is owed.
    Back(&'a str, &'a str),
    /// Entered onto the second shelf.
    EnterLab(&'a str, &'a str),
    /// By hand from the second shelf to the first.
    Across(&'a str),
    /// The same, given out to the first once a manager approved it.
    Approved(&'a str),
    /// By a transfer document to another shelf, which everything after it uses.
    Sent(&'a str),
    /// Sent from the second shelf to the first, and on its way.
    Leaves(&'a str),
    /// What was on its way is there.
    Arrives,
    /// Sold with a connection from the second shelf.
    SoldLab(&'a str),
    /// A customer brings goods back, at the cost named.
    Returned(&'a str, &'a str),
    /// Freight paid for the last goods entered.
    Freight(i64),
    /// The late sale of this number undone: how many it was.
    Undone(usize, &'a str),
}
use Step::*;

struct Shop {
    _db: Option<Db>,
    handle: Handle,
    keeper: Ctx,
    manager: Option<Ctx>,
    sku: &'static str,
    shelf: &'static str,
    company: String,
    /// What the supplier was paid, which no step here tells the books.
    paid: Decimal,
    late: usize,
    /// The transfer on its way.
    way: Option<String>,
}

impl Shop {
    async fn open() -> Result<Self> {
        let (db, handle, keeper, manager) = december().await?;
        new_product(&handle, "INK").await?;
        Ok(Self {
            _db: Some(db),
            handle,
            keeper,
            manager: Some(manager),
            sku: "INK",
            shelf: "STOCK",
            company: "the".into(),
            paid: Decimal::ZERO,
            late: 0,
            way: None,
        })
    }

    async fn moves(
        &self,
        reason: &str,
        from: &str,
        to: &str,
        qty: &str,
        value: Option<Decimal>,
    ) -> Result<()> {
        let moving = Moving {
            sku: self.sku.into(),
            lot: None,
            from: from.into(),
            to: to.into(),
            qty: d(qty),
            unit: None,
            value,
            reference: None,
        };
        let today = self.keeper.today().to_string();
        let handle = self.keeper.handle();
        actions::move_stock(handle, self.keeper.actor(), reason, moving, &today)
            .await
            .map(|_| ())
    }

    fn line(&self, qty: &str) -> Vec<Selling> {
        vec![Selling {
            sku: self.sku.into(),
            lot: None,
            shelf: self.shelf.into(),
            qty: d(qty),
            reference: format!("LATE-{}", self.late),
        }]
    }

    /// Sold at `at` without a connection, and sent now.
    async fn late_since(&mut self, qty: &str, at: DateTime<Utc>) -> Result<()> {
        self.late += 1;
        let (handle, by) = (self.keeper.handle(), self.keeper.actor());
        let (key, today) = (format!("late-{}", self.late), self.keeper.today().date);
        published::recorded_sale(handle, by, &key, self.line(qty), at, today, today)
            .await?
            .append_to(handle.guarded("LET $other_work = true;"))
            .run()
            .await
            .map(|_| ())
    }

    /// The late sales whose shelf is asked to be counted again, and what the
    /// list on hand says of the product.
    async fn count_again(&self) -> Result<(Vec<String>, String)> {
        let lines = books::recounts(self.keeper.handle()).await?;
        let lines = lines.iter();
        let lines = lines.map(|line| format!("{} {} {}", line.sale, line.sku, line.place));
        let all = levels::levels(self.keeper.handle(), None, "2026-10-02").await?;
        let level = all.into_iter().find(|level| level.sku == self.sku);
        Ok((lines.collect(), level.expect("a level").state))
    }

    async fn take(&mut self, step: &Step<'_>) -> Result<()> {
        match step {
            Enter(qty, value) => {
                self.paid += d(value);
                self.moves("receipt", "SUPPLIER", self.shelf, qty, Some(d(value)))
                    .await?;
            }
            Late(qty) => self.late_since(qty, chrono::Utc::now()).await?,
            Count(qty) => {
                let place = self.shelf.to_string();
                let count = counts::open_count(&self.keeper, counts::Opening { place }).await?;
                let line = counts::Counting {
                    id: count.id.clone(),
                    sku: self.sku.into(),
                    variant: None,
                    lot: None,
                    place: self.shelf.into(),
                    counted: d(qty),
                };
                counts::count_line(&self.keeper, line).await?;
                counts::close_count(&self.keeper, &count.id).await?;
                if let Some(manager) = &self.manager {
                    approve_everything(&self.handle, manager).await?;
                }
            }
            Sold(qty) => {
                self.moves("issue", self.shelf, "CUSTOMER", qty, None)
                    .await?
            }
            Scrap(qty) => self.moves("scrap", self.shelf, "SCRAP", qty, None).await?,
            Back(qty, value) => {
                self.paid -= d(value);
                self.moves("return", self.shelf, "SUPPLIER", qty, Some(-d(value)))
                    .await?;
            }
            EnterLab(qty, value) => {
                self.paid += d(value);
                self.moves("receipt", "SUPPLIER", "LAB", qty, Some(d(value)))
                    .await?;
            }
            Across(qty) => {
                self.moves("transfer", "LAB", self.shelf, qty, None).await?;
            }
            Approved(qty) => {
                self.handle
                    .conn()
                    .query(
                        "CREATE approval_policy SET subject = 'stock.issuing',
                             from_amount = 1dec, steps = ['manager']",
                    )
                    .await?
                    .check()?;
                let giving = Moving {
                    sku: self.sku.into(),
                    lot: None,
                    from: "LAB".into(),
                    to: self.shelf.into(),
                    qty: d(qty),
                    unit: None,
                    value: None,
                    reference: None,
                };
                let waiting = actions::issue(&self.keeper, giving).await?;
                assert_eq!(waiting["waiting"], true, "{waiting}");
                let manager = self.manager.as_ref().expect("a manager");
                assert_eq!(approve_everything(&self.handle, manager).await?, 1);
            }
            Sent(qty) => {
                let sending = transfers::NewTransfer {
                    from: self.shelf.into(),
                    to: "LAB".into(),
                    note: None,
                };
                let made = transfers::new_transfer(&self.keeper, sending).await?;
                let line = crate::counts::line(&made.id, self.sku, qty);
                transfers::add_line(&self.keeper, line).await?;
                transfers::send(&self.keeper, &made.id).await?;
                transfers::receive(&self.keeper, &made.id).await?;
                self.shelf = "LAB";
            }
            Leaves(qty) => {
                let sending = transfers::NewTransfer {
                    from: "LAB".into(),
                    to: self.shelf.into(),
                    note: None,
                };
                let made = transfers::new_transfer(&self.keeper, sending).await?;
                let line = crate::counts::line(&made.id, self.sku, qty);
                transfers::add_line(&self.keeper, line).await?;
                transfers::send(&self.keeper, &made.id).await?;
                self.way = Some(made.id);
            }
            Arrives => {
                let id = self.way.take().expect("goods on their way");
                transfers::receive(&self.keeper, &id).await?;
            }
            SoldLab(qty) => self.moves("issue", "LAB", "CUSTOMER", qty, None).await?,
            Returned(qty, value) => {
                self.moves("return", "CUSTOMER", self.shelf, qty, Some(d(value)))
                    .await?;
            }
            Freight(amount) => {
                let (handle, by) = (self.keeper.handle(), self.keeper.actor());
                let entered: Vec<String> = handle
                    .conn()
                    .query(
                        "SELECT VALUE record::id(id) FROM (SELECT id, at FROM stock_move
                             WHERE reason = 'receipt' AND qty > 0dec ORDER BY at DESC LIMIT 1)",
                    )
                    .await?
                    .take(0)?;
                let paid = landed::NewLanded {
                    code: "FREIGHT-1".into(),
                    kind: "freight".into(),
                    method: "qty".into(),
                    amount: amount * 100,
                    moves: entered,
                    note: None,
                };
                let today = self.keeper.today().to_string();
                let made = landed::add(handle, by, &today, paid).await?;
                let at = landed::At {
                    id: made.id,
                    version: made.version,
                };
                landed::post(&self.keeper, at).await?;
            }
            Undone(number, qty) => {
                let (handle, by) = (self.keeper.handle(), self.keeper.actor());
                let mut line = self.line(qty);
                line[0].reference = format!("LATE-{number}");
                let (key, today) = (format!("late-{number}"), self.keeper.today().to_string());
                published::recorded_return(handle, by, &key, line, &today)
                    .await?
                    .append_to(handle.guarded("LET $other_work = true;"))
                    .run()
                    .await?;
            }
        }
        Ok(())
    }

    /// What the stock account holds, and what the list says, by the moving
    /// average and first in, first out.
    async fn stands(&self) -> Result<(Decimal, Decimal, Decimal)> {
        let told: Vec<serde_json::Value> = self
            .handle
            .conn()
            .query(
                "SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due'
                 AND (payload.company ?? 'the') = $company",
            )
            .bind(("company", self.company.clone()))
            .await?
            .take(0)?;
        let mut account = self.paid;
        for entry in told {
            let amount = d(entry["amount"].as_str().expect("an amount"));
            let lines = entry["lines"].as_array().expect("lines");
            let sum: Decimal = lines
                .iter()
                .map(|line| d(line["cost"].as_str().expect("a cost")))
                .sum();
            // Freight names no goods.
            if entry["kind"] != "receipt.stock" {
                assert_eq!(sum, amount, "an entry and its lines: {entry}");
            }
            account += match entry["kind"].as_str().expect("a kind") {
                "stocktake.surplus" | "return.cost" | "receipt.stock" => amount,
                "delivery.cost" | "stock.scrap" | "stocktake.shortage" => -amount,
                kind => panic!("{kind}"),
            };
        }
        let today = self.keeper.today().date;
        let rows = worth::on_day(self.keeper.handle(), today, "UTC").await?;
        let ink = rows
            .iter()
            .find(|row| row.sku == self.sku && row.company == self.company);
        let (list, fifo) = ink.map_or((Decimal::ZERO, Decimal::ZERO), |row| (row.value, row.fifo));
        let shown = |amount: Decimal| amount.round_dp(2).normalize();
        Ok((shown(account), shown(list), shown(fifo)))
    }

    /// What the goods that came settled, as the books were told.
    async fn settled(&self) -> Result<Vec<Decimal>> {
        let told: Vec<String> = self
            .handle
            .conn()
            .query(
                "SELECT VALUE payload.amount FROM (SELECT payload, at, id FROM _outbox
                     WHERE name = 'books.entry_due'
                       AND string::ends_with(payload.document, ':settled') ORDER BY at, id)",
            )
            .await?
            .take(0)?;
        Ok(told.iter().map(|amount| d(amount).normalize()).collect())
    }

    /// The running value, which the next line is costed from.
    async fn running(&self) -> Result<Decimal> {
        let values: Vec<Decimal> = self
            .handle
            .conn()
            .query(
                "SELECT VALUE value FROM stock_cost
                 WHERE product.sku = $sku AND record::id(company) = $company",
            )
            .bind(("sku", self.sku))
            .bind(("company", self.company.clone()))
            .await?
            .take(0)?;
        Ok(values.iter().sum::<Decimal>().round_dp(2).normalize())
    }

    /// Every step, with what account and list hold after it. The running
    /// value is the same but for goods on their way.
    async fn walks(&mut self, name: &str, steps: &[(Step<'_>, &str)]) -> Result<()> {
        for (at, (step, holds)) in steps.iter().enumerate() {
            self.take(step).await?;
            let (account, list, _) = self.stands().await?;
            assert_eq!((account, list), (d(holds), d(holds)), "{name}, step {at}");
            if self.way.is_none() {
                assert_eq!(
                    self.running().await?,
                    d(holds),
                    "{name}, step {at}: running"
                );
            }
        }
        let (_, _, fifo) = self.stands().await?;
        if steps.last().is_some_and(|(_, holds)| *holds == "0") {
            assert_eq!(fifo, Decimal::ZERO, "{name}: first in, first out");
        }
        Ok(())
    }
}

/// One worth 10 on the shelf, three sold late: two short, worth 20 less than
/// nothing. The count finds four, so six are found, at the 10 the shelf
/// carries. The four sell out at their own cost.
#[tokio::test]
async fn a_short_shelf_counted_and_sold_out_leaves_account_and_list_equal() -> Result<()> {
    let steps = [
        (Enter("1", "10"), "10"),
        (Late("3"), "-20"),
        (Count("4"), "40"),
        (Sold("4"), "0"),
    ];
    Shop::open().await?.walks("counted", &steps).await
}

/// Five short, worth 50 less than nothing, and filled at another price. The
/// five that cover them settle the difference at once, the one left is worth
/// its own price, and whatever line takes it leaves nothing behind.
#[tokio::test]
async fn a_short_shelf_filled_at_another_price_ends_at_nothing() -> Result<()> {
    let short = || [(Enter("1", "10"), "10"), (Late("6"), "-50")];
    for (name, after) in [
        (
            "cheaper, sold",
            vec![(Enter("6", "48"), "8"), (Sold("1"), "0")],
        ),
        (
            "cheaper, sold late",
            vec![(Enter("6", "48"), "8"), (Late("1"), "0")],
        ),
        (
            "cheaper, scrapped",
            vec![(Enter("6", "48"), "8"), (Scrap("1"), "0")],
        ),
        (
            "cheaper, not found",
            vec![(Enter("6", "48"), "8"), (Count("0"), "0")],
        ),
        (
            "cheaper, sent back",
            vec![(Enter("6", "48"), "8"), (Back("1", "8"), "0")],
        ),
        (
            "cheaper, moved",
            vec![(Enter("6", "48"), "8"), (Sent("1"), "8"), (Sold("1"), "0")],
        ),
        ("dearer", vec![(Enter("6", "72"), "12"), (Sold("1"), "0")]),
        (
            // Three stay short at the 10 they had, and so does the one sold
            // late meanwhile.
            "in parts",
            vec![
                (Enter("2", "16"), "-30"),
                (Late("1"), "-40"),
                (Enter("5", "40"), "8"),
                (Sold("1"), "0"),
            ],
        ),
    ] {
        let mut shop = Shop::open().await?;
        shop.walks(name, &short()).await?;
        shop.walks(name, &after).await?;
    }
    Ok(())
}

/// Goods moved from a full shelf to the short one, by hand or on a manager's
/// yes, are the same goods: nothing they carry changes, below zero or at it.
#[tokio::test]
async fn goods_moved_onto_a_short_shelf_change_no_worth() -> Result<()> {
    let steps = [
        (Enter("1", "10"), "10"),
        (Late("6"), "-50"),
        (EnterLab("3", "24"), "-20"),
        (Across("1"), "-20"),
        (Approved("2"), "-20"),
        (EnterLab("2", "20"), "0"),
        (Across("2"), "0"),
        (Enter("1", "10"), "10"),
        (Sold("1"), "0"),
    ];
    Shop::open().await?.walks("across", &steps).await
}

/// The one left is worth its own price, and a late sale takes it at that.
/// Undone, it comes back at what it took.
#[tokio::test]
async fn a_late_sale_undone_brings_back_what_it_took() -> Result<()> {
    let mut shop = Shop::open().await?;
    let steps = [
        (Enter("1", "10"), "10"),
        (Late("6"), "-50"),
        (Enter("6", "48"), "8"),
        (Late("1"), "0"),
    ];
    shop.walks("undone", &steps).await?;
    shop.take(&Undone(2, "1")).await?;
    assert_eq!(shop.stands().await?, (d("8"), d("8"), d("8")));
    shop.walks("sold again", &[(Sold("1"), "0")]).await
}

/// Two companies, one shelf each. The south's goes below zero, is filled
/// cheaper and sold out; its books and its list end at nothing, and the first
/// company's goods keep their worth.
#[tokio::test]
async fn a_short_shelf_of_one_company_leaves_the_other_s_goods_alone() -> Result<()> {
    let world = crate::company::two_company_costs().await?;
    let shop = |keeper, shelf, company: &str, paid| Shop {
        _db: None,
        handle: world.handle.clone(),
        keeper,
        manager: None,
        sku: "ACID-1",
        shelf,
        company: company.into(),
        paid,
        late: 0,
        way: None,
    };
    let first = shop(world.a, "STOCK", "the", d("40"));
    let mut south = shop(world.b, "SOUTH-STOCK", "south", d("300"));
    let steps = [
        (Late("16"), "-180"),
        (Enter("7", "140"), "20"),
        (Sold("1"), "0"),
    ];
    south.walks("the south", &steps).await?;
    assert_eq!(first.stands().await?, (d("40"), d("40"), d("40")));
    Ok(())
}

/// Goods that cover what is missing settle the sales before them, and nothing
/// stays on a shelf that has no goods.
#[tokio::test]
async fn goods_that_fill_a_short_shelf_settle_what_was_already_sold() -> Result<()> {
    let short = || vec![(Enter("1", "10"), "10"), (Late("6"), "-50")];
    let then = |step| short().into_iter().chain([step]).collect::<Vec<_>>();
    for (name, steps, settled) in [
        (
            "nothing there",
            vec![(Late("5"), "0"), (Enter("5", "50"), "0")],
            vec!["50"],
        ),
        (
            "all of it, cheaper",
            then((Enter("5", "40"), "0")),
            vec!["-10"],
        ),
        ("one more", then((Enter("6", "48"), "8")), vec!["-10"]),
        ("a part", then((Enter("2", "16"), "-30")), vec!["-4"]),
        ("for nothing", then((Enter("5", "0"), "0")), vec!["-50"]),
        ("at the same price", then((Enter("7", "70"), "20")), vec![]),
        (
            "nearly all, and counted",
            vec![
                (Enter("1", "10"), "10"),
                (Late("11"), "-100"),
                (Enter("9", "72"), "-10"),
                (Count("5"), "50"),
                (Sold("5"), "0"),
            ],
            vec!["-18"],
        ),
        (
            // What a customer brings back at a cost of its own: that cost
            // comes out of cost of sales, and 4 more with it.
            "brought back by a customer",
            then((Returned("2", "16"), "-30")),
            vec!["-4"],
        ),
        (
            // Thirds, where no division comes out even.
            "thirds",
            vec![
                (Enter("3", "10"), "10"),
                (Late("5"), "-6.67"),
                (Enter("3", "10"), "3.33"),
                (Sold("1"), "0"),
            ],
            vec![],
        ),
    ] {
        let mut shop = Shop::open().await?;
        shop.walks(name, &steps).await?;
        let settled: Vec<Decimal> = settled.into_iter().map(d).collect();
        assert_eq!(shop.settled().await?, settled, "{name}");
    }
    Ok(())
}

/// The books are told of it once, as cost of sales, on the day the goods came
/// and under the line they came by. The sale's own document is not touched.
#[tokio::test]
async fn what_the_goods_settle_is_told_on_their_own_day() -> Result<()> {
    let mut shop = Shop::open().await?;
    shop.take(&Enter("1", "10")).await?;
    shop.take(&Late("6")).await?;
    let moving = Moving {
        sku: "INK".into(),
        lot: None,
        from: "SUPPLIER".into(),
        to: "STOCK".into(),
        qty: d("6"),
        unit: None,
        value: Some(d("48")),
        reference: Some("R-1".into()),
    };
    let (day, by) = ("2026-12-01", shop.keeper.actor());
    assert_ne!(shop.keeper.today().to_string(), day);
    actions::move_stock(shop.keeper.handle(), by, "receipt", moving, day).await?;
    let mut found = shop
        .handle
        .conn()
        .query(
            "SELECT VALUE payload FROM _outbox WHERE name = 'books.entry_due' ORDER BY at, id;
             SELECT VALUE record::id(id) FROM stock_move
                 WHERE reference = 'R-1' AND location.kind = 'internal';
             SELECT VALUE <string> settled FROM stock_move_cost WHERE reference = 'R-1'",
        )
        .await?;
    let told: Vec<serde_json::Value> = found.take(0)?;
    let line: Vec<String> = found.take(1)?;
    let settled: Vec<String> = found.take(2)?;
    assert_eq!(told.len(), 2, "the sale and the goods: {told:?}");
    let (sale, goods) = (&told[0], &told[1]);
    assert_eq!(d(sale["amount"].as_str().expect("an amount")), d("60"));
    assert_eq!(goods["document"], format!("stock_move:{}:settled", line[0]));
    assert_eq!(goods["kind"], books::kind::DELIVERY_COST);
    assert_eq!(goods["day"], day);
    assert_eq!(goods["reference"], "R-1");
    assert_eq!(d(goods["amount"].as_str().expect("an amount")), d("-10"));
    assert_eq!(goods["lines"][0]["sku"], "INK");
    assert_eq!(goods["lines"][0]["qty"], "0", "no goods moved");
    assert_eq!(d(&settled[0]), d("-10"), "kept on the line");
    Ok(())
}

/// A till sells three that nobody entered. The warehouse enters three, which
/// settle them, and sends them to the till. They left at nothing, the product
/// having no average, and arrive at nothing, whatever came in meanwhile.
#[tokio::test]
async fn goods_sent_at_nothing_arrive_at_nothing() -> Result<()> {
    let steps = [
        (Late("3"), "0"),
        (EnterLab("3", "30"), "0"),
        (Leaves("3"), "0"),
        (EnterLab("10", "100"), "100"),
        (Arrives, "100"),
        (SoldLab("10"), "0"),
    ];
    let mut shop = Shop::open().await?;
    shop.walks("sent at nothing", &steps).await?;
    assert_eq!(shop.settled().await?, [d("30")], "once, for the three sold");
    Ok(())
}

/// Goods on their way are not sold. What comes in meanwhile is not settled
/// against them, and what they left at arrives with them.
#[tokio::test]
async fn goods_on_their_way_are_not_missing() -> Result<()> {
    for (name, steps, settled) in [
        (
            // Two left and five sold: three short by the shelves, and ten on
            // their way.
            "only on their way",
            vec![
                (EnterLab("12", "120"), "120"),
                (Leaves("10"), "120"),
                (Late("5"), "70"),
                (Enter("4", "80"), "150"),
                (Arrives, "150"),
                (SoldLab("2"), "122.73"),
                (Sold("9"), "0"),
            ],
            vec![],
        ),
        (
            // All there was is on its way, and three are sold meanwhile at
            // nothing. They settle those three as they arrive.
            "sold meanwhile",
            vec![
                (EnterLab("3", "30"), "30"),
                (Leaves("3"), "30"),
                (Late("3"), "30"),
                (Arrives, "0"),
            ],
            vec!["30"],
        ),
        (
            // Eight sold and three on their way: five are missing.
            "some of both",
            vec![
                (EnterLab("3", "30"), "30"),
                (Leaves("3"), "30"),
                (Late("8"), "30"),
                (Enter("5", "50"), "30"),
                (Arrives, "0"),
            ],
            vec!["50", "30"],
        ),
    ] {
        let mut shop = Shop::open().await?;
        shop.walks(name, &steps).await?;
        let settled: Vec<Decimal> = settled.into_iter().map(d).collect();
        assert_eq!(shop.settled().await?, settled, "{name}");
    }
    Ok(())
}

/// A late sale undone is not new goods: it brings back exactly what it took,
/// and settles only what would be left on a shelf with no goods.
#[tokio::test]
async fn a_late_sale_undone_settles_nothing_of_its_own() -> Result<()> {
    for (name, steps, settled) in [
        (
            "still short",
            vec![
                (Enter("1", "10"), "10"),
                (Late("3"), "-20"),
                (Late("2"), "-40"),
                (Undone(1, "3"), "-10"),
                (Enter("1", "10"), "0"),
            ],
            vec![],
        ),
        (
            // The first took nothing and was covered at 10, the second took
            // its 30. With the first back at 10 there is nothing there.
            "nothing left",
            vec![
                (Late("1"), "0"),
                (Enter("3", "30"), "20"),
                (Late("3"), "-10"),
                (Undone(1, "1"), "0"),
            ],
            vec!["10"],
        ),
    ] {
        let mut shop = Shop::open().await?;
        shop.walks(name, &steps).await?;
        let settled: Vec<Decimal> = settled.into_iter().map(d).collect();
        assert_eq!(shop.settled().await?, settled, "{name}");
    }
    Ok(())
}

/// Goods that came after a late sale covered it. Undone, as many of its pieces
/// as they covered come back at their price, the rest at what the sale took.
/// Where no sale is left, all that was paid is on the shelf and nothing in cost
/// of sales, in whatever order the sales are undone.
#[tokio::test]
async fn a_late_sale_undone_after_its_goods_came_brings_them_back_at_their_price() -> Result<()> {
    let six = || vec![(Enter("1", "10"), "10"), (Late("6"), "-50")];
    let then = |steps: Vec<_>| six().into_iter().chain(steps).collect::<Vec<_>>();
    // Three sold, two of them covered at 10, three more sold, four came at 12.
    let mixed = || {
        vec![
            (Late("3"), "0"),
            (Enter("2", "20"), "0"),
            (Late("3"), "0"),
            (Enter("4", "48"), "0"),
        ]
    };
    let mix = |steps: Vec<_>| mixed().into_iter().chain(steps).collect::<Vec<_>>();
    for (name, steps, settled) in [
        (
            "nothing was there",
            vec![
                (Late("5"), "0"),
                (Enter("5", "50"), "0"),
                (Undone(1, "5"), "50"),
            ],
            vec!["50"],
        ),
        (
            "one was there",
            then(vec![(Enter("6", "48"), "8"), (Undone(1, "6"), "58")]),
            vec!["-10"],
        ),
        (
            "a part had come",
            then(vec![(Enter("2", "16"), "-30"), (Undone(1, "6"), "26")]),
            vec!["-4"],
        ),
        (
            "nothing had come",
            then(vec![(Undone(1, "6"), "10")]),
            vec![],
        ),
        (
            "at the same price",
            then(vec![(Enter("5", "50"), "0"), (Undone(1, "6"), "60")]),
            vec![],
        ),
        (
            // Three back, two of them at 8. Those two cover what the rest of
            // the sale still misses, and the rest takes them back in turn.
            "returned in two parts",
            then(vec![
                (Enter("2", "16"), "-30"),
                (Undone(1, "3"), "0"),
                (Undone(1, "3"), "26"),
            ]),
            vec!["-4", "-4"],
        ),
        (
            "two sales",
            vec![
                (Late("3"), "0"),
                (Late("3"), "0"),
                (Enter("6", "72"), "0"),
                (Undone(1, "3"), "36"),
                (Undone(2, "3"), "72"),
            ],
            vec!["72"],
        ),
        (
            "two sales, three came",
            vec![
                (Late("3"), "0"),
                (Late("3"), "0"),
                (Enter("3", "36"), "0"),
                (Undone(1, "3"), "0"),
                (Undone(2, "3"), "36"),
            ],
            vec!["36", "36"],
        ),
        (
            "three sales, three came",
            vec![
                (Late("3"), "0"),
                (Late("3"), "0"),
                (Late("3"), "0"),
                (Enter("3", "36"), "0"),
                (Undone(2, "3"), "0"),
                (Undone(1, "3"), "0"),
                (Undone(3, "3"), "36"),
            ],
            vec!["36", "36", "36"],
        ),
        (
            "two prices, the first one first",
            mix(vec![(Undone(1, "3"), "34"), (Undone(2, "3"), "68")]),
            vec!["20", "48"],
        ),
        (
            "two prices, the last one first",
            mix(vec![(Undone(2, "3"), "36"), (Undone(1, "3"), "68")]),
            vec!["20", "48"],
        ),
        (
            // The first was covered in full before the second was made.
            "one after the other",
            vec![
                (Late("3"), "0"),
                (Enter("3", "30"), "0"),
                (Late("3"), "0"),
                (Enter("3", "60"), "0"),
                (Undone(1, "3"), "30"),
                (Undone(2, "3"), "90"),
            ],
            vec!["30", "60"],
        ),
        (
            "the first back while the second is missing",
            vec![
                (Late("3"), "0"),
                (Enter("3", "30"), "0"),
                (Late("3"), "0"),
                (Undone(1, "3"), "0"),
                (Undone(2, "3"), "30"),
            ],
            vec!["30", "30"],
        ),
        (
            "covered by goods that were on their way",
            vec![
                (EnterLab("3", "30"), "30"),
                (Leaves("3"), "30"),
                (Late("3"), "30"),
                (Arrives, "0"),
                (Undone(1, "3"), "30"),
            ],
            vec!["30"],
        ),
        (
            "some on their way and some entered",
            vec![
                (EnterLab("3", "30"), "30"),
                (Leaves("3"), "30"),
                (Late("8"), "30"),
                (Enter("5", "60"), "30"),
                (Arrives, "0"),
                (Undone(1, "8"), "90"),
            ],
            vec!["60", "30"],
        ),
        (
            // The first was sold from goods that were there. Back on the shelf,
            // they cover the second, and the second brings them back.
            "sold from the shelf, back while another is missing",
            vec![
                (Enter("2", "24"), "24"),
                (Late("2"), "0"),
                (Late("1"), "0"),
                (Undone(1, "2"), "12"),
                (Undone(2, "1"), "24"),
            ],
            vec!["12"],
        ),
        (
            // Goods that came while there was enough covered nothing.
            "never short",
            vec![
                (Enter("10", "100"), "100"),
                (Late("3"), "70"),
                (Enter("7", "140"), "210"),
                (Undone(1, "3"), "240"),
            ],
            vec![],
        ),
    ] {
        let mut shop = Shop::open().await?;
        shop.walks(name, &steps).await?;
        let (_, list, fifo) = shop.stands().await?;
        assert_eq!(fifo, list, "{name}: first in, first out");
        let settled: Vec<Decimal> = settled.into_iter().map(d).collect();
        assert_eq!(shop.settled().await?, settled, "{name}");
        // What came back is sold again, and leaves nothing behind.
        let there: Vec<Decimal> = shop
            .handle
            .conn()
            .query("SELECT VALUE qty FROM stock_cost WHERE product.sku = 'INK'")
            .await?
            .take(0)?;
        let last = there[0].normalize().to_string();
        shop.walks(name, &[(Sold(&last), "0")]).await?;
    }
    Ok(())
}

/// A line of goods keeps how many missing ones it covered, also where they cost
/// what the sale had taken and nothing was settled.
#[tokio::test]
async fn a_line_keeps_how_many_it_covered() -> Result<()> {
    let mut shop = Shop::open().await?;
    let steps = [
        (Enter("1", "10"), "10"),
        (Late("6"), "-50"),
        (Enter("2", "20"), "-30"),
        (Enter("4", "32"), "8"),
        (Enter("1", "8"), "16"),
    ];
    shop.walks("covered", &steps).await?;
    let kept: Vec<Option<Decimal>> = shop
        .handle
        .conn()
        .query(
            "SELECT VALUE covered FROM
                 (SELECT covered, at FROM stock_move_cost
                  WHERE qty > 0dec AND product.sku = 'INK' ORDER BY at)",
        )
        .await?
        .take(0)?;
    assert_eq!(kept, [None, Some(d("2")), Some(d("3")), None]);
    Ok(())
}

/// Freight is part of what the goods cost. Where none of them is left, or less
/// than none, they are sold, and the freight goes on to cost of sales. Goods on
/// their way still carry it.
#[tokio::test]
async fn freight_for_goods_that_are_sold_is_cost_of_sales() -> Result<()> {
    for (name, steps) in [
        (
            "there",
            vec![
                (Enter("1", "10"), "10"),
                (Freight(5), "15"),
                (Sold("1"), "0"),
            ],
        ),
        (
            "none left",
            vec![
                (Enter("1", "10"), "10"),
                (Sold("1"), "0"),
                (Freight(5), "0"),
            ],
        ),
        (
            "short",
            vec![
                (Enter("1", "10"), "10"),
                (Late("6"), "-50"),
                (Freight(5), "-50"),
                (Enter("5", "50"), "0"),
            ],
        ),
        (
            "on their way",
            vec![
                (EnterLab("3", "30"), "30"),
                (Leaves("3"), "30"),
                (Freight(5), "35"),
                (Arrives, "35"),
                (Sold("3"), "0"),
            ],
        ),
    ] {
        Shop::open().await?.walks(name, &steps).await?;
    }
    Ok(())
}

/// A workspace that never was below zero: every door, at the amounts it had
/// before the rule, and no line that settled anything.
#[tokio::test]
async fn a_shelf_that_never_was_short_keeps_every_amount() -> Result<()> {
    let steps = [
        (Enter("10", "100"), "100"),
        (Sold("3"), "70"),
        (Enter("3", "42"), "112"),
        (Late("2"), "89.6"),
        (Undone(1, "2"), "112"),
        (Count("11"), "123.2"),
        (Scrap("1"), "112"),
        (Back("2", "20"), "92"),
        (EnterLab("2", "28"), "120"),
        (Leaves("2"), "120"),
        (Enter("2", "48"), "168"),
        (Arrives, "168"),
        (Returned("1", "13"), "181"),
        (Sent("13"), "181"),
        (Sold("13"), "0"),
    ];
    let mut shop = Shop::open().await?;
    shop.walks("never short", &steps).await?;
    assert_eq!(shop.settled().await?, [], "the books");
    let lines: Vec<bool> = shop
        .handle
        .conn()
        .query("SELECT VALUE settled = NONE FROM stock_move_cost")
        .await?
        .take(0)?;
    assert!(
        lines.len() > 15 && lines.iter().all(|none| *none),
        "{lines:?}"
    );
    Ok(())
}

/// Five on the shelf and three sold without a connection. What a count that
/// ran meanwhile says decides whether the shelf is asked for again.
#[tokio::test]
async fn a_shelf_counted_between_a_late_sale_and_its_arrival_is_counted_again() -> Result<()> {
    let asked = || (vec!["LATE-1 INK STOCK".to_string()], "recount".to_string());
    let quiet = || (vec![], "none".to_string());
    let stocked = async || -> Result<(Shop, DateTime<Utc>)> {
        let mut shop = Shop::open().await?;
        shop.take(&Enter("5", "50")).await?;
        Ok((shop, Utc::now()))
    };
    // The count finds two, or what the books say: either way it came after
    // the sale and before its arrival.
    for (found, left) in [("2", "-10"), ("5", "20")] {
        let (mut shop, sold) = stocked().await?;
        shop.take(&Count(found)).await?;
        assert_eq!(shop.count_again().await?, quiet(), "{found}");
        shop.late_since("3", sold).await?;
        assert_eq!(shop.count_again().await?, asked(), "{found}");
        assert_eq!(shop.stands().await?.0, d(left), "nothing is put back");
        shop.take(&Count("2")).await?;
        assert_eq!(shop.count_again().await?, quiet(), "{found}");
        assert_eq!(shop.stands().await?.0, d("20"), "{found}");
    }

    // Counted first and sold after: the sale is no surprise to the count.
    let (mut shop, _) = stocked().await?;
    shop.take(&Count("5")).await?;
    shop.take(&Late("3")).await?;
    assert_eq!(shop.count_again().await?, quiet(), "counted before");

    // The sale is undone, and its goods are back where the count had them.
    let (mut shop, sold) = stocked().await?;
    shop.take(&Count("5")).await?;
    shop.late_since("3", sold).await?;
    assert_eq!(shop.count_again().await?, asked(), "to be undone");
    let (handle, today) = (shop.keeper.handle(), shop.keeper.today().to_string());
    let (by, line) = (shop.keeper.actor(), shop.line("3"));
    published::recorded_return(handle, by, "late-1", line, &today)
        .await?
        .append_to(handle.guarded("LET $other_work = true;"))
        .run()
        .await?;
    assert_eq!(shop.count_again().await?, quiet(), "undone");
    Ok(())
}

/// The count had the three gone, and they are back: five on the shelf and two in
/// the books. Undone or not, the shelf is asked for until it is counted.
#[tokio::test]
async fn a_late_sale_undone_after_its_count_is_still_asked_for() -> Result<()> {
    let asked = || (vec!["LATE-1 INK STOCK".to_string()], "recount".to_string());
    let mut shop = Shop::open().await?;
    shop.take(&Enter("5", "50")).await?;
    let sold = Utc::now();
    shop.take(&Count("2")).await?;
    shop.late_since("3", sold).await?;
    shop.take(&Undone(1, "3")).await?;
    assert_eq!(shop.stands().await?.0, d("20"), "two in the books");
    assert_eq!(shop.count_again().await?, asked(), "undone");
    shop.take(&Count("5")).await?;
    assert_eq!(shop.count_again().await?, (vec![], "none".into()));
    assert_eq!(shop.stands().await?.0, d("50"));
    Ok(())
}

/// The first count's shortage waits for a manager while the shelf is counted
/// again. Approved after that, it takes the three once more, so the second
/// count does not answer for the shelf. Refused, it does.
#[tokio::test]
async fn a_recount_does_not_answer_for_a_shortage_that_still_waits() -> Result<()> {
    let asked = || (vec!["LATE-1 INK STOCK".to_string()], "recount".to_string());
    let quiet = || (vec![], "none".to_string());
    for decision in ["approved", "rejected"] {
        let mut shop = Shop::open().await?;
        shop.take(&Enter("10", "100")).await?;
        let sold = Utc::now();
        let manager = shop.manager.take().expect("a manager");
        shop.take(&Count("7")).await?;
        shop.late_since("3", sold).await?;
        assert_eq!(shop.count_again().await?, asked(), "the sale arrived");
        shop.take(&Count("7")).await?;
        assert_eq!(shop.count_again().await?, asked(), "the shortage waits");
        let steps: Vec<String> = shop
            .handle
            .conn()
            .query("SELECT VALUE record::id(id) FROM approval_step WHERE decision = NONE")
            .await?
            .take(0)?;
        assert_eq!(steps.len(), 1, "the second count found what the books say");
        let effects = xlarge_module_stock::approvals::definitions();
        xlarge_platform::approval::decide(&manager, &effects, &steps[0], decision).await?;
        if decision == "rejected" {
            assert_eq!(shop.count_again().await?, quiet(), "refused");
            continue;
        }
        assert_eq!(shop.stands().await?.0, d("40"), "taken once more");
        assert_eq!(shop.count_again().await?, asked(), "approved");
        shop.manager = Some(manager);
        shop.take(&Count("7")).await?;
        assert_eq!(shop.count_again().await?, quiet(), "counted again");
        assert_eq!(shop.stands().await?.0, d("70"));
    }
    Ok(())
}

/// A count that is still open has changed nothing yet, one that is called off
/// never does, and another shelf's says nothing of this one.
#[tokio::test]
async fn a_late_sale_is_asked_about_only_by_a_closed_count_of_its_shelf() -> Result<()> {
    for (place, closes) in [("STOCK", true), ("STOCK", false), ("LAB", true)] {
        let mut shop = Shop::open().await?;
        shop.take(&Enter("5", "50")).await?;
        shop.take(&EnterLab("5", "50")).await?;
        let sold = Utc::now();
        let opening = counts::Opening {
            place: place.into(),
        };
        let count = counts::open_count(&shop.keeper, opening).await?;
        let line = counts::Counting {
            id: count.id.clone(),
            sku: "INK".into(),
            variant: None,
            lot: None,
            place: place.into(),
            counted: d("2"),
        };
        counts::count_line(&shop.keeper, line).await?;
        shop.late_since("3", sold).await?;
        assert_eq!(shop.count_again().await?, (vec![], "none".into()), "open");
        if closes {
            counts::close_count(&shop.keeper, &count.id).await?;
        } else {
            counts::cancel_count(&shop.keeper, &count.id).await?;
        }
        let asked = shop.count_again().await?.0;
        let expected = usize::from(place == "STOCK" && closes);
        assert_eq!(asked.len(), expected, "{place}, closed: {closes}");
    }
    Ok(())
}

/// The south's late sale and the south's count: the first company reads
/// neither, and its list says nothing.
#[tokio::test]
async fn a_shelf_to_count_again_is_its_own_company_s() -> Result<()> {
    let world = crate::company::two_company_costs().await?;
    let sold = Utc::now();
    let mut south = Shop {
        _db: None,
        handle: world.handle.clone(),
        keeper: world.b,
        manager: None,
        sku: "ACID-1",
        shelf: "SOUTH-STOCK",
        company: "south".into(),
        way: None,
        paid: d("300"),
        late: 0,
    };
    south.take(&Count("10")).await?;
    south.late_since("1", sold).await?;
    let (asked, level) = south.count_again().await?;
    assert_eq!((asked.len(), level.as_str()), (1, "recount"));
    assert_eq!(books::recounts(world.a.handle()).await?, vec![]);
    Ok(())
}
