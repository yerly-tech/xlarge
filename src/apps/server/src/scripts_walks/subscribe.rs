use super::*;

/// An approved script subscribed to stock.received writes a note once,
/// however often the outbox is drained. A script that writes what it
/// listens to stops at depth three.
#[tokio::test]
async fn a_subscription_runs_once_per_event_and_stops_at_depth() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let product = call(
        &fixture,
        &owner,
        "products.create",
        serde_json::json!({ "sku": "SCR-2", "name": "Received", "unit": "KG" }),
    )
    .await;
    let product_id = product["id"].as_str().expect("an id").to_string();

    let made = call(
        &fixture,
        &owner,
        "scripts.propose",
        serde_json::json!({
            "name": "On receipt",
            "text": r#"call("talk.write", #{ kind: "product", id: input.product, screen: "products.product", text: "got it" })"#,
            "grants": "talk.write",
        }),
    )
    .await;
    let id = made["id"].as_str().expect("id").to_string();
    let before_code = refused(
        &fixture,
        &owner,
        "scripts.run",
        serde_json::json!({ "id": id }),
    )
    .await;
    assert!(
        before_code.contains("scripts.not_approved"),
        "{before_code}"
    );

    call(
        &fixture,
        &owner,
        "scripts.approve",
        serde_json::json!({ "id": id, "digest": made["digest"] }),
    )
    .await;
    call(
        &fixture,
        &owner,
        "scripts.subscribe",
        serde_json::json!({ "id": id, "event": "stock.received" }),
    )
    .await;

    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    xlarge_platform::event::publish(
        &handle,
        "stock.received",
        serde_json::json!({ "product": product_id }),
    )
    .await
    .expect("an event");
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;

    let talk = call(
        &fixture,
        &owner,
        "talk.on",
        serde_json::json!({ "kind": "product", "id": product_id }),
    )
    .await;
    let body = format!("{talk}");
    let times = body.matches("got it").count();
    assert_eq!(times, 1, "{talk}");
}

/// A script subscribed to stock.received that itself receives stock stops
/// at depth three: three runs that finish, then one row that records the
/// refusal. A further drain does not add another.
#[tokio::test]
async fn a_script_that_writes_what_it_listens_to_stops_at_depth() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    call(
        &fixture,
        &owner,
        "products.create",
        serde_json::json!({ "sku": "SCR-3", "name": "Looped", "unit": "KG" }),
    )
    .await;

    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Receive again",
            "text": r#"call("stock.receive", #{ sku: "SCR-3", from: "SUPPLIER", to: "STOCK", qty: "1" })"#,
            "grants": "stock.receive",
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
    call(
        &fixture,
        &owner,
        "scripts.subscribe",
        serde_json::json!({ "id": id, "event": "stock.received" }),
    )
    .await;

    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    xlarge_platform::event::publish(
        &handle,
        "stock.received",
        serde_json::json!({ "sku": "SCR-3" }),
    )
    .await
    .expect("an event");
    for _ in 0..6 {
        call(&fixture, &owner, "events.drain", serde_json::json!({})).await;
    }

    let shown = call(
        &fixture,
        &owner,
        "scripts.script",
        serde_json::json!({ "id": id }),
    )
    .await;
    let runs = shown["runs"].as_array().expect("runs");
    let ok = runs.iter().filter(|run| run["ended"] == "ok").count();
    let depth = runs.iter().filter(|run| run["ended"] == "depth").count();
    assert_eq!(ok, 3, "{shown}");
    assert_eq!(depth, 1, "{shown}");
}

/// A claim written before the drain is the run. The script's note is not
/// written again, even though no `script_run` row exists yet.
#[tokio::test]
async fn a_claim_on_an_event_is_not_run_again() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let product = call(
        &fixture,
        &owner,
        "products.create",
        serde_json::json!({ "sku": "SCR-CLAIM", "name": "Claimed", "unit": "KG" }),
    )
    .await;
    let product_id = product["id"].as_str().expect("an id").to_string();
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Note unless claimed",
            "text": r#"call("talk.write", #{ kind: "product", id: input.product, screen: "products.product", text: "from the claim" })"#,
            "grants": "talk.write",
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
    call(
        &fixture,
        &owner,
        "scripts.subscribe",
        serde_json::json!({ "id": id, "event": "stock.received" }),
    )
    .await;

    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    let event_id = xlarge_platform::event::publish(
        &handle,
        "stock.received",
        serde_json::json!({ "product": product_id }),
    )
    .await
    .expect("an event");
    handle
        .conn()
        .query("CREATE type::record('script_claim', $id) SET script = $script, event = $event")
        .bind(("id", xlarge_platform::ids::new_id()))
        .bind(("script", id.clone()))
        .bind(("event", event_id))
        .await
        .expect("the claim")
        .check()
        .expect("the claim applied");
    call(&fixture, &owner, "events.drain", serde_json::json!({})).await;

    let talk = call(
        &fixture,
        &owner,
        "talk.on",
        serde_json::json!({ "kind": "product", "id": product_id }),
    )
    .await;
    let times = format!("{talk}").matches("from the claim").count();
    assert_eq!(times, 0, "{talk}");
}

/// A run that stops, and a claim left with no run, are both visible. The
/// claim is only "did not finish" once it is older than ten minutes.
#[tokio::test]
async fn a_lost_run_is_on_the_screen() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "Stops",
            "text": "throw \"no\"",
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
    let (_status, ran) = fixture
        .post(
            serde_json::json!({
                "surfaceId": "",
                "action": "scripts.run",
                "context": { "id": id },
            }),
            Some(&owner),
        )
        .await;
    let handle = fixture.db.tenant(&fixture.tenant).await.expect("handle");
    handle
        .conn()
        .query(
            "CREATE type::record('script_claim', $old) SET
                 script = $script, event = $old_event, at = time::now() - 11m;
             CREATE type::record('script_claim', $new) SET
                 script = $script, event = $new_event;",
        )
        .bind(("old", xlarge_platform::ids::new_id()))
        .bind(("new", xlarge_platform::ids::new_id()))
        .bind(("script", id.clone()))
        .bind(("old_event", xlarge_platform::ids::new_id()))
        .bind(("new_event", xlarge_platform::ids::new_id()))
        .await
        .expect("the claims")
        .check()
        .expect("the claims applied");
    let shown = call(
        &fixture,
        &owner,
        "scripts.script",
        serde_json::json!({ "id": id }),
    )
    .await;
    let runs = shown["runs"].as_array().expect("runs");
    assert!(
        runs.iter().any(|run| run["ended"] == "error"),
        "the stopped run is missing: {ran} {shown}"
    );
    assert_eq!(
        runs.iter()
            .filter(|run| run["ended"] == "unfinished")
            .count(),
        1,
        "an old claim with no run: {shown}"
    );
}

/// A subscription names an event this build raises. A dotted name nobody
/// raises is the same refusal as a name with no dot.
#[tokio::test]
async fn a_subscription_names_only_an_event_this_build_raises() {
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let made = call(
        &fixture,
        &owner,
        "scripts.create",
        serde_json::json!({
            "name": "On nothing",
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
    for event in ["not.an_event", "nope", "stock.issued"] {
        let code = refused(
            &fixture,
            &owner,
            "scripts.subscribe",
            serde_json::json!({ "id": id, "event": event }),
        )
        .await;
        assert!(code.contains("scripts.no_such_event"), "{event}: {code}");
    }
    call(
        &fixture,
        &owner,
        "scripts.subscribe",
        serde_json::json!({ "id": id, "event": "stock.received" }),
    )
    .await;
}

#[tokio::test]
async fn workspace_script_keeps_authors_and_event_origin() {
    use serde_json::json;
    use xlarge_platform::{audit, jobs};
    let fixture = ready().await;
    let owner = fixture.owner().await;
    let writer = fixture.joins_as("writer@example.com", Role::Owner).await;
    let drain = fixture.joins_as("drain@example.com", Role::Owner).await;
    let trigger = fixture.joins(Role::Manager).await;
    let approver = fixture
        .joins_as("approver@example.com", Role::Manager)
        .await;
    let made = call(&fixture,&writer,"scripts.create",json!({
        "name":"After receipt", "text":r#"call("products.create", #{ sku: input.sku + "-NEW", name: "Made", unit: "KG" })"#,
        "grants":"products.create"
    })).await;
    call(
        &fixture,
        &owner,
        "scripts.approve",
        json!({"id":made["id"],"digest":made["digest"]}),
    )
    .await;
    call(
        &fixture,
        &owner,
        "scripts.subscribe",
        json!({"id":made["id"],"event":"stock.received"}),
    )
    .await;
    call(
        &fixture,
        &owner,
        "products.create",
        json!({"sku":"SCR-4","name":"Received","unit":"KG"}),
    )
    .await;
    call(
        &fixture,
        &owner,
        "approvals.add_policy",
        json!({"subject":"action:stock.receive","firstStep":"manager"}),
    )
    .await;
    call(
        &fixture,
        &trigger,
        "stock.receive",
        json!({"sku":"SCR-4","from":"SUPPLIER","to":"STOCK","qty":"1"}),
    )
    .await;
    let inbox = call(&fixture, &approver, "approvals.inbox", json!({})).await;
    let decided = call(
        &fixture,
        &approver,
        "approvals.decide",
        json!({"step":inbox["rows"][0]["id"],"decision":"approved"}),
    )
    .await;
    assert_eq!(decided["ran"], "done", "{decided}");
    call(&fixture, &drain, "events.drain", json!({})).await;
    let machine = Ctx::system(&fixture.db, &fixture.files, "acme")
        .await
        .unwrap();
    jobs::ensure(
        machine.handle(),
        jobs::NewJob {
            key: "scripts.test".into(),
            action: "scripts.run".into(),
            input: Some(json!({"id":made["id"],"input":{"sku":"SCHEDULED"}})),
            schedule: jobs::Schedule::Manual,
            every_seconds: None,
            at_hour: None,
            at_minute: None,
        },
        "UTC",
    )
    .await
    .unwrap();
    jobs::run_now(machine.handle(), "scripts.test")
        .await
        .unwrap();
    jobs::tick(
        &machine,
        &crate::modules::registry().unwrap(),
        "UTC",
        "test",
    )
    .await
    .unwrap();
    let entries: Vec<_> = audit::all(machine.handle())
        .await
        .unwrap()
        .into_iter()
        .filter(|e| e.action == "products.create" && e.kind == "script")
        .collect();
    assert_eq!(entries.len(), 2);
    let id = async |token: &str| {
        Ctx::open(&fixture.db, &fixture.files, "acme", token)
            .await
            .unwrap()
            .actor()
            .to_string()
    };
    let setup = vec![id(&writer).await, id(&owner).await];
    let mut received = setup.clone();
    received.extend([id(&trigger).await, id(&approver).await]);
    assert_eq!(entries[0].asked_by, Some(received));
    assert_eq!(entries[1].asked_by, Some(setup));

    // A subscription from before version 120 still has an approved script.
    // Its missing requester must not erase the author or become the drainer.
    machine
        .handle()
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE asked_by ON script_subscription TYPE option<array<string>>;
         UPDATE script_subscription SET asked_by = NONE;",
        )
        .await
        .unwrap()
        .check()
        .unwrap();
    call(
        &fixture,
        &owner,
        "approvals.add_policy",
        json!({"subject":"action:products.create","firstStep":"manager"}),
    )
    .await;
    xlarge_platform::event::publish(machine.handle(), "stock.received", json!({"sku":"LEGACY"}))
        .await
        .unwrap();
    call(&fixture, &drain, "events.drain", json!({})).await;
    let inbox = call(&fixture, &approver, "approvals.inbox", json!({})).await;
    let label = inbox["rows"][0]["label"]
        .as_str()
        .expect("a pending script request");
    assert!(
        label.contains("writer@example.com") && !label.contains("drain@example.com"),
        "{label}"
    );
    assert!(
        ["tr", "en", "de"]
            .iter()
            .any(|lang| label.contains(&xlarge_platform::i18n::say(
                lang,
                "approvals.unknown_origin",
                &[]
            ))),
        "{label}"
    );
}
