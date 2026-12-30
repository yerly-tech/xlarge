//! Wires the automation rule's SMS action to the communication module's
//! gateway (spec 192, spec 195, ADR 0050). The call lives in this file so
//! `modules.rs` still names each module once.

use std::future::Future;
use std::pin::Pin;

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::sms::{Message, Receipt, Sms};

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_platform::sms::route_with(send);
}

pub(super) fn send(
    ctx: Ctx,
    message: Message,
) -> Pin<Box<dyn Future<Output = Result<Receipt>> + Send>> {
    Box::pin(async move {
        if !ctx.workspace_has("communication") {
            return Err(AppError::new("automation.sms_not_configured"));
        }
        let channel = xlarge_module_communication::sms::gateway(ctx.handle())
            .await?
            .ok_or_else(|| AppError::new("automation.sms_not_configured"))?;
        channel.send(&message).await
    })
}
