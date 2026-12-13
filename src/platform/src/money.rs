//! Money, and the rounding a number is not allowed to have by accident.
//!
//! An amount is never a float. A float cannot hold 0.1, so a hundred lines of
//! 0.1 come to 9.999999999999998 and an invoice is a cent out for reasons
//! nobody can point at. Every amount here is a `rust_decimal::Decimal`, which
//! counts in base ten, and the source scan in
//! `src/platform/tests/numbers.rs` refuses a float anywhere in the product.
//!
//! An amount also always knows its currency. The previous system kept amounts
//! as bare numbers and the currency somewhere else, so adding a lira to a euro
//! was a plain `+` that nobody could see going wrong. Here it is a refusal with
//! a code, at the one place it could happen.
//!
//! And rounding is named. `2.5` becomes `2` or `3` depending on a rule, and
//! which rule is a decision — bankers' rounding for a ledger that must not
//! drift, half-up for a price a person reads. A bare `.round()` picks one
//! silently, so `Money` has no such method: every rounding names its policy.

use std::fmt;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// An ISO 4217 code: three letters, upper case.
///
/// Not an enum of every currency in the world. A tenant sets its own and may
/// trade in another, and a list this product had to carry would be a list this
/// product had to keep current.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Currency([u8; 3]);

impl Currency {
    pub fn parse(raw: &str) -> Result<Self> {
        let bytes = raw.as_bytes();
        if bytes.len() != 3 || !bytes.iter().all(|b| b.is_ascii_alphabetic()) {
            return Err(AppError::new("money.currency_invalid")
                .with("code", raw)
                .on_field("currency"));
        }
        let mut code = [0u8; 3];
        for (at, byte) in bytes.iter().enumerate() {
            code[at] = byte.to_ascii_uppercase();
        }
        Ok(Self(code))
    }

    pub fn as_str(&self) -> &str {
        // Three ASCII letters, checked on the way in.
        std::str::from_utf8(&self.0).unwrap_or("???")
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How a number that does not fit is made to fit.
///
/// Named at every site rather than defaulted, because the right answer differs
/// by what the number is for and a default is how a ledger drifts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rounding {
    /// 2.5 → 3, −2.5 → −3. What a person expects of a price.
    HalfUp,
    /// 2.5 → 2, 3.5 → 4. Bankers' rounding: over many lines the errors cancel
    /// instead of accumulating upward, which is why a ledger uses it.
    HalfEven,
    /// Toward zero, always. For a quantity that must not be claimed to be more
    /// than it is: 2.9 units issued is 2.
    Down,
    /// Away from zero, always. For what must be ordered to be enough.
    Up,
}

impl Rounding {
    /// A number to `places` decimal places, by this rule. The one place
    /// rounding happens, so that every caller has had to name a rule to get
    /// here.
    pub fn apply(self, amount: Decimal, places: u32) -> Decimal {
        amount.round_dp_with_strategy(places, self.strategy())
    }

    fn strategy(self) -> RoundingStrategy {
        match self {
            Self::HalfUp => RoundingStrategy::MidpointAwayFromZero,
            Self::HalfEven => RoundingStrategy::MidpointNearestEven,
            Self::Down => RoundingStrategy::ToZero,
            Self::Up => RoundingStrategy::AwayFromZero,
        }
    }
}

/// An amount and the currency it is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    pub amount: Decimal,
    pub currency: Currency,
}

impl Money {
    pub fn new(amount: Decimal, currency: Currency) -> Self {
        Self { amount, currency }
    }

    /// An amount written the way a person or a file writes it: `"12.34"`.
    ///
    /// Never `from_f64`. A float has already lost what it was given by the time
    /// it reaches here, and a parse from text keeps the digits somebody meant.
    pub fn parse(amount: &str, currency: &str) -> Result<Self> {
        let currency = Currency::parse(currency)?;
        let amount: Decimal = amount.parse().map_err(|_| {
            AppError::new("money.amount_invalid")
                .with("amount", amount)
                .on_field("amount")
        })?;
        Ok(Self { amount, currency })
    }

    pub fn zero(currency: Currency) -> Self {
        Self {
            amount: Decimal::ZERO,
            currency,
        }
    }

    /// Two amounts in the same currency, added.
    ///
    /// Called `plus` rather than `add` on purpose. `add` is what `+` is
    /// spelled as underneath, and a reader who saw it here would reasonably
    /// expect `a + b` to work — but adding can fail, and an operator that can
    /// fail either hides the failure or panics. The different word is the
    /// warning.
    pub fn plus(self, other: Self) -> Result<Self> {
        self.same_currency(other)?;
        Ok(Self {
            amount: self.amount + other.amount,
            currency: self.currency,
        })
    }

    pub fn minus(self, other: Self) -> Result<Self> {
        self.same_currency(other)?;
        Ok(Self {
            amount: self.amount - other.amount,
            currency: self.currency,
        })
    }

    /// An amount times a plain number: three of something at 12.34 each.
    /// A quantity has no currency, so this cannot be the mistake `add` guards.
    pub fn times(self, count: Decimal) -> Self {
        Self {
            amount: self.amount * count,
            currency: self.currency,
        }
    }

    /// To `places` decimal places, by a named rule.
    ///
    /// There is deliberately no `round()` that decides for you.
    pub fn round(self, places: u32, how: Rounding) -> Self {
        Self {
            amount: how.apply(self.amount, places),
            currency: self.currency,
        }
    }

    fn same_currency(self, other: Self) -> Result<()> {
        if self.currency == other.currency {
            return Ok(());
        }
        Err(AppError::new("money.currency_mismatch")
            .with("left", self.currency)
            .with("right", other.currency))
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.amount, self.currency)
    }
}

/// What answers how many places a currency is written to. The platform keeps
/// no list of currencies; the host wires the one the product carries.
static PLACES: OnceLock<fn(&str) -> Option<u32>> = OnceLock::new();

/// The host calls this from `registry`, once, when it mounts the modules. A
/// second call is ignored and answers false.
pub fn wire_places(places: fn(&str) -> Option<u32>) -> bool {
    PLACES.set(places).is_ok()
}

/// How many decimal places an amount in this currency is written to: none for
/// the yen, two for the lira, three for the Kuwaiti dinar. Two for a code the
/// list does not know, and where no list is wired.
pub fn places_of(currency: &str) -> u32 {
    PLACES
        .get()
        .and_then(|places| places(currency.trim()))
        .unwrap_or(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one test in this binary that wires a list: before it two, after it
    /// the list's answer, and two for a code the list does not know.
    #[test]
    fn a_currency_is_written_to_the_places_the_wired_list_says() {
        assert_eq!(places_of("JPY"), 2);
        assert!(wire_places(|code| match code {
            "JPY" => Some(0),
            "KWD" => Some(3),
            _ => None,
        }));
        assert_eq!(places_of("JPY"), 0);
        assert_eq!(places_of(" KWD "), 3);
        assert_eq!(places_of("TRY"), 2);
        assert!(!wire_places(|_| Some(4)), "a second list is ignored");
        assert_eq!(places_of("TRY"), 2);
    }

    fn try_lira(amount: &str) -> Money {
        Money::parse(amount, "try").expect("a lira amount")
    }

    #[test]
    fn a_currency_is_three_letters_whatever_case_it_arrives_in() {
        assert_eq!(Currency::parse("try").expect("try").as_str(), "TRY");
        assert_eq!(Currency::parse("EUR").expect("eur").as_str(), "EUR");
        for bad in ["TR", "TRYX", "TR1", "", "€€€"] {
            assert_eq!(
                Currency::parse(bad).unwrap_err().code,
                "money.currency_invalid",
                "{bad:?} is not a currency"
            );
        }
    }

    #[test]
    fn money_refuses_to_add_two_currencies() {
        let lira = try_lira("100.00");
        let euro = Money::parse("100.00", "EUR").expect("a euro amount");
        let err = lira.plus(euro).unwrap_err();
        assert_eq!(err.code, "money.currency_mismatch");
        assert_eq!(err.params.get("left").map(String::as_str), Some("TRY"));
        assert_eq!(err.params.get("right").map(String::as_str), Some("EUR"));
        // And subtracting is the same mistake wearing a different hat.
        assert_eq!(
            lira.minus(euro).unwrap_err().code,
            "money.currency_mismatch"
        );
        // The same currency adds, so the refusal above is about currency and
        // not about addition being broken.
        assert_eq!(
            lira.plus(try_lira("23.45")).expect("same currency").amount,
            "123.45".parse::<Decimal>().expect("a decimal")
        );
    }

    #[test]
    fn a_hundred_tenths_come_to_ten_exactly() {
        // The reason none of this is a float. In f64 this sum is
        // 9.999999999999998, and an invoice is a cent out for no reason anybody
        // can point at.
        let mut total = Money::zero(Currency::parse("TRY").expect("try"));
        for _ in 0..100 {
            total = total.plus(try_lira("0.1")).expect("one currency");
        }
        assert_eq!(total.amount, Decimal::from(10));
    }

    #[test]
    fn rounding_is_named_and_the_names_mean_different_things() {
        let half = |text: &str, how: Rounding| try_lira(text).round(0, how).amount;
        assert_eq!(half("2.5", Rounding::HalfUp), Decimal::from(3));
        assert_eq!(half("2.5", Rounding::HalfEven), Decimal::from(2));
        assert_eq!(half("3.5", Rounding::HalfEven), Decimal::from(4));
        assert_eq!(half("2.9", Rounding::Down), Decimal::from(2));
        assert_eq!(half("2.1", Rounding::Up), Decimal::from(3));
        // Negative amounts are where half-up and toward-zero part company, and
        // a refund is a negative amount.
        assert_eq!(half("-2.5", Rounding::HalfUp), Decimal::from(-3));
        assert_eq!(half("-2.9", Rounding::Down), Decimal::from(-2));
    }

    #[test]
    fn an_amount_is_read_from_text_never_from_a_float() {
        let money = Money::parse("12.34", "TRY").expect("an amount");
        assert_eq!(money.amount.to_string(), "12.34");
        assert_eq!(money.to_string(), "12.34 TRY");
        assert_eq!(
            Money::parse("twelve", "TRY").unwrap_err().code,
            "money.amount_invalid"
        );
    }

    /// A fixed seed, so a failure is the same bytes every time.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    fn text(rng: &mut Rng, len: usize) -> String {
        (0..len)
            .map(|_| char::from(rng.next() as u8))
            .collect::<String>()
    }

    fn hostile_amount(rng: &mut Rng, which: usize) -> String {
        match which % 6 {
            0 => String::new(),
            1 => {
                let len = rng.below(64);
                format!("x{}", text(rng, len))
            }
            2 => "9".repeat(64 + rng.below(8192)),
            3 => format!("{}e{}", rng.next(), 1_000_000 + rng.below(1_000_000)),
            4 => {
                let len = rng.below(32);
                let mut out = String::from("12.");
                out.push_str(&text(rng, len));
                out.push('x');
                out
            }
            _ => {
                let mut out = String::from("12.34");
                out.push(char::from(rng.next() as u8));
                out.push('x');
                out
            }
        }
    }

    fn hostile_currency(rng: &mut Rng, which: usize) -> String {
        match which % 6 {
            0 => String::new(),
            1 => {
                let len = rng.below(8);
                format!("1{}", text(rng, len))
            }
            2 => format!("{}1", text(rng, 3)),
            3 => "€€€".to_string(),
            4 => "TRY ".to_string(),
            _ => {
                let len = 4 + rng.below(8);
                text(rng, len)
            }
        }
    }

    #[test]
    fn hostile_text_is_refused_and_never_panic_the_money_reader() {
        let started = std::time::Instant::now();
        let mut rng = Rng(0xD1B5_4A32_D192_ED03);
        for which in 0..2_000 {
            let currency = hostile_currency(&mut rng, which);
            let why = Currency::parse(&currency).expect_err("a currency");
            assert_eq!(why.code, "money.currency_invalid");
            let amount = hostile_amount(&mut rng, which);
            let why = Money::parse(&amount, "TRY").expect_err("an amount");
            assert_eq!(why.code, "money.amount_invalid", "{amount:?}");
        }
        assert!(
            started.elapsed() < crate::db::TEST_BUDGET,
            "the hostile run took {:?}",
            started.elapsed()
        );
    }
}
