//! Run the same cash sales in memory and in the journal.
//! All amounts are cents. Each sale has one unit of goods.
#[derive(Debug, Clone, Copy)]
pub enum Action {
    Pay(i64),
    Refund(i64),
    VoidSecond,
    Return,
    VoidReturn,
    Debit(i64),
    Credit(i64),
    Cancel,
}

#[derive(Debug)]
pub struct Sale {
    pub price: i64,
    pub step: i64,
    pub foreign: bool,
    pub acts: Vec<Action>,
}

pub fn draw(seed: u64) -> Sale {
    use Action::*;
    let mut bits = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let mut pick = |max: i64| {
        bits = bits.rotate_left(23).wrapping_mul(1442695040888963407);
        ((bits >> 24) % max as u64) as i64
    };
    let step = [5, 10, 50, 100][(seed / 8 % 4) as usize];
    let price = (10 + pick(500)) * 100 + 1 + pick(step - 1);
    let first = 2 + pick(price / 3);
    let second = 1 + pick(price / 3);
    let part = 1 + pick(first - 1);
    let acts = if seed % 8 == 7 && seed > 7 {
        // Shuffle the middle of the row. A later refund still names
        // the first receipt. A return may be voided and made again.
        let mut acts = vec![Pay(first), Pay(second)];
        let mut returned = false;
        let mut second_live = true;
        for _ in 0..2 + pick(5) {
            acts.push(match pick(9) {
                0 if second_live => {
                    second_live = false;
                    VoidSecond
                }
                1 | 2 if returned => {
                    returned = false;
                    VoidReturn
                }
                1 | 2 => {
                    returned = true;
                    Return
                }
                3 => Debit(1 + pick(price)),
                4 => Credit(1 + pick(price)),
                5 => Refund(part),
                6 => Credit(price),
                _ => Refund(first),
            });
        }
        acts.push(Cancel);
        acts
    } else {
        match seed % 8 {
            0 => vec![Pay(first), Refund(part), Refund(first - part), Cancel],
            1 => vec![Pay(first), Pay(second), Return, VoidSecond],
            2 => vec![Pay(first), Pay(second), Credit(price), VoidSecond],
            3 => vec![Credit(price + 1), Credit(price), Return],
            4 => vec![Pay(first), Cancel, Refund(first + 1), Refund(first), Cancel],
            5 => vec![
                Pay(first),
                Pay(second),
                Refund(part),
                Return,
                VoidSecond,
                Refund(first - part),
            ],
            6 => vec![Pay(first), Refund(first), Pay(second), VoidSecond, Cancel],
            _ => vec![Cancel],
        }
    };
    Sale {
        price,
        step,
        foreign: seed == 0 || pick(2) == 0,
        acts,
    }
}
