//! Wires the process egress into the payment port (ADR 0050).
//!
//! The call lives in this file so `modules.rs` still names each module once.
//! The egress is read when a checkout runs. Reading it while the registry is
//! built would freeze it before a test's stand-in is in place.

use std::future::Future;
use std::pin::Pin;
use xlarge_module_payment::port::Door;
use xlarge_platform::context::Ctx;
use xlarge_platform::egress::Egress;
use xlarge_platform::error::Result;

pub(super) struct ProcessDoor;

impl Door for ProcessDoor {
    fn cart_has_code<'a>(
        &self,
        ctx: &'a Ctx,
        cart: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.workspace_has("website") {
                return Err(xlarge_platform::error::AppError::new("payment.not_wired"));
            }
            xlarge_module_website::cart::has_code(ctx.handle(), cart).await
        })
    }

    fn egress(&self) -> Egress {
        xlarge_platform::egress::current()
    }
}

static DOOR: ProcessDoor = ProcessDoor;

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_payment::port::wire(&DOOR);
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_the_payment_port() {
        super::wire();
        assert!(xlarge_module_payment::port::is_wired());
    }
}
