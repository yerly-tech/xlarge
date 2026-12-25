//! Account figures a dashboard tile asks for before a formula is pure
//! (spec 178, ADR 0020, ADR 0050).
//!
//! `BALANCE`, `DEBIT` and `CREDIT` parse in the formula engine and are not
//! worked out there. This port is the question. Accounting answers it; the
//! host wires that answer. Nothing wired is unknown, never zero.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use chrono::NaiveDate;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::context::Ctx;
use crate::error::{AppError, Result};
use crate::formula::{Call, Expression};
use crate::money::Rounding;

/// What one call asks: which figure, which account or group, and the days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub function: String,
    pub account: String,
    pub from: String,
    pub to: String,
}

/// One ask, in whole minor units of the books' currency at its own places.
pub trait AccountFigures: Send + Sync {
    fn figure<'a>(
        &'a self,
        ctx: &'a Ctx,
        asked: &'a Ask,
    ) -> Pin<Box<dyn Future<Output = Result<i64>> + Send + 'a>>;
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored.
static PORT: OnceLock<&'static dyn AccountFigures> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn AccountFigures) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// Read a call into an ask. The account is the text as written. The days are
/// real dates, and the first is not after the last.
pub fn ask(call: &Call) -> Result<Ask> {
    if call.args.len() != 3 {
        return Err(AppError::new("formula.bad_call").with("name", call.name.clone()));
    }
    let account = call.args[0].trim();
    if account.is_empty() || account.chars().count() > 80 {
        return Err(AppError::new("figures.bad_account").on_field("account"));
    }
    let from = a_day(&call.args[1], "from")?;
    let to = a_day(&call.args[2], "to")?;
    if from > to {
        return Err(AppError::new("figures.range_backwards").on_field("from"));
    }
    Ok(Ask {
        function: call.name.clone(),
        account: account.to_string(),
        from,
        to,
    })
}

fn a_day(text: &str, field: &str) -> Result<String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.to_string())
        .map_err(|_| AppError::new("figures.bad_day").on_field(field))
}

/// Work a tile's formula out. Calls are resolved through `port` first, in
/// whole minor units, and the engine then sees only decimals. The one rounding
/// is the final value, to a whole minor unit, half to even.
pub async fn evaluate_with(
    ctx: &Ctx,
    formula: &str,
    port: Option<&dyn AccountFigures>,
) -> Result<i64> {
    let expr = Expression::parse(formula)?;
    if let Some(name) = expr.variables().into_iter().next() {
        return Err(AppError::new("formula.missing_variable").with("name", name));
    }
    let calls = expr.calls();
    let mut answers: BTreeMap<Call, Decimal> = BTreeMap::new();
    if !calls.is_empty() {
        let Some(port) = port else {
            return Err(AppError::new("figures.not_wired"));
        };
        for call in &calls {
            if answers.contains_key(call) {
                continue;
            }
            let asked = ask(call)?;
            let kurus = port.figure(ctx, &asked).await?;
            answers.insert(call.clone(), Decimal::from(kurus));
        }
    }
    let pure = expr.substitute(&answers)?;
    let value = pure.evaluate(&BTreeMap::new())?;
    Rounding::HalfEven
        .apply(value, 0)
        .to_i64()
        .ok_or_else(|| AppError::new("formula.overflow"))
}

/// [`evaluate_with`](evaluate_with) against the host's wired answer.
pub async fn evaluate_tile(ctx: &Ctx, formula: &str) -> Result<i64> {
    evaluate_with(ctx, formula, PORT.get().copied()).await
}

/// The calls a formula would make, once it parses. A tile checks them when
/// it is saved, before anyone is asked.
pub fn calls_of(formula: &str) -> Result<Vec<Ask>> {
    let expr = Expression::parse(formula)?;
    if let Some(name) = expr.variables().into_iter().next() {
        return Err(AppError::new("formula.missing_variable").with("name", name));
    }
    expr.calls().iter().map(ask).collect()
}
