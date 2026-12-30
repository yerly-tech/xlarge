//! A website lead, read through a port this module owns (spec 178, ADR 0050).
//!
//! The lead lives in CRM. Dealers does not depend on that crate: the host
//! wires one answer when it mounts the modules, and a second answer is
//! ignored. Nothing wired means the lead is not there.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

/// A website lead this module may offer to a reseller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebsiteLead {
    pub id: String,
    /// Still active, and not merged into another lead. A won or lost lead
    /// does not add to a reseller's open-lead load.
    pub open: bool,
    pub title: String,
}

/// The host's answer. The future is boxed so one slot can hold it.
pub trait LeadBook: Send + Sync {
    fn read<'a>(
        &'a self,
        handle: &'a Handle,
        id: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<WebsiteLead>>> + Send + 'a>>;

    /// Which of these ids are still open website leads. An empty list is
    /// empty, and the book is not asked.
    fn open_among<'a>(
        &'a self,
        handle: &'a Handle,
        ids: &'a [String],
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn LeadBook> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn LeadBook) {
    let _ = PORT.set(port);
}

/// Whether the host has wired an answer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// The wired lead, or nothing when the host wired none or the book has no
/// such website lead.
pub async fn read(ctx: &Ctx, id: &str) -> Result<Option<WebsiteLead>> {
    match PORT.get() {
        Some(port) if ctx.workspace_keeps_records("crm").await? => {
            port.read(ctx.handle(), id).await
        }
        _ => Ok(None),
    }
}

/// The ids among `ids` that are still open website leads. Nothing wired
/// counts none of them, so a load is not invented.
pub async fn open_among(ctx: &Ctx, ids: &[String]) -> Result<Vec<String>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    match PORT.get() {
        Some(port) if ctx.workspace_keeps_records("crm").await? => {
            port.open_among(ctx.handle(), ids).await
        }
        _ => Ok(Vec::new()),
    }
}
