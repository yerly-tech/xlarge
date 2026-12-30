//! Answers sales' accrued-order cutoff port from stock and invoice (spec 203).
//!
//! New invoice lines use their explicit order-line link. A legacy line matches
//! only a signature sales has already proved unique on that order.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use xlarge_module_sales::accrued::{CutoffFacts, CutoffLine};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

struct FromDocuments;

impl xlarge_module_sales::accrued::Cutoff for FromDocuments {
    fn facts<'a>(
        &'a self,
        ctx: &'a Ctx,
        line: &'a CutoffLine,
        cutoff: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<CutoffFacts>> + Send + 'a>> {
        Box::pin(async move { read(ctx, line, cutoff).await })
    }
}

async fn read(ctx: &Ctx, line: &CutoffLine, cutoff: &str) -> Result<CutoffFacts> {
    const MATCHES: &str = "LET $source = type::record('sales_order_line', $line);
             LET $matches = (SELECT * FROM invoice_line
                 WHERE invoice.state = 'issued' AND invoice.issued_on <= $cutoff
                   AND (line_kind ?? 'product') != 'down_payment'
                   AND (
                       order_line = $source OR (
                           $legacy AND order_line = NONE
                           AND invoice.sales_order = type::record('sales_order', $order)
                           AND product = IF $product = NONE THEN NONE
                                         ELSE type::record('product', $product) END
                           AND description = $description
                           AND unit_price = $unit_price AND discount = $discount
                       )
                   ));
             LET $matched = $matches.map(|$row| $row.id);
             LET $ambiguous = (SELECT VALUE id FROM invoice_line
                 WHERE invoice.state = 'issued' AND invoice.issued_on <= $cutoff
                   AND (line_kind ?? 'product') != 'down_payment' AND order_line = NONE
                   AND invoice.sales_order = type::record('sales_order', $order)
                   AND product = IF $product = NONE THEN NONE
                                 ELSE type::record('product', $product) END
                   AND description = $description
                   AND unit_price = $unit_price AND discount = $discount
                 ORDER BY id LIMIT 1)[0];
             IF ($legacy = false) AND ($ambiguous != NONE) {
                 THROW '{\"code\":\"sales.accrual_legacy_line_ambiguous\",\"field\":\"line\"}';
             };";
    const DELIVERED: &str = "RETURN <decimal> math::sum(
                 SELECT VALUE IF counts = NONE THEN qty ELSE counts END
                 FROM stock_delivery_line
                 WHERE order_line = $line AND delivery.shipped_on <= $cutoff
             );";
    const TOTALS: &str = "RETURN <decimal> math::sum(SELECT VALUE qty FROM $matches);
             RETURN <decimal> math::sum(
                 SELECT VALUE qty FROM invoice_return_line
                 WHERE line IN $matched
                   AND document.voided_at = NONE AND document.document_on <= $cutoff
             );
             RETURN <decimal> math::sum(
                 SELECT VALUE net FROM invoice_note_line
                 WHERE line IN $matched
                   AND document.direction = 'credit' AND document.issued_on <= $cutoff
             );";

    // Keep all four quantities in one read. Without stock the sixth
    // statement still returns a decimal, without naming a delivery table.
    let signature = &line.signature;
    let conn = ctx.handle().conn();
    let mut response = if ctx.workspace_keeps_records("stock").await? {
        conn.query(format!("{MATCHES} {DELIVERED} {TOTALS}"))
    } else {
        conn.query(format!("{MATCHES} RETURN 0dec; {TOTALS}"))
    }
    .bind(("line", line.id.clone()))
    .bind(("order", line.order.clone()))
    .bind(("legacy", line.legacy_unique))
    .bind(("product", signature.product.clone()))
    .bind(("description", signature.description.clone()))
    .bind(("unit_price", signature.unit_price))
    .bind(("discount", signature.discount))
    .bind(("cutoff", cutoff.to_string()))
    .await
    .map_err(AppError::from)?
    .check()
    .map_err(AppError::from)?;
    let delivered: Option<Decimal> = response.take(5).map_err(AppError::from)?;
    let invoiced: Option<Decimal> = response.take(6).map_err(AppError::from)?;
    let returned: Option<Decimal> = response.take(7).map_err(AppError::from)?;
    let credited: Option<Decimal> = response.take(8).map_err(AppError::from)?;
    Ok(CutoffFacts {
        delivered: delivered.unwrap_or(Decimal::ZERO),
        invoiced: invoiced.unwrap_or(Decimal::ZERO),
        returned: returned.unwrap_or(Decimal::ZERO),
        credited: credited.unwrap_or(Decimal::ZERO),
    })
}

pub fn wire() {
    xlarge_module_sales::accrued::wire(&FROM);
}

static FROM: FromDocuments = FromDocuments;

#[cfg(test)]
mod tests {
    #[test]
    fn the_host_wires_cutoff_facts_into_sales() {
        super::wire();
        assert!(xlarge_module_sales::accrued::is_wired());
    }
}
