//! An invoice to the partner that is another company (spec 189, ADR 0050).
//!
//! Invoice owns the question. Purchase knows how the other company's bill is
//! written, because that bill is purchase's table and invoice does not depend
//! on purchase. The host wires the writer. It hands its statement back, and
//! the issue runs it in the transaction that takes the number: there is a bill
//! when there is a number, and it is what that invoice was issued with. An
//! intercompany invoice with no writer is refused, so it is not issued without
//! its bill.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::InvoiceRow;
use crate::published::Written;

/// What company B's bill copies from company A's invoice, but for the lines:
/// those are read in the issue's own transaction ([`Billed`]).
#[derive(Debug, Clone)]
pub struct Mirror {
    /// A's company partner.
    pub supplier: String,
    /// B, the company the bill is written in.
    pub company: String,
    pub currency: String,
    pub issued_on: String,
    pub due_on: String,
}

/// What an issue does about the other company's bill.
#[derive(Debug, Clone, Default)]
pub struct Billed {
    /// Run in the issue's transaction, before the invoice has its number.
    /// `$company_bill_lines` holds the invoice's lines there: `position`,
    /// `product`, `qty`, `unit_price`, `vat_rate`, `discount`,
    /// `withholding_code` and `withholding_fraction`, as they are stored.
    pub write: Option<Written>,
    /// Why the bill is left as it is, when the other company has posted one.
    pub warning: Option<String>,
}

/// The future is boxed so the host can hold one implementation.
pub trait Bills: Send + Sync {
    /// What to run when the invoice `source` is issued. `bill` is absent when
    /// its customer is not a company: then a bill left from before goes.
    /// Writes nothing itself.
    fn with_issue<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
        bill: Option<Mirror>,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>>;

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

/// What the issue of this invoice does about company B's bill, when its
/// customer is company B and the invoice is not B's own. An ordinary customer
/// needs no writer. A company customer with no writer is refused.
pub(crate) async fn with_issue(
    handle: &Handle,
    invoice: &InvoiceRow,
    issuer: &str,
    today: &str,
    due_on: &str,
) -> Result<Billed> {
    // A company created by hand, before its partner was written, receives
    // one now, so the lookup sees it.
    crate::company_partner::ensure_all(handle).await?;
    let buyer = buyer_of(handle, &invoice.partner, issuer).await?;
    let Some(bills) = PORT.get().copied() else {
        return match buyer {
            Some(_) => Err(AppError::new("invoice.intercompany_unwired")),
            None => Ok(Billed::default()),
        };
    };
    let bill = match buyer {
        Some(company) => Some(Mirror {
            supplier: crate::company_partner::partner_id(handle, issuer)
                .await?
                .ok_or_else(|| AppError::new("invoice.company_has_no_partner"))?,
            company,
            currency: invoice.currency.clone(),
            issued_on: today.to_string(),
            due_on: due_on.to_string(),
        }),
        None => None,
    };
    bills.with_issue(handle, &invoice.id, bill).await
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
