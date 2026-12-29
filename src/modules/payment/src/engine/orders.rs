//! Taking an order prepayment, and the shop and course attempt rows.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::rows::settled;
use super::{Attempt, CAN_FINISH, Document, begin_with_key, collect, finish, settle_the_order};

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
/// which issues the down-payment invoice once. When that invoice is refused
/// after the money was taken, the refusal is the answer and the money stays
/// marked `unrecorded`: asking again finishes it.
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
    let document = Document::of("order", order);
    let attempt = begin_with_key(ctx, &provider, document, amount_kurus, currency, key).await?;
    let attempt = match attempt.state.as_str() {
        "pending" => collect(ctx, &attempt.id).await?,
        "done" => finish(ctx, &attempt.id).await?,
        _ => return Ok(attempt),
    };
    if attempt.unrecorded.is_none()
        || !xlarge_module_sales::published::prepayments_received(
            ctx.handle(),
            vec![order.to_owned()],
        )
        .await?
        .is_empty()
    {
        return Ok(attempt);
    }
    // A draft still needs its invoice. Ask again for the full refusal,
    // including the names that the stored code alone cannot give.
    settle_the_order(ctx, &settled(ctx.handle(), &attempt.id).await?).await?;
    finish(ctx, &attempt.id).await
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
    /// Whether this payment can still be used to deliver its document.
    pub can_finish: bool,
}

impl Opened {
    /// A shop or a course also accepts a pending bank transfer.
    pub fn can_order(&self) -> bool {
        self.can_finish || (self.state == "pending" && self.provider == "transfer")
    }
}

/// The attempt, including its link and document, whatever its company: the
/// module that asks holds the id on its own record, which it has read where
/// that record belongs. A booth's paid hold is not freed because somebody of
/// another company ran the pass that frees unpaid ones.
pub async fn opened(ctx: &Ctx, id: &str) -> Result<Opened> {
    let mut response = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, state, amount_kurus, fee_kurus, refunded_kurus,
                    currency, provider, version, link, document_kind, document_id, provider_ref,
                    ({CAN_FINISH}) AS can_finish
             FROM ONLY type::record('payment_transaction', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Opened> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("payment.cannot_move").on_field("id"))
}

/// Of these payments, the ones whose money has been taken and not given back.
/// The shop asks for the carts that still wait for their order, which are every
/// company's, as [`opened`] does.
pub async fn paid_of(handle: &Handle, ids: Vec<String>) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id)
             FROM array::map($ids, |$id| type::record('payment_transaction', $id))
             WHERE {CAN_FINISH}"
        ))
        .bind(("ids", ids))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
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
