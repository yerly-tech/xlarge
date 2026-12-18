//! Erasing a CRM lead clears its WhatsApp thread while keeping the title.

use super::*;

/// Erasing a lead clears the WhatsApp thread's number, user id and profile
/// name, and the words of its messages and replies; the title stays. The
/// takeout taken before the erasure carries them, and the chain records that
/// a message arrived, never what it said (spec 030, spec 175 task 4).
#[tokio::test]
async fn erasing_a_lead_clears_its_whatsapp_thread_and_keeps_the_title() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let manager = fixture.joins(Role::Manager).await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    for module in ["crm", "sales"] {
        xlarge_platform::entitlement::grant(&fixture.db, "acme", module, None, None)
            .await
            .expect("granted");
    }
    xlarge_module_crm::seed(&handle).await.expect("sown");

    let lead = call(
        &fixture,
        &owner,
        "crm.create",
        serde_json::json!({ "title": "WhatsApp lead", "phone": "+1 631-555-1234" }),
    )
    .await;
    let id = lead["id"].as_str().expect("a lead").to_string();

    // The message arrives through the one registry, as the door writes it.
    const BODY: &str = "erase these words";
    const REPLY: &str = "our answer goes too";
    const NAME: &str = "Ada Erasure";
    const FROM: &str = "16315551234";
    const USER: &str = "US.erase";
    let system = Ctx::system(&fixture.db, &fixture.files, "acme")
        .await
        .expect("a system");
    let registry = crate::modules::registry().expect("a registry");
    registry
        .call(
            &system,
            "crm.receive_whatsapp",
            serde_json::json!({ "messages": [{
                "metaId": "wamid.erase",
                "userId": USER,
                "phone": FROM,
                "profileName": NAME,
                "kind": "text",
                "body": BODY,
                "arrived": "2026-11-10T09:00:00Z",
            }], "statuses": [] }),
        )
        .await
        .expect("the message is kept");

    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, record::id(lead) AS lead FROM crm_whatsapp_thread ORDER BY id LIMIT 1")
        .await
        .expect("a read");
    let threads: Vec<serde_json::Value> = response.take(0).expect("rows");
    let thread = threads[0]["id"].as_str().expect("a thread").to_string();
    let linked = threads[0]["lead"].as_str().expect("its lead");
    assert_eq!(linked, id, "the message landed on the lead it wrote to");

    handle
        .conn()
        .query(
            "CREATE crm_whatsapp_reply SET
                 meta_id = 'wamid.erase.reply',
                 thread = type::record('crm_whatsapp_thread', $thread),
                 lead = type::record('crm_lead', $lead),
                 body = $body,
                 sent_at = time::now(),
                 by = 'owner@example.com';",
        )
        .bind(("thread", thread.clone()))
        .bind(("lead", id.clone()))
        .bind(("body", REPLY))
        .await
        .expect("a reply")
        .check()
        .expect("kept");

    // A takeout carries the person's words while the lead is there.
    let takeout = tenant::export(&fixture.db, &fixture.files, "acme")
        .await
        .expect("a takeout");
    for value in [BODY, REPLY, NAME, FROM, USER] {
        assert!(takeout.contains(value), "the takeout carries {value:?}");
    }

    // The chain keeps the marker and never the words.
    let mut response = handle
        .conn()
        .query("SELECT * FROM audit WHERE action = 'crm.receive_whatsapp'")
        .await
        .expect("a read");
    let rows: Vec<serde_json::Value> = response.take(0).expect("rows");
    assert!(!rows.is_empty(), "the arrival is in the chain");
    let chain = serde_json::to_string(&rows).expect("text");
    assert!(
        chain.contains(xlarge_platform::registry::PERSONAL),
        "it says a personal field was there: {chain}"
    );
    for value in [BODY, NAME, FROM, USER] {
        assert!(!chain.contains(value), "the chain holds {value:?}: {chain}");
    }

    // The owner asks, a second person decides.
    let asking = call(
        &fixture,
        &owner,
        "erasure.ask",
        serde_json::json!({ "id": id, "reason": "asked" }),
    )
    .await;
    assert_eq!(asking["kind"], "crm_lead", "{asking}");
    let step = waiting_step(&fixture, &manager).await;
    call(
        &fixture,
        &manager,
        "approvals.decide",
        serde_json::json!({ "step": step, "decision": "approved" }),
    )
    .await;

    let kept = call(
        &fixture,
        &owner,
        "crm.lead",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert_eq!(kept["title"], "WhatsApp lead", "{kept}");
    assert!(kept["contact"].is_null(), "{kept}");
    assert!(kept["phone"].is_null(), "{kept}");

    let thread = everything(&fixture, "crm_whatsapp_thread").await;
    for value in [NAME, FROM, USER] {
        assert!(
            !thread.contains(value),
            "the thread holds {value:?}: {thread}"
        );
    }
    let message = everything(&fixture, "crm_whatsapp_message").await;
    assert!(
        !message.contains(BODY),
        "the message holds its words: {message}"
    );
    let reply = everything(&fixture, "crm_whatsapp_reply").await;
    assert!(!reply.contains(REPLY), "the reply holds its words: {reply}");
}
