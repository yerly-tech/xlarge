//! The host supplies checkout egress and the shop's loyalty check (ADR 0050).
//!
//! The module owns the trait. A call reads the door the host set. Nothing
//! here opens a connection of its own, and a second `wire` is ignored.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use xlarge_platform::db::Handle;
use xlarge_platform::egress::Egress;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::iyzico::{self, Checkout, Keys, Retrieved, Started};

/// What the host supplies when a checkout actually runs.
pub trait Door: Send + Sync {
    fn egress(&self) -> Egress;

    /// Asked only when loyalty is read-only and a shop page is about to open.
    fn cart_has_code<'a>(
        &self,
        _handle: &'a Handle,
        _cart: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async { Err(AppError::new("payment.not_wired")) })
    }
}

static PORT: OnceLock<&'static dyn Door> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(door: &'static dyn Door) {
    let _ = PORT.set(door);
}

/// Whether the host has wired a door.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

pub(crate) fn door() -> Result<&'static dyn Door> {
    PORT.get()
        .copied()
        .ok_or_else(|| AppError::new("payment.not_wired"))
}

/// Open a checkout page with the workspace's own keys.
pub async fn initialize(keys: &Keys, live: bool, checkout: &Checkout) -> Result<Started> {
    let door = door()?;
    iyzico::initialize(&door.egress(), keys, live, checkout).await
}

/// Read the result the provider stored for this checkout.
pub async fn retrieve(
    keys: &Keys,
    live: bool,
    token: &str,
    conversation_id: &str,
) -> Result<Retrieved> {
    let door = door()?;
    iyzico::retrieve(&door.egress(), keys, live, token, conversation_id).await
}
