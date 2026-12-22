//! Vary document order, currencies, rates and posting boundaries without
//! building a database for every prefix. The integration cases in payment
//! run the same movements through the journal and compare the stored lines.
use super::*;
use proptest::prelude::*;

#[derive(Clone, Copy, Debug)]
enum Action {
    Payment,
    Part,
    Last,
    Return,
    Credit,
    Debit,
    VoidPayment,
    VoidReturn,
    Cancel,
}

fn actions() -> impl Strategy<Value = Vec<(Action, bool)>> {
    use Action::*;
    prop::collection::vec(
        (
            prop::sample::select(vec![
                Payment,
                Part,
                Last,
                Return,
                Credit,
                Debit,
                VoidPayment,
                VoidReturn,
                Cancel,
            ]),
            any::<bool>(),
        ),
        1..40,
    )
}

// One row of the journal in minor units, debit positive. The cash of
// each payment is checked independently, even after another one arrives.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Movement {
    receivable: i64,
    cash: i64,
    other: i64,
}

#[derive(Debug)]
struct Payment {
    held: i64,
    settled: i64,
    cash: i64,
    given: Vec<i64>,
}

fn exercise(
    steps: &[(Action, bool)],
    places: u32,
    rate: Decimal,
    paid_at: Decimal,
    total: i64,
) -> Result<()> {
    let base = converted(amount(total, places), Some(rate), 2)?;
    let mut invoice = Standing {
        version: 1,
        rate: Some(rate),
        base_places: 2,
        owed: total,
        base,
        settled: 0,
        taken: 0,
    };
    let mut movements = vec![Movement {
        receivable: base,
        cash: 0,
        other: -base,
    }];
    let mut posted = Vec::new();
    let mut payments: Vec<Payment> = Vec::new();
    let mut returns = Vec::new();
    let mut credits = 0;
    for (index, &(action, post)) in steps.iter().enumerate() {
        use Action::*;
        let open = invoice.owed - invoice.settled;
        let mut cancelled = false;
        let mut cash = 0;
        let mut principal = 0;
        let mut change = 0;
        let mut charge = 0;
        match action {
            Payment if open > 0 => {
                let held = (open - 1).max(1);
                principal = invoice.takes(held)?;
                cash = principal + converted(amount(held, places), Some(paid_at - rate), 2)?;
                invoice.settled += held;
                payments.push(self::Payment {
                    held,
                    settled: principal,
                    cash,
                    given: Vec::new(),
                });
            }
            Part | Last if !payments.is_empty() => {
                let p = payments.last_mut().expect("a payment");
                let back = if matches!(action, Last) {
                    p.held
                } else {
                    (p.held / 2).max(1)
                };
                principal = -invoice.gives_back(back)?;
                invoice.settled -= back;
                p.held -= back;
                cash = -invoice.refund_cash(
                    amount(back, places),
                    paid_at,
                    -principal,
                    (p.held == 0).then_some(p.cash),
                    &p.given,
                )?;
                p.given.push(-cash);
                if p.held == 0 {
                    assert_eq!(p.given.iter().sum::<i64>(), p.cash);
                    payments.pop();
                }
            }
            VoidPayment if payments.last().is_some_and(|p| p.given.is_empty()) => {
                let p = payments.pop().expect("voidable");
                principal = -p.settled;
                invoice.settled -= p.held;
                cash = -p.cash;
            }
            Return | Credit
                if matches!(action, Return) && returns.is_empty()
                    || matches!(action, Credit) && credits < total =>
            {
                let units = if matches!(action, Return) {
                    total / 2
                } else {
                    1
                };
                principal = invoice.takes(units)?;
                invoice.settled += units;
                if matches!(action, Return) {
                    returns.push((units, principal));
                } else {
                    credits += units;
                }
            }
            VoidReturn if !returns.is_empty() => {
                let (units, taken) = returns.pop().expect("return");
                invoice.settled -= units;
                principal = -taken;
            }
            Debit => {
                change = 1;
                charge = invoice.convert(amount(1, places))?;
            }
            Cancel
                if payments.is_empty()
                    && returns.is_empty()
                    && credits == 0
                    && invoice.owed == total =>
            {
                change = -total;
                charge = -base;
                cancelled = true;
            }
            _ => {}
        }
        invoice.taken += principal;
        let differences = invoice.closing_fx(change, charge, String::new(), "2026-11-20")?;
        if !matches!(action, Debit | Cancel | VoidReturn | VoidPayment) {
            assert!(differences.is_empty());
        }
        invoice.owed += change;
        invoice.base += charge;
        let fx = differences
            .first()
            .and_then(|row| row["amount"].as_i64())
            .unwrap_or_default();
        invoice.taken -= fx;
        let receivable = charge - principal;
        movements.push(Movement {
            receivable,
            cash,
            other: principal - charge - cash,
        });
        if fx != 0 {
            movements.push(Movement {
                receivable: fx,
                cash: 0,
                other: -fx,
            });
        }
        if post || cancelled || index + 1 == steps.len() {
            assert!(movements.starts_with(&posted));
            posted.clone_from(&movements);
            assert!(
                posted
                    .iter()
                    .all(|line| line.cash + line.receivable + line.other == 0)
            );
            if invoice.owed == invoice.settled {
                assert_eq!(posted.iter().map(|line| line.receivable).sum::<i64>(), 0);
            }
            assert_eq!(
                posted.iter().map(|line| line.cash).sum::<i64>(),
                payments
                    .iter()
                    .map(|p| p.cash - p.given.iter().sum::<i64>())
                    .sum::<i64>()
            );
        }
        if cancelled {
            break;
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 1024, .. ProptestConfig::default() })]
    #[test]
    fn settlement_and_cash_survive_every_posting_boundary(steps in actions(),total in 2i64..50) {
        for (places,rate,delta) in [(2,Decimal::new(415,1),Decimal::ONE),(0,Decimal::new(255,3),Decimal::new(1,2)),(3,Decimal::new(135,0),Decimal::new(2,0))] {
            for paid_at in [rate,rate+delta] {
                exercise(&steps,places,rate,paid_at,total).expect("small amounts");
            }
        }
    }
}
