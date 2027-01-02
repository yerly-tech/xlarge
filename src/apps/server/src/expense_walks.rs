//! An expense claim walked through the server (spec 113): written by a
//! person with three expenses and their receipts, submitted, refused to its
//! own person, approved by the owner, and once the outbox has been drained and
//! the posting run has run, each category's net on its account, the VAT on 191
//! and what is owed to the person on 335; paid from the bank, 335 is cleared.
//! The moves out of turn, sent back and the receipt read are
//! `expense/tests/rules.rs`.
#![cfg(test)]

use serde_json::{Value, json};
use xlarge_platform::entitlement;
use xlarge_platform::identity::Role;

use crate::walk_helpers::{Fixture, an_upload, ready};

async fn ask(fixture: &Fixture, token: &str, action: &str, context: Value) -> (u16, Value) {
    fixture
        .post(
            json!({ "surfaceId": "", "action": action, "context": context }),
            Some(token),
        )
        .await
}

async fn call(fixture: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, answer) = ask(fixture, token, action, context).await;
    assert_eq!(status, 200, "{action}: {answer}");
    answer
}

/// An amount as written, without the zeros after its point.
fn amount(value: &Value) -> String {
    let text = value
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| value.to_string());
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// What the trial balance says an account holds, debit less credit.
fn balance_of(trial: &Value, code: &str) -> String {
    trial["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["code"] == code)
        .map(|row| amount(&row["balance"]))
        .unwrap_or_else(|| "0".into())
}

#[tokio::test]
async fn a_claim_is_submitted_approved_by_another_posted_and_paid() {
    let server = ready().await;
    server
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2027-01-10T09:00:00Z").expect("fixed"));
    for module in ["expense", "tax", "accounting"] {
        entitlement::grant(&server.db, server.tenant.as_str(), module, None, None)
            .await
            .expect("granted");
    }
    let owner = server.owner().await;
    let ada = server.joins_as("ada@example.com", Role::Operator).await;

    let made = call(
        &server,
        &ada,
        "expense.create",
        json!({ "title": "Ankara visit", "period": "2026-10" }),
    )
    .await;
    let id = made["id"].as_str().expect("an id").to_string();
    assert_eq!(made["next"]["screen"], "screen:expense.claim");
    for (day, category, gross, vat, name) in [
        ("2026-10-02", "travel", "1200", "KDV20A", "ticket.pdf"),
        ("2026-10-03", "accommodation", "2200", "KDV10A", "hotel.pdf"),
        ("2026-10-03", "travel", "360", "KDV20A", "taxi.pdf"),
    ] {
        let (status, attached) = server.send_json(an_upload(&ada, name, None)).await;
        assert_eq!(status, 200, "{attached}");
        call(
            &server,
            &ada,
            "expense.add_line",
            json!({ "id": id, "day": day, "category": category, "gross": gross,
                    "vatCode": vat, "file": attached["id"] }),
        )
        .await;
    }
    let claim = call(&server, &ada, "expense.get", json!({ "id": id })).await;
    assert_eq!(claim["items"].as_array().map(Vec::len), Some(3));
    assert!(claim["items"][0]["file"].is_string(), "{claim}");
    assert_eq!(amount(&claim["gross"]), "3760");
    // The screen draws: its lines, its totals and the submit button.
    let (status, screen) = ask(&server, &ada, "screen:expense.claim", json!({ "id": id })).await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    assert!(
        drawn.contains("expense.submit") && drawn.contains("ticket.pdf"),
        "{drawn}"
    );

    let claim = call(
        &server,
        &ada,
        "expense.submit",
        json!({ "id": id, "version": claim["version"] }),
    )
    .await;
    assert_eq!(claim["state"], "submitted");
    // The person cannot approve it: an operator holds no `.admin`, and its
    // person would be refused anyway.
    let (status, refused) = ask(
        &server,
        &ada,
        "expense.approve",
        json!({ "id": id, "version": claim["version"] }),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    let claim = call(
        &server,
        &owner,
        "expense.approve",
        json!({ "id": id, "version": claim["version"] }),
    )
    .await;
    assert_eq!(claim["state"], "approved");

    call(&server, &owner, "events.drain", json!({})).await;
    let ran = call(&server, &owner, "accounting.post", json!({})).await;
    assert!(
        ran["refused"].as_array().is_some_and(Vec::is_empty),
        "{ran}"
    );
    assert_eq!(claim["postedOn"], "2026-10-31");
    let trial = call(
        &server,
        &owner,
        "accounting.trial_balance",
        json!({"from":"2026-01-01","to":"2026-12-31"}),
    )
    .await;
    // 1560 of travel at 20 per cent is 1300 and 260; 2200 at 10 is 2000 and 200.
    assert_eq!(balance_of(&trial, "770"), "3300", "{trial}");
    assert_eq!(balance_of(&trial, "191"), "460", "{trial}");
    assert_eq!(balance_of(&trial, "335"), "-3760", "{trial}");

    let claim = call(
        &server,
        &owner,
        "expense.pay",
        json!({ "id": id, "version": claim["version"], "account": "102" }),
    )
    .await;
    assert_eq!(claim["state"], "paid");
    call(&server, &owner, "events.drain", json!({})).await;
    let ran = call(&server, &owner, "accounting.post", json!({})).await;
    assert!(
        ran["refused"].as_array().is_some_and(Vec::is_empty),
        "{ran}"
    );
    // Clearing the liability spans the expense and its January payment.
    let trial = call(
        &server,
        &owner,
        "accounting.trial_balance",
        json!({"from":"2026-01-01","to":"2027-01-10"}),
    )
    .await;
    assert_eq!(
        balance_of(&trial, "335"),
        "0",
        "what was owed is cleared: {trial}"
    );
    assert_eq!(balance_of(&trial, "102"), "-3760", "{trial}");
    assert_eq!(
        balance_of(&trial, "770"),
        "3300",
        "the expense stays: {trial}"
    );
}

#[tokio::test]
async fn year_turn_export_keeps_the_trial_movements() {
    let server = ready().await;
    server
        .db
        .set_clock(xlarge_platform::clock::Clock::fixed("2026-12-31T09:00:00Z").expect("fixed"));
    entitlement::grant(&server.db, server.tenant.as_str(), "accounting", None, None)
        .await
        .expect("grant");
    let token = server.owner().await;
    for (debit, credit, mark) in [("100", "500", "opening"), ("500", "100", "closing")] {
        call(&server,&token,"accounting.add_simple_entry",json!({"day":"2026-12-31","description":"Carry","debitAccount":debit,"creditAccount":credit,"amount":"1234","yearEnd":mark})).await;
    }
    let csv = String::from_utf8(
        server
            .bytes(
                "/api/v1/export/accounting.trial_balance?shape=csv&language=en",
                &token,
            )
            .await,
    )
    .expect("csv");
    assert!(
        csv.lines()
            .any(|line| line.contains("100") && line.replace(',', "").matches("1234").count() >= 2),
        "{csv}"
    );
}
