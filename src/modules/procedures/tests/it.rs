//! A procedure freezes when it is active, an execution copies that version,
//! and only somebody else may approve it (spec 107, decision 3).

use serde_json::{Value, json};
use xlarge_module_procedures::actions;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    operator: Ctx,
    manager: Ctx,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_procedures::migrate(&handle).await?;
    xlarge_module_procedures::seed(&handle).await?;
    let operator = signed_in(&db, &handle, "operator@example.com", Role::Operator).await?;
    let manager = signed_in(&db, &handle, "manager@example.com", Role::Manager).await?;
    Ok(World {
        handle,
        operator,
        manager,
    })
}

async fn signed_in(db: &Db, handle: &Handle, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn ask(ctx: &Ctx, name: &str, input: Value) -> Result<Value> {
    let action = actions::definitions()
        .into_iter()
        .find(|action| action.name == name)
        .expect(name);
    (action.handler)(ctx.clone(), input).await
}

fn steps_of(value: &Value) -> &Vec<Value> {
    value["steps"].as_array().expect("steps")
}

async fn open(world: &World) -> Result<Value> {
    ask(
        &world.operator,
        "procedures.open",
        json!({
            "code": "WEIGH",
            "name": "Weighing",
            "steps": "Weigh the sample | Weight\nRecord the temperature | Temperature"
        }),
    )
    .await
}

/// An active procedure takes no more steps. The next version is a draft with
/// the steps copied. An execution starts only from an active one and keeps
/// the version it started from.
#[tokio::test]
async fn an_active_procedure_freezes_and_an_execution_copies_its_version() -> Result<()> {
    let world = ready().await?;
    let opened = open(&world).await?;
    assert_eq!(opened["state"], "draft");
    assert_eq!(opened["version"], 1);
    assert_eq!(steps_of(&opened).len(), 2);
    assert_eq!(steps_of(&opened)[0]["number"], 1);
    assert_eq!(steps_of(&opened)[0]["instruction"], "Weigh the sample");
    assert_eq!(steps_of(&opened)[1]["number"], 2);
    let id = opened["id"].as_str().expect("id").to_string();

    let again = ask(
        &world.operator,
        "procedures.open",
        json!({
            "code": "WEIGH",
            "name": "Again",
            "steps": "One | Check"
        }),
    )
    .await
    .expect_err("the code is taken");
    assert_eq!(again.code, "procedures.code_taken");

    let added = ask(
        &world.operator,
        "procedures.add_step",
        json!({
            "id": id,
            "instruction": "Sign the sheet",
            "check": "Signed"
        }),
    )
    .await?;
    assert_eq!(steps_of(&added).len(), 3);
    assert_eq!(steps_of(&added)[2]["number"], 3);

    let draft = ask(&world.operator, "procedures.start", json!({ "id": id }))
        .await
        .expect_err("a draft does not run");
    assert_eq!(draft.code, "procedures.not_active");

    let active = ask(&world.operator, "procedures.activate", json!({ "id": id })).await?;
    assert_eq!(active["state"], "active");

    let late = ask(
        &world.operator,
        "procedures.add_step",
        json!({ "id": id, "instruction": "Too late", "check": "No" }),
    )
    .await
    .expect_err("active takes no more steps");
    assert_eq!(late.code, "procedures.active");
    let written = world
        .handle
        .conn()
        .query(
            "CREATE procedure_step SET procedure = type::record('procedure', $id), \
             number = 9, instruction = 'Late', check_label = 'Late'",
        )
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from);
    assert_eq!(written.unwrap_err().code, "procedures.active");

    let started = ask(&world.operator, "procedures.start", json!({ "id": id })).await?;
    assert!(started["code"].as_str().expect("code").starts_with("EXE-"));
    assert_eq!(started["procedureCode"], "WEIGH");
    assert_eq!(started["procedureVersion"], 1);
    assert_eq!(started["state"], "in_progress");
    assert_eq!(steps_of(&started).len(), 3);
    assert_eq!(steps_of(&started)[0]["instruction"], "Weigh the sample");
    let execution = started["id"].as_str().expect("id").to_string();

    let revised = ask(&world.operator, "procedures.revise", json!({ "id": id })).await?;
    assert_eq!(revised["version"], 2);
    assert_eq!(revised["state"], "draft");
    assert_eq!(steps_of(&revised).len(), 3);
    let second = revised["id"].as_str().expect("id").to_string();
    let again = ask(&world.operator, "procedures.revise", json!({ "id": id }))
        .await
        .expect_err("a draft is already open");
    assert_eq!(again.code, "procedures.draft_open");

    let grown = ask(
        &world.operator,
        "procedures.add_step",
        json!({ "id": second, "instruction": "File it", "check": "Filed" }),
    )
    .await?;
    assert_eq!(steps_of(&grown).len(), 4);

    let still = ask(
        &world.operator,
        "procedures.execution",
        json!({ "id": execution }),
    )
    .await?;
    assert_eq!(steps_of(&still).len(), 3);
    assert_eq!(still["procedureVersion"], 1);

    let not_yet = ask(&world.operator, "procedures.start", json!({ "id": second }))
        .await
        .expect_err("the draft does not run");
    assert_eq!(not_yet.code, "procedures.not_active");
    ask(
        &world.operator,
        "procedures.activate",
        json!({ "id": second }),
    )
    .await?;
    let second_run = ask(&world.operator, "procedures.start", json!({ "id": second })).await?;
    assert_eq!(second_run["procedureVersion"], 2);
    assert_eq!(steps_of(&second_run).len(), 4);
    Ok(())
}

/// The operator records every check and completes. Review and approval are
/// somebody else. A recorded check cannot be rewritten.
async fn check_execution_action(world: &World, execution: &str, action: &str) -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/execution.toml"))
        .expect("valid screen");
    let button = screen
        .components
        .iter()
        .find(|c| c.id == action)
        .expect("screen control");
    let path = button.properties["when"].as_str().expect("visibility path");
    for (who, offered) in [(&world.operator, false), (&world.manager, true)] {
        let view = ask(who, "procedures.execution", json!({"id": execution})).await?;
        assert_eq!(
            json!({"execution": view}).pointer(path),
            Some(&json!(offered))
        );
    }

    Ok(())
}

#[tokio::test]
async fn an_execution_is_approved_by_somebody_else_and_a_check_is_kept() -> Result<()> {
    let world = ready().await?;
    let opened = open(&world).await?;
    let id = opened["id"].as_str().expect("id").to_string();
    ask(&world.operator, "procedures.activate", json!({ "id": id })).await?;
    let started = ask(&world.operator, "procedures.start", json!({ "id": id })).await?;
    let execution = started["id"].as_str().expect("id").to_string();

    let early = ask(
        &world.operator,
        "procedures.complete",
        json!({ "id": execution }),
    )
    .await
    .expect_err("a step is still open");
    assert_eq!(early.code, "procedures.unchecked");

    let not_theirs = ask(
        &world.manager,
        "procedures.record",
        json!({ "id": execution, "number": 1, "text": "10.2 g" }),
    )
    .await
    .expect_err("the manager did not start it");
    assert_eq!(not_theirs.code, "procedures.not_the_operator");

    ask(
        &world.operator,
        "procedures.record",
        json!({ "id": execution, "number": 1, "text": "10.2 g" }),
    )
    .await?;
    let twice = ask(
        &world.operator,
        "procedures.record",
        json!({ "id": execution, "number": 1, "text": "10.3 g" }),
    )
    .await
    .expect_err("the check is already there");
    assert_eq!(twice.code, "procedures.already_checked");
    let rewritten = world
        .handle
        .conn()
        .query(
            "UPDATE procedure_execution_step SET check_text = 'changed' \
             WHERE execution = type::record('procedure_execution', $id) AND number = 1",
        )
        .bind(("id", execution.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from);
    assert_eq!(rewritten.unwrap_err().code, "procedures.kept");

    ask(
        &world.operator,
        "procedures.record",
        json!({ "id": execution, "number": 2, "text": "21 °C" }),
    )
    .await?;
    let completed = ask(
        &world.operator,
        "procedures.complete",
        json!({ "id": execution }),
    )
    .await?;
    assert_eq!(completed["state"], "completed");
    check_execution_action(&world, &execution, "review").await?;

    let self_review = ask(
        &world.operator,
        "procedures.review",
        json!({ "id": execution }),
    )
    .await
    .expect_err("the operator cannot review");
    assert_eq!(self_review.code, "procedures.four_eyes");
    let forced = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('procedure_execution', $id) SET
                 state = 'reviewed', reviewed_by = operator
             WHERE state = 'completed'",
        )
        .bind(("id", execution.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from);
    assert_eq!(forced.unwrap_err().code, "procedures.four_eyes");

    let reviewed = ask(
        &world.manager,
        "procedures.review",
        json!({ "id": execution }),
    )
    .await?;
    assert_eq!(reviewed["state"], "reviewed");
    check_execution_action(&world, &execution, "approve").await?;

    let self_approve = ask(
        &world.operator,
        "procedures.approve",
        json!({ "id": execution }),
    )
    .await
    .expect_err("the operator cannot approve");
    assert_eq!(self_approve.code, "procedures.four_eyes");

    let approved = ask(
        &world.manager,
        "procedures.approve",
        json!({ "id": execution }),
    )
    .await?;
    assert_eq!(approved["state"], "approved");
    let kept = ask(
        &world.manager,
        "procedures.approve",
        json!({ "id": execution }),
    )
    .await
    .expect_err("it is already approved");
    assert_eq!(kept.code, "procedures.cannot_move");
    Ok(())
}
