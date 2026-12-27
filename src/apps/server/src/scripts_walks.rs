//! Own scripts through the doors (spec 135 and 136).
#![cfg(test)]

mod approval;
mod grants;
mod run;
mod subscribe;

use xlarge_platform::context::Ctx;
use xlarge_platform::identity::Role;

use crate::walk_helpers::{Fixture, ready};

async fn call(
    fixture: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> serde_json::Value {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

async fn refused(
    fixture: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> String {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    let code = answer["code"]
        .as_str()
        .or(answer["error"]["code"].as_str())
        .unwrap_or("");
    format!("{code}/{status}")
}
