//! The walks of people: who is here, inviting, roles and owners, my sessions, narrowing, four eyes, notices, deleting one's own account (they lived in `http.rs` until spec 087).
#![cfg(test)]

use crate::walk_helpers::*;

mod approvals;
mod delegation;
mod leaving;
mod narrowing;
mod sessions;

#[tokio::test]
async fn an_owner_sees_who_is_here_and_a_manager_may_invite() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;

    let (status, screen) = server
        .post(server.action("screen:identity.people"), Some(&owner))
        .await;
    assert_eq!(status, 200, "{screen}");
    let people = &screen[2]["updateDataModel"]["value"]["people"];
    assert_eq!(people.as_array().expect("rows").len(), 2, "{people}");

    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "identity.invite",
                "context": { "email": "new@example.com", "name": "New", "role": "operator" }
            }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["email"], "new@example.com");
    let code = body["oneTimeCode"].as_str().expect("no mail");
    assert_eq!(code.len(), 6);
    let handle = server.db.tenant(&server.tenant).await.unwrap();
    let audit = xlarge_platform::audit::all(&handle).await.unwrap();
    let invite = audit
        .iter()
        .find(|event| event.action == "identity.invite")
        .unwrap();
    assert!(
        invite
            .after
            .as_ref()
            .is_none_or(|value| value["oneTimeCode"] != code)
    );
    assert_eq!(body["minutes"], xlarge_platform::identity::CODE_MINUTES);
    let (_, again) = server
        .post(
            serde_json::json!({
                "surfaceId": "", "action": "identity.invite",
                "context": { "email": "new@example.com" }
            }),
            Some(&manager),
        )
        .await;
    assert!(again.get("oneTimeCode").is_none());
    let (_, person) = server
        .post(
            serde_json::json!({
                "surfaceId": "", "action": "identity.person", "context": { "id":body["id"] }
            }),
            Some(&manager),
        )
        .await;
    assert!(person.get("oneTimeCode").is_none());
    assert!(
        person["roles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|role| role != "owner")
    );
    assert_eq!(body["state"], "invited", "an invitation is not a password");
}

/// A person deletes their own account from My account (spec 014),
/// asked first, and the token they did it with is the
/// last thing it opened. The last owner with colleagues is told to hand
/// the workspace over.
#[tokio::test]
async fn a_person_deletes_their_own_account_and_the_last_owner_hands_over_first() {
    let server = ready().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let staff = server.joins(Role::Staff).await;

    let (status, body) = server
        .post(server.action("auth.delete_account"), Some(&staff))
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, _) = server
        .post(server.action("notify.list"), Some(&staff))
        .await;
    assert_eq!(status, 401, "the deleting session is over");
    assert!(
        identity::get_user(&handle, "staff@example.com")
            .await
            .is_err()
    );

    // The owner is not alone: a manager is still here.
    let owner = server.owner().await;
    server.joins(Role::Manager).await;
    let (status, body) = server
        .post(server.action("auth.delete_account"), Some(&owner))
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["code"], "identity.last_owner", "{body}");
    let (status, _) = server
        .post(server.action("notify.list"), Some(&owner))
        .await;
    assert_eq!(status, 200, "the refused owner is still in");
}

#[tokio::test]
async fn a_manager_cannot_make_themselves_an_owner_or_take_one_over() {
    let server = ready().await;
    let manager = server.joins(Role::Manager).await;
    let call = |action: &str, context: serde_json::Value| serde_json::json!({ "surfaceId": "", "action": action, "context": context });

    // Promoting themselves.
    let (status, body) = server
        .post(
            call(
                "identity.set_role",
                serde_json::json!({ "email": "manager@example.com", "role": "owner" }),
            ),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 403, "{body}");

    // Setting the owner's password, which is signing in as the owner.
    let (status, body) = server
        .post(
            call("identity.set_password", serde_json::json!({ "email": "owner@example.com", "password": "mine now, all of it" })),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 403, "{body}");

    // Closing the owner's account, or ending their sessions.
    for action in ["identity.disable", "identity.revoke"] {
        let (status, body) = server
            .post(
                call(action, serde_json::json!({ "email": "owner@example.com" })),
                Some(&manager),
            )
            .await;
        assert_eq!(status, 403, "{action}: {body}");
    }

    // The owner still signs in with what they knew.
    server.owner().await;

    // And an owner may do all of it.
    let owner = server.owner().await;
    let (status, body) = server
        .post(
            call(
                "identity.set_role",
                serde_json::json!({ "email": "manager@example.com", "role": "owner" }),
            ),
            Some(&owner),
        )
        .await;
    assert_eq!(status, 200, "{body}");
}

#[tokio::test]
async fn somebody_who_may_only_look_can_still_look_after_their_own_things() {
    let server = ready().await;
    let staff = server.joins(Role::Staff).await;

    // Their own password.
    let (status, body) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "auth.change_password",
                "context": { "password": "a new one they chose themselves" }
            }),
            Some(&staff),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    server
        .sign_in("staff@example.com", "a new one they chose themselves")
        .await;

    // And closing somebody else's account is still not theirs to do.
    let staff = server
        .sign_in("staff@example.com", "a new one they chose themselves")
        .await;
    let (status, _) = server
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "identity.disable",
                "context": { "email": "owner@example.com" }
            }),
            Some(&staff),
        )
        .await;
    assert_eq!(status, 403);
}

/// The gate answers "may this role call `approvals.decide` at all"; it
/// passes a manager. Whether this manager may decide *this* request is
/// asked of the row, by the action and by the database, and the manager
/// who asked is refused there.
///
/// "Capability gates are not authorization" (arXiv, June 2026): of four
/// agent toolkits audited, none checked the concrete values of a call by
/// default. Here every door runs the same action, so an agent carrying the
/// same manager's token is refused the same way (`four-eyes.sh` drives it
/// through MCP).
#[tokio::test]
async fn a_permission_check_that_passes_on_the_name_can_still_refuse_the_row() {
    let server = ready().await;
    let owner = server.owner().await;
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    // A policy that asks a manager. Stock sows exactly that when it is
    // granted; this makes sure of it without writing a second tier at the
    // same amount, which the index has refused since spec 009 — it wrote
    // one here, and nothing said so until the index held.
    handle
        .conn()
        .query(
            "IF array::len(SELECT id FROM approval_policy
                           WHERE subject = 'stock.adjustment' AND from_amount = 0dec) = 0 {
                 CREATE approval_policy SET subject = 'stock.adjustment', steps = ['manager'];
             };",
        )
        .await
        .expect("a policy")
        .check()
        .expect("a policy");
    for (action, context) in [(
        "products.create",
        serde_json::json!({ "sku": "ACID-1", "name": "Sulphuric acid", "unit": "KG" }),
    )] {
        let (status, body) = server
            .post(
                serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                Some(&owner),
            )
            .await;
        assert_eq!(status, 200, "{action}: {body}");
    }

    let manager = server.joins(Role::Manager).await;
    let (status, asked) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "stock.ask_to_adjust", "context": {
                "sku": "ACID-1", "from": "COUNT", "to": "STOCK", "qty": "2"
            } }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 200, "{asked}");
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
    let decide = |step: &str| {
        serde_json::json!({ "surfaceId": "", "action": "approvals.decide", "context": {
            "step": step, "decision": "approved"
        } })
    };

    // The name alone would let this manager through.
    assert!(xlarge_platform::permission::allows(
        Role::Manager,
        "approvals.approve"
    ));
    // Refused by the database's own rule, so it arrives as the schema's
    // refusal (400) with the code that names it, not as the gate's 403.
    let (status, refused) = server.post(decide(&steps[0]), Some(&manager)).await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "approvals.asker_cannot_decide");

    // Somebody else may, and does.
    let (status, decided) = server.post(decide(&steps[0]), Some(&owner)).await;
    assert_eq!(status, 200, "{decided}");
    assert_eq!(decided["outcome"], "approved");
}

#[tokio::test]
async fn a_manager_cannot_invite_an_owner() {
    // An invitation is answered with a code sent to the address invited.
    // A manager who invited an address they read as owner could sign in as
    // the owner they had made.
    let server = ready().await;
    let manager = server.joins(Role::Manager).await;
    let (status, body) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "identity.invite", "context": {
                "email": "mine@example.com", "role": "owner"
            } }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "action.not_allowed");

    // Inviting somebody to do the work is still theirs to do.
    let (status, body) = server
        .post(
            serde_json::json!({ "surfaceId": "", "action": "identity.invite", "context": {
                "email": "colleague@example.com", "role": "operator"
            } }),
            Some(&manager),
        )
        .await;
    assert_eq!(status, 200, "{body}");
}

/// A notice a leader writes (spec 037): to one person it reaches them
/// alone, to everybody it reaches every person here but its writer; its
/// words are the writer's, carried as text; staff cannot send one, and a
/// notice longer than a short paragraph is refused.
#[tokio::test]
async fn a_leader_writes_a_notice_to_one_person_or_to_everybody() {
    let server = ready().await;
    let owner = server.owner().await;
    let manager = server.joins(Role::Manager).await;
    let staff = server.joins(Role::Staff).await;
    let operator = server.joins(Role::Operator).await;
    let write = |to: Option<&str>, text: &str| {
        serde_json::json!({ "surfaceId": "", "action": "notify.broadcast",
                            "context": { "to": to, "title": "Fire drill", "text": text } })
    };
    let notices = |token: String| {
        let server = &server;
        async move {
            let (status, page) = server.post(server.action("notify.all"), Some(&token)).await;
            assert_eq!(status, 200, "{page}");
            page["rows"]
                .as_array()
                .expect("rows")
                .iter()
                .filter(|row| row["code"] == "notify.broadcast")
                .cloned()
                .collect::<Vec<_>>()
        }
    };

    let (status, refused) = server.post(write(None, "At three"), Some(&staff)).await;
    assert_eq!(status, 403, "{refused}");
    let (status, refused) = server
        .post(write(None, &"x".repeat(501)), Some(&manager))
        .await;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(refused["code"], "notify.text_too_long");

    let (status, told) = server
        .post(
            write(Some("staff@example.com"), "<b>At three</b>"),
            Some(&manager),
        )
        .await;
    assert_eq!((status, told["told"].as_i64()), (200, Some(1)), "{told}");
    let got = notices(staff.clone()).await;
    assert_eq!(got.len(), 1);
    assert_eq!(
        got[0]["params"]["text"], "<b>At three</b>",
        "kept as it was written"
    );
    assert_eq!(got[0]["params"]["from"], "manager");
    // And in their Messages, with who wrote it (spec 075).
    let (status, messages) = server
        .post(server.action("notify.messages"), Some(&staff))
        .await;
    assert_eq!(status, 200, "{messages}");
    assert_eq!(messages["rows"][0]["id"], got[0]["id"], "{messages}");
    assert_eq!(messages["rows"][0]["sender"]["name"], "manager");
    assert!(
        notices(operator.clone()).await.is_empty(),
        "to one person alone"
    );

    let (status, told) = server
        .post(write(None, "Everybody out at three"), Some(&manager))
        .await;
    assert_eq!(status, 200, "{told}");
    assert_eq!(notices(operator).await.len(), 1);
    assert_eq!(notices(owner).await.len(), 1);
    assert!(notices(manager).await.is_empty(), "not to its writer");

    // The chain keeps that a notice was written, by whom: never to which
    // address or what it said (spec 080; spec 029, an account and never an
    // address).
    let handle = server.db.tenant(&server.tenant).await.expect("a handle");
    let mut response = handle
        .conn()
        .query("SELECT input FROM audit WHERE action = 'notify.broadcast'")
        .await
        .expect("the chain");
    let entries: Vec<serde_json::Value> = response.take(0).expect("entries");
    assert_eq!(entries.len(), 2, "{entries:?}");
    let text = serde_json::to_string(&entries).expect("text");
    for said in [
        "staff@example.com",
        "Fire drill",
        "At three",
        "Everybody out",
    ] {
        assert!(!text.contains(said), "{said} in the chain: {text}");
    }
}

/// A department's screen shows the department, corrected in place, with
/// its head and its people hung in it by `employees` (spec 009). An owner
/// names the head and opens a person's card from the list; a member of
/// staff reads who heads it and who is in it, and nothing on it is a thing
/// for them to change or to open.
#[tokio::test]
async fn a_department_names_its_head_and_lists_its_people() {
    let server = ready().await;
    let owner = server.owner().await;
    let act = |token: &str, action: &str, context: serde_json::Value| {
        let token = token.to_string();
        let action = action.to_string();
        let server = &server;
        async move {
            let (status, body) = server
                .post(
                    serde_json::json!({ "surfaceId": "", "action": action, "context": context }),
                    Some(&token),
                )
                .await;
            assert_eq!(status, 200, "{action}: {body}");
            body
        }
    };
    let quality = act(
        &owner,
        "departments.create",
        serde_json::json!({ "code": "QC", "name": "Quality" }),
    )
    .await;
    let ayla = act(
        &owner,
        "employees.create",
        serde_json::json!({ "name": "Ayla", "department": "QC" }),
    )
    .await;
    act(
        &owner,
        "employees.create",
        serde_json::json!({ "name": "Burak", "department": "QC" }),
    )
    .await;
    act(
        &owner,
        "employees.create",
        serde_json::json!({ "name": "Cem" }),
    )
    .await;
    act(
        &owner,
        "employees.name_head",
        serde_json::json!({ "id": quality["id"], "head": ayla["id"] }),
    )
    .await;

    let open = |token: &str| {
        act(
            token,
            "screen:departments.department",
            serde_json::json!({ "id": quality["id"] }),
        )
    };
    let find = |screen: &serde_json::Value, id: &str| {
        screen[1]["updateComponents"]["components"]
            .as_array()
            .expect("components")
            .iter()
            .find(|component| component["id"] == id)
            .cloned()
            .unwrap_or(serde_json::Value::Null)
    };
    let fill = |id: &str| xlarge_catalog::surface::fill_id("employees.department_people", id);

    let screen = open(&owner).await;
    let data = &screen[2]["updateDataModel"]["value"];
    assert_eq!(data["head"]["headName"], "Ayla", "{data}");
    let people: Vec<&str> = data["people"]
        .as_array()
        .expect("people")
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(people, ["Ayla", "Burak"], "Cem is in no department");
    assert_eq!(find(&screen, "details")["update"], "departments.update");
    assert_eq!(
        find(&screen, &fill("people"))["rowAction"],
        "screen:employees.card"
    );
    assert!(
        !find(&screen, &fill("name_head")).is_null(),
        "the owner names the head"
    );

    let staff = server.joins(Role::Staff).await;
    let screen = open(&staff).await;
    let data = &screen[2]["updateDataModel"]["value"];
    assert_eq!(data["head"]["headName"], "Ayla");
    assert_eq!(data["people"].as_array().map(Vec::len), Some(2));
    assert!(
        find(&screen, "details").get("update").is_none(),
        "a member of staff reads the department and corrects nothing"
    );
    assert!(find(&screen, &fill("name_head")).is_null());
    assert!(
        find(&screen, &fill("people")).get("rowAction").is_none(),
        "a member of staff cannot open a card, so a person is not a row to click"
    );
    assert!(
        data.get("employees.available").is_none(),
        "no picker is filled for a form that is not there"
    );
}
