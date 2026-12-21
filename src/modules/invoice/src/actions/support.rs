use serde::Serialize;
use xlarge_platform::error::{AppError, Result};

pub(super) fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that leads the client to the invoice's own screen next.
pub(super) fn leading_to(invoice: &crate::model::Invoice) -> Result<serde_json::Value> {
    let mut answer = out(invoice)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:invoice.invoice",
        "about": { "id": invoice.row.id },
    });
    Ok(answer)
}
