//! The rows the engine reads: one held for a signed answer, one that has
//! reached done, and the provider flag.

use super::CAN_FINISH;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{READ_IN, bound};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The company wall of an order of PayTR's: its payment's company. Read it on
/// the editor connection, as no company session opens `payment_try`.
pub(super) const THROUGH_PAYMENT: &str = "($xl_open = true OR record::id(payment.company ?? type::record('company', 'the')) IN $xl_companies)";

#[derive(Debug, Deserialize, SurrealValue)]
pub(super) struct Held {
    pub(super) id: String,
    pub(super) state: String,
    pub(super) amount_kurus: i64,
    pub(super) provider: String,
    pub(super) provider_ref: Option<String>,
    pub(super) checkout_page: Option<String>,
    /// The page's own time has passed, or was never kept.
    pub(super) checkout_over: bool,
    /// And ten minutes more.
    pub(super) checkout_long_over: bool,
}

pub(super) async fn held(handle: &Handle, id: &str) -> Result<Held> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state, amount_kurus, provider, provider_ref, checkout_page,
                    (checkout_until = NONE OR checkout_until < time::now()) AS checkout_over,
                    (checkout_until = NONE OR checkout_until < time::now() - 10m) AS checkout_long_over
             FROM type::record('payment_transaction', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Held> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

pub(super) async fn enabled_kinds(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM payment_provider WHERE enabled = true")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub(super) async fn enabled(handle: &Handle, kind: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE enabled FROM ONLY type::record('payment_provider', $kind)")
        .bind(("kind", kind.to_string()))
        .await
        .map_err(AppError::from)?;
    let enabled: Option<bool> = response.take(0).map_err(AppError::from)?;
    Ok(enabled.unwrap_or(false))
}

/// The amount available for settlement. The attempt keeps the original
/// amount and refund separately for the provider and for later refunds.
#[derive(Debug, Deserialize, SurrealValue)]
pub(super) struct Settled {
    pub(super) id: String,
    pub(super) state: String,
    pub(super) amount_kurus: i64,
    pub(super) currency: String,
    pub(super) fee_kurus: i64,
    pub(super) provider: String,
    pub(super) document_kind: String,
    pub(super) document_id: String,
    /// True while the receipt is due, false when covered by hand.
    pub(super) advance_due: Option<bool>,
    pub(super) invoice_payment: Option<String>,
    pub(super) fee_profile: Option<String>,
    pub(super) fee_posted: bool,
    /// The workspace's day it went done; none on a row an older build wrote.
    pub(super) done_on: Option<String>,
    /// The money was a test store's.
    pub(super) test: Option<bool>,
    pub(super) version: i64,
    pub(super) can_finish: bool,
    pub(super) provider_returned: bool,
}

/// Read on the editor connection: whether it can be finished asks its order
/// (`payment_try`), which no company session opens.
pub(super) async fn settled(handle: &Handle, id: &str) -> Result<Settled> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state, amount_kurus - refunded_kurus AS amount_kurus, currency, fee_kurus, provider,
                    document_kind, document_id, advance_due, invoice_payment, fee_profile, fee_posted,
                    done_on, test, version, ({CAN_FINISH}) AS can_finish,
                    (provider = 'paytr' AND type::record('payment_try', provider_ref ?? record::id(id)).returned_at != NONE) AS provider_returned
             FROM type::record('payment_transaction', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Settled> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

/// The company this payment is made to.
pub(super) async fn company_of(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
             FROM type::record('payment_transaction', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}
