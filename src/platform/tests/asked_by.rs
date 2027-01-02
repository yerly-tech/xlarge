//! Who asked for a write that waited for somebody's yes (`Ctx::asked_by`).
//!
//! The write runs as whoever said the last yes. What a module is told of the
//! people who asked is what the core's own records say, on every road a write
//! takes to a second person and as many questions deep as it goes.

use serde_json::{Value, json};
use xlarge_platform::approval::{self, Asking};
use xlarge_platform::audit::{self, Verdict};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::delegation::{self, Lending};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::manifest::AutomationDecl;
use xlarge_platform::registry::{
    ActionDef, ActionHandler, ActionKind, ActionResult, HookDef, HookResult, Registry, SubjectDef,
    When, calling,
};
use xlarge_platform::{automation, once, schema};

use crate::imports::{World, create_thing, import_actions, things};

// ───────────────────────────── the module ─────────────────────────────

fn def(name: &'static str, handler: ActionHandler) -> ActionDef {
    ActionDef {
        name,
        permission: "things.admin",
        kind: ActionKind::Write,
        confirm: false,
        script_safe: true,
        summary: "For a test",
        personal: &[],
        handler,
    }
}

/// Makes a thing, then calls the write its input names.
fn passes_on(ctx: Ctx, input: Value) -> ActionResult {
    Box::pin(async move {
        create_thing(
            ctx.clone(),
            json!({ "code": input["code"], "name": "Passes on" }),
        )
        .await?;
        let then = input["then"].as_str().unwrap_or_default().to_string();
        calling()
            .ok_or_else(|| AppError::internal("things.no_registry"))?
            .call(&ctx, &then, input["with"].clone())
            .await
    })
}

/// Asks for an approval of the module's own instead of making the thing. Its
/// effect, `things.post`, keeps `$asked_by` on the thing.
fn adjusts(ctx: Ctx, input: Value) -> ActionResult {
    Box::pin(async move {
        let asking = Asking {
            subject: "things.adjustment",
            transition: None,
            about: None,
            amount: None,
            action: "things.post",
            input: input.clone(),
        };
        let request = approval::ask_in(&ctx, asking, None).await?;
        Ok(approval::waiting_answer(&ctx, &request, json!({})))
    })
}

/// Meets a module that is read-only while the workspace says it is shut.
fn may_be_shut(ctx: Ctx, input: Value) -> ActionResult {
    Box::pin(async move {
        let mut found = ctx
            .handle()
            .conn()
            .query("RETURN record::exists(shut:now)")
            .await?;
        if found.take::<Option<bool>>(0)? == Some(true) {
            return Err(AppError::forbidden("entitlement.read_only"));
        }
        create_thing(ctx, input).await
    })
}

/// Says who it runs as and who asked; takes anything as its input.
fn notes(ctx: Ctx, _: Value) -> ActionResult {
    Box::pin(async move { seen(&ctx, "note").await.map(|()| json!({ "noted": true })) })
}

/// Never ends: whoever waits for it goes away first.
fn stalls(_: Ctx, _: Value) -> ActionResult {
    Box::pin(std::future::pending())
}

async fn seen(ctx: &Ctx, at: &str) -> Result<()> {
    ctx.handle()
        .conn()
        .query("CREATE seen SET at = $at, by = $by, asked = $asked")
        .bind(("at", at.to_string()))
        .bind(("by", ctx.principal().user.clone()))
        .bind(("asked", ctx.asked_by()))
        .await?
        .check()?;
    Ok(())
}

fn card(ctx: Ctx, _: Value) -> ActionResult {
    Box::pin(async move {
        ctx.handle()
            .conn()
            .query("CREATE card:one SET note = 'new', version = 1")
            .await?
            .check()?;
        Ok(json!({ "id": "one", "note": "new", "version": 1 }))
    })
}

/// Changes the card's note, as a rule's write does.
fn set_note(ctx: Ctx, input: Value) -> ActionResult {
    Box::pin(async move {
        ctx.handle()
            .conn()
            .query("UPDATE card:one SET note = $note, version += 1")
            .bind(("note", input["note"].as_str().map(str::to_string)))
            .await?
            .check()?;
        seen(&ctx, "rule").await?;
        Ok(input)
    })
}

fn on_guard(ctx: Ctx, _: Value, _: Option<Value>) -> HookResult {
    Box::pin(async move { seen(&ctx, "guard").await })
}
fn on_before(ctx: Ctx, _: Value, _: Option<Value>) -> HookResult {
    Box::pin(async move { seen(&ctx, "before").await })
}
fn on_after(ctx: Ctx, _: Value, _: Option<Value>) -> HookResult {
    Box::pin(async move { seen(&ctx, "after").await })
}

fn registry() -> Result<Registry> {
    let mut registry = Registry::new();
    registry.add(xlarge_platform::actions::definitions())?;
    registry.add(automation::definitions())?;
    registry.add(things())?;
    registry.add([
        def("things.passes_on", passes_on),
        def("things.adjust", adjusts),
        def("things.shut", may_be_shut),
        def("things.note", notes),
        def("things.stall", stalls),
        def("things.card", card),
        def("things.set_note", set_note),
    ])?;
    registry.about(
        &["things.card", "things.set_note"].map(|action| SubjectDef {
            action,
            kind: "card",
            id: "id",
        }),
    )?;
    registry.add(xlarge_platform::proposal::definitions())?;
    registry.add(approval::definitions(crate::approvals::effects()))?;
    registry.add(import_actions())?;
    registry.add_hooks(
        [
            ("things.on_guard", When::Guard, on_guard as _),
            ("things.on_before", When::Before, on_before as _),
            ("things.on_after", When::After, on_after as _),
        ]
        .map(|(name, when, handler)| HookDef {
            name,
            action: "things.create",
            when,
            summary: "Says who asked",
            handler,
        }),
    )?;
    registry.open_to_rules(
        "things",
        &[AutomationDecl {
            table: "card".into(),
            shared: Some("a test's".into()),
            writes: [("note".to_string(), "things.set_note".to_string())].into(),
            ..AutomationDecl::default()
        }],
    )?;
    Ok(registry)
}

// ───────────────────────────── the workspace ─────────────────────────────

/// A workspace with five who may decide, and the writes named put behind a
/// second person's yes.
async fn gated(writes: &[&str]) -> Result<World> {
    gated_on(Db::in_memory().await?, writes).await
}

async fn gated_on(db: Db, writes: &[&str]) -> Result<World> {
    let mut world = World::on(db, "acme").await?;
    world.registry = registry()?;
    for email in ["third@example.com", "fourth@example.com"] {
        identity::create_user(
            &world.handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role: Role::Manager,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    query(
        &world,
        "DEFINE TABLE seen SCHEMALESS; DEFINE TABLE shut SCHEMALESS;
         DEFINE TABLE card SCHEMALESS;
         CREATE approval_policy SET subject = 'things.adjustment', from_amount = 0dec,
             steps = ['manager']",
    )
    .await?;
    for write in writes {
        gate(&world, write).await?;
    }
    Ok(world)
}

async fn gate(world: &World, write: &str) -> Result<()> {
    query(
        world,
        &format!(
            "CREATE approval_policy SET subject = 'action:{write}', from_amount = 0dec,
                 steps = ['manager']"
        ),
    )
    .await
}

async fn query(world: &World, sql: &str) -> Result<()> {
    world.handle.conn().query(sql).await?.check()?;
    Ok(())
}

async fn read(world: &World, sql: &str) -> Result<Vec<Value>> {
    Ok(world.handle.conn().query(sql).await?.take(0)?)
}

/// These accounts as the tests name them: `manager` for manager@example.com.
async fn named(world: &World, ids: &Value) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for id in ids.as_array().expect("a list of accounts") {
        let id = id.as_str().expect("an id");
        names.push(match identity::get_by_id(&world.handle, id).await {
            Ok(user) => user.email.trim_end_matches("@example.com").to_string(),
            Err(_) => id.to_string(),
        });
    }
    Ok(names)
}

/// Who made the thing with this code, then who the write said asked for it.
async fn made(world: &World, code: &str) -> Result<Vec<String>> {
    let rows = read(
        world,
        "SELECT code, array::concat([record::id(created_by)], asked ?? ['nothing was said'])
             AS people FROM thing",
    )
    .await?;
    let row = rows
        .iter()
        .find(|row| row["code"] == code)
        .unwrap_or_else(|| panic!("no {code} in {rows:?}"));
    named(world, &row["people"]).await
}

/// The same of everything `seen` kept, sorted.
async fn all_seen(world: &World) -> Result<Vec<(String, Vec<String>)>> {
    let mut all = Vec::new();
    for row in read(
        world,
        "SELECT at, array::concat([by], asked) AS people FROM seen",
    )
    .await?
    {
        let at = row["at"].as_str().unwrap_or_default().to_string();
        all.push((at, named(world, &row["people"]).await?));
    }
    all.sort();
    Ok(all)
}

async fn call(world: &World, who: &Ctx, action: &str, input: Value) -> Result<Value> {
    world.registry.call(who, action, input).await
}

/// `who` says yes to what has waited for them longest.
async fn yes(world: &World, who: &str) -> Result<Value> {
    let who = world.as_(who).await?;
    yes_as(world, &who).await
}

async fn yes_as(world: &World, who: &Ctx) -> Result<Value> {
    let inbox = call(world, who, "approvals.inbox", json!({})).await?;
    let step = inbox["rows"][0]["id"].clone();
    assert!(step.is_string(), "nothing waits for them: {inbox}");
    let input = json!({ "step": step, "decision": "approved" });
    call(world, who, "approvals.decide", input).await
}

fn thing(code: &str) -> Value {
    json!({ "code": code, "name": "One" })
}

/// The entries of an action, each as who acted and who the chain says asked.
async fn chained(world: &World, action: &str) -> Result<Vec<Vec<String>>> {
    let mut all = Vec::new();
    for entry in audit::all(&world.handle).await? {
        if entry.action != action {
            continue;
        }
        let entry = serde_json::to_value(&entry).expect("an entry");
        let mut people = vec![entry["actor"].clone()];
        people.extend(entry["askedBy"].as_array().cloned().unwrap_or_default());
        all.push(named(world, &json!(people)).await?);
    }
    assert!(
        matches!(audit::verify(&world.handle).await?, Verdict::Whole { .. }),
        "the chain is whole"
    );
    Ok(all)
}

// ─────────────────────────────── the roads ───────────────────────────────

#[tokio::test]
async fn a_gated_write_and_all_it_calls_say_who_asked() -> Result<()> {
    let world = gated(&["things.passes_on"]).await?;
    let manager = world.as_("manager").await?;
    let input = json!({ "code": "outer", "then": "things.create", "with": thing("inner") });
    call(&world, &manager, "things.passes_on", input).await?;
    let decided = yes(&world, "second").await?;
    assert_eq!(decided["ran"], "done", "{decided}");
    assert_eq!(made(&world, "outer").await?, ["second", "manager"]);
    assert_eq!(made(&world, "inner").await?, ["second", "manager"]);
    let people = vec!["second".to_string(), "manager".to_string()];
    assert_eq!(
        all_seen(&world).await?,
        ["after", "before", "guard"].map(|at| (at.to_string(), people.clone()))
    );
    // The asking itself is nobody else's; the write and its own call name them.
    assert_eq!(
        chained(&world, "things.passes_on").await?,
        [vec!["manager".to_string()], people.clone()]
    );
    assert_eq!(chained(&world, "things.create").await?, [people]);
    Ok(())
}

#[tokio::test]
async fn a_proposal_names_whose_agent_asked() -> Result<()> {
    let world = gated(&[]).await?;
    let agent = world.as_("manager").await?.as_an_agent();
    let approve = async |who: &str, code: &str| {
        let asked = call(&world, &agent, "things.confirmed", thing(code)).await?;
        let who = world.as_(who).await?;
        let input = json!({ "proposal": asked["proposal"] });
        call(&world, &who, "agents.proposal_approve", input).await
    };
    assert_eq!(approve("second", "another").await?["ran"], "done");
    assert_eq!(made(&world, "another").await?, ["second", "manager"]);
    // One's own agent's: it runs as the one who asked, and nobody else did.
    assert_eq!(approve("manager", "own").await?["ran"], "done");
    assert_eq!(made(&world, "own").await?, ["manager"]);

    gate(&world, "things.confirmed").await?;
    assert_eq!(approve("second", "behind").await?["ran"], "waiting");
    yes(&world, "third").await?;
    assert_eq!(
        made(&world, "behind").await?,
        ["third", "manager", "second"]
    );
    Ok(())
}

#[tokio::test]
async fn a_card_an_assistant_made_names_who_pressed_it() -> Result<()> {
    let world = gated(&["things.create"]).await?;
    let manager = world.as_("manager").await?;
    let key = format!("review.{}.the.card", manager.now().timestamp());
    once::dispatch(
        &world.registry,
        &manager,
        "things.create",
        thing("card"),
        Some(&key),
    )
    .await?;
    yes(&world, "second").await?;
    assert_eq!(made(&world, "card").await?, ["second", "manager"]);
    Ok(())
}

/// An agent carrying on somebody's import may only propose each row: the
/// proposal keeps who started it.
#[tokio::test]
async fn a_row_an_agent_proposes_names_who_started_the_import() -> Result<()> {
    let world = gated(&[]).await?;
    let manager = world.as_("manager").await?;
    let file = world
        .upload(&manager, "one.csv", "code,name\none,One\n")
        .await?;
    let input = json!({ "file": file, "action": "things.confirmed" });
    let job = call(&world, &manager, "imports.start", input).await?;
    let agent = world.as_("third").await?.as_an_agent();
    world
        .commit(&agent, job["id"].as_str().expect("a job"))
        .await?;
    let second = world.as_("second").await?;
    let waiting = call(&world, &second, "agents.proposals", json!({})).await?;
    assert_eq!(
        chained(&world, "things.confirmed").await?,
        [["third", "manager"]]
    );
    let input = json!({ "proposal": waiting["proposals"][0]["id"] });
    call(&world, &second, "agents.proposal_approve", input).await?;
    assert_eq!(made(&world, "one").await?, ["second", "manager", "third"]);
    Ok(())
}

/// Starts a load of these codes as `who`, and answers with its job once it is
/// there: at once, or after `yes_from` said so.
async fn started(
    world: &World,
    who: &str,
    codes: &[&str],
    yes_from: Option<&str>,
) -> Result<String> {
    let who = world.as_(who).await?;
    let mut text = String::from("code,name\n");
    for code in codes {
        text.push_str(&format!("{code},One\n"));
    }
    let file = world.upload(&who, "things.csv", &text).await?;
    let input = json!({ "file": file, "action": "things.create" });
    call(world, &who, "imports.start", input).await?;
    if let Some(yes_from) = yes_from {
        assert_eq!(yes(world, yes_from).await?["ran"], "done");
    }
    let jobs = read(world, "SELECT VALUE record::id(id) FROM import_job").await?;
    Ok(jobs[0].as_str().expect("a job").to_string())
}

#[tokio::test]
async fn an_import_whose_start_waited_names_who_started_it() -> Result<()> {
    let world = gated(&["imports.start"]).await?;
    let job = started(&world, "manager", &["one"], Some("second")).await?;
    world.commit(&world.as_("second").await?, &job).await?;
    assert_eq!(made(&world, "one").await?, ["second", "manager"]);
    assert_eq!(
        chained(&world, "things.create").await?,
        [["second", "manager"]]
    );
    Ok(())
}

#[tokio::test]
async fn an_import_whose_load_waited_names_who_loads_it() -> Result<()> {
    let world = gated(&["imports.commit"]).await?;
    let job = started(&world, "manager", &["one"], None).await?;
    world.commit(&world.as_("manager").await?, &job).await?;
    yes(&world, "second").await?;
    assert_eq!(made(&world, "one").await?, ["second", "manager"]);
    Ok(())
}

#[tokio::test]
async fn an_import_that_waited_twice_names_everybody_who_asked() -> Result<()> {
    let world = gated(&["imports.start", "imports.commit"]).await?;
    let job = started(&world, "manager", &["one"], Some("second")).await?;
    world.commit(&world.as_("third").await?, &job).await?;
    yes(&world, "fourth").await?;
    assert_eq!(
        made(&world, "one").await?,
        ["fourth", "manager", "second", "third"]
    );
    Ok(())
}

#[tokio::test]
async fn an_import_whose_rows_wait_too_names_everybody_before_them() -> Result<()> {
    let world = gated(&["imports.start", "imports.commit", "things.create"]).await?;
    let job = started(&world, "manager", &["one"], Some("second")).await?;
    world.commit(&world.as_("third").await?, &job).await?;
    yes(&world, "fourth").await?;
    yes(&world, "owner").await?;
    assert_eq!(
        made(&world, "one").await?,
        ["owner", "manager", "second", "third", "fourth"]
    );
    Ok(())
}

/// Nobody had to say yes, and whoever started it still had a hand in it.
#[tokio::test]
async fn an_import_somebody_else_carries_on_names_who_started_it() -> Result<()> {
    let world = gated(&[]).await?;
    let job = started(&world, "manager", &["one", "two"], None).await?;
    let step = json!({ "id": job, "limit": 1 });
    call(&world, &world.as_("manager").await?, "imports.commit", step).await?;
    world.commit(&world.as_("second").await?, &job).await?;
    assert_eq!(made(&world, "one").await?, ["manager"]);
    assert_eq!(made(&world, "two").await?, ["second", "manager"]);
    Ok(())
}

#[tokio::test]
async fn an_import_carried_on_much_later_still_names_who_started_it() -> Result<()> {
    let at = |hour: u32| Clock::fixed(&format!("2026-09-19T{hour:02}:00:00Z")).expect("a clock");
    let db = Db::in_memory().await?.with_clock(at(10));
    let world = gated_on(db.clone(), &["imports.start"]).await?;
    let job = started(&world, "manager", &["one", "two"], Some("second")).await?;
    for hour in [10, 13] {
        let later = world
            .as_on(&db.clone().with_clock(at(hour)), "third")
            .await?;
        let step = json!({ "id": job, "limit": 1 });
        call(&world, &later, "imports.commit", step).await?;
    }
    for code in ["one", "two"] {
        assert_eq!(made(&world, code).await?, ["third", "manager", "second"]);
    }
    Ok(())
}

/// Whoever decides on authority they were lent is who the write runs as, and
/// whoever lent it asked for nothing.
#[tokio::test]
async fn a_yes_on_lent_authority_names_who_asked_and_not_the_lender() -> Result<()> {
    let world = gated(&[]).await?;
    let lender = world.as_("manager").await?;
    let today = lender.today().to_string();
    let lending = Lending {
        delegate: "operator@example.com".into(),
        starts_on: today.clone(),
        ends_on: today,
        reason: "On leave".into(),
    };
    delegation::lend(&lender, lending).await?;
    let asker = world.as_("second").await?;
    call(&world, &asker, "things.adjust", json!({ "code": "lent" })).await?;
    yes(&world, "operator").await?;
    assert_eq!(made(&world, "lent").await?, ["operator", "second"]);
    Ok(())
}

/// The approval a module puts on its own change, met by a write that had
/// waited already: the effect is told of both who asked.
#[tokio::test]
async fn an_effect_is_told_everybody_who_asked() -> Result<()> {
    let world = gated(&["things.adjust"]).await?;
    let manager = world.as_("manager").await?;
    call(&world, &manager, "things.adjust", json!({ "code": "deep" })).await?;
    assert_eq!(yes(&world, "second").await?["ran"], "waiting");
    yes(&world, "third").await?;
    assert_eq!(made(&world, "deep").await?, ["third", "manager", "second"]);
    // The effect has no entry but the decision's, so that one names them.
    let decisions = chained(&world, "approvals.decide").await?;
    assert_eq!(
        decisions,
        [vec!["second"], vec!["third", "manager", "second"]]
    );

    // Neither participant can decide while a third person can.
    call(&world, &manager, "things.adjust", json!({ "code": "back" })).await?;
    yes(&world, "second").await?;
    let second = world.as_("second").await?;
    let third = world.as_("third").await?;
    let inbox = call(&world, &third, "approvals.inbox", json!({})).await?;
    let first = call(
        &world,
        &manager,
        "approvals.decide",
        json!({"step":inbox["rows"][0]["id"],"decision":"approved"}),
    )
    .await
    .expect_err("first asker");
    assert_eq!(first.code, "approvals.asker_cannot_decide");
    let denied = call(
        &world,
        &second,
        "approvals.decide",
        json!({"step":inbox["rows"][0]["id"],"decision":"approved"}),
    )
    .await
    .expect_err("current asker");
    assert_eq!(denied.code, "approvals.asker_cannot_decide");
    // Once the other accounts are disabled the original asker is the
    // only eligible person. The direct requester still cannot sign.
    query(&world,"UPDATE app_user SET state='disabled', version += 1 WHERE email IN ['third@example.com','fourth@example.com'];
        UPDATE app_user SET locked_until=d'2099-01-01T00:00:00Z', version += 1 WHERE role='owner'").await?;
    assert_eq!(yes_as(&world, &manager).await?["onlyDecider"], true);
    assert_eq!(made(&world, "back").await?, ["manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn a_request_asked_again_keeps_everybody_who_asked() -> Result<()> {
    let world = gated(&["things.passes_on", "things.shut"]).await?;
    let manager = world.as_("manager").await?;
    query(&world, "CREATE shut:now").await?;
    let input = json!({ "code": "outer", "then": "things.shut", "with": thing("shut") });
    call(&world, &manager, "things.passes_on", input).await?;
    yes(&world, "second").await?;
    let met = yes(&world, "third").await?;
    assert_eq!(met["said"]["code"], "approvals.write_waits_for_module");
    query(&world, "DELETE shut:now").await?;
    yes(&world, "fourth").await?;
    assert_eq!(made(&world, "shut").await?, ["fourth", "manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn a_write_three_questions_deep_names_all_three() -> Result<()> {
    let world = gated(&["things.passes_on", "things.create"]).await?;
    let manager = world.as_("manager").await?;
    let inner = json!({ "code": "two", "then": "things.create", "with": thing("three") });
    let input = json!({ "code": "one", "then": "things.passes_on", "with": inner });
    // Making a thing is no call of its own here, so only the calls wait.
    call(&world, &manager, "things.passes_on", input).await?;
    yes(&world, "second").await?;
    yes(&world, "third").await?;
    yes(&world, "fourth").await?;
    assert_eq!(made(&world, "one").await?, ["second", "manager"]);
    assert_eq!(made(&world, "two").await?, ["third", "manager", "second"]);
    assert_eq!(
        made(&world, "three").await?,
        ["fourth", "manager", "second", "third"]
    );
    Ok(())
}

/// A script writes under its own name. Whoever ran it asked for what it does.
#[tokio::test]
async fn a_script_names_who_ran_it() -> Result<()> {
    let world = gated(&["things.create"]).await?;
    let manager = world.as_("manager").await?;
    let grants = ["things.create", "things.note"].map(String::from).to_vec();
    let script = manager.as_script("robot", grants);
    call(&world, &script, "things.create", thing("script")).await?;
    yes(&world, "second").await?;
    assert_eq!(made(&world, "script").await?, ["second", "manager"]);
    assert_eq!(
        chained(&world, "things.create").await?,
        [vec!["script:robot", "manager"], vec!["second", "manager"]]
    );
    query(&world, "DELETE seen").await?;
    call(&world, &script, "things.note", json!({})).await?;
    assert_eq!(all_seen(&world).await?[0].1, ["script:robot", "manager"]);
    Ok(())
}

/// A rule writes as its author. Whoever's write set it off, and whoever asked
/// for that write, had a hand in what the rule wrote.
#[tokio::test]
async fn a_rule_names_whose_write_set_it_off() -> Result<()> {
    let world = gated(&["things.card"]).await?;
    let author = world.as_("third").await?;
    let rule = json!({ "name": "New card", "model": "card", "when": "created",
        "actions": [{ "kind": "write", "field": "note", "value": "seen" }] });
    call(&world, &author, "automation.put", rule).await?;
    let manager = world.as_("manager").await?;
    call(&world, &manager, "things.card", json!({})).await?;
    yes(&world, "second").await?;
    assert_eq!(
        all_seen(&world).await?,
        [(
            "rule".to_string(),
            ["third", "manager", "second"].map(String::from).to_vec()
        )]
    );
    Ok(())
}

/// Rules set off by rules, past how deep one pass goes: the write that waits
/// for the next pass still says whose it was.
#[tokio::test]
async fn a_rule_left_for_the_next_pass_names_whose_write_set_it_off() -> Result<()> {
    waiting_rule(false).await
}

#[tokio::test]
async fn manual_pass_does_not_ask_for_waiting_writes() -> Result<()> {
    waiting_rule(true).await
}

async fn waiting_rule(manual: bool) -> Result<()> {
    let world = gated(&["things.card"]).await?;
    let author = world.as_("third").await?;
    for at in 0..10 {
        let (when, to) = match at {
            0 => ("created", Value::Null),
            _ => ("field", json!(format!("n{}", at - 1))),
        };
        let mut rule = json!({ "name": format!("Step {at}"), "model": "card", "when": when,
            "actions": [{ "kind": "write", "field": "note", "value": format!("n{at}") }] });
        if at > 0 {
            rule["field"] = "note".into();
            rule["to"] = to;
        }
        call(&world, &author, "automation.put", rule).await?;
    }
    let manager = world.as_("manager").await?;
    call(&world, &manager, "things.card", json!({})).await?;
    yes(&world, "second").await?;
    let left = read(&world, "SELECT VALUE asked_by FROM automation_wait").await?;
    assert!(!left.is_empty(), "nothing went past the depth");
    for people in &left {
        assert_eq!(named(&world, people).await?, ["manager", "second", "third"]);
    }
    // The pass finds the card as the last write it left did.
    query(
        &world,
        "DELETE seen; DELETE automation_run; UPDATE card:one SET note = 'n8'",
    )
    .await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let machine = if manual {
        world.as_("owner").await?
    } else {
        machine
    };
    call(&world, &machine, "automation.due", json!({})).await?;
    let all = all_seen(&world).await?;
    assert!(!all.is_empty(), "the pass ran no rule");
    for (_, people) in all {
        assert_eq!(people, ["third", "manager", "second"]);
    }
    Ok(())
}

// ────────────────────────────── only that write ──────────────────────────────

#[tokio::test]
async fn a_write_nobody_had_to_be_asked_about_names_nobody() -> Result<()> {
    let world = gated(&["things.create"]).await?;
    let (manager, second) = (world.as_("manager").await?, world.as_("second").await?);
    call(&world, &manager, "things.create", thing("asked")).await?;
    // By hand, by the same person, while the approved one runs, and after it.
    let (by_hand, decided) = tokio::join!(
        call(&world, &second, "things.copy", thing("by-hand")),
        yes(&world, "second"),
    );
    by_hand?;
    assert_eq!(decided?["ran"], "done");
    call(&world, &second, "things.copy", thing("after")).await?;
    assert_eq!(made(&world, "asked").await?, ["second", "manager"]);
    assert_eq!(made(&world, "by-hand").await?, ["second"]);
    assert_eq!(made(&world, "after").await?, ["second"]);
    assert_eq!(
        chained(&world, "things.copy").await?,
        [["second"], ["second"]]
    );
    Ok(())
}

#[tokio::test]
async fn two_equal_questions_answered_at_once_each_name_their_own() -> Result<()> {
    let world = gated(&["things.note"]).await?;
    for asker in ["manager", "third"] {
        // Nothing sent with a write says who asked for it.
        let claims = json!({ "askedBy": ["owner"], "asked_before": ["owner"], "asker": "owner" });
        call(&world, &world.as_(asker).await?, "things.note", claims).await?;
    }
    let steps = read(
        &world,
        "SELECT VALUE record::id(id) FROM approval_step ORDER BY id",
    )
    .await?;
    let (second, fourth) = (world.as_("second").await?, world.as_("fourth").await?);
    let decide = |who, step: &Value| {
        let input = json!({ "step": step, "decision": "approved" });
        call(&world, who, "approvals.decide", input)
    };
    let (one, two) = tokio::join!(decide(&second, &steps[0]), decide(&fourth, &steps[1]));
    assert_eq!(
        (&one?["ran"], &two?["ran"]),
        (&json!("done"), &json!("done"))
    );
    let said = all_seen(&world).await?;
    let people: Vec<_> = said.iter().map(|(_, people)| people.join(" ")).collect();
    assert_eq!(people, ["fourth third", "second manager"]);
    Ok(())
}

// ─────────────────────────── the record of it ───────────────────────────

/// An account deleted keeps its id and loses its name, in who asked as in the
/// request's own asker, and the write that waited still says which account.
#[tokio::test]
async fn a_deleted_account_is_shown_as_deleted_where_it_asked() -> Result<()> {
    let world = gated(&["things.adjust"]).await?;
    let manager = world.as_("manager").await?;
    let account = manager.principal().user.clone();
    call(&world, &manager, "things.adjust", json!({ "code": "gone" })).await?;
    yes(&world, "second").await?;
    identity::delete_account(&world.handle, &account).await?;
    let decided = yes(&world, "third").await?;
    assert_eq!(decided["outcome"], "approved", "{decided}");
    let rows = read(&world, "SELECT VALUE asked FROM thing").await?;
    assert_eq!(rows[0][0], json!(account));
    let asked = audit::Asked {
        action: Some("approvals.decide".into()),
        ..audit::Asked::default()
    };
    let page = xlarge_platform::page::Page::default();
    let read_back = audit::read_back(&world.handle, &asked, "UTC", &page).await?;
    let line = serde_json::to_value(&read_back.rows[0]).expect("a line");
    assert_eq!(
        line["askedBy"],
        json!([audit::DELETED_ACCOUNT, "second@example.com"]),
        "{line}"
    );
    Ok(())
}

/// A write cut off before it ended is in the chain as unfinished, and says
/// who asked for it as a finished one does.
#[tokio::test]
async fn a_write_cut_off_half_way_still_says_who_asked() -> Result<()> {
    let world = gated(&["things.stall"]).await?;
    let manager = world.as_("manager").await?;
    call(&world, &manager, "things.stall", json!({})).await?;
    let open = async || {
        let rows = read(
            &world,
            "SELECT VALUE asked_by FROM audit_open WHERE action = 'things.stall'",
        );
        rows.await.map(|rows| rows.len())
    };
    // Gone once the write has been let in, whenever that is.
    tokio::select! {
        ended = yes(&world, "second") => panic!("it does not end: {ended:?}"),
        () = async { while open().await.expect("a read") == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        } } => {}
    }
    let waited = std::time::Instant::now();
    while open().await? > 0 {
        assert!(
            waited.elapsed() < xlarge_platform::db::TEST_BUDGET,
            "still open"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(
        chained(&world, "things.stall").await?,
        [vec!["manager"], vec!["second", "manager"]]
    );
    Ok(())
}

/// A workspace from before the chain of askers was kept: what waited runs as
/// it did, with the asker the request has, and a second upgrade changes
/// nothing.
#[tokio::test]
async fn a_request_waiting_since_before_the_upgrade_names_its_own_asker() -> Result<()> {
    let world = gated(&["things.create"]).await?;
    let manager = world.as_("manager").await?;
    call(&world, &manager, "things.create", thing("old")).await?;
    let job = {
        query(
            &world,
            "UPDATE approval_policy SET subject = 'action:things.copy', version += 1
                 WHERE subject = 'action:things.create'",
        )
        .await?;
        started(&world, "manager", &["row"], None).await?
    };
    query(
        &world,
        "REMOVE FIELD asked_before ON approval_request; REMOVE FIELD asked_before ON proposal;
         REMOVE FIELD asked_before ON import_job; REMOVE FIELD asked_by ON audit;
         REMOVE FIELD asked_by ON audit_open; REMOVE FIELD asked_by ON automation_wait;",
    )
    .await?;
    let rows = || read(&world, "SELECT * FROM approval_request, import_job, audit");
    let before = rows().await?;
    for _ in 0..2 {
        world
            .handle
            .conn()
            .query(format!(
                "UPDATE type::record('{}', 'identity') SET version = 118, fingerprint = NONE",
                schema::VERSION_TABLE
            ))
            .await?
            .check()?;
        assert!(identity::migrate(&world.handle).await?);
        assert!(!identity::migrate(&world.handle).await?, "it is finished");
        assert_eq!(
            schema::current_version(&world.handle, "identity").await?,
            Some(identity::SCHEMA_VERSION)
        );
        assert_eq!(rows().await?, before, "no row is changed");
    }
    yes(&world, "second").await?;
    assert_eq!(made(&world, "old").await?, ["second", "manager"]);
    world.commit(&world.as_("third").await?, &job).await?;
    assert_eq!(made(&world, "row").await?, ["third", "manager"]);
    Ok(())
}

#[tokio::test]
async fn proposed_decision_has_one_list() -> Result<()> {
    let mut world = gated(&[]).await?;
    world.registry.add_hooks(
        [
            ("things.deciding", When::Guard, on_guard as _),
            ("things.decide_before", When::Before, on_before as _),
            ("things.decided", When::After, on_after as _),
        ]
        .map(|(name, when, handler)| HookDef {
            name,
            when,
            handler,
            action: "approvals.decide",
            summary: "Record the decision's askers",
        }),
    )?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.adjust",
        thing("value"),
    )
    .await?;
    proposed_yes(&world).await?;
    let expected = ["third", "manager", "second"].map(String::from).to_vec();
    assert_eq!(made(&world, "value").await?, expected);
    assert_eq!(
        all_seen(&world).await?,
        ["after", "before", "guard"].map(|at| (at.to_string(), expected.clone()))
    );
    assert_eq!(
        chained(&world, "approvals.decide").await?,
        [vec!["second".to_string()], expected]
    );
    Ok(())
}

async fn proposed_yes(world: &World) -> Result<()> {
    let agent = world.as_("second").await?.as_an_agent();
    let proposal = yes_as(world, &agent).await?;
    let third = world.as_("third").await?;
    let result = call(
        world,
        &third,
        "agents.proposal_approve",
        json!({"proposal":proposal["proposal"]}),
    )
    .await?;
    assert_eq!(result["ran"], "done", "{result}");
    Ok(())
}

#[tokio::test]
async fn stop_after_effect_before_entry() -> Result<()> {
    let mut world = gated(&[]).await?;
    world.registry.add_hooks([HookDef {
        name: "things.pause",
        action: "approvals.decide",
        when: When::After,
        summary: "Stop after commit",
        handler: |ctx, _, _| {
            Box::pin(async move {
                seen(&ctx, "committed").await?;
                std::future::pending().await
            })
        },
    }])?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.adjust",
        thing("cut"),
    )
    .await?;
    let wait = async |sql: &str| -> Result<()> {
        tokio::time::timeout(xlarge_platform::db::TEST_BUDGET, async {
            while read(&world, sql).await?.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            Ok(())
        })
        .await
        .expect("reached the expected point")
    };
    tokio::select! {
        ended=yes(&world,"second")=>panic!("should stall {ended:?}"),
        ready=wait("SELECT * FROM seen WHERE at = 'committed'")=>ready?,
    }
    assert_eq!(made(&world, "cut").await?, ["second", "manager"]);
    wait("SELECT * FROM audit WHERE action = 'approvals.decide'").await?;
    assert_eq!(
        chained(&world, "approvals.decide").await?,
        [["second", "manager"]]
    );
    Ok(())
}

#[tokio::test]
async fn subscriber_keeps_origin_through_a_later_drain() -> Result<()> {
    use xlarge_platform::event::{self, SubscriberDef};
    let mut world = gated(&["things.publish"]).await?;
    world.registry.add([def("things.publish", |ctx, _| {
        Box::pin(async move {
            event::publish(ctx.handle(), "things.sent", json!({})).await?;
            ctx.handle()
                .guarded(event::statement())
                .bind("event_name", "things.sent")
                .bind("event_payload", json!({}))
                .run()
                .await?;
            Ok(json!({}))
        })
    })])?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.publish",
        json!({}),
    )
    .await?;
    yes(&world, "second").await?;
    let third = world.as_("third").await?;
    let subscribers = [SubscriberDef {
        name: "things.listen",
        event: "things.sent",
        summary: "Observe delivery",
        handler: |ctx, _| Box::pin(async move { seen(&ctx, "subscriber").await }),
    }];
    let pass = event::drain(&third, third.handle(), &subscribers, "later").await?;
    assert_eq!(pass.delivered, 2);
    let seen = all_seen(&world).await?;
    assert_eq!(seen.len(), 2);
    for (_, people) in seen {
        assert_eq!(&people[1..], ["manager", "second"]);
    }
    // The original asker can drain it too. An old event has no origin.
    query(
        &world,
        "DELETE seen; CREATE _outbox SET name = 'things.sent', payload = {}",
    )
    .await?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.publish",
        json!({}),
    )
    .await?;
    yes(&world, "second").await?;
    let manager = world.as_("manager").await?;
    assert_eq!(
        event::drain(&manager, manager.handle(), &subscribers, "again")
            .await?
            .delivered,
        3
    );
    let people: Vec<_> = all_seen(&world)
        .await?
        .into_iter()
        .map(|(_, row)| row[1..].to_vec())
        .collect();
    assert_eq!(
        people,
        [vec![], vec!["manager", "second"], vec!["manager", "second"]]
    );
    Ok(())
}

#[tokio::test]
async fn gated_rule_keeps_setup_and_trigger() -> Result<()> {
    let world = gated(&["automation.put"]).await?;
    let rule = json!({ "name":"Gated", "model":"card", "when":"created",
        "actions":[{"kind":"write","field":"note","value":"set"}] });
    call(&world, &world.as_("manager").await?, "automation.put", rule).await?;
    assert_eq!(yes(&world, "second").await?["ran"], "done");
    call(&world, &world.as_("third").await?, "things.card", json!({})).await?;
    assert_eq!(
        chained(&world, "things.set_note").await?,
        [["second", "manager", "third"]]
    );
    Ok(())
}

#[tokio::test]
async fn manual_job_names_the_presser_once() -> Result<()> {
    use xlarge_platform::jobs::{self, NewJob, Schedule};
    let world = gated(&[]).await?;
    jobs::ensure(
        &world.handle,
        NewJob {
            key: "things.manual".into(),
            action: "things.note".into(),
            input: None,
            schedule: Schedule::Every,
            every_seconds: Some(60),
            at_hour: None,
            at_minute: None,
        },
        "UTC",
    )
    .await?;
    call(
        &world,
        &world.as_("owner").await?,
        "jobs.run_now",
        json!({"key":"things.manual"}),
    )
    .await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    jobs::tick(&machine, &world.registry, "UTC", "test").await?;
    query(
        &world,
        "UPDATE job SET next_run_at = time::now() WHERE key = 'things.manual'",
    )
    .await?;
    jobs::tick(&machine, &world.registry, "UTC", "test").await?;
    assert_eq!(
        chained(&world, "things.note").await?,
        [vec!["system", "owner"], vec!["system"]]
    );
    Ok(())
}

#[tokio::test]
async fn distinct_loader_and_starter_reach_a_proposed_decision() -> Result<()> {
    let world = gated(&["imports.commit"]).await?;
    let job = started(&world, "manager", &["row"], None).await?;
    world.commit(&world.as_("fourth").await?, &job).await?;
    proposed_yes(&world).await?;
    assert_eq!(
        made(&world, "row").await?,
        ["third", "manager", "fourth", "second"]
    );
    assert_eq!(
        chained(&world, "imports.commit")
            .await?
            .last()
            .expect("import audit entry"),
        &["third", "manager", "fourth", "second"]
    );
    Ok(())
}

#[tokio::test]
async fn bulk_effect_keeps_the_proposer() -> Result<()> {
    let mut world = gated(&[]).await?;
    world.registry.add([def("things.many", notes)])?;
    world.registry.acting_on_many(crate::approvals::effects());
    query(&world,"CREATE approval_policy SET subject = 'platform.bulk', from_amount = 2dec, steps = ['manager']").await?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.many",
        json!({"ids":["one","two"]}),
    )
    .await?;
    proposed_yes(&world).await?;
    assert_eq!(made(&world, "bulk").await?, ["third", "manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn an_import_does_not_reopen_ancestry_recovery() -> Result<()> {
    let world = gated(&["things.create"]).await?;
    let job = started(&world, "manager", &["one"], None).await?;
    world.commit(&world.as_("second").await?, &job).await?;
    // Make a read of the waiting row by the legacy decoder observable.
    // The live approval already carries its askers and needs no row link.
    query(
        &world,
        "DEFINE FIELD OVERWRITE field ON import_row COMPUTED { THROW 'unexpected ancestry scan' };",
    )
    .await?;
    identity::migrate(&world.handle).await?;
    yes(&world, "third").await?;
    assert_eq!(made(&world, "one").await?, ["third", "manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn interrupted_upgrade_recovers_request_and_job_parents() -> Result<()> {
    let world = gated(&["things.passes_on", "things.create", "imports.start"]).await?;
    let job = started(&world, "manager", &["row"], Some("second")).await?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.passes_on",
        json!({"code":"outer","then":"things.create","with":thing("inner")}),
    )
    .await?;
    yes(&world, "second").await?;
    // Only the links from a completed parent's written field survive on 118.
    query(&world,"DEFINE FIELD OVERWRITE asked_before ON approval_request TYPE option<array<record<app_user>>>;
        DEFINE FIELD OVERWRITE asked_before ON import_job TYPE option<array<record<app_user>>>;
        UPDATE approval_request SET asked_before = NONE WHERE state = 'pending';
        UPDATE import_job SET asked_before = NONE, ancestry_after = NONE;
        REMOVE FIELD asked_before ON approval_request; REMOVE FIELD asked_before ON import_job;
        UPDATE _schema_version:identity SET version = 118, fingerprint = NONE, backfill = NONE;").await?;
    // Stop after definitions, before the data pass.
    assert!(
        schema::apply(
            &world.handle,
            "identity",
            identity::SCHEMA_VERSION,
            identity::SCHEMA
        )
        .await?
    );
    for _ in 0..2 {
        identity::migrate(&world.handle).await?;
    }
    yes(&world, "third").await?;
    assert_eq!(made(&world, "inner").await?, ["third", "manager", "second"]);
    world.commit(&world.as_("third").await?, &job).await?;
    yes(&world, "fourth").await?;
    assert_eq!(
        made(&world, "row").await?,
        ["fourth", "manager", "second", "third"]
    );
    Ok(())
}

#[tokio::test]
async fn takeout_restores_old_and_new_entries() -> Result<()> {
    use xlarge_platform::tenant;
    let world = gated(&["things.create"]).await?;
    let manager = world.as_("manager").await?;
    query(
        &world,
        "REMOVE FIELD asked_by ON audit; REMOVE FIELD asked_by ON audit_open",
    )
    .await?;
    call(&world, &manager, "things.note", json!({})).await?;
    query(
        &world,
        "UPDATE _schema_version:identity SET version = 118, fingerprint = NONE",
    )
    .await?;
    identity::migrate(&world.handle).await?;
    let script = manager.as_script("robot", vec!["things.create".into()]);
    call(&world, &script, "things.create", thing("new")).await?;
    yes(&world, "second").await?;
    let export = tenant::export(&world.db, manager.files(), "acme").await?;
    let restored = tenant::import(&world.db, manager.files(), "again", "Again", &export).await?;
    let back = world.db.tenant(&restored.id()?).await?;
    assert!(matches!(audit::verify(&back).await?, Verdict::Whole { .. }));
    let entries = audit::all(&back).await?;
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0].asked_by, None);
    assert_eq!(entries[3].asked_by, Some(vec![manager.actor().to_string()]));
    assert_eq!(
        entries[3].hash,
        audit::head(&world.handle).await?.expect("audit head").hash
    );
    Ok(())
}

#[tokio::test]
async fn proposed_decision_survives_a_reask() -> Result<()> {
    let world = gated(&["things.shut"]).await?;
    query(&world, "CREATE shut:now").await?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.shut",
        thing("retry"),
    )
    .await?;
    proposed_yes(&world).await?;
    query(&world, "DELETE shut:now").await?;
    yes(&world, "fourth").await?;
    assert_eq!(
        made(&world, "retry").await?,
        ["fourth", "manager", "second"]
    );
    Ok(())
}

#[tokio::test]
async fn upgrade_follows_a_replaced_import_row_request() -> Result<()> {
    let mut world = gated(&["things.create"]).await?;
    let job = started(&world, "manager", &["row"], None).await?;
    world.commit(&world.as_("second").await?, &job).await?;
    query(&world, "DEFINE FIELD OVERWRITE asked_before ON approval_request TYPE option<array<record<app_user>>>;
        UPDATE approval_request SET asked_before = NONE WHERE state = 'pending';").await?;
    world.registry.add_hooks([HookDef {
        name: "things.closed",
        action: "things.create",
        when: When::Guard,
        summary: "The module is read-only",
        handler: |_, _, _| Box::pin(async { Err(AppError::forbidden("entitlement.read_only")) }),
    }])?;
    let met = yes(&world, "third").await?;
    assert_eq!(met["said"]["code"], "approvals.write_waits_for_module");
    world.registry = registry()?;
    // On 118 the row still points at the original, already decided request.
    query(
        &world,
        "UPDATE approval_request SET asked_before = NONE WHERE state = 'pending';
        REMOVE FIELD asked_before ON approval_request;
        UPDATE import_job SET ancestry_after = NONE;
        UPDATE _schema_version:identity SET version = 118, fingerprint = NONE, backfill = NONE;",
    )
    .await?;
    identity::migrate(&world.handle).await?;
    yes(&world, "fourth").await?;
    assert_eq!(made(&world, "row").await?, ["fourth", "manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn subscriber_approval_keeps_the_delivery_origin() -> Result<()> {
    use xlarge_platform::event::{self, SubscriberDef};
    let mut world = gated(&[]).await?;
    world.registry.add([def("things.publish", |ctx, _| {
        Box::pin(async move {
            event::publish(ctx.handle(), "things.sent", json!({})).await?;
            Ok(json!({}))
        })
    })])?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.publish",
        json!({}),
    )
    .await?;
    let third = world.as_("third").await?;
    let subscribers = [SubscriberDef {
        name: "things.listen",
        event: "things.sent",
        summary: "Ask the module for an approval on delivery",
        handler: |ctx, _| Box::pin(async move { adjusts(ctx, thing("sent")).await.map(|_| ()) }),
    }];
    let pass = event::drain(&third, third.handle(), &subscribers, "later").await?;
    assert_eq!(pass.delivered, 1);
    yes(&world, "fourth").await?;
    assert_eq!(made(&world, "sent").await?, ["fourth", "manager"]);
    Ok(())
}

#[tokio::test]
async fn an_event_origin_cannot_decide_even_with_the_step_id() -> Result<()> {
    use xlarge_platform::event::{self, SubscriberDef};
    let world = gated(&[]).await?;
    let manager = world.as_("manager").await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    event::publish(manager.handle(), "things.sent", json!({})).await?;
    let subscribers = [SubscriberDef {
        name: "things.ask",
        event: "things.sent",
        summary: "Ask after delivery",
        handler: |ctx, _| Box::pin(async move { adjusts(ctx, thing("sent")).await.map(|_| ()) }),
    }];
    let pass = event::drain(&machine, machine.handle(), &subscribers, "later").await?;
    assert_eq!(pass.delivered, 1);
    let other = world.as_("second").await?;
    let inbox = call(&world, &other, "approvals.inbox", json!({})).await?;
    let row = &inbox["rows"][0];
    {
        let decision = "approved";
        let error = call(
            &world,
            &manager,
            "approvals.decide",
            json!({"step":row["id"],"decision":decision}),
        )
        .await
        .expect_err("the person behind the event");
        assert_eq!(error.code, "approvals.asker_cannot_decide");
    }
    assert_eq!(
        approval::waiting_for(manager.handle(), manager.actor()).await?,
        1
    );
    assert_eq!(row["requestedBy"], manager.principal().email);
    yes_as(&world, &other).await?;
    assert_eq!(made(&world, "sent").await?, ["second", "manager"]);
    Ok(())
}

#[tokio::test]
async fn a_timer_has_no_requester_and_a_legacy_rule_has_missing_history() -> Result<()> {
    let world = gated(&["things.set_note"]).await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    adjusts(machine, thing("automatic")).await?;
    let viewer = world.as_("fourth").await?;
    let inbox = call(&world, &viewer, "approvals.inbox", json!({})).await?;
    assert_eq!(
        inbox["rows"][0]["requestedBy"],
        xlarge_platform::i18n::say(viewer.language(), "approvals.automatic", &[])
    );
    yes_as(&world, &viewer).await?;
    assert_eq!(made(&world, "automatic").await?, ["fourth"]);
    let author = world.as_("third").await?;
    call(
        &world,
        &author,
        "automation.put",
        json!({"name":"Old","model":"card","when":"created",
        "actions":[{"kind":"write","field":"note","value":"set"}]}),
    )
    .await?;
    query(&world, "DEFINE FIELD OVERWRITE asked_before ON automation_rule TYPE option<array<string>>; UPDATE automation_rule SET asked_before = NONE, version += 1").await?;
    call(
        &world,
        &world.as_("manager").await?,
        "things.card",
        json!({}),
    )
    .await?;
    let inbox = call(&world, &viewer, "approvals.inbox", json!({})).await?;
    let label = inbox["rows"][0]["label"].as_str().expect("waiting");
    assert!(
        label.contains(&author.principal().email)
            && label.contains(&xlarge_platform::i18n::say(
                viewer.language(),
                "approvals.unknown_origin",
                &[]
            )),
        "{label}"
    );
    Ok(())
}

#[tokio::test]
async fn an_upgrade_skips_rows_when_all_pending_requests_have_origins() -> Result<()> {
    let world = gated(&["things.create"]).await?;
    let job = started(&world, "manager", &["one"], None).await?;
    world.commit(&world.as_("second").await?, &job).await?;
    world
        .handle
        .conn()
        .query(
            "FOR $n IN 3..10003 {
        CREATE type::record('import_row', [$job, $n]) SET
            job = type::record('import_job', $job), n = $n, state = 'waiting' RETURN NONE;
    }",
        )
        .bind(("job", job))
        .await?
        .check()?;
    query(
        &world,
        "UPDATE _schema_version:identity SET upgrade_done = NONE;
        DEFINE FIELD OVERWRITE field ON import_row COMPUTED { THROW 'unexpected ancestry scan' }",
    )
    .await?;
    for _ in 0..2 {
        let start = std::time::Instant::now();
        identity::migrate(&world.handle).await?;
        eprintln!("identity migration with 10,001 rows: {:?}", start.elapsed());
    }
    Ok(())
}

#[tokio::test]
async fn a_sole_account_can_still_decide_for_a_machine() -> Result<()> {
    let world = gated(&[]).await?;
    let owner = world.as_("owner").await?;
    query(
        &world,
        "UPDATE app_user SET state = 'disabled', version += 1 WHERE role != 'owner'",
    )
    .await?;
    let script = owner.as_script("robot", vec![]);
    adjusts(script, thing("solo")).await?;
    yes_as(&world, &owner).await?;
    assert_eq!(made(&world, "solo").await?, ["owner"]);
    let err = adjusts(owner, thing("direct"))
        .await
        .expect_err("no independent person");
    assert_eq!(err.code, "approvals.nobody_could_decide_this");
    Ok(())
}

#[tokio::test]
async fn an_event_published_during_delivery_keeps_the_first_person() -> Result<()> {
    use xlarge_platform::event::{self, SubscriberDef};
    let world = gated(&[]).await?;
    let manager = world.as_("manager").await?;
    let third = world.as_("third").await?;
    event::publish(manager.handle(), "things.first", json!({})).await?;
    let subscribers = [
        SubscriberDef {
            name: "things.forward",
            event: "things.first",
            summary: "Publish again",
            handler: |ctx, _| {
                Box::pin(async move {
                    event::publish(ctx.handle(), "things.next", json!({}))
                        .await
                        .map(|_| ())
                })
            },
        },
        SubscriberDef {
            name: "things.next_ask",
            event: "things.next",
            summary: "Ask on the second event",
            handler: |ctx, _| {
                Box::pin(async move { adjusts(ctx, thing("next")).await.map(|_| ()) })
            },
        },
    ];
    for pass in ["first", "next"] {
        event::drain(&third, third.handle(), &subscribers, pass).await?;
    }
    let inbox = call(
        &world,
        &world.as_("second").await?,
        "approvals.inbox",
        json!({}),
    )
    .await?;
    assert_eq!(inbox["rows"][0]["requestedBy"], manager.principal().email);
    yes(&world, "second").await?;
    assert_eq!(made(&world, "next").await?, ["second", "manager"]);
    Ok(())
}

#[tokio::test]
async fn a_stopped_import_upgrade_resumes_after_the_last_complete_page() -> Result<()> {
    let world = gated(&[]).await?;
    let job = started(&world, "manager", &["one"], None).await?;
    let request = adjusts(world.as_("second").await?, thing("last")).await?;
    // The legacy row still points at the pending request. Interrupt the
    // last page, after the first 256 rows have been committed.
    world.handle.conn().query(
        "DEFINE FIELD OVERWRITE asked_before ON approval_request TYPE option<array<record<app_user>>>;
         UPDATE approval_request SET asked_before = NONE;
         UPDATE import_job SET ancestry_after = NONE;
         UPDATE _schema_version:identity SET upgrade_done = NONE;
         DEFINE EVENT stop_recovery ON approval_request WHEN $after.recovered_askers != NONE
             THEN { THROW 'interrupted' };
         OPTION IMPORT;
         FOR $n IN 3..260 {
             CREATE type::record('import_row', [$job, $n]) SET
                 job = type::record('import_job', $job), n = $n, state = 'unknown',
                 code = 'imports.waits_approval',
                 field = IF $n = 259 THEN $request ELSE 'old' END RETURN NONE;
         }"
    ).bind(("job",job)).bind(("request",request["request"].clone())).await?.check()?;
    let _interruption = identity::migrate(&world.handle)
        .await
        .expect_err("interrupted");
    assert_eq!(
        read(&world, "SELECT VALUE ancestry_after FROM import_job").await?,
        [json!(258)]
    );
    query(&world, "REMOVE EVENT stop_recovery ON approval_request").await?;
    for _ in 0..2 {
        identity::migrate(&world.handle).await?;
    }
    assert_eq!(
        read(&world, "SELECT VALUE ancestry_after FROM import_job").await?,
        [json!(-1)]
    );
    yes(&world, "third").await?;
    assert_eq!(made(&world, "last").await?, ["third", "manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn a_rule_author_can_decide_another_persons_trigger() -> Result<()> {
    let world = gated(&["things.set_note"]).await?;
    let author = world.as_("third").await?;
    call(
        &world,
        &author,
        "automation.put",
        json!({"name":"New card","model":"card","when":"created",
        "actions":[{"kind":"write","field":"note","value":"set"}]}),
    )
    .await?;
    let manager = world.as_("manager").await?;
    call(&world, &manager, "things.card", json!({})).await?;
    assert_eq!(
        approval::waiting_for(author.handle(), author.actor()).await?,
        1
    );
    assert_eq!(
        approval::waiting_for(manager.handle(), manager.actor()).await?,
        1
    );
    yes_as(&world, &author).await?;
    Ok(())
}

#[tokio::test]
async fn a_script_approver_can_decide_a_staff_trigger() -> Result<()> {
    let world = gated(&[]).await?;
    let owner = world.as_("owner").await?;
    query(
        &world,
        "UPDATE app_user SET state = 'disabled', version += 1 WHERE role = 'manager';
                  UPDATE app_user SET role = 'staff', version += 1 WHERE role = 'operator'",
    )
    .await?;
    let staff = world.as_("operator").await?;
    assert_eq!(staff.principal().role, Role::Staff);
    let script = staff.as_configured_script("receipt", vec![], vec![owner.actor().into()]);
    adjusts(script, thing("receipt")).await?;
    let inbox = call(&world, &owner, "approvals.inbox", json!({})).await?;
    let names = inbox["rows"][0]["requestedBy"]
        .as_str()
        .expect("owner can decide");
    assert!(names.contains(&owner.principal().email) && names.contains(&staff.principal().email));
    yes_as(&world, &owner).await?;
    assert_eq!(made(&world, "receipt").await?, ["owner", "operator"]);
    Ok(())
}

#[tokio::test]
async fn a_second_request_can_finish_when_only_the_original_asker_remains() -> Result<()> {
    let world = gated(&["things.adjust"]).await?;
    query(&world, "UPDATE app_user SET state = 'disabled', version += 1 WHERE email NOT IN ['owner@example.com','second@example.com']").await?;
    let owner = world.as_("owner").await?;
    call(&world, &owner, "things.adjust", thing("again")).await?;
    assert_eq!(yes(&world, "second").await?["ran"], "waiting");
    assert_eq!(yes_as(&world, &owner).await?["onlyDecider"], true);
    assert_eq!(made(&world, "again").await?, ["owner", "second"]);
    Ok(())
}

#[tokio::test]
async fn a_bulk_request_excludes_the_script_runner() -> Result<()> {
    let mut world = gated(&[]).await?;
    world.registry.add([def("things.many", notes)])?;
    world.registry.acting_on_many(crate::approvals::effects());
    query(&world,"CREATE approval_policy SET subject = 'platform.bulk', from_amount = 2dec, steps = ['manager']").await?;
    let manager = world.as_("manager").await?;
    let owner = world.as_("owner").await?;
    let script = manager.as_configured_script(
        "batch",
        vec!["things.many".into()],
        vec![owner.actor().into()],
    );
    call(&world, &script, "things.many", json!({"ids":["one","two"]})).await?;
    assert_eq!(
        approval::waiting_for(manager.handle(), manager.actor()).await?,
        1
    );
    yes_as(&world, &owner).await?;
    assert_eq!(made(&world, "bulk").await?, ["owner", "manager"]);
    Ok(())
}

#[tokio::test]
async fn accepting_an_agent_proposal_starts_the_gated_request() -> Result<()> {
    let world = gated(&["things.confirmed"]).await?;
    let manager = world.as_("manager").await?;
    let second = world.as_("second").await?;
    let proposal = call(
        &world,
        &manager.as_an_agent(),
        "things.confirmed",
        thing("agent"),
    )
    .await?;
    let result = call(
        &world,
        &second,
        "agents.proposal_approve",
        json!({"proposal":proposal["proposal"]}),
    )
    .await?;
    assert_eq!(result["ran"], "waiting");
    assert_eq!(
        approval::waiting_for(second.handle(), second.actor()).await?,
        0
    );
    assert_eq!(
        yes_as(&world, &manager).await.unwrap_err().code,
        "approvals.asker_cannot_decide"
    );
    yes(&world, "third").await?;
    assert_eq!(made(&world, "agent").await?, ["third", "manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn a_rule_author_stands_aside_on_own_and_unattended_runs() -> Result<()> {
    for unattended in [false, true] {
        let world = gated(&["things.set_note"]).await?;
        let author = world.as_("third").await?;
        call(
            &world,
            &author,
            "automation.put",
            json!({"name":"New card","model":"card","when":"created",
        "actions":[{"kind":"write","field":"note","value":"set"}]}),
        )
        .await?;
        let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
        let ctx = if unattended { &machine } else { &author };
        call(&world, ctx, "things.card", json!({})).await?;
        assert_eq!(
            approval::waiting_for(author.handle(), author.actor()).await?,
            1
        );
        yes(&world, "second").await?;
    }
    Ok(())
}

#[tokio::test]
async fn only_decider_is_recorded_on_card_and_decision() -> Result<()> {
    let world = gated(&[]).await?;
    let owner = world.as_("owner").await?;
    query(
        &world,
        "UPDATE app_user SET state = 'disabled', version += 1 WHERE role = 'manager'",
    )
    .await?;
    adjusts(owner.as_script("robot", vec![]), thing("one")).await?;
    let inbox = call(&world, &owner, "approvals.inbox", json!({})).await?;
    assert!(
        inbox["rows"][0]["label"]
            .as_str()
            .expect("card text")
            .contains("Only you")
    );
    assert_eq!(yes_as(&world, &owner).await?["onlyDecider"], true);
    let entries = audit::all(&world.handle).await?;
    let decision = entries
        .iter()
        .find(|e| e.action == "approvals.decide")
        .expect("decision");
    assert_eq!(
        decision.after.as_ref().expect("decision history")["onlyDecider"],
        true
    );
    assert_eq!(
        read(&world, "SELECT only_decider FROM approval_step").await?[0]["only_decider"],
        true
    );
    Ok(())
}

#[tokio::test]
async fn the_initiator_can_see_who_else_can_decide() -> Result<()> {
    let world = gated(&[]).await?;
    let manager = world.as_("manager").await?;
    let reply = adjusts(manager.as_script("robot", vec![]), thing("away")).await?;
    let card = call(
        &world,
        &manager,
        "approvals.request",
        json!({"id":reply["request"]}),
    )
    .await?;
    let label = card["label"].as_str().expect("card label");
    assert!(
        label.contains("second@example.com") && !label.contains("operator@example.com"),
        "{label}"
    );
    assert_eq!(
        approval::waiting_for(manager.handle(), manager.actor()).await?,
        1
    );
    Ok(())
}

#[tokio::test]
async fn a_legacy_machine_request_is_unknown_and_decidable() -> Result<()> {
    let world = gated(&[]).await?;
    query(&world,"FOR $actor IN ['system','script:old'] {
        LET $request = type::record('approval_request',$actor);
        CREATE $request SET subject='things.adjustment', action='things.post', requested_by=type::record('app_user',$actor), input={code:'old'};
        CREATE type::record('approval_step',$actor) SET request=$request, position=0, needs_role='manager'
    };").await?;
    query(
        &world,
        &format!(
            "UPDATE type::record('{}', 'identity') SET version = 121, fingerprint = NONE",
            schema::VERSION_TABLE
        ),
    )
    .await?;
    assert!(identity::migrate(&world.handle).await?);
    assert!(!identity::migrate(&world.handle).await?);
    let owner = world.as_("owner").await?;
    let inbox = call(&world, &owner, "approvals.inbox", json!({})).await?;
    let rows = inbox["rows"].as_array().expect("inbox rows");
    assert_eq!(rows.len(), 2);
    for row in rows {
        assert_eq!(row["requestedBy"], "Original requester unknown");
        call(
            &world,
            &owner,
            "approvals.decide",
            json!({"step":row["id"],"decision":"rejected"}),
        )
        .await?;
    }
    Ok(())
}

/// The recovery reads one job's rows from its cursor on, by the rows' own key:
/// never the other jobs' rows, and never through an index an existing
/// workspace would have to rebuild for it.
#[tokio::test]
async fn recovery_can_page_in_row_order_for_one_job_and_state() -> Result<()> {
    let page = "FROM import_row:[$job, $after]>..[$job, '']";
    assert!(include_str!("../src/identity/ancestry.rs").contains(page));
    let index = "DEFINE INDEX OVERWRITE import_row_state ON import_row FIELDS job, state;";
    for schema in [
        include_str!("../schema/tenant.surql"),
        include_str!("fixtures/tenant-schema-v115.surql"),
    ] {
        assert!(schema.contains(index));
    }
    let world = gated(&[]).await?;
    query(
        &world,
        "OPTION IMPORT; FOR $job IN ['a', 'b', 'c'] { FOR $n IN 1..12 {
             CREATE type::record('import_row', [$job, $n]) SET n = $n } }",
    )
    .await?;
    let rows: Vec<i64> = world
        .handle
        .conn()
        .query(format!("SELECT VALUE n {page} ORDER BY n LIMIT 256"))
        .bind(("job", "b"))
        .bind(("after", 2))
        .await?
        .take(0)?;
    assert_eq!(rows, (3..12).collect::<Vec<i64>>());
    let plan: Vec<Value> = world
        .handle
        .conn()
        .query(format!("SELECT n {page} ORDER BY n LIMIT 256 EXPLAIN"))
        .bind(("job", "b"))
        .bind(("after", 2))
        .await?
        .take(0)?;
    let plan = serde_json::json!(plan).to_string();
    assert!(plan.contains("RecordIdScan"), "{plan}");
    assert!(plan.contains("import_row:['b', 2]>..['b', '']"), "{plan}");
    Ok(())
}

#[test]
fn refusal_covers_an_indirect_trigger_too() {
    let say = |lang, key| xlarge_platform::i18n::say(lang, key, &[]);
    assert!(!say("en", "approvals.asker_cannot_decide").contains("You asked"));
    assert!(say("tr", "approvals.automatic").contains("talep"));
}

#[tokio::test]
async fn visitors_are_named_without_their_pass_or_subject() -> Result<()> {
    use xlarge_platform::event::{self, SubscriberDef};
    let world = gated(&[]).await?;
    let owner = world.as_("owner").await?;
    let (portal, _) = identity::open_portal_session(&world.handle, "customer:private").await?;
    let guest = identity::open_guest_pass(
        &world.handle,
        "table_session:private",
        chrono::Duration::hours(1),
    )
    .await?;
    for (token, name) in [
        (Some(portal), "Customer"),
        (Some(guest.token), "Guest"),
        (None, "A visitor of the website"),
    ] {
        let visitor = match token {
            Some(token) => Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await?,
            None => Ctx::stranger(&world.db, &Store::in_memory(), "acme").await?,
        };
        event::publish(visitor.handle(), "things.sent", json!({})).await?;
        let subscribers = [SubscriberDef {
            name: "things.visitor",
            event: "things.sent",
            summary: "Ask after delivery",
            handler: |ctx, _| {
                Box::pin(async move { adjusts(ctx, thing("visit")).await.map(|_| ()) })
            },
        }];
        let pass = event::drain(&owner, owner.handle(), &subscribers, "later").await?;
        assert_eq!(pass.delivered, 1);
        let inbox = call(&world, &owner, "approvals.inbox", json!({})).await?;
        let row = &inbox["rows"][0];
        assert_eq!(row["requestedBy"], name);
        assert!(!row.to_string().contains("private"));
        call(
            &world,
            &owner,
            "approvals.decide",
            json!({"step":row["id"],"decision":"rejected"}),
        )
        .await?;
    }
    Ok(())
}

/// The first name at each step presses yes. Every other name in that
/// list must have the same choice, and nobody else may have it.
#[tokio::test]
async fn every_accepted_request_has_a_path_to_completion() -> Result<()> {
    use xlarge_platform::event::{self, SubscriberDef};
    #[derive(Clone, Copy)]
    enum Source {
        Receipt,
        Direct,
        Rule(&'static str),
    }
    struct Case {
        people: &'static [&'static str],
        starter: &'static str,
        source: Source,
        lender: Option<&'static str>,
        limited: bool,
        unavailable: Option<&'static str>,
        roles: &'static [&'static str],
        choices: &'static [&'static [&'static str]],
    }
    let receipt = Case {
        people: &["manager", "owner"],
        starter: "manager",
        source: Source::Receipt,
        lender: None,
        limited: false,
        unavailable: None,
        roles: &["manager", "owner"],
        choices: &[&["manager"], &["owner"]],
    };
    for case in [
        Case {
            people: &["owner"],
            starter: "owner",
            roles: &["manager"],
            choices: &[&["owner"]],
            ..receipt
        },
        // Leaders cannot be narrowed. An operator may be limited to Stock.
        Case {
            people: &["operator", "owner"],
            starter: "owner",
            roles: &["operator"],
            choices: &[&["owner"]],
            limited: true,
            ..receipt
        },
        Case {
            starter: "owner",
            roles: &["manager"],
            choices: &[&["owner"]],
            unavailable: Some("state='invited', password_hash=NONE"),
            ..receipt
        },
        Case {
            starter: "owner",
            roles: &["manager"],
            choices: &[&["owner"]],
            unavailable: Some("locked_until=d'2099-01-01T00:00:00Z'"),
            ..receipt
        },
        Case {
            people: &["operator", "owner"],
            starter: "operator",
            roles: &["manager"],
            lender: Some("owner"),
            choices: &[&["owner"]],
            ..receipt
        },
        Case {
            people: &["owner", "manager", "second"],
            starter: "owner",
            roles: &["manager"],
            source: Source::Direct,
            choices: &[&["manager", "second"], &["second"]],
            ..receipt
        },
        Case {
            people: &["owner", "manager"],
            starter: "owner",
            roles: &["manager"],
            source: Source::Direct,
            choices: &[&["manager"], &["owner"]],
            ..receipt
        },
        Case {
            people: &["manager", "third", "owner", "second"],
            starter: "manager",
            roles: &["manager"],
            source: Source::Rule("third"),
            choices: &[&["third", "owner", "second"]],
            ..receipt
        },
        receipt,
    ] {
        let clock = Clock::fixed("2026-09-19T10:00:00Z").expect("fixed clock");
        let gates: &[&str] = match case.source {
            Source::Direct => &["things.adjust"],
            Source::Rule(_) => &["things.set_note"],
            Source::Receipt => &[],
        };
        let world = gated_on(Db::in_memory().await?.with_clock(clock), gates).await?;
        let emails: Vec<_> = case
            .people
            .iter()
            .map(|name| format!("{name}@example.com"))
            .collect();
        query(
            &world,
            &format!(
                "UPDATE app_user SET state='disabled', version += 1 WHERE email NOT IN {};
            UPDATE approval_policy SET version += 1, steps={} WHERE subject='things.adjustment'",
                json!(emails),
                json!(case.roles)
            ),
        )
        .await?;
        if case.limited {
            query(
                &world,
                "UPDATE app_user SET modules=['stock'], version += 1 WHERE role='operator'",
            )
            .await?;
        }
        if let Some(change) = case.unavailable {
            query(
                &world,
                &format!(
                    "UPDATE app_user SET {change}, version += 1 WHERE email='manager@example.com'"
                ),
            )
            .await?;
            let user = identity::get_user(&world.handle, "manager@example.com").await?;
            assert_eq!(approval::waiting_for(&world.handle, &user.id).await?, 0);
        }
        let mut people = Vec::new();
        for name in case.people {
            if *name == "manager" && case.unavailable.is_some() {
                continue;
            }
            people.push((*name, world.as_(name).await?));
        }
        let person = |name: &str| {
            &people
                .iter()
                .find(|(who, _)| *who == name)
                .expect("participant")
                .1
        };
        let starter = person(case.starter);
        if let Some(lender) = case.lender {
            world
                .handle
                .conn()
                .query(
                    "CREATE approval_delegation SET
                lender=type::record('app_user',$from), delegate=type::record('app_user',$to),
                starts_on='2026-01-01', ends_on='2099-01-01', starts_at=d'2026-01-01T00:00:00Z',
                ends_at=d'2099-01-02T00:00:00Z', reason='Leave'",
                )
                .bind(("from", person(lender).actor().to_string()))
                .bind(("to", starter.actor().to_string()))
                .await?
                .check()?;
        }
        match case.source {
            Source::Direct => {
                call(&world, starter, "things.adjust", thing("receipt")).await?;
            }
            Source::Rule(author) => {
                call(
                    &world,
                    person(author),
                    "automation.put",
                    json!({"name":"New card","model":"card","when":"created",
                    "actions":[{"kind":"write","field":"note","value":"set"}]}),
                )
                .await?;
                call(&world, starter, "things.card", json!({})).await?;
            }
            Source::Receipt => {
                event::publish(starter.handle(), "things.sent", json!({})).await?;
                let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
                let subscribers = [SubscriberDef {
                    name: "things.ask",
                    event: "things.sent",
                    summary: "Ask after delivery",
                    handler: |ctx, _| {
                        Box::pin(async move { adjusts(ctx, thing("receipt")).await.map(|_| ()) })
                    },
                }];
                assert_eq!(
                    event::drain(&machine, machine.handle(), &subscribers, "later")
                        .await?
                        .delivered,
                    1
                );
            }
        }
        for choices in case.choices {
            if case.unavailable.is_some() {
                let user = identity::get_user(&world.handle, "manager@example.com").await?;
                assert_eq!(approval::waiting_for(&world.handle, &user.id).await?, 0);
            }
            let mut allowed = Vec::new();
            for (name, ctx) in &people {
                let inbox = call(&world, ctx, "approvals.inbox", json!({})).await?;
                assert_eq!(
                    approval::waiting_for(ctx.handle(), ctx.actor()).await?,
                    inbox["rows"].as_array().expect("inbox rows").len()
                );
                if inbox["rows"][0]["canApprove"] == true {
                    allowed.push(*name);
                }
            }
            assert_eq!(allowed, *choices, "started by {}", case.starter);
            let who = person(choices[0]);
            let inbox = call(&world, who, "approvals.inbox", json!({})).await?;
            let row = &inbox["rows"][0];
            let card = call(&world, who, "approvals.request", json!({"id": row["id"]})).await?;
            refusal_button(&card, "approvals.decision.rejected");
            if let Some(lender) = case.lender {
                let refused = call(
                    &world,
                    starter,
                    "approvals.decide",
                    json!({"step":row["id"],"decision":"approved"}),
                )
                .await
                .expect_err("the starter cannot borrow a yes");
                assert_eq!(refused.code, "approvals.asker_cannot_decide");
                let raw = world.handle.conn().query("UPDATE type::record('approval_step',$step)
                    SET decided_by=type::record('app_user',$actor), on_behalf_of=type::record('app_user',$lender),
                        decision='approved', only_decider=true")
                    .bind(("step",row["id"].as_str().expect("step id").to_owned()))
                    .bind(("actor",starter.actor().to_string()))
                    .bind(("lender",person(lender).actor().to_string())).await?.check()
                    .expect_err("the event must ignore the signature being checked");
                assert_eq!(AppError::from(raw).code, "approvals.asker_cannot_decide");
            }
            let exception = choices[0] == case.starter;
            assert_eq!(
                row["label"]
                    .as_str()
                    .expect("step label")
                    .contains("Only you"),
                exception
            );
            assert_eq!(yes_as(&world, who).await?["onlyDecider"], exception);
        }
        assert!(
            read(
                &world,
                "SELECT id FROM approval_request WHERE state != 'approved'"
            )
            .await?
            .is_empty()
        );
        if !matches!(case.source, Source::Rule(_)) {
            assert_eq!(
                made(&world, "receipt").await?[0],
                case.choices.last().expect("last step")[0]
            );
        } else {
            assert_eq!(
                read(&world, "SELECT note FROM card").await?[0]["note"],
                "set"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn a_lone_owner_cannot_fill_two_steps() -> Result<()> {
    let world = gated(&[]).await?;
    query(
        &world,
        "UPDATE app_user SET state='disabled', version += 1 WHERE role != 'owner';
        UPDATE approval_policy SET version += 1, steps=['manager','owner']",
    )
    .await?;
    let owner = world.as_("owner").await?;
    let error = adjusts(owner.as_script("receipt", vec![]), thing("receipt"))
        .await
        .expect_err("needs two people");
    assert_eq!(error.code, "approvals.nobody_could_decide_this");
    assert!(
        read(&world, "SELECT id FROM approval_request")
            .await?
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn departure_cannot_trap_a_waiting_request() -> Result<()> {
    let world = gated(&[]).await?;
    query(&world, "UPDATE app_user SET state='disabled', version+=1 WHERE role='manager' AND email!='manager@example.com';
        UPDATE approval_policy SET steps=['manager','owner'], version+=1").await?;
    let operator = world.as_("operator").await?;
    let owner = world.as_("owner").await?;
    adjusts(operator, thing("left")).await?;
    query(
        &world,
        "UPDATE app_user SET state='disabled', version+=1 WHERE role='manager'",
    )
    .await?;
    assert_eq!(
        approval::waiting_for(owner.handle(), owner.actor()).await?,
        1
    );
    let page = call(&world, &owner, "approvals.inbox", json!({})).await?;
    let row = &page["rows"][0];
    let label = row["label"].as_str().expect("step label");
    assert!(
        label.contains("Manager") && label.contains("assign"),
        "{label}"
    );
    let decide = |decision| json!({"step":row["id"],"decision":decision});
    assert_eq!(
        call(&world, &owner, "approvals.decide", decide("approved"))
            .await
            .unwrap_err()
            .code,
        "approvals.not_senior_enough"
    );
    call(&world, &owner, "approvals.decide", decide("rejected")).await?;
    assert_eq!(
        read(&world, "SELECT state FROM approval_request").await?[0]["state"],
        "rejected"
    );
    Ok(())
}

#[tokio::test]
async fn trigger_can_refuse_without_the_required_role() -> Result<()> {
    let world = gated(&[]).await?;
    let operator = world.as_("operator").await?;
    adjusts(operator.as_script("receipt", vec![]), thing("stop")).await?;
    let page = call(&world, &operator, "approvals.inbox", json!({})).await?;
    let step = page["rows"][0]["id"].as_str().expect("may refuse");
    call(
        &world,
        &operator,
        "approvals.decide",
        json!({"step":step,"decision":"rejected"}),
    )
    .await?;
    assert_eq!(
        approval::waiting_for(operator.handle(), operator.actor()).await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn direct_asker_can_withdraw_from_the_request_card() -> Result<()> {
    let world = gated(&[]).await?;
    let operator = world.as_("operator").await?;
    let asked = adjusts(operator.clone(), thing("withdraw")).await?;
    let card = call(
        &world,
        &operator,
        "approvals.request",
        json!({"id":asked["request"]}),
    )
    .await?;
    let result = call(
        &world,
        &operator,
        "approvals.decide",
        json!({"step":card["id"],"decision":"rejected","reason":"Wrong quantity"}),
    )
    .await?;
    assert_eq!(result["outcome"], "rejected");
    let entries = audit::all(&world.handle).await?;
    assert_eq!(
        entries
            .last()
            .expect("decision entry")
            .input
            .as_ref()
            .expect("decision input")["reason"],
        "Wrong quantity"
    );
    assert_eq!(
        approval::pending_asked_by(operator.handle(), operator.actor()).await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn an_owner_can_finish_a_second_approval_in_a_company_of_two() -> Result<()> {
    let world = gated(&["things.adjust"]).await?;
    query(
        &world,
        "UPDATE app_user SET state='disabled',version+=1 WHERE role='manager'",
    )
    .await?;
    let operator = world.as_("operator").await?;
    approval::ask_in(
        &operator,
        Asking {
            subject: "action:things.adjust",
            action: "things.adjust",
            transition: None,
            about: None,
            amount: None,
            input: thing("twice"),
        },
        None,
    )
    .await?;
    assert_eq!(yes(&world, "owner").await?["ran"], "waiting");
    assert_eq!(yes(&world, "owner").await?["onlyDecider"], true);
    assert_eq!(made(&world, "twice").await?, ["owner", "operator"]);
    Ok(())
}

#[tokio::test]
async fn the_starter_cannot_sign_an_import_row() -> Result<()> {
    let world = gated(&["imports.start", "things.create"]).await?;
    let job = started(&world, "manager", &["one"], Some("second")).await?;
    world.commit(&world.as_("second").await?, &job).await?;
    assert_eq!(
        yes(&world, "manager").await.unwrap_err().code,
        "approvals.asker_cannot_decide"
    );
    yes(&world, "third").await?;
    assert_eq!(made(&world, "one").await?, ["third", "manager", "second"]);
    Ok(())
}

#[tokio::test]
async fn platform_work_is_open_even_when_limited_to_stock() -> Result<()> {
    let world = gated(&["imports.start"]).await?;
    query(&world,"UPDATE app_user SET modules=['stock'],version+=1 WHERE role='operator';
        UPDATE approval_policy SET steps=['operator'],version+=1 WHERE subject='action:imports.start'").await?;
    let installed: Vec<String> = world
        .handle
        .conn()
        .query("RETURN fn::platform_apps()")
        .await?
        .take(0)?;
    assert_eq!(installed, xlarge_platform::entitlement::PLATFORM);
    let manager = world.as_("manager").await?;
    let file = world
        .upload(&manager, "things.csv", "code,name\none,One\n")
        .await?;
    call(
        &world,
        &manager,
        "imports.start",
        json!({"file":file,"action":"things.create"}),
    )
    .await?;
    let operator = world.as_("operator").await?;
    assert!(operator.may_use("imports.start"));
    let answer = yes_as(&world, &operator).await?;
    assert_eq!(answer["outcome"], "approved");
    // The import itself still checks access to its target, outside Stock.
    assert_eq!(answer["ran"], "entitlement.not_for_this_person");
    assert!(read(&world, "SELECT id FROM import_job").await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn measure_waiting() -> Result<()> {
    let world = gated(&[]).await?;
    let owner = world.as_("owner").await?;
    query(&world,"LET $n = count(SELECT id FROM app_user);
    FOR $i IN $n..1000 { CREATE app_user SET email='person'+<string>$i+'@example.com', name='Test', state='active', role='manager' };
    LET $asker = (SELECT VALUE id FROM app_user WHERE role='operator')[0];
    FOR $i IN 0..1000 {
        LET $r = type::record('approval_request',<string>$i);
        CREATE $r SET subject='things.adjustment', action='things.post', input={}, requested_by=$asker;
        CREATE approval_step SET request=$r, position=0, needs_role='manager';
    }").await?;
    let now = std::time::Instant::now();
    assert_eq!(
        approval::waiting_for(owner.handle(), owner.actor()).await?,
        1000
    );
    eprintln!("count {:?}", now.elapsed());
    let now = std::time::Instant::now();
    let page = approval::inbox_page(
        owner.handle(),
        owner.actor(),
        &xlarge_platform::page::Page {
            limit: Some(20),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(page.rows.len(), 20);
    eprintln!("page {:?}", now.elapsed());
    Ok(())
}

#[tokio::test]
async fn one_people_read_per_inbox_or_count() -> Result<()> {
    let world = gated(&[]).await?;
    let owner = world.as_("owner").await?;
    let operator = world.as_("operator").await?;
    for code in ["a", "b", "c"] {
        adjusts(operator.clone(), thing(code)).await?;
    }
    // Instrument the actual function at the people SELECT, after preflight.
    let select = "LET $people = (SELECT id, fn::role_rank(role)";
    let (before, after) = identity::SCHEMA.split_once(select).expect("schema query");
    let start = before.rfind("DEFINE FUNCTION").expect("function start");
    let end = after.find("\n};").expect("function end");
    query(
        &world,
        &format!(
            "DEFINE TABLE roster_read SCHEMALESS; {} CREATE roster_read; {select}{}",
            &before[start..],
            &after[..end + 3]
        ),
    )
    .await?;
    assert_eq!(
        approval::waiting_for(owner.handle(), owner.actor()).await?,
        3
    );
    assert_eq!(read(&world, "SELECT id FROM roster_read").await?.len(), 1);
    let rows = approval::inbox_page(
        owner.handle(),
        owner.actor(),
        &xlarge_platform::page::Page::default(),
    )
    .await?;
    assert_eq!(rows.rows.len(), 3);
    assert_eq!(read(&world, "SELECT id FROM roster_read").await?.len(), 2);
    Ok(())
}

#[tokio::test]
async fn departure_before_or_after_the_first_yes_leaves_a_way_to_say_no() -> Result<()> {
    for signed in [false, true] {
        let world = gated(&[]).await?;
        query(&world, "UPDATE app_user SET state='disabled', version+=1 WHERE email NOT IN ['owner@example.com','manager@example.com'];
            UPDATE approval_policy SET steps=['operator','manager'], version+=1").await?;
        let owner = world.as_("owner").await?;
        let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
        let asked = adjusts(machine, thing("timer")).await?;
        if signed {
            assert_eq!(yes_as(&world, &owner).await?["outcome"], "waiting");
        }
        query(
            &world,
            "UPDATE app_user SET state='disabled', version+=1 WHERE role='manager'",
        )
        .await?;
        assert_eq!(
            approval::waiting_for(owner.handle(), owner.actor()).await?,
            1,
            "signed={signed}"
        );
        let card = call(
            &world,
            &owner,
            "approvals.request",
            json!({"id":asked["request"]}),
        )
        .await?;
        assert_eq!(card["canApprove"], false);
        refusal_button(&card, "approvals.decision.rejected");
        let result = call(
            &world,
            &owner,
            "approvals.decide",
            json!({"step":card["id"],"decision":"rejected"}),
        )
        .await?;
        assert_eq!(result["outcome"], "rejected");
    }
    Ok(())
}

#[tokio::test]
async fn staff_can_stop_their_own_requests() -> Result<()> {
    can_stop_own_requests("role='staff'").await
}

#[tokio::test]
async fn app_limits_do_not_prevent_stopping_own_requests() -> Result<()> {
    can_stop_own_requests("modules=['stock']").await
}

async fn can_stop_own_requests(change: &str) -> Result<()> {
    let world = gated(&[]).await?;
    query(
        &world,
        &format!("UPDATE app_user SET {change}, version+=1 WHERE role='operator'"),
    )
    .await?;
    let operator = world.as_("operator").await?;
    for (ctx, label) in [
        (operator.clone(), "approvals.action.withdraw"),
        (
            operator.as_script("receipt", vec![]),
            "approvals.decision.rejected",
        ),
    ] {
        let asked = adjusts(ctx, thing("stop")).await?;
        let card = call(
            &world,
            &operator,
            "approvals.request",
            json!({"id":asked["request"]}),
        )
        .await?;
        assert_eq!(card["canApprove"], false);
        refusal_button(&card, label);
        let result = call(
            &world,
            &operator,
            "approvals.decide",
            json!({"step":card["id"],"decision":"rejected"}),
        )
        .await?;
        assert_eq!(result["outcome"], "rejected");
    }
    Ok(())
}

fn refusal_button(card: &Value, label: &str) {
    let screen: toml::Value = toml::from_str(include_str!("../surfaces/approvals-request.toml"))
        .expect("request surface");
    let components = screen["components"].as_array().expect("components");
    let forms: Vec<_> = components
        .iter()
        .filter(|form| {
            form["type"].as_str() == Some("Form")
                && form["submit"].as_str() == Some("approvals.decide")
                && card[form["when"]
                    .as_str()
                    .expect("visibility condition")
                    .strip_prefix("/request/")
                    .expect("request path")]
                    == true
        })
        .collect();
    assert_eq!(forms.len(), 1, "{card}");
    let form = forms[0];
    assert_eq!(form["submit_label"].as_str(), Some(label));
    assert_eq!(form["context"]["step"].as_str(), Some("/request/id"));
    assert_eq!(form["context"]["decision"].as_str(), Some("rejected"));
    assert!(
        components
            .iter()
            .any(|field| field.get("parent") == form.get("id")
                && field["field"].as_str() == Some("reason"))
    );
}

#[tokio::test]
async fn the_request_card_offers_a_confirmed_no() -> Result<()> {
    let world = gated(&[]).await?;
    let operator = world.as_("operator").await?;
    let asked = adjusts(operator.clone(), thing("withdraw")).await?;
    for (person, label) in [
        ("operator", "approvals.action.withdraw"),
        ("manager", "approvals.decision.rejected"),
    ] {
        let who = world.as_(person).await?;
        let card = call(
            &world,
            &who,
            "approvals.request",
            json!({"id":asked["request"]}),
        )
        .await?;
        refusal_button(&card, label);
    }
    assert!(world.registry.get("approvals.decide")?.confirm);
    let screen: toml::Value = toml::from_str(include_str!("../surfaces/approvals-decide.toml"))
        .expect("decision surface");
    let decision = screen["components"]
        .as_array()
        .expect("components")
        .iter()
        .find(|field| field["id"].as_str() == Some("decision"))
        .expect("decision field");
    assert_ne!(
        decision.get("default").and_then(toml::Value::as_str),
        Some("approved")
    );
    Ok(())
}

#[tokio::test]
async fn an_own_proposal_stays_direct_after_the_other_person_leaves() -> Result<()> {
    let world = gated(&["things.confirmed"]).await?;
    let owner = world.as_("owner").await?;
    let proposal = call(
        &world,
        &owner.as_an_agent(),
        "things.confirmed",
        thing("alone"),
    )
    .await?;
    let result = call(
        &world,
        &owner,
        "agents.proposal_approve",
        json!({"proposal":proposal["proposal"]}),
    )
    .await?;
    assert_eq!(result["ran"], "waiting");
    let request = read(&world, "SELECT VALUE record::id(id) FROM approval_request").await?;
    query(
        &world,
        "UPDATE app_user SET state='disabled', version+=1 WHERE role!='owner'",
    )
    .await?;
    let card = call(
        &world,
        &owner,
        "approvals.request",
        json!({"id":request[0]}),
    )
    .await?;
    refusal_button(&card, "approvals.action.withdraw");
    let decide = |decision| json!({"step": card["id"], "decision":decision});
    assert_eq!(
        call(&world, &owner, "approvals.decide", decide("approved"))
            .await
            .unwrap_err()
            .code,
        "approvals.asker_cannot_decide"
    );
    assert_eq!(card["canApprove"], false);
    assert_eq!(
        call(&world, &owner, "approvals.decide", decide("rejected")).await?["outcome"],
        "rejected"
    );
    Ok(())
}
#[tokio::test]
async fn accepting_ones_own_agent_is_a_direct_request() -> Result<()> {
    let world = gated(&["things.confirmed"]).await?;
    let owner = world.as_("owner").await?;
    query(
        &world,
        "UPDATE app_user SET state='disabled', version+=1 WHERE role!='owner'",
    )
    .await?;
    let proposal = call(
        &world,
        &owner.as_an_agent(),
        "things.confirmed",
        thing("alone"),
    )
    .await?;
    let result = call(
        &world,
        &owner,
        "agents.proposal_approve",
        json!({"proposal":proposal["proposal"]}),
    )
    .await?;
    assert_eq!(result["ran"], "approvals.nobody_could_decide_this");
    assert_eq!(
        approval::waiting_for(owner.handle(), owner.actor()).await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn loading_ones_own_import_is_a_direct_request() -> Result<()> {
    let world = gated(&["things.create"]).await?;
    let owner = world.as_("owner").await?;
    query(
        &world,
        "UPDATE app_user SET state='disabled', version+=1 WHERE role!='owner'",
    )
    .await?;
    let job = started(&world, "owner", &["alone"], None).await?;
    let result = world.commit(&owner, &job).await?;
    assert_eq!(result["failed"], 1, "{result}");
    assert_eq!(
        approval::waiting_for(owner.handle(), owner.actor()).await?,
        0
    );
    Ok(())
}

#[tokio::test]
async fn my_requests_include_triggers_and_recent_outcomes() -> Result<()> {
    let world = gated(&[]).await?;
    let who = world.as_("operator").await?;
    let other = world.as_("manager").await?;
    let direct = adjusts(who.clone(), thing("mine")).await?;
    let automatic = adjusts(who.as_script("receipt", vec![]), thing("auto")).await?;
    let mine = async || call(&world, &who, "approvals.mine", json!({})).await;
    let first = mine().await?;
    assert_eq!(first["rows"].as_array().expect("requests").len(), 2);
    assert_eq!(first["rows"][0]["request"], automatic["request"]);
    assert_eq!(first["rows"][0]["needsRole"], "manager");
    assert_eq!(
        call(&world, &other, "approvals.mine", json!({})).await?["rows"],
        json!([])
    );
    let card = call(
        &world,
        &who,
        "approvals.request",
        json!({"id":first["rows"][0]["id"]}),
    )
    .await?;
    assert_eq!(card["canWithdraw"], true);
    call(
        &world,
        &who,
        "approvals.decide",
        json!({"step":card["id"],"decision":"rejected"}),
    )
    .await?;
    let page = mine().await?;
    assert_eq!(page["rows"][0]["request"], direct["request"]);
    assert_eq!(page["rows"][1]["state"], "withdrawn");
    let one = call(&world, &who, "approvals.mine", json!({"limit":1})).await?;
    assert_eq!(one["rows"][0], page["rows"][0]);
    let next = call(
        &world,
        &who,
        "approvals.mine",
        json!({"limit":1,"cursor":one["nextCursor"]}),
    )
    .await?;
    assert_eq!(next["rows"][0], page["rows"][1]);
    assert!(next["nextCursor"].is_null());
    let closed = call(
        &world,
        &who,
        "approvals.request",
        json!({"id":automatic["request"]}),
    )
    .await?;
    assert_eq!(closed["canWithdraw"], false);
    assert!(
        call(
            &world,
            &other,
            "approvals.request",
            json!({"id":automatic["request"]})
        )
        .await
        .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn refusal_reaches_the_asker_with_its_reason() -> Result<()> {
    let world = gated(&[]).await?;
    let who = world.as_("operator").await?;
    let other = world.as_("manager").await?;
    let asked = adjusts(who.clone(), thing("refuse")).await?;
    let card = call(
        &world,
        &who,
        "approvals.request",
        json!({"id":asked["request"]}),
    )
    .await?;
    call(
        &world,
        &other,
        "approvals.decide",
        json!({"step":card["id"],"decision":"rejected","reason":"Wrong quantity"}),
    )
    .await?;
    let reasons = read(
        &world,
        "SELECT VALUE reason FROM approval_step WHERE decision='rejected'",
    )
    .await?;
    assert_eq!(reasons, vec![json!("Wrong quantity")]);
    let notes = read(&world,"SELECT user, params.reason AS reason FROM notification WHERE code='approvals.notice.refused'").await?;
    assert_eq!(
        notes,
        vec![json!({"user": who.actor(), "reason":"Wrong quantity"})]
    );
    for row in [
        call(
            &world,
            &who,
            "approvals.request",
            json!({"id":asked["request"]}),
        )
        .await?,
        call(&world, &who, "approvals.mine", json!({})).await?["rows"][0].clone(),
    ] {
        assert_eq!(row["reason"], "Wrong quantity");
        assert_eq!(row["state"], "rejected");
    }
    query(&world, "CREATE company:south SET name = 'South'").await?;
    identity::add_company_member(&world.handle, "south", who.actor()).await?;
    let moved = world.as_("operator").await?;
    assert_eq!(moved.companies(), ["south"]);
    assert_eq!(
        call(&world, &moved, "approvals.mine", json!({})).await?["rows"],
        json!([])
    );
    assert!(
        call(
            &world,
            &moved,
            "approvals.request",
            json!({"id":asked["request"]})
        )
        .await
        .is_err()
    );
    let bell =
        xlarge_platform::notify::unread(moved.handle(), moved.actor(), Role::Operator).await?;
    assert!(
        !bell
            .iter()
            .any(|note| note.code == "approvals.notice.refused")
    );
    Ok(())
}

#[tokio::test]
async fn withdrawal_survives_a_first_signature() -> Result<()> {
    let world = gated(&[]).await?;
    query(&world,"UPDATE approval_policy SET version += 1, steps=['manager','owner'] WHERE subject='things.adjustment'").await?;
    let who = world.as_("operator").await?;
    let other = world.as_("manager").await?;
    let asked = adjusts(who.clone(), thing("older")).await?;
    let card = call(
        &world,
        &who,
        "approvals.request",
        json!({"id":asked["request"]}),
    )
    .await?;
    call(
        &world,
        &other,
        "approvals.decide",
        json!({"step":card["id"],"decision":"approved"}),
    )
    .await?;
    call(
        &world,
        &who,
        "approvals.decide",
        json!({"step":card["id"],"decision":"rejected"}),
    )
    .await?;
    assert_eq!(
        read(
            &world,
            "SELECT VALUE decision FROM approval_step ORDER BY position"
        )
        .await?,
        vec![json!("approved"), json!("rejected")]
    );
    let owner = world.as_("owner").await?;
    let mut received = read(
        &world,
        "SELECT VALUE user FROM notification WHERE code='approvals.notice.withdrawn'",
    )
    .await?;
    received.sort_by_key(Value::to_string);
    let mut expected = vec![json!(other.actor()), json!(owner.actor())];
    expected.sort_by_key(Value::to_string);
    assert_eq!(received, expected);
    Ok(())
}
