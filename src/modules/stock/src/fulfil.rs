//! A make-to-order request handed on to whoever buys or makes the goods
//! (spec 178, ADR 0050).
//!
//! Purchase and manufacturing sit above stock, so stock does not name them.
//! Stock owns the question. The host wires one implementation when it mounts
//! the modules. Unwired, the request stays open: confirming a sale does not
//! fail for want of either. Nothing here is a price.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// Something that turns one open request into a purchase or a manufacturing
/// order. `Ok(None)` leaves the request open. `Ok(Some(code))` means it was
/// handed on, and the request is then done.
///
/// The future is boxed so the host can hold one implementation. An action
/// hook is a function pointer and cannot carry the value itself.
pub trait Fulfil: Send + Sync {
    fn available(&self, _ctx: &Ctx, _kind: &str) -> bool {
        true
    }

    fn fulfil<'a>(
        &'a self,
        ctx: &'a Ctx,
        kind: &'a str,
        product: &'a str,
        qty: Decimal,
        origin: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>>;
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored: the host sets it, nobody else appends.
static PORT: OnceLock<&'static dyn Fulfil> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn Fulfil) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer. A product that mounts stock alone
/// has not, and every request stays open.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// The wired answer, or nothing when the host wired none.
pub async fn ask(
    ctx: &Ctx,
    kind: &str,
    product: &str,
    qty: Decimal,
    origin: &str,
) -> Result<Option<String>> {
    match PORT.get().copied() {
        Some(port) => port.fulfil(ctx, kind, product, qty, origin).await,
        None => Ok(None),
    }
}

pub(crate) fn available(ctx: &Ctx, kind: &str) -> bool {
    PORT.get().is_some_and(|port| port.available(ctx, kind))
}

struct Wired;

impl Fulfil for Wired {
    fn fulfil<'a>(
        &'a self,
        ctx: &'a Ctx,
        kind: &'a str,
        product: &'a str,
        qty: Decimal,
        origin: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(async move { ask(ctx, kind, product, qty, origin).await })
    }
}

/// Hand on every open request of this sale. A request the port does not take
/// stays open. One already done is not asked again.
pub async fn open(ctx: &Ctx, origin: &str) -> Result<()> {
    open_with(ctx, origin, &Wired).await
}

/// [`open`] with a chosen implementation. Tests pass their own and do not
/// call [`wire`], so the host's answer stays the only one in the process.
pub async fn open_with(ctx: &Ctx, origin: &str, port: &impl Fulfil) -> Result<()> {
    let origin = origin.trim();
    if origin.is_empty() {
        return Ok(());
    }
    let rows = crate::routes::procurements_of(ctx.handle(), origin).await?;
    for row in rows {
        if row.state != "open" {
            continue;
        }
        let answered = port
            .fulfil(ctx, &row.kind, &row.product, row.qty, origin)
            .await?;
        let taken = answered
            .as_deref()
            .map(str::trim)
            .filter(|code| !code.is_empty());
        if taken.is_some() {
            mark_done(ctx.handle(), &row.id).await?;
        }
    }
    Ok(())
}

/// Hand one request on, by its kind. An open request the port does not take
/// stays open and says so; one already handed on is not asked again.
pub async fn one(ctx: &Ctx, id: &str) -> Result<crate::routes::Procurement> {
    one_with(ctx, id, &Wired).await
}

/// [`one`] with a chosen implementation, as [`open_with`] is to [`open`].
pub async fn one_with(
    ctx: &Ctx,
    id: &str,
    port: &impl Fulfil,
) -> Result<crate::routes::Procurement> {
    let row = crate::routes::procurement_of(ctx.handle(), id).await?;
    if row.state != "open" {
        return Err(AppError::new("stock.procurement_already_done").on_field("state"));
    }
    let answered = port
        .fulfil(ctx, &row.kind, &row.product, row.qty, &row.origin)
        .await?;
    let taken = answered
        .as_deref()
        .map(str::trim)
        .filter(|code| !code.is_empty());
    if taken.is_none() {
        return Err(AppError::new("stock.procurement_not_taken"));
    }
    mark_done(ctx.handle(), &row.id).await?;
    crate::routes::procurement_of(ctx.handle(), &row.id).await
}

async fn mark_done(handle: &Handle, id: &str) -> Result<()> {
    let id = id.trim();
    if id.is_empty() {
        return Ok(());
    }
    handle
        .guarded(
            "UPDATE type::record('stock_procurement', $id) SET state = 'done'
             WHERE state = 'open';",
        )
        .bind("id", id.to_string())
        .run()
        .await?;
    Ok(())
}
