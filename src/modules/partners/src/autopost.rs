//! What a partner's card lacks before its drafts may be posted by themselves,
//! through a port this module owns (ADR 0050).
//!
//! The daily job finds nobody to ask, so what an invoice to this partner will
//! need is asked while a person switches automatic posting on. Invoice answers,
//! and the host wires it.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;

/// Refuses with what is missing, naming the partner and the field.
pub trait Card: Send + Sync {
    fn whole<'a>(
        &'a self,
        ctx: &'a Ctx,
        partner: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Card> = OnceLock::new();

/// The host calls this once. A second call is ignored.
pub fn wire(port: &'static dyn Card) {
    let _ = PORT.set(port);
}

pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// Nothing is asked where nobody is wired.
pub(crate) async fn whole(ctx: &Ctx, partner: &str) -> Result<()> {
    match PORT.get() {
        Some(port) => port.whole(ctx, partner).await,
        None => Ok(()),
    }
}
