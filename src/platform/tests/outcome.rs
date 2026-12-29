//! What is said of a write that waited for a second person's yes when nobody
//! knows whether it was made: its reply was lost, or the server stopped after
//! the decision. Never that it was refused, and never made twice.

use serde_json::{Value, json};
use xlarge_platform::context::Ctx;
use xlarge_platform::db;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::once;
use xlarge_platform::registry::{Became, Dispatched};

use crate::imports::World;

/// The decision's own transaction, once it says yes.
fn the_decision(body: &str) -> bool {
    body.contains("UPDATE type::record('approval_request', record::id($request)) SET")
        && body.contains("state = 'approved'")
}

async fn query(world: &World, sql: &str) -> Result<()> {
    let done = world.handle.conn().query(sql).await;
    done.and_then(|response| response.check())
        .map_err(AppError::from)
        .map(|_| ())
}

/// `things.create` waits for a second person's yes.
async fn gated() -> Result<(World, Ctx, Ctx)> {
    let world = World::new("acme").await?;
    query(
        &world,
        "CREATE approval_policy SET subject = 'action:things.create', from_amount = 0dec,
             steps = ['manager']",
    )
    .await?;
    let (manager, second) = (world.as_("manager").await?, world.as_("second").await?);
    Ok((world, manager, second))
}

async fn press(world: &World, asker: &Ctx, code: &str, name: &str) -> Result<Dispatched> {
    let input = json!({ "code": code, "name": name });
    once::dispatch(&world.registry, asker, "things.create", input, Some(code)).await
}

/// The one step waiting for `who`.
async fn step(world: &World, who: &Ctx) -> Result<Value> {
    let inbox = world
        .registry
        .call(who, "approvals.inbox", json!({}))
        .await?;
    Ok(inbox["rows"][0]["id"].clone())
}

async fn say_yes(world: &World, who: &Ctx, step: &Value) -> Result<Value> {
    let input = json!({ "step": step, "decision": "approved" });
    world.registry.call(who, "approvals.decide", input).await
}

#[tokio::test]
async fn an_approved_write_whose_reply_was_lost_is_not_told_as_refused() -> Result<()> {
    let (world, manager, second) = gated().await?;
    press(&world, &manager, "lost", "Reply lost").await?;
    let step_of_lost = step(&world, &second).await?;
    let decided = say_yes(&world, &second, &step_of_lost).await?;
    assert_eq!(decided["ran"], "db.outcome_unknown", "{decided}");
    assert_eq!(
        decided["said"]["code"], "approvals.write_unknown",
        "{decided}"
    );

    // Pressed again, by the approver and by the asker: it is not run again.
    let again = say_yes(&world, &second, &step_of_lost).await;
    assert_eq!(
        again.expect_err("decided").code,
        "approvals.already_resolved"
    );
    let told = press(&world, &manager, "lost", "Reply lost").await?;
    assert_eq!(told.became, Became::Unknown);
    assert_eq!(told.answer["unknown"], true, "{}", told.answer);
    assert_eq!(told.answer.get("refused"), None);
    assert_eq!(world.things().await?, ["lost"], "made, and made once");

    // One that failed for a known reason still says which.
    press(&world, &manager, "broke", "Break here").await?;
    let step_of_broke = step(&world, &second).await?;
    let decided = say_yes(&world, &second, &step_of_broke).await?;
    assert_eq!(decided["ran"], "things.broke", "{decided}");
    assert_eq!(decided["said"]["code"], "approvals.write_refused");
    let told = press(&world, &manager, "broke", "Break here").await?;
    assert_eq!(told.became, Became::Refused);
    Ok(())
}

/// The decision was made and the write never began. The decision stands, nobody
/// can start that write again, and the asker asks anew.
#[tokio::test]
async fn a_stop_between_the_yes_and_the_write_leaves_the_write_to_be_asked_for_again() -> Result<()>
{
    let (world, manager, second) = gated().await?;
    for (at, code) in ["dropped", "unheard"].into_iter().enumerate() {
        press(&world, &manager, code, "One").await?;
        let waiting = step(&world, &second).await?;
        let deciding = say_yes(&world, &second, &waiting);
        let told = if code == "dropped" {
            db::lost_after(the_decision, deciding)
                .await
                .and_then(|answer| answer)
        } else {
            db::reply_lost(the_decision, deciding).await
        };
        assert_eq!(told.expect_err("no answer").code, "db.outcome_unknown");
        let again = say_yes(&world, &second, &waiting).await;
        assert_eq!(
            again.expect_err("decided").code,
            "approvals.already_resolved"
        );
        assert_eq!(world.things().await?.len(), at, "the write has not run");

        // It may be running this moment, so it waits for a while yet.
        let told = press(&world, &manager, code, "One").await?;
        assert_eq!(told.became, Became::Waiting);
        query(
            &world,
            "REMOVE EVENT IF EXISTS approval_request_is_resolved_once ON approval_request;
             UPDATE approval_request SET resolved_at = time::now() - 2m
             WHERE state = 'approved' AND ran = NONE;",
        )
        .await?;
        let told = press(&world, &manager, code, "One").await?;
        assert_eq!(told.became, Became::Unknown);
        assert_eq!(world.things().await?.len(), at);

        // They looked, it is not there, and they ask again.
        let anew = format!("{code}-anew");
        press(&world, &manager, &anew, "One").await?;
        let waiting = step(&world, &second).await?;
        let decided = say_yes(&world, &second, &waiting).await?;
        assert_eq!(decided["ran"], "done", "{decided}");
        assert_eq!(world.things().await?.len(), at + 1);
        query(
            &world,
            "UPDATE approval_request SET ran = 'things.broke' WHERE ran = NONE",
        )
        .await?;
    }
    Ok(())
}

/// A row of a spreadsheet whose approved write nobody saw end is one nobody
/// knows of, in the counts, on the screen and in the file handed back.
#[tokio::test]
async fn an_approved_row_whose_reply_was_lost_is_not_told_as_not_approved() -> Result<()> {
    let (world, manager, second) = gated().await?;
    let file = world
        .upload(&manager, "one.csv", "code,name\nW-1,Reply lost\n")
        .await?;
    let input = json!({ "file": file, "action": "things.create", "partial": true });
    let started = world
        .registry
        .call(&manager, "imports.start", input)
        .await?;
    let id = started["id"].as_str().expect("a job").to_string();
    world.commit(&manager, &id).await?;
    let waiting = step(&world, &second).await?;
    say_yes(&world, &second, &waiting).await?;

    let job = world.commit(&manager, &id).await?;
    assert_eq!((&job["unknown"], &job["failed"]), (&json!(1), &json!(0)));
    let problems = world
        .registry
        .call(&manager, "imports.problems", json!({ "job": id }))
        .await?;
    let row = &problems["rows"][0];
    assert_eq!(row["state"], "unknown", "{problems}");
    assert_eq!(row["code"], "imports.not_confirmed", "{problems}");
    Ok(())
}

/// What an agent proposed is kept, and the database goes before anybody is
/// told: the agent is told that nobody knows, not that nothing was saved.
#[tokio::test]
async fn a_proposal_kept_as_the_database_went_is_not_told_as_unreachable() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let agent = manager.as_an_agent();
    let input = json!({ "code": "asked", "name": "One", "agentReason": "they asked" });
    let asking = world
        .registry
        .call(&agent, "things.confirmed", input.clone());
    let kept = |body: &str| body.contains("CREATE type::record('proposal'");
    let told = db::lost_after(kept, asking).await;
    assert_eq!(told.expect_err("no answer").code, "db.outcome_unknown");
    let ask = || {
        world
            .registry
            .call(&agent, "things.confirmed", input.clone())
    };
    let again = ask().await?;
    assert_eq!(ask().await?, again);
    let mut rows = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM proposal WHERE entry != NONE")
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = rows.take(0).map_err(AppError::from)?;
    assert_eq!(json!(ids), json!([again["proposal"]]));
    let waiting = world
        .registry
        .call(&manager, "agents.proposals", json!({}))
        .await?;
    assert_eq!(waiting["proposals"].as_array().unwrap().len(), 1);
    world
        .registry
        .call(
            &manager,
            "agents.proposal_reject",
            json!({"proposal":again["proposal"]}),
        )
        .await?;
    assert_ne!(ask().await?["proposal"], again["proposal"]);
    Ok(())
}

/// The same for what an agent proposed, once a person approved it.
#[tokio::test]
async fn an_approved_proposal_whose_reply_was_lost_is_not_told_as_refused() -> Result<()> {
    let world = World::new("acme").await?;
    let manager = world.as_("manager").await?;
    let input = json!({ "code": "asked", "name": "Reply lost", "agentReason": "they asked" });
    let asked = world
        .registry
        .call(&manager.as_an_agent(), "things.confirmed", input)
        .await?;
    let approve = || {
        let input = json!({ "proposal": asked["proposal"] });
        world
            .registry
            .call(&manager, "agents.proposal_approve", input)
    };
    let approved = approve().await?;
    assert_eq!(approved["ran"], "db.outcome_unknown", "{approved}");
    assert_eq!(approved["said"]["code"], "approvals.write_unknown");
    let again = approve().await.expect_err("decided");
    assert_eq!(again.code, "agents.proposal_decided");
    assert_eq!(world.things().await?, ["asked"], "made, and made once");
    Ok(())
}

#[tokio::test]
async fn an_approver_repeating_a_key_gets_the_first_outcome() -> Result<()> {
    let (world, manager, second) = gated().await?;
    for (code, name) in [
        ("lost", "Reply lost"),
        ("refused", "Break here"),
        ("saved", "One"),
    ] {
        press(&world, &manager, code, name).await?;
        let waiting = step(&world, &second).await?;
        let decide = || {
            once::dispatch(
                &world.registry,
                &second,
                "approvals.decide",
                json!({"step":waiting,"decision":"approved"}),
                Some(code),
            )
        };
        let first = decide().await?;
        let again = decide().await?;
        assert!(again.repeat);
        assert_eq!(again.answer["ran"], first.answer["ran"], "{}", again.answer);
        assert_eq!(again.answer["said"], first.answer["said"]);
        assert_eq!(again.answer["request"], first.answer["request"]);
    }
    assert_eq!(world.things().await?, ["lost", "saved"]);
    Ok(())
}
