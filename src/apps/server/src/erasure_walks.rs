//! Erasure through the product's own doors (spec 030): a person asked to be
//! forgotten, an owner asks, a second person decides, and the modules that
//! hold that person are what change.
#![cfg(test)]

mod campaigns;
mod despatches;
mod leads;
mod partners;
mod recruitment;
mod retention;

use xlarge_platform::context::Ctx;
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::identity::Role;
use xlarge_platform::tenant;

use crate::walk_helpers::{Fixture, ready};

/// An action as this person, which has to succeed.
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

/// An action as this person, which has to be refused: the status and the code.
async fn refused(
    fixture: &Fixture,
    token: &str,
    action: &str,
    context: serde_json::Value,
) -> (u16, String) {
    let (status, answer) = fixture
        .post(
            serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await;
    assert_ne!(status, 200, "{action} was let through: {answer}");
    (
        status,
        answer["code"].as_str().unwrap_or_default().to_string(),
    )
}

/// The step of the one erasure request waiting for this person.
async fn waiting_step(fixture: &Fixture, token: &str) -> String {
    let inbox = call(fixture, token, "approvals.inbox", serde_json::json!({})).await;
    let rows: Vec<&serde_json::Value> = inbox["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter(|row| row["subject"] == xlarge_platform::erasure::SUBJECT)
        .collect();
    assert_eq!(rows.len(), 1, "one erasure waiting: {inbox}");
    rows[0]["id"].as_str().expect("a step").to_string()
}

/// A person who is a customer: a sole trader, whose tax number is their
/// national identity number.
async fn a_person_as_a_customer(fixture: &Fixture, owner: &str) -> serde_json::Value {
    call(
        fixture,
        owner,
        "partners.create",
        serde_json::json!({
            "name": "Ayse Yilmaz", "kind": "customer", "taxNumber": "10000000146",
            "firstName": "Ayse", "familyName": "Yilmaz",
            "email": "ayse@example.com", "phone": "0532 000 00 00",
            "address": "Gul Sokak 3", "city": "Ankara"
        }),
    )
    .await
}

/// Everything the workspace holds, as text, so a test can say a value is
/// nowhere in it: the rows of every table, the chain's among them.
async fn everything(fixture: &Fixture, table: &str) -> String {
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT * FROM type::table($table)")
        .bind(("table", table.to_string()))
        .await
        .expect("a read");
    let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
    serde_json::to_string(&rows).expect("text")
}

async fn server(fixture: &Fixture) -> xlarge_platform::db::Handle {
    fixture
        .db
        .tenant_as_server(&fixture.tenant)
        .await
        .expect("server")
}
