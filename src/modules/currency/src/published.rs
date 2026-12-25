//! What another module may ask of this one, without reading its tables.
//!
//! Contract rule 10. A document names its currency by code and keeps the rate
//! it was written at; this is how it finds both. Absent is `None`, never a
//! refusal: the caller names its own.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// A currency, as much of it as a document needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct CurrencyRef {
    pub id: String,
    pub code: String,
    pub name: String,
    /// How many places an amount in it is written to.
    pub places: i64,
    pub in_use: bool,
}

/// The currency a code names, whatever case it was typed in.
pub async fn by_code(handle: &Handle, code: &str) -> Result<Option<CurrencyRef>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, code, name, places, in_use FROM currency
             WHERE code = $code LIMIT 1",
        )
        .bind(("code", code.trim().to_ascii_uppercase()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<CurrencyRef> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// How many places an amount in a currency is written to: ISO 4217's, and two
/// for a code the list does not have.
///
/// The answer is the list this crate carries. A workspace's `currency` rows
/// copy it and cannot be changed, and a workspace without this module has no
/// such rows, yet its amounts are in a currency too.
pub async fn places_of(_handle: &Handle, code: &str) -> Result<u32> {
    Ok(iso_places(code))
}

/// The same list for file readers and formatters without a database handle.
pub fn iso_places(code: &str) -> u32 {
    crate::iso::find(code).map_or(2, |currency| currency.places)
}

/// Whether a document may be written in this currency here: it is the
/// workspace's own, or one switched on.
pub async fn offered(handle: &Handle, code: &str, base: &str) -> Result<bool> {
    if code.trim().eq_ignore_ascii_case(base.trim()) {
        return Ok(by_code(handle, code).await?.is_some());
    }
    Ok(by_code(handle, code)
        .await?
        .is_some_and(|found| found.in_use))
}

/// The rate a currency had on a day: the one typed for that day, or the last
/// one before it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct RateOn {
    pub day: String,
    pub rate: Decimal,
    pub source: String,
}

pub async fn rate_on(handle: &Handle, code: &str, day: &str) -> Result<Option<RateOn>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT day, rate, source FROM exchange_rate
             WHERE currency.code = $code AND day <= $day
             ORDER BY day DESC LIMIT 1",
        )
        .bind(("code", code.trim().to_ascii_uppercase()))
        .bind(("day", day.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<RateOn> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}
