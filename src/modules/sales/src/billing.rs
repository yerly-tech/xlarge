//! What an invoice may take of an order line (spec 191).
//!
//! A product invoices on the ordered quantity or on the delivered quantity.
//! Sales owns the question. The host wires the delivered quantity (ADR 0050):
//! stock already depends on sales, so sales does not name stock. Nothing
//! wired is zero delivered, never a guess.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::model::Line;

/// The delivered quantity of one order line, in the line's unit.
///
/// The future is boxed so the host can hold one implementation. An action
/// handler is a function pointer and cannot carry the value itself.
pub trait Delivered: Send + Sync {
    /// A host with stock and invoicing checks the same records as the guards,
    /// and only in a workspace that has them: a module that is off has no
    /// tables to ask.
    fn restrictions<'a>(
        &'a self,
        _ctx: &'a Ctx,
        _order: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Restrictions>> + Send + 'a>> {
        Box::pin(async { Ok(Restrictions::default()) })
    }

    fn delivered<'a>(
        &'a self,
        handle: &'a Handle,
        order_line: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Decimal>> + Send + 'a>>;
}

#[derive(Default)]
pub struct Restrictions {
    pub shipped: bool,
    pub invoiced: bool,
}

pub(crate) async fn restrictions(ctx: &Ctx, order: &str) -> Result<Restrictions> {
    match PORT.get() {
        Some(port) => port.restrictions(ctx, order).await,
        None => Ok(Restrictions::default()),
    }
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored: the host sets it, nobody else appends.
static PORT: OnceLock<&'static dyn Delivered> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn Delivered) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// The wired delivered quantity, or zero when the host wired none.
pub async fn ask(handle: &Handle, order_line: &str) -> Result<Decimal> {
    match PORT.get().copied() {
        Some(port) => port.delivered(handle, order_line).await,
        None => Ok(Decimal::ZERO),
    }
}

/// What an invoice may take.
///
/// `delivered` is the delivered quantity, and never more than ordered.
/// Anything else, including a product written before the field existed, is
/// the ordered quantity. A negative reading is zero.
pub fn due_qty(policy: &str, ordered: Decimal, delivered: Decimal) -> Decimal {
    let ordered = ordered.max(Decimal::ZERO);
    if policy == "delivered" {
        delivered.max(Decimal::ZERO).min(ordered)
    } else {
        ordered
    }
}

/// Set each line's `to_invoice` from its product's policy.
pub async fn apply(handle: &Handle, lines: &mut [Line]) -> Result<()> {
    for line in lines.iter_mut() {
        let delivered = if line.row.invoice_policy == "delivered" {
            ask(handle, &line.row.id).await?
        } else {
            Decimal::ZERO
        };
        line.to_invoice = due_qty(&line.row.invoice_policy, line.row.qty, delivered);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        Decimal::from_str_exact(text).expect("a number")
    }

    #[test]
    fn ordered_invoices_the_order_and_delivered_invoices_what_arrived() {
        assert_eq!(due_qty("ordered", d("10"), d("4")), d("10"));
        assert_eq!(due_qty("delivered", d("10"), d("4")), d("4"));
        assert_eq!(due_qty("delivered", d("10"), d("12")), d("10"));
        assert_eq!(due_qty("delivered", d("10"), d("0")), d("0"));
        assert_eq!(due_qty("", d("3"), d("1")), d("3"));
        assert_eq!(due_qty("delivered", d("-1"), d("2")), d("0"));
    }
}
