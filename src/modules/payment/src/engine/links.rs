//! The pay link a quote or invoice screen opens and reads.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};

use super::{Attempt, begin, existing_document, load, minor_of};

/// The pay link for one quote or invoice. The amount is what is still owed,
/// in that document's currency. A link already opened is returned as it is.
pub async fn open_link(
    ctx: &Ctx,
    provider: &str,
    document_kind: &str,
    document_id: &str,
) -> Result<Attempt> {
    let document_id = document_id.trim();
    if !matches!(document_kind, "quote" | "invoice") || document_id.is_empty() {
        return Err(AppError::new("payment.cannot_move").on_field("documentKind"));
    }
    if let Some(existing) = existing_document(ctx.handle(), document_kind, document_id).await? {
        return load(ctx.handle(), &existing).await;
    }
    let (currency, places, amount) = if document_kind == "quote" {
        let quote = xlarge_module_sales::published::quote_to_pay(ctx.handle(), document_id).await?;
        if quote.gross <= Decimal::ZERO {
            return Err(AppError::new("payment.nothing_due"));
        }
        (quote.currency, quote.places, quote.gross)
    } else {
        let invoice =
            xlarge_module_invoice::published::invoice_to_pay(ctx.handle(), document_id).await?;
        if !invoice.issued || invoice.open <= Decimal::ZERO {
            return Err(AppError::new("payment.nothing_due"));
        }
        (invoice.currency, invoice.places, invoice.open)
    };
    begin(
        ctx,
        provider,
        document_kind,
        document_id,
        minor_of(amount, places)?,
        &currency,
    )
    .await
}

/// The link a quote or invoice screen shows. Missing input, and a document
/// with no transaction yet, are an empty list: the screen still opens.
pub async fn for_document(ctx: &Ctx, input: &serde_json::Value) -> Result<Vec<LinkView>> {
    let Some((kind, id)) = asked(input) else {
        return Ok(Vec::new());
    };
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT link, state FROM payment_transaction
             WHERE document_kind = $kind AND document_id = $id ORDER BY id LIMIT 1",
        )
        .bind(("kind", kind))
        .bind(("id", id))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One pay link, as the screen lists it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub link: String,
    pub state: String,
}

fn field<'a>(input: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn asked(input: &serde_json::Value) -> Option<(String, String)> {
    let kind = match field(input, "documentKind") {
        Some(kind @ ("quote" | "invoice")) => kind,
        _ if field(input, "quote").is_some() => "quote",
        _ if field(input, "invoice").is_some() => "invoice",
        _ => return None,
    };
    let id = ["documentId", "document_id", kind, "id"]
        .iter()
        .find_map(|key| field(input, key))?;
    Some((kind.to_string(), id.to_string()))
}
