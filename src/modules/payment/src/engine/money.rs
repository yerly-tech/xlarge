//! Whole minor units and a decimal of the currency places.

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use xlarge_platform::error::{AppError, Result};

/// Whole minor units as a decimal of `places`.
pub fn decimal_of(minor: i64, places: i64) -> Result<Decimal> {
    Ok(Decimal::from(minor) / scale_of(places)?)
}

/// A decimal amount as whole minor units. An amount with more places than the
/// currency writes, or one that does not fit in an `i64`, is refused.
pub fn minor_of(amount: Decimal, places: i64) -> Result<i64> {
    let scale = scale_of(places)?;
    if amount.normalize().scale() > places_of(places)? {
        return Err(AppError::new("payment.amount_places"));
    }
    let minor = (amount * scale).normalize();
    if minor.scale() > 0 {
        return Err(AppError::new("payment.amount_places"));
    }
    minor
        .to_i64()
        .ok_or_else(|| AppError::new("payment.amount_places"))
}

fn places_of(places: i64) -> Result<u32> {
    let places = u32::try_from(places).map_err(|_| AppError::new("payment.amount_places"))?;
    if places > 8 {
        return Err(AppError::new("payment.amount_places"));
    }
    Ok(places)
}

fn scale_of(places: i64) -> Result<Decimal> {
    let mut scale = Decimal::ONE;
    for _ in 0..places_of(places)? {
        scale *= Decimal::from(10);
    }
    Ok(scale)
}
