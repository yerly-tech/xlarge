//! Receipts and returns, summed per product, for the margin invoice asks
//! (spec 178, ADR 0050).
//!
//! A receipt adds its quantity and its value. A return in the same period
//! subtracts both. The value is already the workspace currency, net of VAT.
//! Invoice turns that total into whole kurus; this crate does not.
//!
//! A return also answers, by the invoice it wrote, what its goods took off the
//! stock: the ledger credits 153 with that, whatever the rate of the invoice.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::{Bought, Purchases, SentBack};
use xlarge_platform::company;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The receipts purchase keeps. The host wires this into invoice's port.
pub struct Receipts;

/// One process-wide answer. The host holds it for the life of the process.
pub static RECEIPTS: Receipts = Receipts;

impl Purchases for Receipts {
    fn bought<'a>(
        &'a self,
        handle: &'a Handle,
        start: &'a str,
        end: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<Bought>>> + Send + 'a>> {
        let handle = handle.clone();
        let start = start.to_string();
        let end = end.to_string();
        Box::pin(async move { between(&handle, &start, &end).await })
    }

    fn sent_back<'a>(
        &'a self,
        handle: &'a Handle,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SentBack>>> + Send + 'a>> {
        Box::pin(sent_back(handle))
    }
}

#[derive(serde::Deserialize, SurrealValue)]
struct Back {
    invoice: String,
    value: Decimal,
}

/// Every return that wrote an invoice, and the value its goods left the shelf
/// at. A return is reached through its order, as `between` reaches it.
pub async fn sent_back(handle: &Handle) -> Result<Vec<SentBack>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(invoice) AS invoice, value FROM purchase_return
             WHERE invoice != NONE
               AND ($xl_open = true OR record::id(receipt.order_line.purchase_order.company ?? type::record('company', 'the')) IN $xl_companies)",
        )
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Back> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| SentBack {
            invoice: row.invoice,
            value: row.value,
        })
        .collect())
}

#[derive(serde::Deserialize, SurrealValue)]
struct Row {
    product: Option<String>,
    qty: Decimal,
    value: Decimal,
}

/// Bought quantity and purchase total per product, both days counted.
///
/// A product with no sku is skipped. Returns in the period are subtracted
/// from the receipts in the period, so a return whose receipt fell outside
/// the period can leave a negative quantity.
pub async fn between(handle: &Handle, start: &str, end: &str) -> Result<Vec<Bought>> {
    // A receipt is reached through its order, the same way a sale is reached
    // through its invoice (spec 189). An open request still sees every company.
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(
            "SELECT order_line.product.sku AS product, qty, value FROM purchase_receipt
             WHERE received_on >= $start AND received_on <= $end
               AND ($xl_open = true OR record::id(order_line.purchase_order.company ?? type::record('company', 'the')) IN $xl_companies);
             SELECT receipt.order_line.product.sku AS product, qty, value FROM purchase_return
             WHERE returned_on >= $start AND returned_on <= $end
               AND ($xl_open = true OR record::id(receipt.order_line.purchase_order.company ?? type::record('company', 'the')) IN $xl_companies);",
        )
        .bind(("start", start.to_string()))
        .bind(("end", end.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let receipts: Vec<Row> = response.take(0).map_err(AppError::from)?;
    let sent_back: Vec<Row> = response.take(1).map_err(AppError::from)?;
    let mut sums: BTreeMap<String, (Decimal, Decimal)> = BTreeMap::new();
    for row in &receipts {
        add(&mut sums, row, false);
    }
    for row in &sent_back {
        add(&mut sums, row, true);
    }
    Ok(sums
        .into_iter()
        .map(|(product, (qty, total))| Bought {
            product,
            qty,
            total,
        })
        .collect())
}

fn add(sums: &mut BTreeMap<String, (Decimal, Decimal)>, row: &Row, subtract: bool) {
    let Some(sku) = row
        .product
        .as_deref()
        .map(str::trim)
        .filter(|sku| !sku.is_empty())
    else {
        return;
    };
    let acc = sums
        .entry(sku.to_string())
        .or_insert((Decimal::ZERO, Decimal::ZERO));
    if subtract {
        acc.0 -= row.qty;
        acc.1 -= row.value;
    } else {
        acc.0 += row.qty;
        acc.1 += row.value;
    }
}
