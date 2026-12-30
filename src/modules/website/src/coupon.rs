//! A loyalty code on the shop cart (spec 178, ADR 0050).
//!
//! Website owns the question. The host wires one answer when it mounts the
//! modules: what a code takes off the goods, and the statement that spends it.
//! A second answer is ignored. Nothing wired, and a code is refused.
//!
//! The spend runs inside the order's own transaction. Loyalty's published
//! apply writes a quote, a sales order or a till sale, and it does not take a
//! statement back, so the host's answer carries the spend for the shop order.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// What a code takes off the goods, in whole kuruş.
///
/// `amount_kurus` is already capped at the goods. `code_id` is a loyalty code,
/// empty when the customer presented a card. `card_id` is the other way round.
/// The order transaction binds these and runs [`spend_extra`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quoted {
    pub code: String,
    pub amount_kurus: i64,
    pub single: bool,
    pub code_id: String,
    pub card_id: String,
    pub card_version: i64,
    pub program_id: String,
}

/// The host's answer. The future is boxed so one slot can hold it.
pub trait CouponBook: Send + Sync {
    fn quote<'a>(
        &'a self,
        handle: &'a Handle,
        code: &'a str,
        goods_kurus: i64,
        places: u32,
    ) -> Pin<Box<dyn Future<Output = Result<Quoted>> + Send + 'a>>;

    /// Resolve spend identities for a paid cart without pricing the code again.
    fn frozen<'a>(
        &'a self,
        handle: &'a Handle,
        code: &'a str,
        discount: i64,
    ) -> Pin<Box<dyn Future<Output = Result<Quoted>> + Send + 'a>>;

    /// Statements the order transaction runs after it has claimed the code
    /// and before it writes the order. Empty when the book spends nothing
    /// of its own. `$code_id`, `$card_id`, `$card_version`, `$single`,
    /// `$program`, `$amount` (the major-unit decimal), `$amount_int` (whole
    /// minor units), `$paid` (the charge is final), `$code_text` and `$id` (the order) are bound.
    fn spend_extra(&self) -> &'static str;
}

static PORT: OnceLock<&'static dyn CouponBook> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn CouponBook) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// What `code` takes off `goods_kurus`. Nothing wired is a refusal.
///
/// Both are whole minor units of a currency that has `places`.
pub async fn quote(ctx: &Ctx, code: &str, goods_kurus: i64, places: u32) -> Result<Quoted> {
    match PORT.get().copied() {
        Some(port) if ctx.workspace_has("loyalty") => {
            port.quote(ctx.handle(), code, goods_kurus, places).await
        }
        _ => Err(AppError::new("website.coupon.unavailable").on_field("code")),
    }
}

pub(crate) async fn frozen(ctx: &Ctx, code: &str, discount: i64) -> Result<Quoted> {
    match PORT.get() {
        Some(port) if ctx.workspace_keeps_records("loyalty").await? => {
            port.frozen(ctx.handle(), code, discount).await
        }
        _ => Err(AppError::new("website.coupon.unavailable")
            .with("module", "loyalty")
            .on_field("code")),
    }
}

/// The wired book's extra spend, or nothing when nobody wired one.
pub fn spend_extra() -> &'static str {
    PORT.get()
        .copied()
        .map(CouponBook::spend_extra)
        .unwrap_or("")
}
