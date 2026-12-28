//! The rows the engine reads: one held for a signed answer, one that has
//! reached done, and the provider flag.

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

#[derive(Debug, Deserialize, SurrealValue)]
pub(super) struct Held {
    pub(super) id: String,
    pub(super) state: String,
    pub(super) amount_kurus: i64,
    pub(super) provider: String,
    pub(super) provider_ref: Option<String>,
}

pub(super) async fn held(handle: &Handle, id: &str) -> Result<Held> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, amount_kurus, provider, provider_ref
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Held> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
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

/// A row that has reached `done`, with what a payment and a fee need.
#[derive(Debug, Deserialize, SurrealValue)]
pub(super) struct Settled {
    pub(super) id: String,
    pub(super) state: String,
    pub(super) provider_ref: Option<String>,
    pub(super) amount_kurus: i64,
    pub(super) fee_kurus: i64,
    pub(super) provider: String,
    pub(super) document_kind: String,
    pub(super) document_id: String,
    pub(super) invoice_payment: Option<String>,
    pub(super) fee_profile: Option<String>,
    pub(super) fee_posted: bool,
    /// The workspace's day it went done; none on a row an older build wrote.
    pub(super) done_on: Option<String>,
    /// The money was a test store's.
    pub(super) test: Option<bool>,
    /// Why the money is not on its invoice.
    pub(super) unrecorded: Option<String>,
    /// A person saw to the money another way.
    pub(super) dealt: bool,
}

pub(super) async fn settled(handle: &Handle, id: &str) -> Result<Settled> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, provider_ref, amount_kurus, fee_kurus, provider,
                    document_kind, document_id, invoice_payment, fee_profile, fee_posted,
                    done_on, test, unrecorded, dealt_at != NONE AS dealt
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Settled> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

/// The kind and the id of the document this transaction is for.
pub(super) async fn document_of(handle: &Handle, id: &str) -> Result<(String, String)> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE [document_kind, document_id]
             FROM type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Vec<String>> = response.take(0).map_err(AppError::from)?;
    match found.first().map(Vec::as_slice) {
        Some([kind, id]) => Ok((kind.clone(), id.clone())),
        _ => Err(AppError::not_found("payment.cannot_move").on_field("id")),
    }
}
