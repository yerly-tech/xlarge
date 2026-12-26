//! The walks of the second yes: changes to people that wait for one, and the approval tiers.
#![cfg(test)]

use crate::walk_helpers::*;

/// Four eyes on the changes to people, when the owner wants them (spec
/// 037): with no tier a role change happens at once; with one on
/// `identity.role_change` it waits, its asker cannot approve it, and the
/// approver's yes changes the role in the approving transaction. An
/// account closed waits the same way under its own subject.
#[tokio::test]
async fn a_change_to_a_person_waits_for_a_second_yes_when_the_owner_asks_for_one() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    server.joins(Role::Operator).await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let role_of = |email: &'static str| {
        let handle = handle.clone();
        async move {
            xlarge_platform::identity::get_user(&handle, email)
                .await
                .expect("the person")
        }
    };
    let set_role = |role: &str| {
        serde_json::json!({ "surfaceId": "", "action": "identity.set_role",
                            "context": { "email": "operator@example.com", "role": role } })
    };

    let (status, done) = server.post(set_role("accountant"), Some(&manager)).await;
    assert_eq!(status, 200, "{done}");
    assert_eq!(
        role_of("operator@example.com").await.role,
        "accountant",
        "at once"
    );

    for subject in ["identity.role_change", "identity.account_closed"] {
        let (status, tier) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": "approvals.add_policy",
                                    "context": { "subject": subject, "firstStep": "owner" } }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{subject}: {tier}");
    }
    let (status, asked) = server.post(set_role("operator"), Some(&manager)).await;
    assert_eq!(status, 200, "{asked}");
    assert_eq!(asked["waiting"], true, "{asked}");
    assert_eq!(
        role_of("operator@example.com").await.role,
        "accountant",
        "not yet"
    );
    let request = asked["request"].as_str().expect("a request").to_string();
    let step = |request: String| {
        let handle = handle.clone();
        async move {
            let steps: Vec<String> = handle
                .conn()
                .query(
                    "SELECT VALUE record::id(id) FROM approval_step
                     WHERE request = type::record('approval_request', $r) AND decision = NONE",
                )
                .bind(("r", request))
                .await
                .expect("steps")
                .take(0)
                .expect("steps");
            steps[0].clone()
        }
    };
    let decide = |step: String| {
        serde_json::json!({ "surfaceId": "", "action": "approvals.decide",
                            "context": { "step": step, "decision": "approved" } })
    };
    let first = step(request).await;
    let (status, refused) = server.post(decide(first.clone()), Some(&manager)).await;
    assert_ne!(
        status, 200,
        "the asker, and below the step's role: {refused}"
    );
    let (status, approved) = server.post(decide(first), Some(&owner)).await;
    assert_eq!(status, 200, "{approved}");
    assert_eq!(
        role_of("operator@example.com").await.role,
        "operator",
        "approved"
    );

    // An account closed by its leader waits for the owner's yes too.
    let (status, asked) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "identity.disable",
                                "context": { "email": "operator@example.com" } }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 200, "{asked}");
    assert_eq!(asked["waiting"], true, "{asked}");
    assert_eq!(role_of("operator@example.com").await.state, "active");
    let request = asked["request"].as_str().expect("a request").to_string();
    let (status, approved) = server.post(decide(step(request).await), Some(&owner)).await;
    assert_eq!(status, 200, "{approved}");
    assert_eq!(role_of("operator@example.com").await.state, "disabled");
}

/// **An approved write that asks again waits for the next approval** (review of
/// 2026-12-26, 07:35): with the act itself and what it changes both behind a
/// yes, the first yes runs the write, which only asks for the second. The
/// approver is told so, the role is what it was, and the asker's retry says it
/// waits until the second is decided, and then how that went.
#[tokio::test]
async fn an_approved_write_that_asks_again_waits_for_the_next_approval() {
    use serde_json::json;
    for (decision, says, role) in [
        ("approved", "approved", "accountant"),
        ("rejected", "refused", "operator"),
    ] {
        let server = ready().await;
        let owner = server.owner().await;
        let second = server
            .joins_as("second-owner@example.com", Role::Owner)
            .await;
        let manager = server.joins(Role::Manager).await;
        server.joins(Role::Operator).await;
        let post = async |token: &str, action: &str, context: serde_json::Value| {
            let (status, answer) = server
                .post(
                    json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(token),
                )
                .await;
            assert_eq!(status, 200, "{action}: {answer}");
            answer
        };
        for subject in ["action:identity.set_role", "identity.role_change"] {
            let tier = json!({ "subject": subject, "firstStep": "owner" });
            post(&owner, "approvals.add_policy", tier).await;
        }
        let registry = crate::modules::registry().expect("a registry");
        let ctx = Ctx::open(&server.db, &server.files, "acme", &manager)
            .await
            .expect("the manager");
        let press = async || {
            xlarge_platform::once::dispatch(
                &registry,
                &ctx,
                "identity.set_role",
                json!({ "email": "operator@example.com", "role": "accountant" }),
                Some("one-press"),
            )
            .await
            .expect("pressed")
        };
        let role_now = async || {
            xlarge_platform::identity::get_user(ctx.handle(), "operator@example.com")
                .await
                .expect("the person")
                .role
        };
        let decide = async |token: &str, decision: &str| {
            let inbox = post(token, "approvals.inbox", json!({})).await;
            let rows = inbox["rows"].as_array().expect("rows");
            assert_eq!(rows.len(), 1, "{inbox}");
            let input = json!({ "step": rows[0]["id"], "decision": decision, "reason": "So" });
            post(token, "approvals.decide", input).await
        };

        let first = press().await;
        assert!(first.approval.is_some());
        let decided = decide(&owner, "approved").await;
        assert_eq!(decided["ran"], "waiting", "{decided}");
        assert_eq!(decided["said"]["code"], "approvals.write_waits_again");
        assert_eq!(role_now().await, "operator", "not yet");
        let again = press().await;
        assert_eq!(again.answer["waiting"], true, "{}", again.answer);
        assert_eq!(again.answer.get("approved"), None);

        decide(&second, decision).await;
        assert_eq!(role_now().await, role);
        let again = press().await;
        assert_eq!(again.answer[says], true, "{}", again.answer);
        assert_eq!(again.answer.get("waiting"), None);
    }
}

/// An owner closed or demoted through the approvals tier ends the delegations
/// that named them, as the direct actions do: the
/// effect closed the account and kept the manager's copy of the owner's
/// authority, and the closed owner's mail grant with it.
#[tokio::test]
async fn an_owner_closed_or_demoted_through_a_tier_lends_no_authority_any_more() {
    let server = ready().await;
    let first = server.owner().await;
    let second = server
        .joins_as("second-owner@example.com", Role::Owner)
        .await;
    let asker = server
        .joins_as("third-owner@example.com", Role::Owner)
        .await;
    let approver = server
        .joins_as("fourth-owner@example.com", Role::Owner)
        .await;
    let closed_for = server.joins_as("manager@example.com", Role::Manager).await;
    let demoted_for = server
        .joins_as("other-manager@example.com", Role::Manager)
        .await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let person = |email: &'static str| {
        let handle = handle.clone();
        async move {
            xlarge_platform::identity::get_user(&handle, email)
                .await
                .expect("the person")
        }
    };
    let call = |action: &'static str, context: serde_json::Value| serde_json::json!({ "surfaceId": "", "action": action, "context": context });
    let lent = |token: String, manager: &'static str| {
        let server = &server;
        let person = &person;
        async move {
            let id = person(manager).await.id;
            let (status, given) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": "identity.delegate",
                                        "context": { "id": id } }),
                    Some(&token),
                )
                .await;
            assert_eq!(status, 200, "{given}");
        }
    };
    lent(first.clone(), "manager@example.com").await;
    lent(second.clone(), "other-manager@example.com").await;
    let owner_id = person("owner@example.com").await.id;
    // The closed owner's mail grant, as connecting one writes it.
    handle
        .conn()
        .query(
            "CREATE type::record('person_account', $id) SET
                 person = type::record('app_user', $id), provider = 'gmail',
                 client_id = 'client.owner', account = 'owner@example.com',
                 set_at = time::now();
             CREATE type::record('person_oauth', $id) SET
                 person = type::record('app_user', $id), sealed = 'sealed',
                 key_id = '0123456789abcdef', set_at = time::now();",
        )
        .bind(("id", owner_id.clone()))
        .await
        .expect("a grant")
        .check()
        .expect("a grant");
    // The rows the grant is kept in; a revoked grant leaves neither.
    let grant = |id: String| {
        let handle = handle.clone();
        async move {
            let kept: Option<i64> = handle
                .conn()
                .query(
                    "RETURN array::len((SELECT id FROM type::record('person_account', $id)))
                         + array::len((SELECT id FROM type::record('person_oauth', $id)))",
                )
                .bind(("id", id))
                .await
                .expect("the grant")
                .take(0)
                .expect("the grant");
            kept.unwrap_or(0)
        }
    };
    assert_eq!(grant(owner_id.clone()).await, 2);

    // While it holds, each manager does what only an owner may.
    for (token, amount) in [(&closed_for, "5000"), (&demoted_for, "6000")] {
        let (status, tier) = server
            .post(
                call(
                    "approvals.add_policy",
                    serde_json::json!({ "subject": "stock.adjustment", "fromAmount": amount,
                                        "firstStep": "owner" }),
                ),
                Some(token),
            )
            .await;
        assert_eq!(status, 200, "lent: {tier}");
    }
    for subject in ["identity.role_change", "identity.account_closed"] {
        let (status, tier) = server
            .post(
                call(
                    "approvals.add_policy",
                    serde_json::json!({ "subject": subject, "firstStep": "owner" }),
                ),
                Some(&approver),
            )
            .await;
        assert_eq!(status, 200, "{subject}: {tier}");
    }

    let approved = |asked: serde_json::Value| {
        let server = &server;
        let handle = handle.clone();
        let approver = approver.clone();
        async move {
            assert_eq!(asked["waiting"], true, "{asked}");
            let request = asked["request"].as_str().expect("a request").to_string();
            let steps: Vec<String> = handle
                .conn()
                .query(
                    "SELECT VALUE record::id(id) FROM approval_step
                     WHERE request = type::record('approval_request', $r) AND decision = NONE",
                )
                .bind(("r", request))
                .await
                .expect("steps")
                .take(0)
                .expect("steps");
            let (status, decided) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": "approvals.decide",
                                        "context": { "step": steps[0], "decision": "approved" } }),
                    Some(&approver),
                )
                .await;
            assert_eq!(status, 200, "{decided}");
        }
    };
    let (status, asked) = server
        .post(
            call(
                "identity.disable",
                serde_json::json!({ "email": "owner@example.com" }),
            ),
            Some(&asker),
        )
        .await;
    assert_eq!(status, 200, "{asked}");
    approved(asked).await;
    assert_eq!(person("owner@example.com").await.state, "disabled");
    let (status, asked) = server
        .post(
            call(
                "identity.set_role",
                serde_json::json!({ "email": "second-owner@example.com", "role": "manager" }),
            ),
            Some(&asker),
        )
        .await;
    assert_eq!(status, 200, "{asked}");
    approved(asked).await;
    assert_eq!(person("second-owner@example.com").await.role, "manager");

    for (manager, token) in [
        ("manager@example.com", &closed_for),
        ("other-manager@example.com", &demoted_for),
    ] {
        let after = person(manager).await;
        assert!(after.delegation.is_none(), "{manager}: {after:?}");
        let (status, refused) = server
            .post(
                call(
                    "approvals.add_policy",
                    serde_json::json!({ "subject": "stock.adjustment", "fromAmount": "7000",
                                        "firstStep": "owner" }),
                ),
                Some(token),
            )
            .await;
        assert_eq!(status, 403, "{manager} lends nothing now: {refused}");
    }
    // Each lapse is in the chain, as the direct actions write it.
    let lapses: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE before.owner FROM audit WHERE action = 'identity.delegation_lapsed'")
        .await
        .expect("the chain")
        .take(0)
        .expect("the chain");
    let second_id = person("second-owner@example.com").await.id;
    assert_eq!(lapses.len(), 2, "{lapses:?}");
    assert!(lapses.contains(&serde_json::json!(owner_id)), "{lapses:?}");
    assert!(lapses.contains(&serde_json::json!(second_id)), "{lapses:?}");
    assert_eq!(grant(owner_id).await, 0, "the closed owner's mail grant");
}

/// The approval tiers are the owner's to change and the managers' to read
/// (spec 009). The menu offers them to both and to nobody else; the owner
/// is sent the form that adds one, a tier's values to click and the button
/// that removes it, and a manager is sent the same screens with none of
/// the three.
#[tokio::test]
async fn the_approval_tiers_are_set_by_the_owner_and_read_by_the_managers() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let operator = server.joins(Role::Operator).await;
    let (status, tier) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "approvals.add_policy",
                                "context": { "subject": "stock.adjustment",
                                             "fromAmount": "5000",
                                             "firstStep": "manager",
                                             "secondStep": "owner" } }),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{tier}");
    for (token, offered) in [(&owner, true), (&manager, true), (&operator, false)] {
        let (_, shell) = server
            .post(server.action("shell.describe"), Some(token))
            .await;
        assert_eq!(
            shell["nav"].to_string().contains("screen:approvals.tiers"),
            offered,
            "{shell}"
        );
    }
    let find = |screen: &serde_json::Value, id: &str| {
        screen[1]["updateComponents"]["components"]
            .as_array()
            .expect("components")
            .iter()
            .find(|component| component["id"] == id)
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    let open = |token: &str, screen: &str, context: serde_json::Value| {
        let token = token.to_string();
        let screen = screen.to_string();
        let server = &server;
        async move {
            let (status, body) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": screen, "context": context }),
                    Some(&token),
                )
                .await;
            assert_eq!(status, 200, "{screen}: {body}");
            body
        }
    };

    let list = open(&owner, "screen:approvals.tiers", serde_json::json!({})).await;
    assert!(!find(&list, "add").is_null(), "the owner adds a tier");
    let rows = list[2]["updateDataModel"]["value"]["tiers"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(
        rows.iter().any(|row| row["fromAmount"] == "5000"
            && row["steps"] == serde_json::json!(["manager", "owner"])),
        "{rows:?}"
    );
    let one = open(
        &owner,
        "screen:approvals.tier",
        serde_json::json!({ "id": tier["id"] }),
    )
    .await;
    assert_eq!(find(&one, "details")["update"], "approvals.update_policy");
    assert!(!find(&one, "remove").is_null());

    let list = open(&manager, "screen:approvals.tiers", serde_json::json!({})).await;
    assert!(
        find(&list, "add").is_null(),
        "a manager reads the tiers and adds none"
    );
    let one = open(
        &manager,
        "screen:approvals.tier",
        serde_json::json!({ "id": tier["id"] }),
    )
    .await;
    assert!(find(&one, "details").get("update").is_none());
    assert!(find(&one, "remove").is_null());

    let (status, _) = server
        .post(server.action("screen:approvals.tiers"), Some(&operator))
        .await;
    assert_eq!(status, 403, "an operator is not shown the tiers");
}
