//! Wires delivered quantities into the port sales owns (spec 191, ADR 0050).
//!
//! The sum is what left on delivery notes for that order line. Sales does
//! not name the stock table. The call lives in this file so `modules.rs`
//! still names each module once.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

struct FromDeliveries;

impl xlarge_module_sales::billing::Delivered for FromDeliveries {
    fn restrictions<'a>(
        &'a self,
        ctx: &'a Ctx,
        order: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<xlarge_module_sales::billing::Restrictions>> + Send + 'a>>
    {
        Box::pin(async move {
            let handle = ctx.handle();
            let shipped = ctx.workspace_keeps_records("stock").await?
                && match xlarge_module_stock::delivery::refuse_if_shipped(handle, order).await {
                    Ok(()) => false,
                    Err(err) if err.code == "stock.order_has_shipped" => true,
                    Err(err) => return Err(err),
                };
            let invoiced = ctx.workspace_keeps_records("invoice").await?
                && xlarge_module_invoice::published::order_has_invoice(handle, order).await?;
            Ok(xlarge_module_sales::billing::Restrictions { shipped, invoiced })
        })
    }

    fn delivered<'a>(
        &'a self,
        ctx: &'a Ctx,
        order_line: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Decimal>> + Send + 'a>> {
        Box::pin(async move {
            if !ctx.workspace_keeps_records("stock").await? {
                return Ok(Decimal::ZERO);
            }
            delivered(ctx.handle(), order_line).await
        })
    }
}

async fn delivered(handle: &Handle, order_line: &str) -> Result<Decimal> {
    let mut response = handle
        .conn()
        .query(
            // The sum of nothing is the integer 0, which no decimal reads.
            "RETURN <decimal> math::sum(
                 SELECT VALUE qty FROM stock_delivery_line WHERE order_line = $line
             );",
        )
        .bind(("line", order_line.to_string()))
        .await
        .map_err(AppError::from)?;
    let qty: Option<Decimal> = response.take(0).map_err(AppError::from)?;
    Ok(qty.unwrap_or(Decimal::ZERO))
}

/// The host calls this from `registry`, once, when it mounts the modules.
pub fn wire() {
    xlarge_module_sales::billing::wire(&FROM);
}

static FROM: FromDeliveries = FromDeliveries;

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_deliveries_into_sales() {
        super::wire();
        assert!(xlarge_module_sales::billing::is_wired());
    }
}
