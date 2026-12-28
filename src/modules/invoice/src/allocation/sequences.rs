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
    amount: i64,
    given: i64,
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
        credits: Credits::default(),
        rate: Some(rate),
        base_places: 2,
        places,
        owed: total,
        base,
        settled: 0,
        taken: 0,
        closed: Vec::new(),
        history: Vec::new(),
        movements: Vec::new(),
        replayed: None,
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
                cash = if rate == paid_at {
                    principal
                } else {
                    converted(amount(held, places), Some(paid_at), 2)?
                };
                invoice.settled += held;
                payments.push(self::Payment {
                    held,
                    settled: principal,
                    cash,
                    amount: held,
                    given: 0,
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
                let receipt = Receipt {
                    amount: p.amount,
                    cash: p.cash,
                    rate: Some(paid_at),
                    returned_at_rate: p.amount - p.held,
                };
                cash = -receipt.refund_cash(back, places, Some(paid_at), invoice.base_places)?;
                p.held -= back;
                p.given -= cash;
                if p.held == 0 {
                    assert_eq!(p.given, p.cash);
                    payments.pop();
                }
            }
            VoidPayment if payments.last().is_some_and(|p| p.held == p.amount) => {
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
                payments.iter().map(|p| p.cash - p.given).sum::<i64>()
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

// Compare the ending cash, receivable and net exchange difference after
// posting the same refunds in two orders.
fn balances(refunds: &[(i64, Decimal)], places: u32, paid_at: Decimal) -> Result<[i64; 3]> {
    let total = refunds.iter().map(|r| r.0).sum::<i64>();
    let brought = converted(amount(total, places), Some(paid_at), 2)?;
    let mut invoice = Standing {
        version: 1,
        credits: Credits::default(),
        rate: Some(paid_at),
        base_places: 2,
        places,
        owed: total,
        base: brought,
        settled: total,
        taken: brought,
        closed: Vec::new(),
        history: Vec::new(),
        movements: Vec::new(),
        replayed: None,
    };
    let mut receipt = Receipt {
        amount: total,
        cash: brought,
        rate: Some(paid_at),
        returned_at_rate: 0,
    };
    let mut bank = brought;
    for &(back, rate) in refunds {
        let principal = invoice.gives_back(back)?;
        invoice.settled -= back;
        invoice.taken -= principal;
        bank -= receipt.refund_cash(back, places, Some(rate), invoice.base_places)?;
        if rate == paid_at {
            receipt.returned_at_rate += back;
        }
    }
    Ok([bank, invoice.base - invoice.taken, invoice.taken - bank])
}

proptest! {
    #[test]
    fn permuting_refunds_preserves_balances(parts in prop::collection::vec((1i64..10000, any::<bool>(), any::<u16>()), 2..15)) {
        for (places, paid_at) in [(2, Decimal::new(415,1)), (0, Decimal::new(255,3)), (3, Decimal::new(135,0))] {
            for mixed in [true, false] {
                let mut order = parts.clone();
                let run = |order: &[(i64, bool, u16)]| {
                    let refunds: Vec<_> = order.iter().map(|&(back, other, _)| {
                        (back, if mixed && other { paid_at + Decimal::ONE } else { paid_at })
                    }).collect();
                    balances(&refunds, places, paid_at).expect("small amounts")
                };
                let first = run(&order);
                order.sort_by_key(|part| part.2);
                let second = run(&order);
                let one_rate = !mixed || order.iter().all(|part| part.1 == order[0].1);
                for (a, b) in first.into_iter().zip(second) {
                    prop_assert!(a.abs_diff(b) <= u64::from(!one_rate));
                }
                if !mixed {
                    prop_assert_eq!(first[0], 0);
                }
            }
        }
    }
}
