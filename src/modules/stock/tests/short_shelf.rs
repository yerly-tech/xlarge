//! A shelf a late till sale took below zero, and what becomes of it: counted,
//! filled at another price, sold out, sent back, moved. The stock account and
//! the stock list stay equal at every step and end at nothing.

use rust_decimal::Decimal;
use xlarge_module_stock::model::Moving;
use xlarge_module_stock::published::{self, Selling};
use xlarge_module_stock::{actions, counts, transfers, worth};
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
    /// By a transfer document to another shelf, which everything after it uses.
    Sent(&'a str),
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

    async fn take(&mut self, step: &Step<'_>) -> Result<()> {
        let today = self.keeper.today().date;
        match step {
            Enter(qty, value) => {
                self.paid += d(value);
                self.moves("receipt", "SUPPLIER", self.shelf, qty, Some(d(value)))
                    .await?;
            }
            Late(qty) => {
                self.late += 1;
                let handle = self.keeper.handle();
                let key = format!("late-{}", self.late);
                let by = self.keeper.actor();
                published::recorded_sale(handle, by, &key, self.line(qty), today, today)
                    .await?
                    .append_to(handle.guarded("LET $other_work = true;"))
                    .run()
                    .await?;
            }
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
                let manager = self.manager.as_ref().expect("a manager");
                approve_everything(&self.handle, manager).await?;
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
            assert_eq!(sum, amount, "an entry and its lines: {entry}");
            account += match entry["kind"].as_str().expect("a kind") {
                "stocktake.surplus" | "return.cost" => amount,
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

    /// Every step, with what account and list hold after it.
    async fn walks(&mut self, name: &str, steps: &[(Step<'_>, &str)]) -> Result<()> {
        for (at, (step, holds)) in steps.iter().enumerate() {
            self.take(step).await?;
            let (account, list, _) = self.stands().await?;
            assert_eq!((account, list), (d(holds), d(holds)), "{name}, step {at}");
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

/// Five short, worth 50 less than nothing, and filled at another price. What
/// is left carries the difference, and the line that empties the shelf takes
/// it with its sign, whatever that line is.
#[tokio::test]
async fn a_short_shelf_filled_at_another_price_ends_at_nothing() -> Result<()> {
    let short = || [(Enter("1", "10"), "10"), (Late("6"), "-50")];
    for (name, after) in [
        (
            "cheaper, sold",
            vec![(Enter("6", "48"), "-2"), (Sold("1"), "0")],
        ),
        (
            "cheaper, sold late",
            vec![(Enter("6", "48"), "-2"), (Late("1"), "0")],
        ),
        (
            "cheaper, scrapped",
            vec![(Enter("6", "48"), "-2"), (Scrap("1"), "0")],
        ),
        (
            "cheaper, not found",
            vec![(Enter("6", "48"), "-2"), (Count("0"), "0")],
        ),
        (
            "cheaper, sent back",
            vec![(Enter("6", "48"), "-2"), (Back("1", "8"), "0")],
        ),
        (
            "cheaper, moved",
            vec![
                (Enter("6", "48"), "-2"),
                (Sent("1"), "-2"),
                (Sold("1"), "0"),
            ],
        ),
        ("dearer", vec![(Enter("6", "72"), "22"), (Sold("1"), "0")]),
        (
            // Three short at 34 carry 11.33 each, and so does the one sold
            // late meanwhile.
            "in parts",
            vec![
                (Enter("2", "16"), "-34"),
                (Late("1"), "-45.33"),
                (Enter("5", "40"), "-5.33"),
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

/// Goods moved by hand from a full shelf to the short one are the same goods:
/// nothing they carry changes, below zero or at it.
#[tokio::test]
async fn goods_moved_onto_a_short_shelf_change_no_worth() -> Result<()> {
    let steps = [
        (Enter("1", "10"), "10"),
        (Late("6"), "-50"),
        (EnterLab("3", "24"), "-26"),
        (Across("3"), "-26"),
        (EnterLab("2", "20"), "-6"),
        (Across("2"), "-6"),
        (Enter("1", "10"), "4"),
        (Sold("1"), "0"),
    ];
    Shop::open().await?.walks("across", &steps).await
}

/// The one that empties the shelf costs less than nothing. Undone, it comes
/// back at that: one on the shelf again, and the difference with it.
#[tokio::test]
async fn a_late_sale_that_took_the_difference_brings_it_back_when_undone() -> Result<()> {
    let mut shop = Shop::open().await?;
    let steps = [
        (Enter("1", "10"), "10"),
        (Late("6"), "-50"),
        (Enter("6", "48"), "-2"),
        (Late("1"), "0"),
    ];
    shop.walks("undone", &steps).await?;
    let handle = shop.keeper.handle();
    let today = shop.keeper.today().to_string();
    published::recorded_return(
        handle,
        shop.keeper.actor(),
        "late-2",
        shop.line("1"),
        &today,
    )
    .await?
    .append_to(handle.guarded("LET $other_work = true;"))
    .run()
    .await?;
    assert_eq!(shop.stands().await?, (d("-2"), d("-2"), d("-2")));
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
    };
    let first = shop(world.a, "STOCK", "the", d("40"));
    let mut south = shop(world.b, "SOUTH-STOCK", "south", d("300"));
    let steps = [
        (Late("16"), "-180"),
        (Enter("7", "140"), "-40"),
        (Sold("1"), "0"),
    ];
    south.walks("the south", &steps).await?;
    assert_eq!(first.stands().await?, (d("40"), d("40"), d("40")));
    Ok(())
}
