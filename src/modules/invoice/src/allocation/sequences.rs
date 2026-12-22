//! Check every prefix at the allocation boundary. The integration tests
//! replay the rounding cases against both ledgers and compare stored rows.
use super::*;
use proptest::prelude::*;

#[derive(Default)]
struct Receipt {
    held: i64,
    left: i64,
    taken: i64,
    rate: Decimal,
    refunded: bool,
    same_rate: bool,
}

// Signed debits to 120, cash (one subaccount per receipt), revenue and FX.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Entry(i64, usize, i64, i64, i64);

fn walk(places: u32, rate: Decimal, total: i64, steps: &[(u8, u8, bool, bool)]) -> Result<()> {
    let money = |n| amount(n, places);
    let base = converted(money(total), Some(rate), 2)?;
    let mut s = Standing {
        version: 0,
        rate: Some(rate),
        base_places: 2,
        owed: total,
        base,
        settled: 0,
        taken: 0,
    };
    let mut receipts = Vec::<Receipt>::new();
    let mut returns = Vec::new();
    let mut credit = 0;
    let mut entries = vec![Entry(base, 0, 0, -base, 0)];
    let mut posted = Vec::new();
    for &(op, n, different, post) in steps {
        let n = i64::from(n) + 1;
        let today = if different {
            rate + Decimal::new(1, 2)
        } else {
            rate
        };
        let mut cancelled = false;
        match op {
            0 if s.owed > s.settled => {
                let paid = n.min(s.owed - s.settled);
                let taken = s.takes(paid)?;
                let gain = converted(money(paid), Some(today - rate), 2)?;
                receipts.push(Receipt {
                    held: paid,
                    left: taken + gain,
                    taken,
                    rate: today,
                    same_rate: true,
                    refunded: false,
                });
                entries.push(Entry(-taken, receipts.len(), taken + gain, 0, -gain));
                s.settled += paid;
                s.taken += taken;
            }
            1 | 2 | 3 if !receipts.is_empty() => {
                let id = n as usize % receipts.len();
                let p = &mut receipts[id];
                if p.held == 0 {
                    continue;
                }
                if op == 3 && !p.refunded {
                    entries.push(Entry(p.taken, id + 1, -p.left, 0, p.left - p.taken));
                    s.settled -= p.held;
                    s.taken -= p.taken;
                    p.held = 0;
                    p.left = 0;
                } else {
                    let back = if op == 1 { n.min(p.held) } else { p.held };
                    let at = if op == 2 { p.rate } else { today };
                    let restored = s.gives_back(back)?;
                    let cash = s.refund_cash(
                        money(back),
                        at,
                        restored,
                        (back == p.held && at == p.rate).then_some(p.left),
                    )?;
                    p.held -= back;
                    p.left -= cash;
                    p.refunded = true;
                    p.same_rate &= at == p.rate;
                    s.settled -= back;
                    s.taken -= restored;
                    entries.push(Entry(restored, id + 1, -cash, 0, cash - restored));
                }
            }
            4 | 5 => {
                let limit = if op == 4 {
                    total - credit
                } else {
                    total - returns.iter().map(|(n, _)| *n).sum::<i64>()
                };
                let part = n.min(limit);
                if part == 0 {
                    continue;
                }
                let taken = s.takes(part)?;
                if op == 4 {
                    credit += part;
                } else {
                    returns.push((part, taken));
                }
                s.settled += part;
                s.taken += taken;
                entries.push(Entry(-taken, 0, 0, taken, 0));
            }
            6 => {
                let more = s.convert(money(n))?;
                s.owed += n;
                s.base += more;
                entries.push(Entry(more, 0, 0, -more, 0));
            }
            7 => {
                let Some((part, taken)) = returns.pop() else {
                    continue;
                };
                s.settled -= part;
                s.taken -= taken;
                entries.push(Entry(taken, 0, 0, -taken, 0));
            }
            8 if s.settled == 0 && s.owed == total => {
                entries.push(Entry(-base, 0, 0, base, 0));
                s.owed = 0;
                s.base = 0;
                cancelled = true;
            }
            _ => continue,
        }
        if matches!(op, 3 | 6 | 7 | 8) {
            let fx = s.settled_difference(s.owed, s.base)?;
            s.taken -= fx;
            if fx != 0 {
                entries.push(Entry(fx, 0, 0, 0, -fx));
            }
        }
        if post || cancelled || s.owed == s.settled {
            assert!(entries.starts_with(&posted));
            posted.extend_from_slice(&entries[posted.len()..]);
            let mut cash = vec![0; receipts.len() + 1];
            let mut customer = 0;
            for &Entry(ar, id, bank, revenue, fx) in &posted {
                assert_eq!(ar + bank + revenue + fx, 0);
                cash[id] += bank;
                customer += ar;
            }
            if s.owed == s.settled {
                assert_eq!(customer, 0);
            }
            for (p, balance) in receipts.iter().zip(&cash[1..]) {
                if p.held == 0 && p.same_rate {
                    assert_eq!(*balance, 0);
                }
            }
        }
        if cancelled {
            break;
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]
    #[test]
    fn settled_receivables_and_fully_returned_cash_clear(
        total in 2i64..40,
        steps in prop::collection::vec((0u8..9,0u8..15,any::<bool>(),any::<bool>()),8..48)
    ){
        for (places,rate) in [(2,Decimal::new(415,1)),(0,Decimal::new(255,3)),(3,Decimal::new(135,0))]{
            walk(places,rate,total,&steps).unwrap();
        }
    }
}
