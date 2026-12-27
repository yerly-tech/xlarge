//! Where answers to a company's mail go (spec 076): each
//! company says its own Reply-To, and a manager of one company can neither
//! set another's nor one for the whole workspace.
#![cfg(test)]

use std::sync::{Arc, Mutex};

use xlarge_platform::identity::Role;
use xlarge_platform::mail::{Answer, Letter};
use xlarge_platform::outgoing::{self, Limits, Post};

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

/// An action as this person, which has to be refused: its status and code.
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
    assert_ne!(status, 200, "{action}: {answer}");
    (
        status,
        answer["code"].as_str().unwrap_or_default().to_string(),
    )
}

/// The letters the worker hands over, as the mail server sees them.
async fn drained(fixture: &Fixture) -> Vec<Letter> {
    let seen: Arc<Mutex<Vec<Letter>>> = Arc::default();
    let kept = seen.clone();
    let post = Post::stand_in(move |letter| {
        kept.lock().expect("letters").push(letter.clone());
        Answer::Taken
    });
    let ctx =
        xlarge_platform::context::Ctx::system(&fixture.db, &fixture.files, fixture.tenant.as_str())
            .await
            .expect("a context");
    outgoing::drain(&ctx, &post, Limits::default())
        .await
        .expect("drained");
    seen.lock().expect("letters").clone()
}

/// An invoice issued to a customer and mailed to them, as this person, in the
/// company they work in.
async fn an_invoice_mailed(fixture: &Fixture, token: &str, email: &str) {
    fixture.sells().await;
    let partner = call(
        fixture,
        token,
        "partners.create",
        serde_json::json!({ "name": "Acme Kimya", "kind": "customer", "email": email,
                            "taxNumber": "1234567890" }),
    )
    .await;
    let invoice = call(
        fixture,
        token,
        "invoice.create",
        serde_json::json!({ "partner": partner["id"] }),
    )
    .await;
    call(
        fixture,
        token,
        "invoice.add_line",
        serde_json::json!({ "id": invoice["id"], "description": "Analysis", "qty": "1",
                            "unitPrice": "100", "vatCode": "KDV20" }),
    )
    .await;
    let now = call(
        fixture,
        token,
        "invoice.invoice",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    call(
        fixture,
        token,
        "invoice.issue",
        serde_json::json!({ "id": invoice["id"], "version": now["version"] }),
    )
    .await;
    let sent = call(
        fixture,
        token,
        "invoice.send",
        serde_json::json!({ "id": invoice["id"] }),
    )
    .await;
    assert_eq!(sent["address"], email, "{sent}");
}

/// **Each company's mail carries its own Reply-To, set by that company's
/// people**. Two companies in one workspace: north's
/// manager says where north's answers go; a manager of the first company
/// says where the first company's go, and is refused naming north. North's
/// invoice leaves with north's address, never the first manager's.
#[tokio::test]
async fn a_company_says_where_its_own_answers_go() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    call(
        &fixture,
        &owner,
        "identity.add_company",
        serde_json::json!({ "id": "north", "name": "North" }),
    )
    .await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    let mut tokens = Vec::new();
    for (email, company) in [("first@example.com", "the"), ("north@example.com", "north")] {
        tokens.push(fixture.joins_as(email, Role::Manager).await);
        let id = xlarge_platform::identity::get_user(&handle, email)
            .await
            .expect("a manager")
            .id;
        xlarge_platform::identity::add_company_member(&handle, company, &id)
            .await
            .expect("a member");
    }
    let (first, north) = (&tokens[0], &tokens[1]);

    // North's manager says where north's answers go, and mails an invoice.
    call(
        &fixture,
        north,
        "mail.set_reply_to",
        serde_json::json!({ "address": "desk@north.example" }),
    )
    .await;
    an_invoice_mailed(&fixture, north, "buyer@customer.example").await;

    // The first company's manager says where the first company's go; north's
    // they may not name.
    call(
        &fixture,
        first,
        "mail.set_reply_to",
        serde_json::json!({ "address": "taker@example.net" }),
    )
    .await;
    let (status, code) = refused(
        &fixture,
        first,
        "mail.set_reply_to",
        serde_json::json!({ "address": "taker@example.net", "company": "north" }),
    )
    .await;
    assert_eq!((status, code.as_str()), (403, "identity.not_in_company"));

    // Each reads its own company's.
    let theirs = call(&fixture, first, "mail.standing", serde_json::json!({})).await;
    assert_eq!(theirs["replyTo"], "taker@example.net", "{theirs}");
    let norths = call(&fixture, north, "mail.standing", serde_json::json!({})).await;
    assert_eq!(norths["replyTo"], "desk@north.example", "{norths}");

    // North's invoice leaves with north's Reply-To.
    let letters = drained(&fixture).await;
    let invoice = letters
        .iter()
        .find(|letter| letter.to == "buyer@customer.example")
        .expect("the invoice went");
    assert_eq!(
        invoice.reply_to.as_deref(),
        Some("desk@north.example"),
        "north's answers stay north's"
    );
}
