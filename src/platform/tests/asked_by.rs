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
    let inbox = call(world, &who, "approvals.inbox", json!({})).await?;
    let step = inbox["rows"][0]["id"].clone();
    assert!(step.is_string(), "nothing waits for them: {inbox}");
    let input = json!({ "step": step, "decision": "approved" });
    call(world, &who, "approvals.decide", input).await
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

    // The first asker says the last yes: it runs as them, and they are not
    // somebody else who asked.
    call(&world, &manager, "things.adjust", json!({ "code": "back" })).await?;
    yes(&world, "second").await?;
    yes(&world, "manager").await?;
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
    assert_eq!(
        made(&world, "script").await?,
        ["second", "manager", "script:robot"]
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
