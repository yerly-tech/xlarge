//! Erasing a customer clears the campaign, mailing list and consent copies
//! kept of them while their rows stay for the counts.

use super::*;
use crate::walk_helpers::ready_with_modules;

#[tokio::test]
async fn asking_without_a_kind_finds_a_partner_without_campaigns() {
    let fixture = ready_with_modules(None, Some(&["partners".into()])).await;
    let owner = fixture.owner().await;
    fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let asking = call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": partner["id"], "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "partner");
}

#[tokio::test]
async fn approving_erases_a_partner_and_logs_it_without_campaigns() {
    let fixture = ready_with_modules(None, Some(&["partners".into()])).await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = &partner["id"];
    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "kind": "partner", "reason": "asked" }),
    )
    .await;
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let erased = call(
        &fixture,
        &owner,
        "partners.get",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(erased["name"], "Erased #1");
    for field in ["email", "phone", "address", "city", "taxNumber"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    let log = call(&fixture, &owner, "erasure.log", serde_json::json!({})).await;
    let rows = log["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["number"], 1);
    assert_eq!(rows[0]["kind"], "partner");
    assert_eq!(&rows[0]["record"], id);
}

/// Erasing a customer clears the copy a campaign and a mailing list kept of
/// them: the address, the name and the partner go, while their rows stay for
/// the counts.
#[tokio::test]
async fn erasing_a_customer_clears_the_campaign_and_mailing_list_copies_of_them() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();

    async fn rows(fixture: &Fixture, table: &str) -> Vec<serde_json::Value> {
        let text = everything(fixture, table).await;
        serde_json::from_str(&text).expect("rows")
    }

    let campaign = call(
        &fixture,
        &owner,
        "campaigns.create",
        serde_json::json!({
            "title": "Autumn", "subject": "Our new prices",
            "body": "Dear customer, our new prices.",
            "purpose": "Product news for consenting customers",
            "retentionUntil": "2030-01-01T00:00"
        }),
    )
    .await;
    let campaign_id = campaign["id"].as_str().expect("a campaign").to_string();
    call(
        &fixture,
        &owner,
        "campaigns.add_recipients",
        serde_json::json!({ "id": campaign_id, "kind": "customer" }),
    )
    .await;
    let list = call(
        &fixture,
        &owner,
        "campaigns.create_list",
        serde_json::json!({ "name": "News" }),
    )
    .await;
    let list_id = list["id"].as_str().expect("a list").to_string();
    call(
        &fixture,
        &owner,
        "campaigns.add_list_members",
        serde_json::json!({ "list": list_id, "kind": "customer" }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "campaigns.record_consent",
        serde_json::json!({
            "address": "ayse@example.com", "partner": id,
            "givenOn": "2026-01-01", "how": "Ticked on the order form"
        }),
    )
    .await;

    let recipients = rows(&fixture, "campaign_recipient").await;
    assert_eq!(recipients.len(), 1, "{recipients:?}");
    assert_eq!(
        recipients[0]["address"], "ayse@example.com",
        "{recipients:?}"
    );
    assert_eq!(recipients[0]["name"], "Ayse Yilmaz", "{recipients:?}");
    assert!(!recipients[0]["partner"].is_null(), "{recipients:?}");
    let members = rows(&fixture, "mailing_list_member").await;
    assert_eq!(members.len(), 1, "{members:?}");
    assert_eq!(members[0]["address"], "ayse@example.com", "{members:?}");
    assert_eq!(members[0]["name"], "Ayse Yilmaz", "{members:?}");
    assert!(!members[0]["partner"].is_null(), "{members:?}");

    let asking = call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "partner");
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let recipients = rows(&fixture, "campaign_recipient").await;
    assert_eq!(recipients.len(), 1, "the count row stays: {recipients:?}");
    assert!(recipients[0]["address"].is_null(), "{recipients:?}");
    assert!(recipients[0]["name"].is_null(), "{recipients:?}");
    assert!(recipients[0]["partner"].is_null(), "{recipients:?}");
    let members = rows(&fixture, "mailing_list_member").await;
    assert_eq!(members.len(), 1, "the list keeps its count: {members:?}");
    assert!(members[0]["address"].is_null(), "{members:?}");
    assert!(members[0]["name"].is_null(), "{members:?}");
    assert!(members[0]["partner"].is_null(), "{members:?}");
    let consent = rows(&fixture, "contact_consent").await;
    assert_eq!(consent.len(), 1, "{consent:?}");
    assert!(consent[0]["address"].is_null(), "{consent:?}");
    assert!(consent[0]["partner"].is_null(), "{consent:?}");
    assert!(consent[0]["withdrawn_on"].is_string(), "{consent:?}");
}
