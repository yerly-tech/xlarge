//! A finished payment confirms the ticket or the booth it names.
//!
//! Payment does not depend on this module. The host runs [`settle_done`] from
//! the after hook on `payment.iyzico_webhook`, once that action has returned
//! a done attempt. Demo is still confirmed in the request that collected it.

use xlarge_platform::context::Ctx;
use xlarge_platform::error::Result;

/// Confirm the registration or the booth booking this attempt paid for.
/// Another document kind is left alone. A booth that was opened under the
/// old kind `event` is confirmed when the id is not a registration.
pub async fn settle_done(ctx: &Ctx, attempt: &str) -> Result<()> {
    let opened = xlarge_module_payment::published::opened(ctx, attempt).await?;
    if !opened.can_finish {
        return Ok(());
    }
    match opened.document_kind.as_str() {
        "event_booth" => {
            crate::booths::confirm_paid(ctx.handle(), &opened.document_id).await?;
        }
        "event" => match crate::tickets::confirm(ctx.handle(), &opened.document_id).await {
            Err(err) if err.code == "company_events.no_such_registration" => {
                if let Err(err) =
                    crate::booths::confirm_paid(ctx.handle(), &opened.document_id).await
                    && err.code != "company_events.no_such_booth_booking"
                {
                    return Err(err);
                }
            }
            other => {
                other?;
            }
        },
        _ => {}
    }
    Ok(())
}
