use super::*;

/// A deal's contact is personal (spec 030): erased, the title stays.
#[tokio::test]
async fn an_erased_deal_loses_its_contact_and_keeps_its_title() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let partner = call(
        &server,
        &owner,
        "partners.create",
        json!({ "name": "Delta Labs", "kind": "customer" }),
    )
    .await["id"]
        .as_str()
        .expect("a partner")
        .to_string();
    let deal = call(
        &server,
        &owner,
        "crm.open_deal",
        json!({
            "title": "Lab equipment", "partner": partner,
            "contact": "Ayse Demir", "email": "ayse@delta.example",
            "phone": "+90 232 000 00 00",
        }),
    )
    .await;
    let id = deal["id"].as_str().expect("a deal").to_string();
    let asking = call(
        &server,
        &owner,
        "erasure.ask",
        json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "crm_deal", "{asking}");
    let inbox = call(&server, &manager, "approvals.inbox", json!({})).await;
    let step = inbox["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["subject"] == xlarge_platform::erasure::SUBJECT)
        .and_then(|row| row["id"].as_str())
        .expect("a step")
        .to_string();
    call(
        &server,
        &manager,
        "approvals.decide",
        json!({ "step": step, "decision": "approved" }),
    )
    .await;
    let erased = call(&server, &owner, "crm.deal", json!({ "id": id })).await;
    assert_eq!(erased["title"], "Lab equipment", "{erased}");
    for field in ["email", "phone"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    assert_ne!(erased["contact"], "Ayse Demir", "{erased}");
}

#[tokio::test]
async fn an_erased_lead_loses_its_contact_and_keeps_its_title() {
    let server = ready().await;
    granted(&server).await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let lead = call(
        &server,
        &owner,
        "crm.create",
        json!({ "title": "Lab equipment", "contact": "Ayse Demir",
                "email": "ayse@delta.example", "phone": "+90 232 000 00 00",
                "referredBy": "Kemal Yilmaz" }),
    )
    .await;
    let id = lead["id"].as_str().expect("a lead").to_string();
    let asking = call(
        &server,
        &owner,
        "erasure.ask",
        json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "crm_lead", "{asking}");
    let inbox = call(&server, &manager, "approvals.inbox", json!({})).await;
    let step = inbox["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .find(|row| row["subject"] == xlarge_platform::erasure::SUBJECT)
        .and_then(|row| row["id"].as_str())
        .expect("a step")
        .to_string();
    call(
        &server,
        &manager,
        "approvals.decide",
        json!({ "step": step, "decision": "approved" }),
    )
    .await;
    let erased = call(&server, &owner, "crm.lead", json!({ "id": id })).await;
    assert_eq!(erased["title"], "Lab equipment", "{erased}");
    for field in ["email", "phone", "referredBy"] {
        assert!(erased[field].is_null(), "{field}: {erased}");
    }
    assert_ne!(erased["contact"], "Ayse Demir", "{erased}");
}
