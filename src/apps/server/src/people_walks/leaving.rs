//! A card and an account have independent closing dates.
use super::*;
use serde_json::{Value, json};

async fn call(server: &Fixture, token: &str, action: &str, context: Value) -> Value {
    let (status, body) = server
        .post(
            json!({"surfaceId": "", "action": action, "context": context}),
            Some(token),
        )
        .await;
    assert_eq!(status, 200, "{action}: {body}");
    body
}

async fn linked(server: &Fixture, owner: &str, name: &str) -> Value {
    let email = format!("{name}@example.com");
    server.joins_as(&email, Role::Staff).await;
    let handle = server.db.tenant(&server.tenant).await.unwrap();
    let account = identity::get_user(&handle, &email).await.unwrap();
    let card = call(server, owner, "employees.create", json!({"name": name})).await;
    call(
        server,
        owner,
        "employees.link_user",
        json!({
            "id": card["id"], "version": card["version"], "user": account.id
        }),
    )
    .await
}

async fn leave(server: &Fixture, owner: &str, card: &Value) {
    call(
        server,
        owner,
        "employees.leave",
        json!({
            "id": card["id"], "version": card["version"], "leftAt": "2026-01-01"
        }),
    )
    .await;
}

fn model(screen: &Value) -> &Value {
    &screen[2]["updateDataModel"]["value"]
}

async fn jobs() -> Fixture {
    let server = ready().await;
    xlarge_platform::entitlement::grant(&server.db, "acme", "work_orders", None, None)
        .await
        .unwrap();
    server
}

#[tokio::test]
async fn an_operator_assigns_work_without_seeing_why_somebody_is_missing() {
    let server = jobs().await;
    let owner = server.owner().await;
    let operator = server.joins(Role::Operator).await;
    let closed = linked(&server, &owner, "ada").await;
    let left = linked(&server, &owner, "bea").await;
    call(&server, &owner, "employees.create", json!({"name": "cara"})).await;
    linked(&server, &owner, "dora").await;
    let job = call(
        &server,
        &owner,
        "work_orders.create",
        json!({
            "title": "Check", "kind": "general", "person": closed["userEmail"]
        }),
    )
    .await;
    leave(&server, &owner, &left).await;
    call(
        &server,
        &owner,
        "identity.disable",
        json!({"email": closed["userEmail"]}),
    )
    .await;

    let saved = call(
        &server,
        &owner,
        "work_orders.update",
        json!({
            "id": job["id"], "version": job["version"], "title": "Check again"
        }),
    )
    .await;
    assert_eq!(saved["people"], job["people"]);
    assert!(saved["people"].to_string().contains("ada@example.com"));
    let directory = call(
        &server,
        &operator,
        "employees.directory",
        json!({"query":"ada"}),
    )
    .await;
    assert_eq!(directory["rows"][0]["name"], "ada");
    let screen = call(
        &server,
        &operator,
        "screen:equipment.request_form",
        json!({}),
    )
    .await;
    let field = screen[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "assignee")
        .unwrap();
    let source = field["from"].as_str().unwrap();
    let rows = &model(&screen)[source];
    assert_eq!(rows.as_array().unwrap().len(), 2, "{rows}");
    assert_eq!(rows[0]["name"], "cara");
    assert_eq!(rows[1]["name"], "dora");
    for row in rows.as_array().unwrap() {
        assert!(
            row.as_object()
                .unwrap()
                .keys()
                .all(|k| matches!(k.as_str(), "id" | "name"))
        );
    }
    let page = call(&server, &operator, source, json!({"limit":1})).await;
    assert_eq!(page["rows"][0]["name"], "cara");
    assert!(page["nextCursor"].is_string());
    for action in ["work_orders.people", "approvals.candidates"] {
        let accounts = call(&server, &operator, action, json!({})).await;
        assert!(!accounts.to_string().contains("ada@example.com"));
        assert!(!accounts.to_string().contains("bea@example.com"));
        assert!(accounts.to_string().contains("dora@example.com"));
    }
    let order = call(
        &server,
        &owner,
        "screen:work_orders.order",
        json!({"id":job["id"]}),
    )
    .await;
    assert_eq!(model(&order)["job"]["people"], job["people"]);
    let remove = order[1]["updateComponents"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "off_person")
        .unwrap();
    assert_eq!(remove["optionsAt"], json!({"@path": "/job/people"}));
    let inspectors = call(&server, &owner, "employees.with_account", json!({})).await;
    assert_eq!(inspectors["rows"], json!([rows[1]]));
}

#[tokio::test]
async fn assigning_and_lending_stop_at_the_company_wall() {
    let server = jobs().await;
    let owner = server.owner().await;
    let operator = server.joins(Role::Operator).await;
    let local = linked(&server, &owner, "local").await;
    let remote = linked(&server, &owner, "remote").await;
    let handle = server.db.tenant(&server.tenant).await.unwrap();
    let user = identity::get_user(&handle, "operator@example.com")
        .await
        .unwrap();
    identity::add_company(&handle, None, &user.id, &[], None, "branch", "Branch")
        .await
        .unwrap();
    for (company, card) in [("branch", &local), ("the", &remote)] {
        identity::add_company_member(&handle, company, card["user"].as_str().unwrap())
            .await
            .unwrap();
    }
    for action in [
        "approvals.candidates",
        "work_orders.people",
        "employees.available",
    ] {
        let result = call(&server, &operator, action, json!({})).await;
        let rows = result["rows"].as_array().unwrap();
        assert!(!result.to_string().contains("remote"), "{action}: {rows:?}");
        assert!(result.to_string().contains("local"), "{action}: {rows:?}");
        let searched = call(&server, &operator, action, json!({"query":"remote"})).await;
        assert_eq!(searched["rows"], json!([]));
    }
}

#[tokio::test]
async fn the_two_screens_point_to_the_half_still_open() {
    let server = ready().await;
    let owner = server.owner().await;
    let operator = server.joins(Role::Operator).await;
    let ada = linked(&server, &owner, "ada").await;
    let bea = linked(&server, &owner, "bea").await;
    leave(&server, &owner, &ada).await;
    call(
        &server,
        &owner,
        "identity.disable",
        json!({"email": bea["userEmail"]}),
    )
    .await;
    let card = call(
        &server,
        &owner,
        "screen:employees.card",
        json!({"id":ada["id"]}),
    )
    .await;
    assert_eq!(model(&card)["employee"]["openAccount"], ada["user"]);
    assert!(card.to_string().contains("screen:identity.person"));
    let person = call(
        &server,
        &owner,
        "screen:identity.person",
        json!({"id":bea["user"]}),
    )
    .await;
    assert_eq!(model(&person)["openCard"], bea["id"]);
    assert!(person.to_string().contains("screen:employees.card"));
    let other = call(
        &server,
        &operator,
        "screen:identity.person",
        json!({"id":bea["user"]}),
    )
    .await;
    assert!(model(&other).get("openCard").is_none());
    assert!(!other.to_string().contains("screen:employees.card"));
    let active = call(
        &server,
        &owner,
        "screen:identity.person",
        json!({"id":ada["user"]}),
    )
    .await;
    assert!(active.to_string().contains("identity.disable"));
    call(
        &server,
        &owner,
        "identity.disable",
        json!({"email":ada["userEmail"]}),
    )
    .await;
    let both = call(
        &server,
        &owner,
        "screen:employees.card",
        json!({"id":ada["id"]}),
    )
    .await;
    assert!(model(&both)["employee"].get("openAccount").is_none());
}

#[tokio::test]
async fn an_open_job_on_today_precludes_nothing_waiting() {
    let server = jobs().await;
    let owner = server.owner().await;
    let idle = server.joins(Role::Staff).await;
    let empty = call(&server, &idle, "screen:shell.dashboard", json!({})).await;
    assert_eq!(model(&empty)["metrics"]["nothingWaiting"], true);
    call(
        &server,
        &owner,
        "work_orders.create",
        json!({"title":"Inspect", "kind":"general"}),
    )
    .await;
    let screen = call(&server, &idle, "screen:shell.dashboard", json!({})).await;
    let data = model(&screen);
    assert_eq!(data["job_figures"]["live"], 1);
    for key in ["waitingForMe", "myPending", "myActivities"] {
        assert_eq!(data["metrics"][key], 0);
    }
    assert_eq!(data["metrics"]["nothingWaiting"], false);
    xlarge_platform::entitlement::revoke(&server.db, "acme", "work_orders")
        .await
        .unwrap();
    let hidden = call(&server, &idle, "screen:shell.dashboard", json!({})).await;
    assert!(model(&hidden).get("job_figures").is_none());
    assert_eq!(model(&hidden)["metrics"]["nothingWaiting"], true);
}

#[tokio::test]
async fn nobody_is_offered_to_close_their_own_account() {
    let server = ready().await;
    let owner = server.owner().await;
    let people = call(&server, &owner, "identity.list", json!({})).await;
    let me = people["rows"][0]["id"].clone();
    let own = call(&server, &owner, "screen:identity.person", json!({"id": me})).await;
    assert_eq!(model(&own)["person"]["id"], me);
    assert!(model(&own)["person"].get("mayDisable").is_none(), "{own}");
}

#[tokio::test]
async fn a_workspace_without_the_staff_module_still_picks_people() {
    let server =
        crate::walk_helpers::ready_with_modules(None, Some(&["work_orders".to_string()])).await;
    let owner = server.owner().await;
    server.joins(Role::Operator).await;
    for action in ["approvals.candidates", "work_orders.people"] {
        let people = call(&server, &owner, action, json!({})).await;
        assert!(
            people.to_string().contains("operator@example.com"),
            "{action}: {people}"
        );
    }
}
