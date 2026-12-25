use super::*;

/// A script is never granted `scripts.*`, and a grant written into the row
/// anyway is still refused when the script calls it.
#[tokio::test]
async fn a_script_is_not_granted_the_scripts_it_could_run() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let code = refused(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Would run itself",
            "text": "1 + 1",
            "grants": "scripts.run",
        }),
    )
    .await;
    assert!(code.contains("scripts.not_for_a_script"), "{code}");

    let text = r#"call("scripts.run", #{ id: "missing" })"#;
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Stored grant",
            "text": text,
            "grants": "products.get",
        }),
    )
    .await;
    let id = made["id"].as_str().expect("id").to_string();
    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": id, "digest": made["digest"] }),
    )
    .await;
    let grants = vec!["scripts.run".to_string()];
    let digest = xlarge_scripts::version_digest(text, &grants);
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    handle
        .conn()
        .query(
            "UPDATE script_version SET grants = $grants, digest = $digest WHERE script = $script",
        )
        .bind(("grants", grants))
        .bind(("digest", digest))
        .bind(("script", id.clone()))
        .await
        .expect("the stored grant")
        .check()
        .expect("the stored grant applied");

    let (status, ran) = fixture
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "scripts.run",
                "context": { "id": id },
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(ran["ended"], "refused", "status {status}: {ran}");
}

/// A run that is already three deep does not start another. A person, at
/// depth zero, still runs.
#[tokio::test]
async fn a_run_already_three_deep_is_refused() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "One plus one",
            "text": "1 + 1",
            "grants": "",
        }),
    )
    .await;
    let id = made["id"].as_str().expect("id").to_string();
    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": id, "digest": made["digest"] }),
    )
    .await;

    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    let signed =
        xlarge_platform::identity::sign_in(&handle, "owner@example.com", &fixture.password)
            .await
            .expect("sign in");
    let ctx =
        xlarge_platform::context::Ctx::open(&fixture.db, &fixture.files, "acme", &signed.token)
            .await
            .expect("a session");
    let registry = crate::modules::registry().expect("the registry");
    let input = serde_json::json!({ "id": id });
    let err = xlarge_platform::event::as_script_depth(
        3,
        registry.call(&ctx, "scripts.run", input.clone()),
    )
    .await
    .expect_err("depth three");
    assert_eq!(err.code, "scripts.too_deep");

    let ran = registry
        .call(&ctx, "scripts.run", input)
        .await
        .expect("a person still runs");
    assert_eq!(ran["ended"], "ok", "{ran}");
}

/// A script is not granted an action that manages people or keys, not even
/// one written into the row afterwards.
#[tokio::test]
async fn a_script_is_not_granted_a_key() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let code = refused(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Would mint a key",
            "text": "1 + 1",
            "grants": "apikeys.add",
        }),
    )
    .await;
    assert!(code.contains("scripts.not_for_a_script"), "{code}");
}

/// A grant of a key written straight into the row is still refused when the
/// script calls it. The handler that would mint the key does not run.
#[tokio::test]
async fn a_stored_grant_of_a_key_is_still_refused() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let text = r#"call("apikeys.add", #{ name: "from a script" })"#;
    let stored = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Key written into the row",
            "text": text,
            "grants": "products.get",
        }),
    )
    .await;
    let stored_id = stored["id"].as_str().expect("id").to_string();
    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": stored_id, "digest": stored["digest"] }),
    )
    .await;
    let grants = vec!["apikeys.add".to_string()];
    let digest = xlarge_scripts::version_digest(text, &grants);
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    handle
        .conn()
        .query(
            "UPDATE script_version SET grants = $grants, digest = $digest WHERE script = $script",
        )
        .bind(("grants", grants))
        .bind(("digest", digest))
        .bind(("script", stored_id.clone()))
        .await
        .expect("the stored grant")
        .check()
        .expect("the stored grant applied");
    let (status, ran) = fixture
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "scripts.run",
                "context": { "id": stored_id },
            }),
            Some(&owner),
        )
        .await;
    assert_eq!(ran["ended"], "refused", "status {status}: {ran}");
}

/// A script is granted only an action that opts in. Money, anything sent out,
/// a signature, consent, policy, a role, a personal mark and the workspace
/// do not, even when the verb looks like a plain record write.
#[test]
fn a_script_may_be_granted_only_what_the_action_marks_safe() {
    let registry = crate::modules::registry().expect("the registry");
    for name in [
        "approvals.update_policy",
        "fields.change",
        "reports.write_schedule",
        "invoice.record_payment",
        "invoice.payment",
        "purchase.record_payment",
        "purchase.payment",
        "payroll.create_run",
        "payroll.change_line",
        "campaigns.record_consent",
        "dealers.update_price",
        "rules.change_row",
        "rules.change_table",
        "talk.write_to",
        "teams.add_member",
        "workspace.takeout",
        "mail.list",
        "documents.signature",
        "documents.file",
        "invoice.ubl",
        "invoice.sheet",
        "expense.pay",
        "pos.complete",
        "pos.receipt",
        "stock.delivery_sheet",
        "stock.lot_label",
        "sales.quote_sheet",
        "employees.link_user",
        "employees.unlinked_accounts",
        "meetings.invite",
    ] {
        let def = registry.get(name).expect(name);
        assert!(!def.script_safe, "{name}");
    }
    for name in ["products.get", "talk.write", "stock.receive"] {
        let def = registry.get(name).expect(name);
        assert!(def.script_safe, "{name}");
    }
    assert!(!registry.get("stock.issue").expect("issue").script_safe);
    assert!(!registry.get("stock.scrap").expect("scrap").script_safe);
    // The mark is the field on the action. Only a daily-work module, or a
    // note on a record, may set it. A safe-looking verb elsewhere stays off.
    const DAILY: &[&str] = &[
        "accounting",
        "appointment",
        "assets",
        "attendance",
        "bank",
        "calibration",
        "campaigns",
        "communication",
        "company_events",
        "content_templates",
        "crm",
        "currency",
        "customer_portal",
        "dealers",
        "departments",
        "documents",
        "emergency",
        "employees",
        "equipment",
        "expense",
        "feedback",
        "helpdesk",
        "invoice",
        "inspection",
        "livechat",
        "lunch",
        "manufacturing",
        "meetings",
        "ohs",
        "okr",
        "partners",
        "personnel",
        "pos",
        "products",
        "project",
        "purchase",
        "quality",
        "recruitment",
        "repair",
        "sales",
        "service",
        "stock",
        "subcontracting",
        "talk",
        "tax",
        "teams",
        "trainings",
        "uom",
        "vehicles",
        "visitors",
        "website",
        "weighbridge",
        "work_orders",
        "workplace",
    ];
    // A vertical's own modules are its daily work (spec 207's module map),
    // and which of their actions are safe is the vertical's to say and test.
    let verticals: Vec<String> = crate::modules::manifests()
        .expect("the manifests")
        .into_iter()
        .filter(|manifest| crate::kinds::in_an_own_group(&manifest.group))
        .map(|manifest| manifest.key)
        .collect();
    for def in registry.iter() {
        if def.script_safe {
            let module = def.name.split('.').next().unwrap_or("");
            assert!(
                DAILY.contains(&module) || verticals.iter().any(|key| key == module),
                "{}",
                def.name
            );
        }
    }
}

/// An action that asks to be confirmed is not grantable. A row that names it
/// anyway is refused before it runs, so the product stays where it was.
#[tokio::test]
async fn a_script_cannot_confirm() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let code = refused(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Archive without a person",
            "text": "1 + 1",
            "grants": "products.archive",
        }),
    )
    .await;
    assert!(code.contains("scripts.not_for_a_script"), "{code}");
    let product = call(
        &fixture,
        &owner,
        "products.create",
        serde_json::json!({ "sku": "SCR-KEY", "name": "Still here", "unit": "KG" }),
    )
    .await;
    let product_id = product["id"].as_str().expect("an id").to_string();
    let version = product["version"].as_i64().expect("a version");
    let text = r#"let mark = "ran"; try { call("products.archive", #{ id: input.id, version: input.version }); mark = "archived"; } catch (err) { mark = "caught " + err; } mark"#;
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Archive without a person",
            "text": text,
            "grants": "products.get",
        }),
    )
    .await;
    let id = made["id"].as_str().expect("id").to_string();
    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": id, "digest": made["digest"] }),
    )
    .await;
    let grants = vec!["products.archive".to_string()];
    let digest = xlarge_scripts::version_digest(text, &grants);
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    handle
        .conn()
        .query(
            "UPDATE script_version SET grants = $grants, digest = $digest WHERE script = $script",
        )
        .bind(("grants", grants))
        .bind(("digest", digest))
        .bind(("script", id.clone()))
        .await
        .expect("the stored grant")
        .check()
        .expect("the stored grant applied");
    let (status, ran) = fixture
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "scripts.run",
                "context": { "id": id, "input": { "id": product_id, "version": version } },
            }),
            Some(&owner),
        )
        .await;
    let body = format!("{status} {ran}");
    assert!(body.contains("scripts.needs_the_person"), "{body}");
    let still = call(
        &fixture,
        &owner,
        "products.get",
        serde_json::json!({ "id": product_id }),
    )
    .await;
    assert_eq!(still["archived"], false, "{still}");
}
