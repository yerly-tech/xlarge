//! Wires the process egress into the payment port (ADR 0050), and what gives
//! what a payment paid for.
//!
//! The call lives in this file so `modules.rs` still names each module once.
//! The egress is read when a checkout runs. Reading it while the registry is
//! built would freeze it before a test's stand-in is in place.

use std::future::Future;
use std::pin::Pin;
use xlarge_module_payment::port::{Delivered, Door};
use xlarge_platform::context::Ctx;
use xlarge_platform::egress::Egress;
use xlarge_platform::error::{AppError, Result};

pub(super) struct ProcessDoor;

impl Door for ProcessDoor {
    fn cart_has_code<'a>(
        &self,
        ctx: &'a Ctx,
        cart: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<bool>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.workspace_has("website") {
                return Err(AppError::new("payment.not_wired"));
            }
            xlarge_module_website::cart::has_code(ctx.handle(), cart).await
        })
    }

    fn egress(&self) -> Egress {
        xlarge_platform::egress::current()
    }

    fn deliver<'a>(
        &self,
        ctx: &'a Ctx,
        kind: &'a str,
        document: &'a str,
        payment: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Delivered>> + Send + 'a>> {
        Box::pin(give(ctx, kind, document, payment))
    }
}

/// Give what a done payment paid for. The refusal of the module that owns it
/// is passed on, unless it was given already: two answers at once both come
/// here.
async fn give(ctx: &Ctx, kind: &str, document: &str, payment: &str) -> Result<Delivered> {
    let owner = match kind {
        "cart" => "website",
        "course" => "trainings",
        "event" | "event_booth" => "company_events",
        _ => return Ok(Delivered::Yes),
    };
    // The till asks about its own payment and finishes its own sale.
    if kind == "cart" && document.starts_with("pos-sale:") {
        return Ok(Delivered::Yes);
    }
    if !ctx.workspace_has(owner) {
        return Ok(Delivered::NotHere);
    }
    match kind {
        "cart" => {
            let order = xlarge_module_website::cart::settle(ctx, document).await?;
            if order.payment != payment {
                return Err(AppError::new("website.cart.closed"));
            }
        }
        "course" => {
            xlarge_module_trainings::outside::admit_paid(ctx, payment)
                .await?
                .ok_or_else(|| AppError::new("trainings.outside.not_in"))?;
        }
        "event_booth" => booth(ctx, document).await?,
        _ => match xlarge_module_company_events::published::confirm(ctx.handle(), document).await {
            Ok(_) => {}
            // A booth an older build opened as an event.
            Err(err) if err.code == "company_events.no_such_registration" => {
                booth(ctx, document).await?;
            }
            Err(err) => {
                let stands =
                    xlarge_module_company_events::published::registration(ctx.handle(), document)
                        .await?;
                if !matches!(stands.state.as_str(), "confirmed" | "checked_in") {
                    return Err(err);
                }
            }
        },
    }
    Ok(Delivered::Yes)
}

async fn booth(ctx: &Ctx, booking: &str) -> Result<()> {
    xlarge_module_company_events::booths::confirm_paid(ctx.handle(), booking)
        .await
        .map(|_| ())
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
