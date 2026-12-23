//! Erasing a customer clears the campaign, mailing list and consent copies
//! kept of them while their rows stay for the counts.

use super::*;
use crate::walk_helpers::ready_with_modules;

#[tokio::test]
async fn asking_without_a_kind_finds_a_partner_without_campaigns() {
    let fixture = ready_with_modules(None, Some(&["partners".into()])).await;
    // An applied schema in another database on the same store is irrelevant.
    let other = xlarge_platform::db::TenantId::parse("other").expect("tenant");
    let handle = fixture.db.tenant_as_server(&other).await.expect("server");
    xlarge_platform::schema::apply(&handle, "campaigns", 9, "DEFINE TABLE campaign_recipient;")
        .await
        .expect("another workspace's schema");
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

async fn with_list_member() -> (Fixture, String, String, String) {
    let fixture = ready_with_modules(None, Some(&["partners".into(), "campaigns".into()])).await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let partner = a_person_as_a_customer(&fixture, &owner).await;
    let id = partner["id"].as_str().expect("an id").to_string();
    let list = call(
        &fixture,
        &owner,
        "campaigns.create_list",
        serde_json::json!({ "name": "News" }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "campaigns.add_list_members",
        serde_json::json!({ "list": list["id"], "kind": "customer" }),
    )
    .await;
    assert!(
        everything(&fixture, "mailing_list_member")
            .await
            .contains("ayse@example.com")
    );
    (fixture, owner, manager, id)
}

async fn applied_version(fixture: &Fixture, module: &str, version: u32) {
    server(fixture)
        .await
        .conn()
        .query("UPDATE type::record('_schema_version', $module) SET version = $version")
        .bind(("module", module.to_string()))
        .bind(("version", version))
        .await
        .expect("query")
        .check()
        .expect("version");
}

enum Missing {
    Partner,
    Recipient,
}

async fn approval_rolls_back_after(missing: Missing) {
    let (fixture, owner, manager, id) = with_list_member().await;
    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "kind": "partner", "reason": "asked" }),
    )
    .await;
    let step = waiting_step(&fixture, &manager).await;
    let handle = server(&fixture).await;
    match missing {
        Missing::Partner => handle.conn().query("REMOVE TABLE partner"),
        Missing::Recipient => handle.conn().query("REMOVE TABLE campaign_recipient"),
    }
    .await
    .expect("query")
    .check()
    .expect("removed");
    let (status, code) = refused(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;
    assert_eq!(code, "erasure.missing_table");
    assert_eq!(status, 500);
    assert_eq!(waiting_step(&fixture, &manager).await, step);
    assert_eq!(everything(&fixture, "erasure_log").await, "[]");
    assert_eq!(everything(&fixture, "erasure_counter").await, "[]");
    assert!(
        !everything(&fixture, "_outbox")
            .await
            .contains("erasure.done")
    );
    assert!(
        everything(&fixture, "mailing_list_member")
            .await
            .contains("ayse@example.com")
    );
}

#[tokio::test]
async fn approval_rolls_back_if_the_target_table_disappears() {
    approval_rolls_back_after(Missing::Partner).await;
}

#[tokio::test]
async fn approval_rolls_back_if_an_applied_campaign_table_disappears() {
    approval_rolls_back_after(Missing::Recipient).await;
}

#[tokio::test]
async fn lookup_requires_a_table_from_its_first_applied_version() {
    let (fixture, owner, _, id) = with_list_member().await;
    server(&fixture)
        .await
        .conn()
        .query("REMOVE TABLE sms_campaign_recipient")
        .await
        .expect("query")
        .check()
        .expect("removed");
    applied_version(&fixture, "campaigns", 4).await;
    let ask = serde_json::json!({ "id": id, "reason": "asked" });
    let (_, code) = refused(&fixture, &owner, "erasure.ask", ask.clone()).await;
    assert_eq!(code, "erasure.missing_table");
    applied_version(&fixture, "campaigns", 3).await;
    let asking = call(&fixture, &owner, "erasure.ask", ask).await;
    assert_eq!(asking["kind"], "partner");
}

#[tokio::test]
async fn switching_campaigns_off_still_erases_its_stored_addresses() {
    let (fixture, owner, manager, id) = with_list_member().await;
    call(
        &fixture,
        &owner,
        "workspace.switch_off",
        serde_json::json!({ "id": "campaigns" }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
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
    assert!(
        !everything(&fixture, "mailing_list_member")
            .await
            .contains("ayse@example.com")
    );
}

#[tokio::test]
async fn approval_checks_the_version_that_added_partner_banks() {
    let (fixture, owner, manager, id) = with_list_member().await;
    call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "kind": "partner", "reason": "asked" }),
    )
    .await;
    let step = waiting_step(&fixture, &manager).await;
    let decision = serde_json::json!({ "step": step, "decision": "approved" });
    server(&fixture)
        .await
        .conn()
        .query("REMOVE TABLE partner_bank")
        .await
        .expect("query")
        .check()
        .expect("removed");
    applied_version(&fixture, "partners", 5).await;
    let (_, code) = refused(&fixture, &manager, "approvals.decide", decision.clone()).await;
    assert_eq!(code, "erasure.missing_table");
    assert!(
        everything(&fixture, "partner")
            .await
            .contains("ayse@example.com")
    );

    // A workspace still at version 4 never had bank accounts.
    applied_version(&fixture, "partners", 4).await;
    call(&fixture, &manager, "approvals.decide", decision).await;
    assert!(
        !everything(&fixture, "mailing_list_member")
            .await
            .contains("ayse@example.com")
    );
    let log = call(&fixture, &owner, "erasure.log", serde_json::json!({})).await;
    assert_eq!(log["rows"][0]["number"], 1);
}

#[tokio::test]
async fn restore_clears_remaining_copies_even_without_the_target_table() {
    let (fixture, _, _, id) = with_list_member().await;
    let handle = server(&fixture).await;
    handle
        .conn()
        .query(
            "REMOVE TABLE partner;
             CREATE custom_field:phone SET kind = 'partner', key = 'phone',
                 label = 'Phone', type = 'text', personal = true;
             CREATE custom_value:one SET kind = 'partner', record = $person,
                 values = { phone: 'private', zone: 'north' };",
        )
        .bind(("person", id.clone()))
        .await
        .expect("query")
        .check()
        .expect("removed");
    let platform = fixture.db.platform().await.expect("platform");
    platform
        .conn()
        .query(
            "CREATE erasure_copy:later SET tenant = 'acme', entry = 'later', number = 1,
            at = time::now(), kind = 'partner', record = $id, fields = ['name'],
            reason = 'asked', requested_by = 'owner', decided_by = 'manager',
            controller = 'Acme';",
        )
        .bind(("id", id))
        .await
        .expect("query")
        .check()
        .expect("copy");
    let count = xlarge_platform::erasure::reapply(
        &fixture.db,
        &handle,
        &fixture.files,
        crate::modules::personal().expect("catalog"),
        "acme",
        chrono::DateTime::UNIX_EPOCH,
    )
    .await
    .expect("replayed");
    // Copies from older servers have only the catalog fields.
    let values: Option<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE values FROM ONLY custom_value:one")
        .await
        .unwrap()
        .take(0)
        .unwrap();
    assert_eq!(values, Some(serde_json::json!({"zone": "north"})));
    assert_eq!(count, 1);
    assert!(
        !everything(&fixture, "mailing_list_member")
            .await
            .contains("ayse@example.com")
    );
}
