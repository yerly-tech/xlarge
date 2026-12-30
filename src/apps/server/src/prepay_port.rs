//! Wires a paid prepayment into the port sales owns (spec 191, ADR 0050).
//!
//! The payment engine takes the money and, once it is done, issues the
//! down-payment invoice and confirms the order. Sales does not name that
//! engine. The call lives in this file so `modules.rs` still names each
//! module once.

use std::future::Future;
use std::pin::Pin;

use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

struct FromPayment;

impl xlarge_module_sales::prepay::Take for FromPayment {
    fn instructions<'a>(
        &'a self,
        ctx: &'a Ctx,
        order: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(xlarge_module_payment::published::order_instructions(
            ctx, order,
        ))
    }
    fn refresh<'a>(
        &'a self,
        ctx: &'a Ctx,
        order: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(xlarge_module_payment::published::refresh_order(ctx, order))
    }

    fn take<'a>(
        &'a self,
        ctx: &'a Ctx,
        order: &'a str,
        amount_minor: i64,
        currency: &'a str,
        idempotency_key: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        let order = order.to_string();
        let currency = currency.to_string();
        Box::pin(async move {
            if !ctx.workspace_has("payment") {
                return Err(AppError::new("sales.prepayment_due").on_field("state"));
            }
            xlarge_module_payment::published::take_order_keyed(
                ctx,
                &order,
                amount_minor,
                &currency,
                idempotency_key,
            )
            .await?;
            Ok(())
        })
    }
}

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_sales::prepay::wire(&FROM);
}

static FROM: FromPayment = FromPayment;

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_prepayment_into_sales() {
        super::wire();
        assert!(xlarge_module_sales::prepay::is_wired());
    }
}
