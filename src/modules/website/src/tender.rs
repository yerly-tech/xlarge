//! The currency a shop sells in, and how its amounts are written.
//!
//! A listing's price, a delivery fee, a band that starts at an amount, a
//! ticket and a booth are whole minor units of the workspace's currency, the
//! same count `payment` asks for: 65 is 65 yen, 6500 is 65.00 lira and 1234
//! is 1.234 Kuwaiti dinars. A product variant's surcharge is hundredths in
//! every currency (`docs/module-contract.md`), so it is converted here.

use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

/// How many places an amount in a currency is written to.
pub use xlarge_module_stock::published::places_of;

/// A currency's code and its places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tender {
    pub code: String,
    pub places: u32,
}

impl Tender {
    /// Turkish lira: what a workspace that named no currency has.
    pub fn lira() -> Self {
        Self {
            code: "TRY".into(),
            places: 2,
        }
    }

    /// The currency this code names.
    pub async fn named(handle: &Handle, code: &str) -> Result<Self> {
        let code = code.trim().to_ascii_uppercase();
        let places = places_of(handle, &code).await?;
        Ok(Self { code, places })
    }

    /// The workspace's own currency.
    pub async fn of(ctx: &Ctx) -> Result<Self> {
        let tenant = xlarge_platform::tenant::get_by_handle(ctx).await?;
        Self::named(ctx.handle(), &tenant.base_currency).await
    }

    /// Whole minor units as a visitor reads them: `65 JPY`, `15.00 TRY`.
    pub fn text(&self, minor: i64) -> String {
        format!("{} {}", major(minor, self.places), self.code)
    }

    /// A listing's price with a variant's surcharge. None when it is no price.
    pub fn priced(&self, base: Option<i64>, extra: i64) -> Option<i64> {
        let base = base.filter(|price| *price > 0)?;
        let unit = base.checked_add(surcharge(extra, self.places)?)?;
        (unit > 0).then_some(unit)
    }
}

/// Whole minor units at `places`, as the major unit's decimal words.
pub(crate) fn major(minor: i64, places: u32) -> String {
    Decimal::new(minor, places).to_string()
}

/// A variant's surcharge, kept as hundredths, in minor units, half up.
pub(crate) fn surcharge(hundredths: i64, places: u32) -> Option<i64> {
    let minor = Decimal::from(hundredths)
        .checked_mul(Decimal::from(10_i64.checked_pow(places)?))?
        .checked_div(Decimal::ONE_HUNDRED)?;
    minor
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
        .to_i64()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_amount_is_written_at_the_currency_s_places() {
        for (code, places, minor, text) in [
            ("JPY", 0, 65, "65 JPY"),
            ("TRY", 2, 6500, "65.00 TRY"),
            ("TRY", 2, 5, "0.05 TRY"),
            ("KWD", 3, 1234, "1.234 KWD"),
        ] {
            let tender = Tender {
                code: code.into(),
                places,
            };
            assert_eq!(tender.text(minor), text);
        }
    }

    #[test]
    fn a_surcharge_in_hundredths_becomes_minor_units() {
        assert_eq!(surcharge(1500, 0), Some(15));
        assert_eq!(surcharge(1550, 0), Some(16));
        assert_eq!(surcharge(1500, 2), Some(1500));
        assert_eq!(surcharge(150, 3), Some(1500));
        assert_eq!(surcharge(i64::MAX, 3), None);
    }
}
