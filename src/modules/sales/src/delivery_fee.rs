//! The delivery price a draft order's shipping line should carry (spec 178,
//! A35, ADR 0050).
//!
//! Sales owns the question. The crate that holds the carrier's rule implements
//! [`DeliveryFee`]; the host wires that implementation when it mounts the
//! modules. Sales does not depend on stock: stock already depends on sales.
//! Unwired, a line keeps the price it was written with.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

/// The shipping line and the unit price the rule now comes to, in the order's
/// currency. The rule itself is whole minor units of that currency.
#[derive(Debug, Clone)]
pub struct DeliveryPrice {
    pub line: String,
    pub unit_price: Decimal,
}

/// What the delivery line should cost, or nothing when this order has no rule
/// to apply. Nothing leaves the line as it is.
pub trait DeliveryFee: Send + Sync {
    fn quote<'a>(
        &'a self,
        handle: &'a Handle,
        order: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<DeliveryPrice>>> + Send + 'a>>;
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored: the host sets it, nobody else appends.
static PORT: OnceLock<&'static dyn DeliveryFee> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn DeliveryFee) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer. A product that mounts sales alone
/// has not, and a delivery line keeps the price it was given.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// The wired answer, or nothing when the host wired none.
pub async fn ask(handle: &Handle, order: &str) -> Result<Option<DeliveryPrice>> {
    match PORT.get().copied() {
        Some(port) => port.quote(handle, order).await,
        None => Ok(None),
    }
}
