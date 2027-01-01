use super::*;

#[tokio::test]
async fn edited_draft_keeps_script_authors() {
    check_script_authors(false).await;
}

#[tokio::test]
async fn new_version_keeps_script_authors() {
    check_script_authors(true).await;
}

async fn check_script_authors(approve_first: bool) {
    use serde_json::json;
    use xlarge_platform::audit;

    let fixture = ready().await;
    let writer = fixture.owner().await;
    let editor = fixture.joins_as("editor@example.com", Role::Owner).await;
    let text = r#"call("products.create", #{ sku: "EDIT", name: "Original", unit: "KG" })"#;
    let made = call(
        &fixture,
        &writer,
        "scripts.create",
        json!({"name":"Create product", "text":text, "grants":"products.create"}),
    )
    .await;
    if approve_first {
        call(
            &fixture,
            &writer,
            "scripts.approve",
            json!({"id":made["id"], "digest":made["digest"]}),
        )
        .await;
    }
    let edited = call(
        &fixture,
        &editor,
        "scripts.edit",
        json!({"id":made["id"], "text":text.replace("Original", "Edited"), "version":made["version"]}),
    )
    .await;
    call(
        &fixture,
        &editor,
        "scripts.approve",
        json!({"id":made["id"], "digest":edited["digest"]}),
    )
    .await;
    let run = call(
        &fixture,
        &editor,
        "scripts.run",
        json!({"id":made["id"], "input":{}}),
    )
    .await;
    assert_eq!(run["ended"], "ok", "{run}");
    assert_eq!(run["answer"]["name"], "Edited");
    let account = async |token: &str| {
        Ctx::open(&fixture.db, &fixture.files, "acme", token)
            .await
            .unwrap()
    };
    let a = account(&writer).await;
    let b = account(&editor).await;
    let write = audit::all(a.handle())
        .await
        .unwrap()
        .into_iter()
        .find(|entry| entry.kind == "script" && entry.action == "products.create")
        .unwrap();
    assert_eq!(
        write.asked_by,
        Some(vec![a.actor().to_owned(), b.actor().to_owned()])
    );
}

/// An approved script reads a product and writes a note; a third action is
/// refused. A draft does not run; a changed approved script keeps the old
/// text until the new one is approved. Someone who is not the owner cannot
/// approve.
#[tokio::test]
async fn an_approved_script_reads_a_product_and_a_draft_does_not_run() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let product = call(
        &fixture,
        &owner,
        "products.create",
        serde_json::json!({ "sku": "SCR-1", "name": "Scripted", "unit": "KG" }),
    )
    .await;
    let product_id = product["id"].as_str().expect("an id");

    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Note on a product",
            "text": r#"let p = call("products.get", #{ id: input.id }); call("talk.write", #{ kind: "product", id: input.id, screen: "products.product", text: "seen " + p.name }); p"#,
            "grants": "products.get, talk.write",
        }),
    )
    .await;
    let id = made["id"].as_str().expect("a script").to_string();

    let draft_code = refused(
        &fixture,
        &owner,
        "scripts.run",
        serde_json::json!({ "id": id, "input": { "id": product_id } }),
    )
    .await;
    assert!(draft_code.contains("scripts.not_approved"), "{draft_code}");

    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": id, "digest": made["digest"] }),
    )
    .await;

    let ran = call(
        &fixture,
        &owner,
        "scripts.run",
        serde_json::json!({ "id": id, "input": { "id": product_id } }),
    )
    .await;
    assert_eq!(ran["ended"], "ok", "{ran}");
    assert_eq!(ran["answer"]["name"], "Scripted", "{ran}");

    let talk = call(
        &fixture,
        &owner,
        "talk.on",
        serde_json::json!({ "kind": "product", "id": product_id }),
    )
    .await;
    let text = format!("{talk}");
    assert!(text.contains("seen Scripted"), "{talk}");

    let denied = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Too much",
            "text": r#"call("partners.create", #{ name: "no" })"#,
            "grants": "products.get",
        }),
    )
    .await;
    let bad = denied["id"].as_str().expect("id").to_string();
    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": bad, "digest": denied["digest"] }),
    )
    .await;
    let refused_run = call(
        &fixture,
        &owner,
        "scripts.run",
        serde_json::json!({ "id": bad, "input": {} }),
    )
    .await;
    assert_eq!(refused_run["ended"], "refused", "{refused_run}");

    let manager = fixture.joins(Role::Manager).await;
    let other = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Manager cannot",
            "text": "1 + 1",
            "grants": "",
        }),
    )
    .await;
    let other_id = other["id"].as_str().expect("id").to_string();
    let code = refused(
        &fixture,
        &manager,
        "scripts.approve",
        serde_json::json!({ "id": other_id, "digest": other["digest"] }),
    )
    .await;
    assert!(
        code.contains("scripts.not_the_owner") || code.contains("action.not_allowed"),
        "{code}"
    );

    call(
        &fixture,
        &owner,
        "scripts.edit",
        serde_json::json!({
            "id": id,
            "text": "2 + 2",
            "version": 1,
        }),
    )
    .await;
    let still = call(
        &fixture,
        &owner,
        "scripts.run",
        serde_json::json!({ "id": id, "input": { "id": product_id } }),
    )
    .await;
    assert_eq!(still["answer"]["name"], "Scripted", "{still}");
}

/// **A script whose call waits for an approval waits too** (review of
/// 2026-12-26, 07:35): the run ended well and stored nothing, and says so to
/// the person, at the door and on the kept run.
#[tokio::test]
async fn a_script_whose_write_asks_for_an_approval_says_that_it_waits() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    fixture.joins(Role::Manager).await;
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "A gated write",
            "text": r#"call("products.create", #{ sku: "SCR-9", name: "Asked", unit: "KG" }); "over""#,
            "grants": "products.create",
        }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": made["id"], "digest": made["digest"] }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "approvals.add_policy",
        serde_json::json!({ "subject": "action:products.create", "firstStep": "manager" }),
    )
    .await;
    let registry = crate::modules::registry().expect("a registry");
    let ctx = Ctx::open(&fixture.db, &fixture.files, "acme", &owner)
        .await
        .expect("a context");
    let ran = registry
        .dispatch(&ctx, "scripts.run", serde_json::json!({ "id": made["id"] }))
        .await
        .expect("it ran");
    assert_eq!(ran.answer["ended"], "ok", "{}", ran.answer);
    assert!(ran.approval.is_some(), "{}", ran.answer);
    assert_eq!(ran.answer["waiting"], 1, "{}", ran.answer);
    let log = ran.answer["log"].to_string();
    assert!(log.contains("approvals.write_waiting"), "{log}");
}
