//! An invoice to the partner that is another company (spec 189, ADR 0050).
//!
//! Invoice owns the question. Purchase writes the other company's bill,
//! because that bill is purchase's table and invoice does not depend on
//! purchase. The host wires the writer. An ordinary invoice, whose customer
//! is not a company, never asks. An intercompany invoice with no writer
//! fails, so a retry can write the bill rather than issue without it.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// One line of the mirror. `product` is the product's id, when the line
/// names one. Money is the decimal the invoice already stores.
#[derive(Debug, Clone)]
pub struct MirrorLine {
    pub product: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate: Decimal,
    pub discount: Decimal,
    /// The line's withholding code and the fraction of its VAT the buyer
    /// withholds. Both absent when the line withholds nothing.
    pub withholding_code: Option<String>,
    pub withholding_fraction: Option<Decimal>,
}

/// What company B's bill copies from company A's issued invoice.
#[derive(Debug, Clone)]
pub struct Mirror {
    /// The source invoice's id. The bill is unique on this.
    pub source: String,
    /// A's company partner.
    pub supplier: String,
    /// B, the company the bill is written in.
    pub company: String,
    pub currency: String,
    pub issued_on: String,
    pub due_on: String,
    pub lines: Vec<MirrorLine>,
}

/// The future is boxed so the host can hold one implementation.
pub trait Bills: Send + Sync {
    fn mirror<'a>(
        &'a self,
        handle: &'a Handle,
        bill: Mirror,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;

    /// `Some` is the warning when the other bill is already posted.
    fn source_cancelled<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>>;
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored.
static PORT: OnceLock<&'static dyn Bills> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(bills: &'static dyn Bills) {
    let _ = PORT.set(bills);
}

/// Whether the host has wired a writer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredLine {
    product: Option<String>,
    qty: Decimal,
    unit_price: Decimal,
    vat_rate: Decimal,
    discount: Decimal,
    withholding_code: Option<String>,
    withholding_fraction: Option<Decimal>,
}

/// Write B's bill when this invoice's customer is company B, and this
/// invoice is not B's own. An ordinary customer does nothing, even when no
/// writer is wired. A company customer with no writer is refused.
pub async fn mirror_if_company(handle: &Handle, invoice_id: &str, today: &str) -> Result<()> {
    let found = crate::invoices::row(handle, invoice_id).await?;
    let issuer = crate::invoices::company_of(handle, invoice_id).await?;
    // A company created by hand, before its partner was written, receives
    // one now, so the lookup sees it.
    crate::company_partner::ensure_all(handle).await?;
    let buyer = buyer_of(handle, &found.partner, &issuer).await?;
    let Some(buyer) = buyer else {
        return Ok(());
    };
    let Some(bills) = PORT.get().copied() else {
        return Err(AppError::new("invoice.intercompany_unwired"));
    };
    let supplier = crate::company_partner::partner_id(handle, &issuer)
        .await?
        .ok_or_else(|| AppError::new("invoice.company_has_no_partner"))?;
    let lines = lines_of(handle, invoice_id).await?;
    bills
        .mirror(
            handle,
            Mirror {
                source: found.id,
                supplier,
                company: buyer,
                currency: found.currency,
                issued_on: today.to_string(),
                due_on: crate::invoices::day_after(today, found.payment_days)?,
                lines,
            },
        )
        .await
}

/// Cancel B's draft, or warn when B has already posted. No writer means no
/// bill could have been written, so a cancel proceeds.
pub async fn on_cancelled(handle: &Handle, invoice_id: &str) -> Result<Option<String>> {
    match PORT.get().copied() {
        Some(bills) => bills.source_cancelled(handle, invoice_id).await,
        None => Ok(None),
    }
}

/// The other company whose partner is this customer. The issuer's own
/// partner is not a bill to itself. Several matches take the first id.
async fn buyer_of(handle: &Handle, partner: &str, issuer: &str) -> Result<Option<String>> {
    xlarge_platform::identity::company_for_partner(handle, partner, issuer).await
}

async fn lines_of(handle: &Handle, invoice_id: &str) -> Result<Vec<MirrorLine>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT IF product = NONE THEN NONE ELSE record::id(product) END AS product, \
                    qty, unit_price, vat_rate, discount, withholding_code, withholding_fraction \
             FROM invoice_line WHERE invoice = type::record('invoice', $id) \
             ORDER BY position",
        )
        .bind(("id", invoice_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StoredLine> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| MirrorLine {
            product: row.product,
            qty: row.qty,
            unit_price: row.unit_price,
            vat_rate: row.vat_rate,
            discount: row.discount,
            withholding_code: row.withholding_code,
            withholding_fraction: row.withholding_fraction,
        })
        .collect())
}
