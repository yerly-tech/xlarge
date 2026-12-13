//! What a line earns above its cost (spec 178, ADR 0050).
//!
//! Sales owns the question. The crate that holds the cost implements
//! [`UnitCost`]; the host wires that implementation when it mounts the
//! modules. Sales does not depend on stock: stock already depends on sales.
//! No cost is unknown, never zero. A zero is a sale at cost.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Line;

/// What a screen prints when the cost is not known. A dictionary code, so each
/// language says the word, and never a nought standing in for it.
pub const UNKNOWN: &str = "sales.margin.unknown";

/// A product's unit cost in whole minor units of the books' currency, or
/// nothing when nobody priced it. The asker says how many `places` that
/// currency has: none for a yen, two for a lira, three for a Kuwaiti dinar.
///
/// The future is boxed so the host can hold one implementation. An action
/// handler is a function pointer and cannot carry the value itself.
pub trait UnitCost: Send + Sync {
    fn unit_cost<'a>(
        &'a self,
        handle: &'a Handle,
        product: &'a str,
        places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>>;

    /// The unit cost of a variant, in the same minor units. The product's cost when
    /// `variant` is none. A host that only implements `unit_cost` answers the
    /// product's cost for every variant.
    fn variant_cost<'a>(
        &'a self,
        handle: &'a Handle,
        product: &'a str,
        _variant: Option<&'a str>,
        places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>> {
        self.unit_cost(handle, product, places)
    }
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored: the host sets it, nobody else appends.
static PORT: OnceLock<&'static dyn UnitCost> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn UnitCost) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer. A product that mounts sales alone
/// has not, and every margin stays unknown.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// The wired answer, or nothing when the host wired none.
pub async fn ask(handle: &Handle, product: &str, places: u32) -> Result<Option<i64>> {
    match PORT.get().copied() {
        Some(port) => port.unit_cost(handle, product, places).await,
        None => Ok(None),
    }
}

struct Wired;

impl UnitCost for Wired {
    fn unit_cost<'a>(
        &'a self,
        handle: &'a Handle,
        product: &'a str,
        places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Option<i64>>> + Send + 'a>> {
        let handle = handle.clone();
        let product = product.to_string();
        Box::pin(async move { ask(&handle, &product, places).await })
    }
}

/// An amount as whole minor units of a currency with `places` decimal places,
/// half up: kuruş for a lira, the yen itself for a yen.
///
/// An amount that does not fit in a whole number of them is refused rather
/// than truncated.
pub fn kurus_of(amount: Decimal, places: u32) -> Result<i64> {
    amount
        .round_dp_with_strategy(places, RoundingStrategy::MidpointAwayFromZero)
        .checked_mul(Decimal::from(10_i64.saturating_pow(places)))
        .and_then(|minor| minor.to_i64())
        .ok_or_else(|| AppError::new("formula.overflow"))
}

/// What `qty` of a unit cost comes to, in the same whole minor units, half up.
pub fn cost_of_qty(unit_kurus: i64, qty: Decimal) -> Result<i64> {
    let raw = Decimal::from(unit_kurus) * qty;
    let rounded = raw.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    rounded
        .to_i64()
        .ok_or_else(|| AppError::new("formula.overflow"))
}

/// The line's margin in whole minor units of a currency with `places`.
///
/// `None` when `unit_cost` is unknown — never zero. Zero is returned only when
/// the cost is known and the line earned nothing above it.
pub fn line_margin(
    net: Decimal,
    qty: Decimal,
    unit_cost: Option<i64>,
    places: u32,
) -> Result<Option<i64>> {
    let Some(unit) = unit_cost else {
        return Ok(None);
    };
    let net_kurus = kurus_of(net, places)?;
    let cost = cost_of_qty(unit, qty)?;
    Ok(Some(
        net_kurus
            .checked_sub(cost)
            .ok_or_else(|| AppError::new("formula.overflow"))?,
    ))
}

/// Write each line's margin from `cost`.
///
/// A currency other than the books' stays unknown: pricing it would be an
/// exchange difference, which this does not invent. A line with no product
/// stays unknown. The same product is asked once.
pub async fn fill_from(
    ctx: &Ctx,
    currency: &str,
    lines: &mut [Line],
    cost: &impl UnitCost,
) -> Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    let books = crate::actions::base_of(ctx).await?;
    let places = crate::actions::places_of(ctx.handle(), &books).await?;
    let same = currency.eq_ignore_ascii_case(&books);
    let mut cache: BTreeMap<String, Option<i64>> = BTreeMap::new();
    for line in lines.iter_mut() {
        let found = if same {
            match line
                .row
                .product_id
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                Some(id) => {
                    let key = format!("{}:{}", id, line.row.variant.as_deref().unwrap_or(""));
                    match cache.get(&key) {
                        Some(known) => *known,
                        None => {
                            let answer = cost
                                .variant_cost(ctx.handle(), id, line.row.variant.as_deref(), places)
                                .await?;
                            cache.insert(key, answer);
                            answer
                        }
                    }
                }
                None => None,
            }
        } else {
            None
        };
        let margin = line_margin(line.net, line.row.qty, found, places)?;
        line.margin_known = found.is_some();
        line.margin = margin;
        line.margin_text = match margin {
            Some(kurus) => kurus.to_string(),
            None => UNKNOWN.to_string(),
        };
    }
    Ok(())
}

/// [`fill_from`] with the implementation the host wired.
pub async fn fill(ctx: &Ctx, currency: &str, lines: &mut [Line]) -> Result<()> {
    fill_from(ctx, currency, lines, &Wired).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    #[test]
    fn no_cost_is_unknown_and_never_zero() {
        let unknown = line_margin(d("20.00"), d("2"), None, 2).expect("fits");
        assert_eq!(unknown, None);
        assert_ne!(unknown, Some(0));
    }

    #[test]
    fn a_known_cost_of_nothing_is_a_margin_of_the_whole_net() {
        // 20.00 lira is 2000 kuruş. A unit cost of 0 on two units costs 0.
        let margin = line_margin(d("20.00"), d("2"), Some(0), 2).expect("fits");
        assert_eq!(margin, Some(2000));
    }

    #[test]
    fn the_margin_is_the_net_less_the_cost_of_the_quantity() {
        // 20.00 lira net, unit cost 2.50 lira (250 kuruş), quantity 2.
        // Cost 500 kuruş, margin 1500. Sold at cost on one unit of 10.00 is 0.
        assert_eq!(
            line_margin(d("20.00"), d("2"), Some(250), 2).expect("fits"),
            Some(1500)
        );
        assert_eq!(
            line_margin(d("10.00"), d("1"), Some(1000), 2).expect("fits"),
            Some(0)
        );
        // A fraction under half a kuruş rounds down: 2.4 × 1 is 2 kuruş,
        // against a net of 0.03 lira (3 kuruş), so the margin is 1.
        assert_eq!(
            line_margin(d("0.03"), d("2.4"), Some(1), 2).expect("fits"),
            Some(1)
        );
        // Half a kuruş rounds away from zero: 1.5 × 1 is 2, against 4, margin 2.
        assert_eq!(
            line_margin(d("0.04"), d("1.5"), Some(1), 2).expect("fits"),
            Some(2)
        );
    }

    #[test]
    fn a_kuruş_is_half_up_and_a_negative_margin_stays_negative() {
        assert_eq!(kurus_of(d("2.555"), 2).expect("fits"), 256);
        assert_eq!(kurus_of(d("2.5"), 2).expect("fits"), 250);
        // The places are the currency's: a yen is whole, a dinar has three.
        assert_eq!(kurus_of(d("1500"), 0).expect("fits"), 1_500);
        assert_eq!(kurus_of(d("0.5"), 0).expect("fits"), 1);
        assert_eq!(kurus_of(d("1.255"), 3).expect("fits"), 1_255);
        // Cost above the net is a loss, not an unknown.
        assert_eq!(
            line_margin(d("1.00"), d("1"), Some(250), 2).expect("fits"),
            Some(-150)
        );
    }
}
