//! What a transfer pay page shows: the IBAN copied onto it and its short
//! reference.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{READ_IN, bound};
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

/// What a transfer's pay page shows: the workspace's account IBAN and a short
/// reference. Not the company's subscription IBAN.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub iban: String,
    pub reference: String,
    pub state: String,
    pub amount_kurus: i64,
    pub currency: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct NoticeRow {
    state: String,
    provider: String,
    currency: String,
    amount_kurus: i64,
    reference: Option<String>,
    iban: Option<String>,
}

/// The IBAN and reference for one transfer: the IBAN copied onto it when it
/// was prepared, whatever has been named since. A
/// transfer with no copy is `payment.iban_currency`.
pub async fn notice(ctx: &Ctx, id: &str) -> Result<Notice> {
    let (open, companies) = bound(ctx.handle());
    let mut response = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT state, provider, currency, amount_kurus, reference, iban
             FROM type::record('payment_transaction', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<NoticeRow> = response.take(0).map_err(AppError::from)?;
    let Some(row) = found else {
        return Err(AppError::not_found("payment.cannot_move").on_field("id"));
    };
    if row.provider != "transfer" {
        return Err(AppError::new("payment.cannot_move").on_field("provider"));
    }
    let Some(reference) = row.reference.filter(|text| !text.is_empty()) else {
        return Err(AppError::new("payment.cannot_move").on_field("reference"));
    };
    let Some(iban) = row.iban.filter(|text| !text.is_empty()) else {
        return Err(AppError::new("payment.iban_currency").on_field("iban"));
    };
    Ok(Notice {
        iban,
        reference,
        state: row.state,
        amount_kurus: row.amount_kurus,
        currency: row.currency,
    })
}
