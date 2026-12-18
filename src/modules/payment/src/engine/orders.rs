//! Taking an order prepayment, and the shop and course attempt rows.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use super::{Attempt, begin_with_key, collect, finish};

/// The first enabled provider, in the order demo, transfer, iyzico.
async fn enabled_provider(ctx: &Ctx) -> Result<String> {
    let mut response = ctx
        .handle()
        .conn()
        .query("SELECT VALUE record::id(id) FROM payment_provider WHERE enabled = true")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = response.take(0).map_err(AppError::from)?;
    for kind in ["demo", "transfer", "iyzico"] {
        if ids.iter().any(|id| id == kind) {
            return Ok(kind.to_string());
        }
    }
    Err(AppError::new("payment.provider_off").on_field("kind"))
}

/// Take a prepayment on an order: begin it, and collect it when it is still
/// pending. One order has one transaction. A finished one settles again,
/// which issues the down-payment invoice once.
pub async fn take_order(
    ctx: &Ctx,
    order: &str,
    amount_kurus: i64,
    currency: &str,
) -> Result<Attempt> {
    take_order_inner(ctx, order, amount_kurus, currency, None).await
}

/// Take an order's prepayment under its accepted quote's stable key. The key
/// is the attempt id, so a retry returns the same row before asking again.
pub async fn take_order_keyed(
    ctx: &Ctx,
    order: &str,
    amount_kurus: i64,
    currency: &str,
    key: &str,
) -> Result<Attempt> {
    take_order_inner(ctx, order, amount_kurus, currency, Some(key)).await
}

async fn take_order_inner(
    ctx: &Ctx,
    order: &str,
    amount_kurus: i64,
    currency: &str,
    key: Option<&str>,
) -> Result<Attempt> {
    let provider = enabled_provider(ctx).await?;
    let attempt =
        begin_with_key(ctx, &provider, "order", order, amount_kurus, currency, key).await?;
    if attempt.state == "pending" {
        collect(ctx, &attempt.id).await
    } else if attempt.state == "done" {
        finish(ctx, &attempt.id).await
    } else {
        Ok(attempt)
    }
}

/// One attempt with the link and the document it belongs to. The shop and a
/// course read this instead of the payment tables.
#[derive(Debug, Clone, Deserialize, Serialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Opened {
    pub id: String,
    pub state: String,
    pub amount_kurus: i64,
    pub fee_kurus: i64,
    pub refunded_kurus: i64,
    pub currency: String,
    pub provider: String,
    pub version: i64,
    pub link: String,
    pub document_kind: String,
    pub document_id: String,
    pub provider_ref: Option<String>,
}

/// The attempt, including its link and document.
pub async fn opened(ctx: &Ctx, id: &str) -> Result<Opened> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, state, amount_kurus, fee_kurus, refunded_kurus,
                    currency, provider, version, link, document_kind, document_id, provider_ref
             FROM ONLY type::record('payment_transaction', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Opened> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

/// Drop a failed cart or course attempt so a later ask can open another.
/// A quote, an invoice, or an attempt that is not failed, stays.
pub async fn release_failed(ctx: &Ctx, id: &str) -> Result<()> {
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "DELETE type::record('payment_transaction', $id)
             WHERE state = 'failed' AND document_kind IN ['cart', 'course', 'event', 'event_booth']
             RETURN BEFORE",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let gone: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if gone.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("state"));
    }
    Ok(())
}
