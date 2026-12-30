//! The walks of which modules a workspace has: grants, the owner's switches, the hosted list, the menu's order, kinds of business (they lived in `http.rs` until spec 087).
#![cfg(test)]

use crate::walk_helpers::*;

pub(crate) mod forms;
mod halves;
pub(crate) mod paid;
mod terms;

#[tokio::test]
async fn a_module_nobody_granted_cannot_be_reached_at_all() {
    let server = ready().await;
    let token = server.owner().await;

    // It works, because provisioning granted every community module.
    let (status, _) = server
        .post(server.action("partners.list"), Some(&token))
        .await;
    assert_eq!(status, 200);

    xlarge_platform::entitlement::revoke(&server.db, "acme", "partners")
        .await
        .expect("revoked");

    // A session opened after the grant was taken away sees it gone, at
    // every door: the action, the screen, and the screen endpoint.
    let token = server.owner().await;
    let (status, body) = server
        .post(server.action("partners.list"), Some(&token))
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "entitlement.not_enabled");
    assert_eq!(body["params"]["module"], "partners");

    let (status, body) = server
        .post(server.action("screen:partners.list"), Some(&token))
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "entitlement.not_enabled");

    let (status, _) = server
        .get("/api/v1/surface/partners.list", Some(&token))
        .await;
    assert_eq!(status, 403);

    // And the platform itself keeps working, or nobody could sign in to be
    // told what they no longer have.
    let (status, _) = server
        .post(server.action("identity.list"), Some(&token))
        .await;
    assert_eq!(status, 200);
    let (status, _) = server
        .post(server.action("screen:auth.sign-in"), None)
        .await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn a_tenant_with_no_grants_at_all_is_refused_rather_than_trusted() {
    // Fail-closed, proven by making a tenant the long way: registered,
    // schemas applied, nobody granted anything.
    let db = Db::in_memory().await.expect("a database");
    let tenant = TenantId::parse("bare").expect("a key");
    xlarge_platform::tenant::create(
        &db,
        NewTenant {
            key: "bare".into(),
            name: "Bare".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await
    .expect("a tenant");
    let handle = db.tenant(&tenant).await.expect("a handle");
    identity::migrate(&handle).await.expect("identity tables");
    modules::migrate_all(&handle).await.expect("module tables");
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("an owner");

    let files = xlarge_platform::files::Store::in_memory();
    let server = Fixture {
        router: router(Api {
            db: db.clone(),
            files: files.clone(),
            registry: modules::registry().expect("a registry"),
            served: crate::workspaces::Served::One(tenant.clone()),
            turns: crate::workspaces::Turns::default(),
            demo: None,
            sign_up: None,
            client_header: None,
            legal: None,
            site_domain: None,
        }),
        db,
        files,
        tenant,
        password: "a long enough password".into(),
    };
    let token = server.owner().await;
    let (status, body) = server
        .post(server.action("partners.list"), Some(&token))
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "entitlement.not_enabled");
}

/// A workspace without a vertical's modules (spec 081) quotes products and
/// is offered no test panel: the quote's screen leaves off the panel's form,
/// a panel named anyway is refused in sales' own words, and quality keeps its
/// complaints with no result to open one from. The panel's form itself is
/// walked where the vertical that answers it is (spec 207 step 2.4).
#[tokio::test]
async fn a_shop_quotes_products_and_is_offered_no_test_panel() {
    let server = ready().await;
    server.without_verticals().await;
    let owner = server.owner().await;
    let call = |action: &'static str, context: serde_json::Value| {
        let owner = owner.clone();
        let server = &server;
        async move {
            server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&owner),
                )
                .await
        }
    };
    let (_, partner) = call("partners.create", serde_json::json!({ "name": "Deniz" })).await;
    let (status, quote) = call(
        "sales.create_quote",
        serde_json::json!({ "partner": partner["id"] }),
    )
    .await;
    assert_eq!(status, 200, "{quote}");
    let (status, screen) = call(
        "screen:sales.quote",
        serde_json::json!({ "id": quote["id"] }),
    )
    .await;
    assert_eq!(status, 200, "{screen}");
    let drawn = screen.to_string();
    assert!(
        drawn.contains("sales.action.add_product"),
        "the product's form is gone too: {drawn}"
    );
    for gone in ["sales.action.add_panel", "panel_samples"] {
        assert!(!drawn.contains(gone), "{gone} is offered: {drawn}");
    }
    let (status, refused) = call(
        "sales.add_line",
        serde_json::json!({ "id": quote["id"], "panel": "WATER", "qty": "1" }),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "sales.no_panels_here");
    let (status, refused) = call(
        "sales.set_price",
        serde_json::json!({ "id": "test_panel:water", "price": "10" }),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "sales.no_panels_here");
    let (status, complaint) = call(
        "quality.receive_complaint",
        serde_json::json!({ "title": "Late delivery", "partner": partner["id"] }),
    )
    .await;
    assert_eq!(status, 200, "{complaint}");
}

/// The owner switches modules from a screen (spec 081): on brings what a
/// module needs, off is refused while something on needs it, a module
/// switched off keeps its records and leaves the menu, turning everything
/// on brings every one back, and every switch is in the chain with what it
/// switched. A manager reads the screen and switches nothing; somebody
/// doing the work does not open it.
#[tokio::test]
async fn the_owner_switches_modules_and_a_manager_only_reads_them() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let operator = server.joins(Role::Operator).await;
    let send = |token: String, action: &'static str, context: serde_json::Value| {
        let server = &server;
        async move {
            server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&token),
                )
                .await
        }
    };

    // A complaint, before quality goes.
    let (status, complaint) = send(
        owner.clone(),
        "quality.receive_complaint",
        serde_json::json!({ "title": "Late delivery", "customerName": "Deniz" }),
    )
    .await;
    assert_eq!(status, 200, "{complaint}");

    // Off: quality is refused while qms, which needs it, is on (spec 207
    // step 3.C), and named so; qms, which nothing needs, goes first, and
    // then quality. Refused for equipment, which calibration needs.
    let (status, refused) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "quality" }),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "entitlement.needed_by");
    assert_eq!(refused["params"]["by"], "qms");
    let (status, off) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "qms" }),
    )
    .await;
    assert_eq!(status, 200, "{off}");
    let (status, off) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "quality" }),
    )
    .await;
    assert_eq!(status, 200, "{off}");
    let (status, refused) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "equipment" }),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "entitlement.needed_by");
    assert_eq!(refused["params"]["module"], "equipment");

    // Gone from the menu and refused at the door, for everybody.
    let owner = server.owner().await;
    let (_, shell) = send(owner.clone(), "shell.describe", serde_json::json!({})).await;
    assert!(!shell["nav"].to_string().contains("quality."), "{shell}");
    let (status, refused) = send(owner.clone(), "quality.complaints", serde_json::json!({})).await;
    assert_eq!(status, 403, "{refused}");
    assert_eq!(refused["code"], "entitlement.not_enabled");

    // On again: the complaint is where it was.
    let (status, on) = send(
        owner.clone(),
        "workspace.switch_on",
        serde_json::json!({ "id": "quality" }),
    )
    .await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["switched"], serde_json::json!(["quality"]));
    let owner = server.owner().await;
    let (status, complaints) =
        send(owner.clone(), "quality.complaints", serde_json::json!({})).await;
    assert_eq!(status, 200, "{complaints}");
    assert!(
        complaints.to_string().contains("Late delivery"),
        "{complaints}"
    );
    let (status, on) = send(
        owner.clone(),
        "workspace.switch_on",
        serde_json::json!({ "id": "qms" }),
    )
    .await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["switched"], serde_json::json!(["qms"]));

    // On brings what it needs: bank needs accounting. Payment needs the
    // bank, so it is off first. The import needs the chart too, so it is
    // off before the chart can be.
    for module in ["payment", "bank", "erp_import", "accounting"] {
        let (status, off) = send(
            owner.clone(),
            "workspace.switch_off",
            serde_json::json!({ "id": module }),
        )
        .await;
        assert_eq!(status, 200, "{module}: {off}");
    }
    let owner = server.owner().await;
    let (_, bank) = send(
        owner.clone(),
        "workspace.module",
        serde_json::json!({ "id": "bank" }),
    )
    .await;
    assert_eq!(bank["module"]["state"], "off");
    assert_eq!(
        bank["module"]["alsoOn"].as_array().map(Vec::len),
        Some(1),
        "switching bank on says it brings accounting: {bank}"
    );
    let (status, on) = send(
        owner.clone(),
        "workspace.switch_on",
        serde_json::json!({ "id": "bank" }),
    )
    .await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["switched"], serde_json::json!(["accounting", "bank"]));
    let (status, on) = send(
        owner.clone(),
        "workspace.switch_on",
        serde_json::json!({ "id": "erp_import" }),
    )
    .await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["switched"], serde_json::json!(["erp_import"]));
    let (status, on) = send(
        owner.clone(),
        "workspace.switch_on",
        serde_json::json!({ "id": "payment" }),
    )
    .await;
    assert_eq!(status, 200, "{on}");
    assert_eq!(on["switched"], serde_json::json!(["payment"]));

    // Everything on brings back whatever was off.
    let (status, off) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "documents" }),
    )
    .await;
    assert_eq!(status, 200, "{off}");
    let (status, every) = send(
        owner.clone(),
        "workspace.everything_on",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 200, "{every}");
    assert_eq!(every["switched"], serde_json::json!(["documents"]));
    let owner = server.owner().await;
    let (_, all) = send(owner.clone(), "workspace.modules", serde_json::json!({})).await;
    assert_eq!(all["mayAll"], false, "{all}");

    // In the chain, each switch with what it switched.
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let entries = xlarge_platform::audit::all(&handle).await.expect("entries");
    let switched: Vec<(String, serde_json::Value)> = entries
        .iter()
        .filter(|entry| entry.action.starts_with("workspace."))
        .map(|entry| {
            (
                entry.action.clone(),
                entry.after.as_ref().expect("after")["switched"].clone(),
            )
        })
        .collect();
    assert_eq!(
        switched,
        vec![
            ("workspace.switch_off".into(), serde_json::json!(["qms"])),
            (
                "workspace.switch_off".into(),
                serde_json::json!(["quality"])
            ),
            ("workspace.switch_on".into(), serde_json::json!(["quality"])),
            ("workspace.switch_on".into(), serde_json::json!(["qms"])),
            (
                "workspace.switch_off".into(),
                serde_json::json!(["payment"])
            ),
            ("workspace.switch_off".into(), serde_json::json!(["bank"])),
            (
                "workspace.switch_off".into(),
                serde_json::json!(["erp_import"])
            ),
            (
                "workspace.switch_off".into(),
                serde_json::json!(["accounting"])
            ),
            (
                "workspace.switch_on".into(),
                serde_json::json!(["accounting", "bank"])
            ),
            (
                "workspace.switch_on".into(),
                serde_json::json!(["erp_import"])
            ),
            ("workspace.switch_on".into(), serde_json::json!(["payment"])),
            (
                "workspace.switch_off".into(),
                serde_json::json!(["documents"])
            ),
            (
                "workspace.everything_on".into(),
                serde_json::json!(["documents"])
            ),
        ]
    );

    // A manager reads, and is drawn no switch; somebody doing the work
    // does not open the screen.
    let (status, read) = send(manager.clone(), "workspace.modules", serde_json::json!({})).await;
    assert_eq!(status, 200, "{read}");
    let (status, refused) = send(
        manager.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "quality" }),
    )
    .await;
    assert_eq!(status, 403, "{refused}");
    let (status, screen) = send(
        manager.clone(),
        "screen:workspace.module",
        serde_json::json!({ "id": "quality" }),
    )
    .await;
    assert_eq!(status, 200, "{screen}");
    assert!(
        !screen.to_string().contains("workspace.switch_"),
        "{screen}"
    );
    let (status, _) = send(operator, "workspace.modules", serde_json::json!({})).await;
    assert_eq!(status, 403);
}

/// **The hosted service's free modules** (spec 084): with a free list,
/// the owner switches only those; a module off the list is paid, shown so,
/// refused to the owner's switch both ways, left out of "everything on"
/// and of what a bundle switches on, and asked for in a conversation with
/// the team, once while it waits; the operator's grant puts it on, paid.
/// A workspace made as a shop on the hosted service is given only the free
/// part of what its kind wants. With no list, every community module is the
/// owner's again.
#[tokio::test]
async fn on_the_hosted_service_the_owner_switches_the_free_modules_and_asks_for_the_rest() {
    xlarge_door::helper::open(xlarge_door::helper::Helper { team: true });
    let server = ready().await;
    let free: Vec<String> = [
        "partners",
        "products",
        "uom",
        "tax",
        "currency",
        "sales",
        "stock",
        "purchase",
        "invoice",
        "documents",
        "employees",
        "departments",
    ]
    .map(String::from)
    .to_vec();
    let manifests = crate::modules::manifests().expect("manifests");
    assert_eq!(
        crate::workspace::free_list(&manifests, Some(&free.join(", "))).expect("a list"),
        Some(free.clone()),
        "the list the hosted service starts with is closed under what it needs"
    );
    xlarge_platform::entitlement::keep_free(&server.db, Some(&free))
        .await
        .expect("kept");
    // The operator took the books away, as when a subscription ended.
    for module in ["bank", "accounting"] {
        xlarge_platform::entitlement::revoke(&server.db, server.tenant.as_str(), module)
            .await
            .expect("revoked");
    }
    let owner = server.owner().await;
    let send = |token: String, action: &'static str, context: serde_json::Value| {
        let server = &server;
        async move {
            server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&token),
                )
                .await
        }
    };

    // The screen: free ones on or off, quality on and paid, the books paid,
    // one sentence saying so.
    let (status, all) = send(owner.clone(), "workspace.modules", serde_json::json!({})).await;
    assert_eq!(status, 200, "{all}");
    assert_eq!(all["hosted"], true);
    let state = |key: &str| {
        all["modules"]
            .as_array()
            .expect("modules")
            .iter()
            .find(|row| row["id"] == key)
            .unwrap_or_else(|| panic!("{key} in {all}"))["state"]
            .clone()
    };
    assert_eq!(state("sales"), "on");
    assert_eq!(state("quality"), "on_paid");
    assert_eq!(state("accounting"), "paid");
    assert_eq!(state("bank"), "paid");

    // Paid is the operator's, both ways.
    for (action, module) in [
        ("workspace.switch_on", "accounting"),
        ("workspace.switch_off", "quality"),
    ] {
        let (status, refused) =
            send(owner.clone(), action, serde_json::json!({ "id": module })).await;
        assert_eq!(status, 403, "{action} {module}: {refused}");
        assert_eq!(refused["code"], "workspace.paid");
    }
    // A free one is the owner's, and everything on is the free ones.
    let (status, off) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "documents" }),
    )
    .await;
    assert_eq!(status, 200, "{off}");
    let (status, every) = send(
        owner.clone(),
        "workspace.everything_on",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 200, "{every}");
    assert_eq!(every["switched"], serde_json::json!(["documents"]));

    // A bundle shows its paid modules and switches on none of them.
    let (_, erp) = send(
        owner.clone(),
        "workspace.preset",
        serde_json::json!({ "id": "bundle.erp" }),
    )
    .await;
    let shown = |key: &str| {
        erp["modules"]
            .as_array()
            .expect("modules")
            .iter()
            .find(|row| row["id"] == key)
            .unwrap_or_else(|| panic!("{key} in {erp}"))["state"]
            .clone()
    };
    assert_eq!(shown("accounting"), "paid");
    assert_eq!(erp["preset"]["paid"], 2, "{erp}");
    let (status, applied) = send(
        owner.clone(),
        "workspace.apply",
        serde_json::json!({ "id": "bundle.erp" }),
    )
    .await;
    assert_eq!(status, 200, "{applied}");
    assert_eq!(applied["switched"], serde_json::json!([]));

    // Asked for: one conversation with the team, in every language,
    // which a second ask does not add to.
    let (_, books) = send(
        owner.clone(),
        "workspace.module",
        serde_json::json!({ "id": "accounting" }),
    )
    .await;
    assert_eq!(books["module"]["mayAsk"], true, "{books}");
    assert_eq!(books["module"]["mayOn"], false, "{books}");
    let (status, asked) = send(
        owner.clone(),
        "workspace.ask_for",
        serde_json::json!({ "id": "accounting" }),
    )
    .await;
    assert_eq!(status, 200, "{asked}");
    let (status, again) = send(
        owner.clone(),
        "workspace.ask_for",
        serde_json::json!({ "id": "accounting" }),
    )
    .await;
    assert_eq!(status, 200, "{again}");
    assert_eq!(again["thread"], asked["thread"]);
    let (_, threads) = send(owner.clone(), "support.threads", serde_json::json!({})).await;
    let threads = threads["rows"].as_array().expect("rows").clone();
    assert_eq!(threads.len(), 1, "{threads:?}");
    assert_eq!(threads[0]["screen"], "workspace.module:accounting");
    let words = threads[0]["last"].as_str().expect("words");
    assert!(
        words.contains("Muhasebe") && words.contains("acme"),
        "{words}"
    );
    let (_, books) = send(
        owner.clone(),
        "workspace.module",
        serde_json::json!({ "id": "accounting" }),
    )
    .await;
    assert_eq!(books["module"]["state"], "asked", "{books}");
    assert_eq!(books["module"]["mayAsk"], false, "{books}");
    let (status, refused) = send(
        owner.clone(),
        "workspace.ask_for",
        serde_json::json!({ "id": "sales" }),
    )
    .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "workspace.not_paid");

    // The operator grants it: on, and paid.
    xlarge_platform::entitlement::grant(
        &server.db,
        server.tenant.as_str(),
        "accounting",
        Some("asked for on 2026-10-12".into()),
        None,
    )
    .await
    .expect("granted");
    let owner = server.owner().await;
    let (_, books) = send(
        owner.clone(),
        "workspace.module",
        serde_json::json!({ "id": "accounting" }),
    )
    .await;
    assert_eq!(books["module"]["state"], "on_paid", "{books}");
    assert_eq!(books["module"]["mayOff"], false, "{books}");

    // A shop made on the hosted service: the free part of its kind.
    crate::provision_as(
        &server.db,
        NewTenant {
            key: "hosted_shop".into(),
            name: "Hosted shop".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
        Some("retail"),
        None,
    )
    .await
    .expect("a workspace");
    let live = xlarge_platform::entitlement::live(&server.db, "hosted_shop")
        .await
        .expect("live");
    assert!(
        !live.is_empty() && live.iter().all(|key| free.contains(key)),
        "{live:?}"
    );
    assert!(!live.contains("pos"), "{live:?}");

    // A server of one's own: every community module is the owner's.
    xlarge_platform::entitlement::keep_free(&server.db, None)
        .await
        .expect("kept");
    let (_, bank) = send(
        owner.clone(),
        "workspace.module",
        serde_json::json!({ "id": "bank" }),
    )
    .await;
    assert_eq!(bank["module"]["state"], "off", "{bank}");
    assert_eq!(bank["module"]["mayOn"], true, "{bank}");
    assert_eq!(bank["module"]["mayAsk"], false, "{bank}");
}

/// The owner orders the menu for everybody (spec 081): the groups, and
/// the screens inside one; an operator's menu follows it, a screen of a
/// module switched on later comes at the end of its group, an order read
/// before somebody else's is refused, and putting it back gives the
/// product's own. Only the owner arranges it, and a manager is drawn no
/// button to a screen they may not open.
#[tokio::test]
async fn the_owner_orders_the_menu_for_everybody() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let operator = server.joins(Role::Operator).await;
    let send = |token: String, action: &'static str, context: serde_json::Value| {
        let server = &server;
        async move {
            server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&token),
                )
                .await
        }
    };
    let nav_of = |shell: &serde_json::Value| -> Vec<(String, String)> {
        shell["nav"]
            .as_array()
            .expect("a menu")
            .iter()
            .map(|entry| {
                (
                    entry["group"].as_str().unwrap_or_default().to_string(),
                    entry["screen"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    };
    let (_, shell) = send(operator.clone(), "shell.describe", serde_json::json!({})).await;
    let before = nav_of(&shell);
    assert_eq!(before[0].0, "daily_work", "{before:?}");

    let (status, menu) = send(owner.clone(), "workspace.menu", serde_json::json!({})).await;
    assert_eq!(status, 200, "{menu}");
    let version = menu["version"].clone();
    assert_eq!(version, 0);
    let (status, kept) = send(
        owner.clone(),
        "workspace.order_menu",
        serde_json::json!({ "version": version, "menu": [
            { "kind": "commercial", "fields": [
                { "key": "sales.orders" }, { "key": "sales.quotes" } ] },
            { "kind": "daily_work" },
        ] }),
    )
    .await;
    assert_eq!(status, 200, "{kept}");

    // The operator's menu: commercial first, orders before quotes, and
    // the rest of commercial after the two named.
    let (_, shell) = send(operator.clone(), "shell.describe", serde_json::json!({})).await;
    let after = nav_of(&shell);
    assert_eq!(
        after[0],
        ("commercial".into(), "screen:sales.orders".into()),
        "{after:?}"
    );
    assert_eq!(
        after[1],
        ("commercial".into(), "screen:sales.quotes".into()),
        "{after:?}"
    );
    let first_daily = after
        .iter()
        .position(|(g, _)| g == "daily_work")
        .expect("daily work");
    assert!(
        after[..first_daily].iter().all(|(g, _)| g == "commercial"),
        "{after:?}"
    );
    let commercial_of = |nav: &[(String, String)]| -> Vec<String> {
        nav.iter()
            .filter(|(g, _)| g == "commercial")
            .map(|(_, s)| s.clone())
            .collect()
    };

    // A module switched on later comes in at the end of its group.
    for (action, module) in [
        ("workspace.switch_off", "payment"),
        ("workspace.switch_off", "bank"),
        ("workspace.switch_on", "bank"),
        ("workspace.switch_on", "payment"),
    ] {
        let (status, answer) =
            send(owner.clone(), action, serde_json::json!({ "id": module })).await;
        assert_eq!(status, 200, "{action}: {answer}");
    }
    let (_, shell) = send(operator.clone(), "shell.describe", serde_json::json!({})).await;
    let commercial = commercial_of(&nav_of(&shell));
    assert_eq!(
        commercial[..2],
        ["screen:sales.orders", "screen:sales.quotes"]
    );

    // An order read before the last one was kept is refused.
    let (status, stale) = send(
        owner.clone(),
        "workspace.order_menu",
        serde_json::json!({ "version": 0, "menu": [ { "kind": "system" } ] }),
    )
    .await;
    assert_eq!(status, 400, "{stale}");
    assert_eq!(stale["code"], "workspace.menu_stale");
    let (status, unknown) = send(
        owner.clone(),
        "workspace.order_menu",
        serde_json::json!({ "version": 1, "menu": [ { "kind": "nowhere" } ] }),
    )
    .await;
    assert_eq!(status, 400, "{unknown}");
    assert_eq!(unknown["code"], "workspace.menu_unknown");

    // The owner's alone.
    let (status, _) = send(manager.clone(), "workspace.menu", serde_json::json!({})).await;
    assert_eq!(status, 403);
    let (status, _) = send(
        manager.clone(),
        "workspace.order_menu",
        serde_json::json!({ "version": 1, "menu": [] }),
    )
    .await;
    assert_eq!(status, 403);
    let (status, screen) = send(
        manager.clone(),
        "screen:workspace.modules",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 200, "{screen}");
    assert!(
        !screen.to_string().contains("screen:workspace.menu"),
        "{screen}"
    );
    let (_, screen) = send(
        owner.clone(),
        "screen:workspace.modules",
        serde_json::json!({}),
    )
    .await;
    assert!(
        screen.to_string().contains("screen:workspace.menu"),
        "{screen}"
    );

    // Back to the product's own order.
    let (status, reset) = send(
        owner.clone(),
        "workspace.reset_menu",
        serde_json::json!({ "version": 1 }),
    )
    .await;
    assert_eq!(status, 200, "{reset}");
    let (_, shell) = send(operator.clone(), "shell.describe", serde_json::json!({})).await;
    assert_eq!(nav_of(&shell), before);

    // Arranged whole, as the screen sends it back: a module switched on
    // afterwards comes in at the end of its group.
    let (status, _) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "payment" }),
    )
    .await;
    assert_eq!(status, 200);
    let (status, _) = send(
        owner.clone(),
        "workspace.switch_off",
        serde_json::json!({ "id": "bank" }),
    )
    .await;
    assert_eq!(status, 200);
    let (_, menu) = send(owner.clone(), "workspace.menu", serde_json::json!({})).await;
    assert!(!menu.to_string().contains("bank."), "{menu}");
    let (status, kept) = send(
        owner.clone(),
        "workspace.order_menu",
        serde_json::json!({ "version": menu["version"], "menu": menu["groups"] }),
    )
    .await;
    assert_eq!(status, 200, "{kept}");
    let (status, _) = send(
        owner.clone(),
        "workspace.switch_on",
        serde_json::json!({ "id": "bank" }),
    )
    .await;
    assert_eq!(status, 200);
    let (_, shell) = send(operator, "shell.describe", serde_json::json!({})).await;
    let commercial = commercial_of(&nav_of(&shell));
    let first_bank = commercial
        .iter()
        .position(|screen| screen.starts_with("screen:bank."))
        .expect("bank's screens");
    assert!(
        commercial[first_bank..]
            .iter()
            .all(|screen| screen.starts_with("screen:bank.")),
        "bank's screens are not at the end of commercial: {commercial:?}"
    );
}

/// A workspace made as a kind of business (spec 081) is given the kind's
/// modules this build has and what they need, and no vertical's own; it
/// remembers its kind, so applying another only adds, a bundle adds its
/// own, and a module its kind wanted that a later build is the first to
/// carry is given at boot — unless its owner had switched it off.
#[tokio::test]
async fn a_cafe_is_given_its_modules_and_applies_more_only_by_adding() {
    let server = ready().await;
    let db = &server.db;
    let (cafe, _) = crate::provision_as(
        db,
        NewTenant {
            key: "cafe".into(),
            name: "A café".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
        Some("cafe"),
        None,
    )
    .await
    .expect("a café");
    let live = || async {
        xlarge_platform::entitlement::live(db, "cafe")
            .await
            .expect("live")
            .into_iter()
            .collect::<Vec<_>>()
    };
    let expected = |keys: &[&str]| {
        let mut keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        keys.sort();
        keys
    };
    // The counter sale came with spec 088, which the café's kind names.
    // Country is on every kind (spec 186): `uses` does not grant it, and a
    // café has no books of its own, so the package module has to be named.
    let given = [
        "country", "currency", "invoice", "partners", "pos", "products", "purchase", "sales",
        "stock", "tax", "uom",
    ];
    assert_eq!(live().await, expected(&given));

    // Applying the wholesale kind adds the books and nothing else.
    let handle = db
        .tenant(&cafe.id().expect("an id"))
        .await
        .expect("a handle");
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@cafe.example".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await
    .expect("an owner");
    let grant = identity::sign_in(&handle, "owner@cafe.example", "a long enough password")
        .await
        .expect("signed in");
    let ctx = xlarge_platform::context::Ctx::open(db, &server.files, "cafe", &grant.token)
        .await
        .expect("a context");
    let registry = modules::registry().expect("the registry");
    let applied = registry
        .call(
            &ctx,
            "workspace.apply",
            serde_json::json!({ "id": "kind.wholesale" }),
        )
        .await
        .expect("applied");
    assert_eq!(
        applied["switched"],
        serde_json::json!(["accounting", "bank"])
    );
    let mut with_books = given.to_vec();
    with_books.extend(["accounting", "bank"]);
    assert_eq!(live().await, expected(&with_books));

    // A bundle adds its own: quality and documents for QMS, occupational
    // safety with what it stands on, the staff and their departments (spec
    // 115), and trainings (spec 120).
    let ctx = xlarge_platform::context::Ctx::open(db, &server.files, "cafe", &grant.token)
        .await
        .expect("a context");
    let applied = registry
        .call(
            &ctx,
            "workspace.apply",
            serde_json::json!({ "id": "bundle.qms" }),
        )
        .await
        .expect("applied");
    assert_eq!(
        applied["switched"],
        serde_json::json!([
            "departments",
            "employees",
            "documents",
            "quality",
            "ohs",
            "trainings",
            "meetings"
        ])
    );

    // A module the café's kind wants and has no row for — as one a later
    // build is the first to carry — is given at boot; one its owner
    // switched off stays off.
    let platform = db.platform().await.expect("the platform");
    platform
        .conn()
        .query("DELETE entitlement WHERE tenant = 'cafe' AND module = 'purchase'")
        .await
        .expect("forgotten")
        .check()
        .expect("forgotten");
    xlarge_platform::entitlement::revoke(db, "cafe", "documents")
        .await
        .expect("switched off");
    let server_handle = db
        .tenant_as_server(&cafe.id().expect("an id"))
        .await
        .expect("a handle");
    let arrived = crate::workspace::arrivals(db, &server_handle, "cafe")
        .await
        .expect("arrivals");
    assert_eq!(arrived, vec!["purchase".to_string()]);
    assert!(!live().await.contains(&"documents".to_string()));

    // And it is still a café when it is put back from its takeout.
    let kinds = crate::workspace::grant_kinds(db, &server_handle, "cafe", None)
        .await
        .expect("granted again");
    assert!(
        kinds.is_empty(),
        "no enterprise module in this build: {kinds:?}"
    );
    let verticals: Vec<String> = modules::manifests()
        .expect("the manifests")
        .into_iter()
        .filter(|manifest| crate::kinds::in_an_own_group(&manifest.group))
        .map(|manifest| manifest.key)
        .collect();
    assert!(
        !live()
            .await
            .iter()
            .any(|module| verticals.contains(module) || module == "customer_portal"),
        "a café was given a vertical's module"
    );
}

/// A module whose manifest says it is beta is marked in the menu and in the
/// Modules screen, and a stable one has no mark. The first screen of the
/// module alone carries `first`, where the one-line notice sits; removing
/// `stage = "beta"` from the manifest takes both away.
#[tokio::test]
async fn a_beta_module_is_marked_in_the_menu_and_the_module_list() {
    let server = ready().await;
    let owner = server.owner().await;

    let (status, described) = server
        .post(server.action("shell.describe"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{described}");
    let nav = described["nav"].as_array().expect("a menu");
    let entry = |screen: &str| {
        nav.iter()
            .find(|entry| {
                entry["screen"]
                    .as_str()
                    .is_some_and(|named| named == format!("screen:{screen}"))
            })
            .unwrap_or_else(|| panic!("{screen} is not in the menu: {described}"))
    };
    let runs = entry("payroll.runs");
    assert_eq!(runs["stage"], "beta", "{runs}");
    assert_eq!(runs["first"], true, "{runs}");
    let payslips = entry("payroll.payslips");
    assert_eq!(payslips["stage"], "beta", "{payslips}");
    assert!(payslips.get("first").is_none(), "{payslips}");
    let partners = entry("partners.list");
    assert!(partners.get("stage").is_none(), "{partners}");
    assert!(partners.get("first").is_none(), "{partners}");

    let (status, listed) = server
        .post(server.action("workspace.modules"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{listed}");
    let rows = listed["modules"].as_array().expect("modules");
    let row = |key: &str| {
        rows.iter()
            .find(|row| row["module"] == key)
            .unwrap_or_else(|| panic!("{key} is not listed: {listed}"))
    };
    assert_eq!(row("payroll")["stage"], "beta");
    assert!(row("pos")["stage"].is_null());
    assert!(row("partners")["stage"].is_null());
}
