use super::*;

/// The digest on the screen covers the text and the grants. A draft edited
/// after that screen was opened is not the one the owner approved.
#[tokio::test]
async fn a_draft_edited_after_the_screen_opened_is_refused() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Opened then edited",
            "text": "1 + 1",
            "grants": "products.get",
        }),
    )
    .await;
    let id = made["id"].as_str().expect("id").to_string();
    let opened = call(
        &fixture,
        &owner,
        "scripts.script",
        serde_json::json!({ "id": id }),
    )
    .await;
    let digest = opened["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .find(|version| version["status"] == "draft")
        .expect("the draft")["digest"]
        .as_str()
        .expect("the digest the screen showed")
        .to_string();
    assert_eq!(opened["digest"].as_str(), Some(digest.as_str()), "{opened}");

    call(
        &fixture,
        &owner,
        "scripts.edit",
        serde_json::json!({
            "id": id,
            "text": "1 + 1",
            "grants": "talk.write",
            "version": opened["version"],
        }),
    )
    .await;
    let code = refused(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": id, "digest": digest }),
    )
    .await;
    assert!(code.contains("scripts.stale"), "{code}");
}

/// The owner approves from this screen. The text and the grants are on it,
/// not only in the dialog that edits them.
#[test]
fn the_approval_screen_shows_the_text_and_the_grants() {
    let text = crate::modules::surface("scripts.script").expect("the screen");
    let def = xlarge_catalog::SurfaceDef::parse(text).expect("it parses");
    let reading = def
        .components
        .iter()
        .find(|component| {
            component.component_type == "Detail"
                && component
                    .properties
                    .get("record")
                    .and_then(|value| value.as_str())
                    == Some("/script")
        })
        .expect("a detail of the script");
    let fields: Vec<&str> = reading
        .properties
        .get("rows")
        .and_then(|rows| rows.as_array())
        .expect("rows")
        .iter()
        .filter_map(|row| row.get("field").and_then(|field| field.as_str()))
        .collect();
    assert!(fields.contains(&"text"), "{fields:?}");
    assert!(fields.contains(&"grants"), "{fields:?}");
}

/// A proposal is made and answered even when the bell that would tell the
/// owner cannot be raised; the failure is named in the log (design rule 7).
#[tokio::test]
async fn a_proposal_is_made_even_when_the_owner_cannot_be_told() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("a handle");
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_notification ON TABLE notification
             WHEN $event = 'CREATE' THEN { THROW '{\"code\":\"test.refused\"}' };",
        )
        .await
        .expect("the event")
        .check()
        .expect("the event is defined");

    let made = call(
        &fixture,
        &owner,
        "scripts.propose",
        serde_json::json!({
            "name": "On receipt",
            "text": r#"call("talk.write", #{ kind: "product", id: "product:missing", screen: "products.product", text: "got it" })"#,
            "grants": "talk.write",
        }),
    )
    .await;
    assert!(made["id"].as_str().is_some(), "{made}");
}
