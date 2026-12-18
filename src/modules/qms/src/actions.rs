//! What this module can be asked to do (spec 100).

mod definitions;
mod subjects;

pub use definitions::definitions;
pub use subjects::SUBJECTS;

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// Land on the CAPA. A second open is the same screen, and says it was the first.
fn pointed(opened: &crate::model::Opened) -> Result<serde_json::Value> {
    let mut answer = out(opened)?;
    if opened.already {
        answer["said"] = serde_json::json!({
            "code": "qms.already_open",
            "params": { "number": opened.number }
        });
    }
    answer["next"] =
        serde_json::json!({ "screen": "screen:qms.capa", "about": { "id": opened.id } });
    Ok(answer)
}

fn back<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    onto(value, "screen:qms.capa", id)
}

fn onto<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}
