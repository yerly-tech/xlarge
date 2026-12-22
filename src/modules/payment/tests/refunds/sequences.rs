//! A bounded product of currency precision, rate, operation order and
//! posting boundaries. Each prefix is checked against the actual journal.
use super::*;

#[derive(Clone, Copy, Debug)]
enum Step {
    Pay,
    Part,
    Last,
    Credit,
    Debit,
    Return,
    VoidReturn,
    Other,
    VoidOther,
    Cancel,
}

#[derive(Default)]
struct Journal(BTreeMap<String, String>);

impl Journal {
    async fn check(&mut self, w: &World, cleared: bool) -> Result<()> {
        let run = posting::run(&w.owner).await?;
        assert!(run.refused.is_empty() && run.waiting == 0, "{run:?}");
        let mut query = w
            .handle
            .conn()
            .query(
                "SELECT record::id(id) AS id, <string> $this AS snapshot,
                    math::sum(lines.debit) - math::sum(lines.credit) AS balance
             FROM journal_entry",
            )
            .await?;
        #[derive(serde::Deserialize, surrealdb::types::SurrealValue)]
        struct Posted {
            id: String,
            snapshot: String,
            balance: Decimal,
        }
        let rows: Vec<Posted> = query.take(0)?;
        let mut now = BTreeMap::new();
        for entry in rows {
            assert_eq!(entry.balance, Decimal::ZERO);
            now.insert(entry.id, entry.snapshot);
        }
        for (id, old) in &self.0 {
            assert_eq!(now.get(id), Some(old), "entry {id} changed");
        }
        self.0 = now;
        let invoice = invoices::get(&w.handle, &w.invoice).await?;
        let balances = books(&w.handle).await?;
        if invoice.row.state == "cancelled" || (invoice.open.is_zero() && invoice.credit.is_zero())
        {
            assert!(!balances.contains_key("120"), "{balances:?}");
        }
        if cleared {
            assert!(!balances.contains_key("102"), "{balances:?}");
        }
        Ok(())
    }
}

async fn sequence(
    code: &str,
    places: u32,
    rate: &str,
    paid_at: &str,
    steps: &[Step],
    mask: u16,
) -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-20T09:00:00Z").unwrap());
    let units = |n| Decimal::new(n, places);
    let w = crate::fx::world_in(&db, &units(4).to_string(), rate, code).await?;
    let today = w.owner.today().to_string();
    xlarge_module_currency::actions::set_rate(
        &w.handle,
        serde_json::from_value(json!({"currency":code,"day":today,"rate":paid_at})).unwrap(),
        "TRY",
        &today,
        w.owner.actor(),
    )
    .await?;
    let mut journal = Journal::default();
    let mut tx = String::new();
    let mut back = String::new();
    let mut other = String::new();
    let mut cleared = false;
    journal.check(&w, false).await?;
    for (index, step) in steps.iter().enumerate() {
        match step {
            Step::Pay => {
                tx = engine::begin(&w.owner, "transfer", "invoice", &w.invoice, 3, code)
                    .await?
                    .id;
                engine::confirm(&w.owner, &tx).await?;
            }
            Step::Part => {
                engine::refund(&w.owner, &tx, 2).await?;
            }
            Step::Last => {
                engine::refund(&w.owner, &tx, 1).await?;
                cleared = true;
            }
            Step::Credit => {
                price_note(&w, false, units(1)).await?;
            }
            Step::Debit => {
                price_note(&w, true, units(1)).await?;
            }
            Step::Return => {
                back = send_back(&w, d("0.75")).await?;
            }
            Step::VoidReturn => {
                let version = collections::get_return(&w.handle, &back).await?.row.version;
                collections::void_return(&w.owner, voiding(&back, version)).await?;
            }
            Step::Other => {
                other = collections::record_payment(
                    &w.owner,
                    NewPayment {
                        id: w.invoice.clone(),
                        paid_on: today.clone(),
                        method: "cash".into(),
                        amount: units(1),
                        reference: None,
                    },
                )
                .await?
                .id;
            }
            Step::VoidOther => {
                let version = collections::payment(&w.handle, &other).await?.version;
                collections::void_payment(&w.owner, voiding(&other, version)).await?;
            }
            Step::Cancel => {
                cancel_sale(&w).await?;
            }
        }
        if mask & (1 << index) != 0 {
            journal.check(&w, cleared).await?;
        }
    }
    journal.check(&w, cleared).await?;
    twice(&w).await?;
    Ok(())
}

#[tokio::test]
async fn yen_last_refund_and_settling_return() -> Result<()> {
    use Step::*;
    sequence(
        "JPY",
        0,
        "0.255",
        "0.255",
        &[Pay, Part, Credit, Last, Return, Debit, Other, VoidOther],
        0xff,
    )
    .await
}

#[tokio::test]
async fn dinar_last_refund_and_settling_return() -> Result<()> {
    use Step::*;
    sequence(
        "KWD",
        3,
        "135",
        "135",
        &[Pay, Part, Credit, Last, Return, Debit, Other, VoidOther],
        0x55,
    )
    .await
}

#[tokio::test]
async fn two_payments_void_and_cancel() -> Result<()> {
    use Step::*;
    sequence(
        "USD",
        2,
        "41.50",
        "42.50",
        &[
            Pay, Other, Part, Return, Last, VoidReturn, VoidOther, Cancel,
        ],
        0xaa,
    )
    .await
}
