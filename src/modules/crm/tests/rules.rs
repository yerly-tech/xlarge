//! Leads and the pipeline (spec 091): every rule with a test that tries to
//! break it. A won lead's quote, erasure and the website's form through its
//! door are walked in the server (`crm_walks.rs`).

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_crm::deals;
use xlarge_module_crm::merge;
use xlarge_module_crm::model::{
    At, DealFilter, DealRef, Inquiry, LeadFilter, LeadRow, Losing, MergePair, Moving, MovingDeal,
    NewActivity, NewDeal, NewPipeline, NewStage, NewTag, StageRobot, Winning,
};
use xlarge_module_crm::pipeline;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::manifest::Edition;
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
    seller: Ctx,
    token: String,
}

async fn finish_on_card(ctx: &Ctx, card: &str, id: &str, activity: &str) -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(match card {
        "lead" => include_str!("../surfaces/lead.toml"),
        _ => include_str!("../surfaces/deal.toml"),
    })
    .expect("screen");
    let control = |id: &str| {
        json!(
            &screen
                .components
                .iter()
                .find(|c| c.id == id)
                .expect("control")
                .properties
        )
    };
    let field = control("unfinished");
    let form = control("finish_activity");
    let action = |name: &str| {
        xlarge_module_crm::actions::definitions()
            .into_iter()
            .find(|a| a.name == name)
            .expect("action")
    };
    let read = action(&format!("crm.{card}"));
    let finish = action(form["submit"].as_str().expect("submit"));
    let mut sent = serde_json::Value::Null;
    for after in [false, true] {
        let data = json!({(card):(read.handler)(ctx.clone(),json!({"id":id})).await?});
        let choices = data
            .pointer(field["options_at"].as_str().expect("choices"))
            .and_then(|v| v.as_array())
            .expect("list");
        assert_eq!(
            data.pointer(form["when"].as_str().expect("visibility path"))
                .is_some(),
            !choices.is_empty()
        );
        let choice = choices.iter().find(|v| v["id"] == activity);
        if after {
            assert!(choice.is_none());
            assert_eq!(
                (finish.handler)(ctx.clone(), sent.clone())
                    .await
                    .expect_err("old version")
                    .code,
                "crm.stale"
            );
        } else {
            let picked =
                &choice.expect("unfinished activity")[field["value"].as_str().expect("selection")];
            sent = json!({"id":id,(field["field"].as_str().expect("field")):picked});
            let answer = (finish.handler)(ctx.clone(), sent.clone()).await?;
            assert_eq!(answer["id"], activity);
            assert_eq!(answer["done"], true);
        }
    }
    Ok(())
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

async fn person(db: &Db, tenant: &str, email: &str, role: Role) -> Result<(Ctx, String)> {
    let handle = db.tenant(&TenantId::parse(tenant)?).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, email, "a long enough password").await?;
    Ok((
        Ctx::open(db, &Store::in_memory(), tenant, &grant.token).await?,
        grant.token,
    ))
}

async fn workspace(db: &Db, key: &str, sown: bool) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_crm::migrate(&handle).await?;
    if sown {
        xlarge_module_crm::seed(&handle).await?;
    }
    Ok(handle)
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", true).await?;
    let (owner, _) = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    let (seller, token) = person(&db, "acme", "seller@example.com", Role::Operator).await?;
    Ok(World {
        db,
        handle,
        owner,
        seller,
        token,
    })
}

async fn a_lead(
    ctx: &Ctx,
    title: &str,
    worth: Option<&str>,
    likelihood: Option<i64>,
) -> Result<LeadRow> {
    pipeline::create(
        ctx,
        serde_json::from_value(json!({
            "title": title, "company": "Aegean Foods", "contact": "Ayse Demir",
            "worth": worth, "likelihood": likelihood,
        }))
        .expect("a lead"),
    )
    .await
}

fn at(lead: &LeadRow) -> At {
    At {
        id: lead.id.clone(),
        version: lead.version,
    }
}

fn pairing(id: &LeadRow, other: &LeadRow) -> MergePair {
    MergePair {
        id: id.id.clone(),
        version: id.version,
        other: other.id.clone(),
        other_version: Some(other.version),
    }
}

async fn sourced(ctx: &Ctx, title: &str, source: &str) -> Result<LeadRow> {
    pipeline::create(
        ctx,
        serde_json::from_value(json!({
            "title": title,
            "source": source,
        }))
        .expect("a lead"),
    )
    .await
}

async fn win_it(ctx: &Ctx, lead: &LeadRow) -> Result<LeadRow> {
    pipeline::win(
        ctx,
        Winning {
            id: lead.id.clone(),
            version: lead.version,
            pipeline: None,
        },
    )
    .await
}

async fn lose_it(ctx: &Ctx, handle: &Handle, lead: &LeadRow) -> Result<LeadRow> {
    let reasons = pipeline::reasons(handle).await?;
    pipeline::lose(
        ctx,
        Losing {
            id: lead.id.clone(),
            version: lead.version,
            reason: Some(reasons[0].id.clone()),
            note: None,
        },
    )
    .await
}

#[tokio::test]
async fn a_lead_is_scored_from_how_often_its_source_was_won() -> Result<()> {
    // spec 178: a predicted score from past win frequency, no external service.
    let world = ready().await?;
    let open = a_lead(&world.seller, "Equipment", None, None).await?;
    let card = pipeline::lead(&world.seller, &open.id).await?;
    assert_eq!(card.score, None, "nothing is won or lost yet");
    assert_eq!(card.row.likelihood, 0, "the typed likelihood stays");

    let won = win_it(&world.seller, &open).await?;
    assert_eq!(
        pipeline::lead(&world.seller, &won.id).await?.score,
        Some(100),
        "the one decided lead was won"
    );

    let second = a_lead(&world.seller, "Second", None, None).await?;
    lose_it(&world.seller, &world.handle, &second).await?;
    let third = a_lead(&world.seller, "Third", None, None).await?;
    lose_it(&world.seller, &world.handle, &third).await?;
    // 1 won and 2 lost of manual is 33. An open lead of that source reads it.
    let fourth = a_lead(&world.seller, "Fourth", None, None).await?;
    let card = pipeline::lead(&world.seller, &fourth.id).await?;
    assert_eq!(card.score, Some(33));
    assert_eq!(card.row.likelihood, 0);

    // A source with nothing decided uses the workspace rate.
    let site = sourced(&world.seller, "From the site", "website").await?;
    assert_eq!(
        pipeline::lead(&world.seller, &site.id).await?.score,
        Some(33)
    );

    // Once that source has its own closes, it no longer borrows: 3 won and
    // 1 lost is 75. Manual stays 1 and 2.
    let site = win_it(&world.seller, &site).await?;
    let lost_site = sourced(&world.seller, "Site lost", "website").await?;
    lose_it(&world.seller, &world.handle, &lost_site).await?;
    let again = sourced(&world.seller, "Site won", "website").await?;
    let again = win_it(&world.seller, &again).await?;
    let more = sourced(&world.seller, "Site won again", "website").await?;
    win_it(&world.seller, &more).await?;
    let quiet = sourced(&world.seller, "Still open", "website").await?;
    assert_eq!(
        pipeline::lead(&world.seller, &quiet.id).await?.score,
        Some(75)
    );
    assert_eq!(
        pipeline::lead(&world.seller, &site.id).await?.score,
        Some(75)
    );
    assert_eq!(
        pipeline::lead(&world.seller, &again.id).await?.score,
        Some(75)
    );
    assert_eq!(
        pipeline::lead(&world.seller, &fourth.id).await?.score,
        Some(33)
    );
    Ok(())
}

#[tokio::test]
async fn a_new_lead_is_active_in_the_first_stage_worth_nought_unless_said() -> Result<()> {
    // invariant 352
    // invariant 367
    // invariant 370
    let world = ready().await?;
    let lead = a_lead(&world.seller, "Equipment", None, None).await?;
    assert_eq!(lead.state, "active");
    assert_eq!(lead.stage_name, "crm.stage.new", "the first stage");
    assert_eq!((lead.worth, lead.likelihood), (Decimal::ZERO, 0));
    assert_eq!(lead.salesperson.as_deref(), Some("seller@example.com"));
    Ok(())
}

#[tokio::test]
async fn the_first_stage_is_the_open_one_lowest_in_the_order() -> Result<()> {
    // invariant 343
    // invariant 348
    let world = ready().await?;
    let stages = pipeline::stages(&world.handle).await?;
    let names: Vec<&str> = stages.iter().map(|stage| stage.name.as_str()).collect();
    assert_eq!(
        names,
        xlarge_module_crm::pipeline::SOWN_STAGES,
        "four sown, in order"
    );
    // One added between the first two moves the rest down.
    let between = pipeline::add_stage(
        &world.handle,
        NewStage {
            name: "Demo given".into(),
            after: Some(stages[0].id.clone()),
            pipeline: None,
        },
    )
    .await?;
    let names: Vec<String> = pipeline::stages(&world.handle)
        .await?
        .into_iter()
        .map(|stage| stage.name)
        .collect();
    assert_eq!(names[1], "Demo given");
    assert_eq!(names[2], "crm.stage.qualified");
    // Archive the first, and the next is first; nothing kept a flag. The add
    // moved every stage after it, so the first is read again for its version.
    let now = pipeline::stages(&world.handle)
        .await?
        .into_iter()
        .find(|stage| stage.id == stages[0].id)
        .expect("the first");
    let first = pipeline::archive_stage(
        &world.handle,
        At {
            id: now.id,
            version: now.version,
        },
        true,
    )
    .await?;
    assert!(first.archived);
    assert_eq!(
        pipeline::first_stage(&world.handle).await?,
        Some(between.id.clone())
    );
    // An archived stage takes no new lead, by the code or past it.
    let refused = pipeline::create(
        &world.seller,
        serde_json::from_value(json!({ "title": "Late", "stage": first.id })).expect("a lead"),
    )
    .await
    .expect_err("archived");
    assert_eq!(code(&refused), "crm.stage_archived");
    Ok(())
}

async fn check_stage_removal(world: &World, occupied: &str, empty: &str) -> Result<()> {
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/stage.toml"))
        .expect("valid screen");
    let remove = screen
        .components
        .iter()
        .find(|c| c.id == "remove")
        .expect("screen control");
    let read = xlarge_module_crm::actions::definitions()
        .into_iter()
        .find(|a| a.name == "crm.stage")
        .expect("registered action");
    for (id, allowed) in [(occupied, false), (empty, true)] {
        let view = (read.handler)(world.owner.clone(), json!({"id": id})).await?;
        let data = json!({"stage": view});
        assert_eq!(
            data.pointer(remove.properties["when"].as_str().expect("visibility path")),
            Some(&json!(allowed))
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_stage_with_leads_stays_and_one_without_is_removed() -> Result<()> {
    let world = ready().await?;
    let lead = a_lead(&world.seller, "Equipment", None, None).await?;
    let stages = pipeline::stages(&world.handle).await?;
    let in_use = stages
        .iter()
        .find(|stage| stage.id == lead.stage)
        .expect("its stage");
    check_stage_removal(&world, &in_use.id, &stages.last().expect("empty stage").id).await?;
    let refused = pipeline::remove_stage(
        &world.handle,
        At {
            id: in_use.id.clone(),
            version: in_use.version,
        },
    )
    .await
    .expect_err("in use");
    assert_eq!(code(&refused), "crm.stage_in_use");
    let empty = stages.last().expect("a stage");
    pipeline::remove_stage(
        &world.handle,
        At {
            id: empty.id.clone(),
            version: empty.version,
        },
    )
    .await?;
    assert_eq!(pipeline::stages(&world.handle).await?.len(), 3);
    Ok(())
}

/// A stage that holds a deal and no lead stays. Removing it would leave the
/// deal pointing at a stage that is gone.
#[tokio::test]
async fn a_stage_a_deal_is_in_stays() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let deal =
        deals::open_deal(&world.seller, opening("Only a deal", &customer, None, None)).await?;
    let stages = pipeline::stages(&world.handle).await?;
    let in_use = stages
        .iter()
        .find(|stage| stage.id == deal.stage)
        .expect("its stage");
    check_stage_removal(&world, &in_use.id, &stages.last().expect("empty stage").id).await?;
    let refused = pipeline::remove_stage(
        &world.handle,
        At {
            id: in_use.id.clone(),
            version: in_use.version,
        },
    )
    .await
    .expect_err("a deal is in it");
    assert_eq!(code(&refused), "crm.stage_in_use");
    assert!(
        pipeline::stages(&world.handle)
            .await?
            .iter()
            .any(|stage| stage.id == in_use.id),
        "the stage is still there"
    );
    Ok(())
}

#[tokio::test]
async fn a_lead_moves_active_won_lost_and_back_and_no_other_way() -> Result<()> {
    // invariant 356
    let world = ready().await?;
    let lead = a_lead(&world.seller, "Equipment", None, None).await?;
    let stages = pipeline::stages(&world.handle).await?;
    let moved = pipeline::move_to(
        &world.seller,
        Moving {
            id: lead.id.clone(),
            version: lead.version,
            stage: stages[1].id.clone(),
        },
    )
    .await?;
    let moved = pipeline::move_to(
        &world.seller,
        Moving {
            id: lead.id.clone(),
            version: moved.version,
            stage: stages[2].id.clone(),
        },
    )
    .await?;
    assert_eq!(moved.stage_name, "crm.stage.proposal");
    let refused = pipeline::lose(
        &world.seller,
        Losing {
            id: lead.id.clone(),
            version: moved.version,
            reason: None,
            note: None,
        },
    )
    .await
    .expect_err("why");
    assert_eq!(code(&refused), "crm.reason_needed");
    let reasons = pipeline::reasons(&world.handle).await?;
    let lost = pipeline::lose(
        &world.seller,
        Losing {
            id: lead.id.clone(),
            version: moved.version,
            reason: Some(reasons[0].id.clone()),
            note: None,
        },
    )
    .await?;
    assert_eq!(lost.state, "lost");
    assert_eq!(lost.decided_on.as_deref(), Some("2026-10-13"));
    let reopened = pipeline::reopen(&world.seller, at(&lost)).await?;
    assert_eq!(reopened.state, "active");
    assert_eq!(
        reopened.stage_name, "crm.stage.proposal",
        "back in its stage"
    );
    assert!(reopened.lost_reason.is_none());
    let won = pipeline::win(
        &world.seller,
        Winning {
            id: reopened.id.clone(),
            version: reopened.version,
            pipeline: None,
        },
    )
    .await?;
    assert_eq!(won.state, "won");
    // Won to lost is no way; nor is lost with no reason, past the code.
    for statement in [
        "UPDATE type::record('crm_lead', $id) SET state = 'lost', lost_note = 'x', version = version + 1",
    ] {
        let written = world
            .handle
            .conn()
            .query(statement)
            .bind(("id", lead.id.clone()))
            .await
            .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
        assert!(written.is_err(), "{statement}: {written:?}");
    }
    let other = a_lead(&world.seller, "Other", None, None).await?;
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('crm_lead', $id) SET state = 'lost', version = version + 1")
        .bind(("id", other.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(written.is_err(), "lost with no reason: {written:?}");
    Ok(())
}

#[tokio::test]
async fn an_activity_is_only_on_a_lead_this_workspace_has() -> Result<()> {
    // invariant 351
    let world = ready().await?;
    let refused = pipeline::add_activity(
        &world.seller,
        NewActivity {
            id: "nothing".into(),
            kind: "call".into(),
            text: "Call them".into(),
            due_on: None,
            person: None,
        },
    )
    .await
    .expect_err("no such lead");
    assert_eq!(code(&refused), "crm.no_such_lead");
    let written = world
        .handle
        .conn()
        .query("CREATE crm_activity SET lead = crm_lead:nothing, kind = 'call', text = 'x'")
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(written.is_err(), "an activity of no lead: {written:?}");
    Ok(())
}

#[tokio::test]
async fn an_activity_rings_its_person_s_bell_on_its_day_once() -> Result<()> {
    let world = ready().await?;
    let lead = a_lead(&world.seller, "Equipment", None, None).await?;
    pipeline::add_activity(
        &world.seller,
        NewActivity {
            id: lead.id.clone(),
            kind: "call".into(),
            text: "Call about the samples".into(),
            due_on: Some("2026-10-14".into()),
            person: None,
        },
    )
    .await?;
    let seller = world.seller.principal().user.clone();
    let told = || async {
        Ok::<usize, AppError>(
            xlarge_platform::notify::unread(&world.handle, &seller, Role::Operator)
                .await?
                .into_iter()
                .filter(|notice| notice.code == "crm.told.activity_due")
                .count(),
        )
    };
    assert_eq!(pipeline::due_today(&world.owner).await?, 0, "not today");
    assert_eq!(told().await?, 0);
    // The next morning, on the test clock: told, and told once.
    let tomorrow = world
        .db
        .clone()
        .with_clock(Clock::fixed("2026-10-14T05:00:00Z").expect("an instant"));
    let morning = Ctx::open(&tomorrow, &Store::in_memory(), "acme", &world.token).await?;
    assert_eq!(pipeline::due_today(&morning).await?, 1);
    pipeline::due_today(&morning).await?;
    assert_eq!(told().await?, 1, "once");
    Ok(())
}

#[tokio::test]
async fn the_pipeline_s_figures_are_its_active_leads_sums() -> Result<()> {
    // invariant 342
    // invariant 347
    let world = ready().await?;
    let stages = pipeline::stages(&world.handle).await?;
    a_lead(&world.seller, "One", Some("1000"), Some(50)).await?;
    a_lead(&world.seller, "Two", Some("2000"), Some(10)).await?;
    let three = a_lead(&world.seller, "Three", Some("500"), Some(100)).await?;
    pipeline::move_to(
        &world.seller,
        Moving {
            id: three.id.clone(),
            version: three.version,
            stage: stages[1].id.clone(),
        },
    )
    .await?;
    // A lost one counts nowhere but in the losses.
    let four = a_lead(&world.seller, "Four", Some("9999"), Some(90)).await?;
    pipeline::lose(
        &world.seller,
        Losing {
            id: four.id.clone(),
            version: four.version,
            reason: None,
            note: Some("Went quiet".into()),
        },
    )
    .await?;
    let figures = pipeline::pipeline(&world.owner).await?;
    let by = |name: &str| {
        figures
            .stages
            .iter()
            .find(|stage| stage.name == name)
            .map(|stage| (stage.leads, stage.worth, stage.weighted))
            .expect("a stage")
    };
    // By hand: 1000 + 2000 = 3000, weighted 500 + 200 = 700; 500 at 100 %.
    assert_eq!(by("crm.stage.new"), (2, d("3000"), d("700")));
    assert_eq!(by("crm.stage.qualified"), (1, d("500"), d("500")));
    assert_eq!((figures.worth, figures.weighted), (d("3500"), d("1200")));
    let october = figures
        .months
        .iter()
        .find(|month| month.month == "2026-10")
        .expect("this month");
    assert_eq!((october.won, october.lost), (0, 1));
    assert_eq!(figures.reasons[0].reason, "crm.reason.other");
    Ok(())
}

#[tokio::test]
async fn one_workspace_never_reaches_another_s_leads_or_stages() -> Result<()> {
    // invariant 358
    // invariant 359
    // invariant 364
    // invariant 365
    let world = ready().await?;
    let lead = a_lead(&world.seller, "Equipment", Some("1000"), Some(50)).await?;
    let other = workspace(&world.db, "beta", true).await?;
    let (theirs, _) = person(&world.db, "beta", "owner@beta.example", Role::Owner).await?;
    assert!(
        pipeline::leads(&theirs, Page::default(), Default::default())
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(
        code(
            &pipeline::lead_row(&other, &lead.id)
                .await
                .expect_err("not theirs")
        ),
        "crm.no_such_lead"
    );
    let figures = pipeline::pipeline(&theirs).await?;
    assert_eq!(
        figures.worth,
        Decimal::ZERO,
        "their pipeline holds nothing of ours"
    );
    // Their stages are their own, and ours never takes one of theirs.
    let their_stage = pipeline::stages(&other).await?.remove(1);
    assert!(
        pipeline::stages(&world.handle)
            .await?
            .iter()
            .all(|stage| stage.id != their_stage.id)
    );
    let refused = pipeline::move_to(
        &world.seller,
        Moving {
            id: lead.id.clone(),
            version: lead.version,
            stage: their_stage.id.clone(),
        },
    )
    .await
    .expect_err("their stage");
    assert_eq!(code(&refused), "crm.no_such_stage");
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('crm_lead', $id) SET stage = type::record('crm_stage', $stage), version = version + 1")
        .bind(("id", lead.id.clone()))
        .bind(("stage", their_stage.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(
        written.is_err(),
        "a stage this workspace has not got: {written:?}"
    );
    Ok(())
}

#[tokio::test]
async fn no_first_stage_before_any_is_sown_and_the_form_keeps_nothing() -> Result<()> {
    // invariant 368
    let world = ready().await?;
    let bare = workspace(&world.db, "bare", false).await?;
    let (owner, _) = person(&world.db, "bare", "owner@bare.example", Role::Owner).await?;
    assert_eq!(pipeline::first_stage(&bare).await?, None);
    let refused = pipeline::create(
        &owner,
        serde_json::from_value(json!({ "title": "Nowhere" })).expect("a lead"),
    )
    .await
    .expect_err("no stage");
    assert_eq!(code(&refused), "crm.no_stage");
    world
        .db
        .tenant(&TenantId::parse("bare")?)
        .await?
        .conn()
        .query("UPSERT crm_form:form SET open = true")
        .await
        .map_err(AppError::from)?;
    let kept = pipeline::inquiry(
        &owner,
        Inquiry {
            name: "A visitor".into(),
            email: "visitor@example.com".into(),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(kept, None, "nothing, rather than a failure");
    Ok(())
}

#[tokio::test]
async fn the_form_makes_a_lead_only_when_switched_on_and_two_hundred_a_day() -> Result<()> {
    let world = ready().await?;
    let sent = || Inquiry {
        name: "A visitor".into(),
        email: "visitor@example.com".into(),
        company: Some("Delta Labs".into()),
        message: Some("We need a quote".into()),
        ..Default::default()
    };
    let refused = pipeline::inquiry(&world.owner, sent())
        .await
        .expect_err("off");
    assert_eq!(code(&refused), "crm.form_closed");
    let form = pipeline::form(&world.handle).await?;
    pipeline::set_form(
        &world.handle,
        serde_json::from_value(json!({ "version": form.version, "open": true })).expect("a change"),
    )
    .await?;
    let id = pipeline::inquiry(&world.owner, sent())
        .await?
        .expect("a lead");
    assert!(
        xlarge_platform::utm::of(&world.handle, "lead", &id)
            .await?
            .is_none(),
        "a form with no campaign keeps none"
    );
    let lead = pipeline::lead_row(&world.handle, &id).await?;
    assert_eq!(
        (lead.source.as_str(), lead.title.as_str()),
        ("website", "Delta Labs")
    );
    assert_eq!(lead.stage_name, "crm.stage.new");
    let owner = world.owner.principal().user.clone();
    let told = xlarge_platform::notify::unread(&world.handle, &owner, Role::Owner)
        .await?
        .into_iter()
        .filter(|notice| notice.code == "crm.told.inquiry")
        .count();
    assert_eq!(told, 1, "the owner is told");
    // The two hundred and first of a day keeps nothing.
    world
        .handle
        .conn()
        .query("UPSERT crm_form_day:⟨the:2026-10-13⟩ SET taken = 200")
        .await
        .map_err(AppError::from)?;
    let refused = pipeline::inquiry(&world.owner, sent())
        .await
        .expect_err("full");
    assert_eq!(code(&refused), "crm.form_full");
    let listed = pipeline::leads(&world.owner, Page::default(), Default::default()).await?;
    assert_eq!(listed.rows.len(), 1, "nothing more kept");
    Ok(())
}

/// The lead is already stored when the managers' notice fails. The visitor
/// is still given that lead: the door says thanks for an id, and not-kept
/// only for an error.
#[tokio::test]
async fn an_inquiry_is_kept_when_the_notice_cannot_be_raised() -> Result<()> {
    let world = ready().await?;
    let form = pipeline::form(&world.handle).await?;
    pipeline::set_form(
        &world.handle,
        serde_json::from_value(json!({ "version": form.version, "open": true })).expect("a change"),
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE notification_refuses ON TABLE notification
             WHEN $event = 'CREATE' THEN { THROW '{\"code\":\"notify.down\"}' };",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let id = pipeline::inquiry(
        &world.owner,
        Inquiry {
            name: "A visitor".into(),
            email: "visitor@example.com".into(),
            ..Default::default()
        },
    )
    .await?
    .expect("the lead was written");
    let lead = pipeline::lead_row(&world.handle, &id).await?;
    assert_eq!(lead.email.as_deref(), Some("visitor@example.com"));
    assert_eq!(lead.source.as_str(), "website");
    Ok(())
}

#[tokio::test]
async fn an_inquiry_keeps_the_campaign_it_was_sent_with() -> Result<()> {
    let world = ready().await?;
    let form = pipeline::form(&world.handle).await?;
    pipeline::set_form(
        &world.handle,
        serde_json::from_value(json!({ "version": form.version, "open": true })).expect("a change"),
    )
    .await?;
    let id = pipeline::inquiry(
        &world.owner,
        Inquiry {
            name: "A visitor".into(),
            email: "visitor@example.com".into(),
            source: Some(" newsletter ".into()),
            medium: Some("email".into()),
            campaign: Some("spring".into()),
            ..Default::default()
        },
    )
    .await?
    .expect("a lead");
    let kept = xlarge_platform::utm::of(&world.handle, "lead", &id)
        .await?
        .expect("the campaign");
    assert_eq!(kept.source.as_deref(), Some("newsletter"));
    assert_eq!(kept.medium.as_deref(), Some("email"));
    assert_eq!(kept.campaign.as_deref(), Some("spring"));
    Ok(())
}

/// A lead's phone, and the website form's, is stored as E.164. A national
/// number is Turkey. A number that is not one is refused before a lead exists.
#[tokio::test]
async fn a_lead_keeps_its_phone_as_e164() -> Result<()> {
    let world = ready().await?;
    let lead = pipeline::create(
        &world.seller,
        serde_json::from_value(json!({
            "title": "A call",
            "phone": "0212 555 00 00",
        }))
        .expect("a lead"),
    )
    .await?;
    assert_eq!(lead.phone.as_deref(), Some("+902125550000"));
    let updated = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": lead.id,
            "version": lead.version,
            "phone": "0044 20 7946 0958",
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(updated.phone.as_deref(), Some("+442079460958"));
    let cleared = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": lead.id,
            "version": updated.version,
            "phone": null,
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(cleared.phone, None);
    let refused = pipeline::create(
        &world.seller,
        serde_json::from_value(json!({ "title": "No number", "phone": "abc" })).expect("a lead"),
    )
    .await
    .expect_err("letters");
    assert_eq!(code(&refused), "phone.not_a_number");

    let form = pipeline::form(&world.handle).await?;
    pipeline::set_form(
        &world.handle,
        serde_json::from_value(json!({ "version": form.version, "open": true })).expect("a change"),
    )
    .await?;
    let id = pipeline::inquiry(
        &world.owner,
        Inquiry {
            name: "A visitor".into(),
            email: "phone@example.com".into(),
            phone: Some("0532 000 00 00".into()),
            ..Default::default()
        },
    )
    .await?
    .expect("a lead");
    let kept = pipeline::lead_row(&world.handle, &id).await?;
    assert_eq!(kept.phone.as_deref(), Some("+905320000000"));
    let bad = pipeline::inquiry(
        &world.owner,
        Inquiry {
            name: "A visitor".into(),
            email: "bad-phone@example.com".into(),
            phone: Some("123".into()),
            ..Default::default()
        },
    )
    .await
    .expect_err("too short");
    assert_eq!(code(&bad), "phone.not_a_number");
    Ok(())
}

fn opening(title: &str, partner: &str, pipeline: Option<String>, amount: Option<&str>) -> NewDeal {
    NewDeal {
        title: title.into(),
        partner: partner.into(),
        amount: amount.map(d),
        pipeline,
        salesperson: None,
        contact: None,
        email: None,
        phone: None,
        note: None,
    }
}

/// Stages written before a pipeline existed become Sales, and a lead already
/// won or lost is not given a deal. The bring-forward runs twice and the
/// second changes nothing (spec 174).
#[tokio::test]
async fn existing_stages_become_sales_and_an_old_win_gets_no_deal() -> Result<()> {
    let world = ready().await?;
    let won = a_lead(&world.seller, "Old win", None, None).await?;
    let lost = a_lead(&world.seller, "Old loss", None, None).await?;
    let stage = won.stage.clone();
    let reasons = pipeline::reasons(&world.handle).await?;
    world
        .handle
        .conn()
        .query(
            "UPDATE type::record('crm_lead', $won) SET state = 'won',
                 decided_on = '2026-10-01', version = version + 1;
             UPDATE type::record('crm_lead', $lost) SET state = 'lost',
                 lost_reason = type::record('crm_reason', $reason),
                 decided_on = '2026-10-01', version = version + 1;
             UPDATE crm_stage SET pipeline = NONE, version = version + 1;
             DELETE crm_pipeline;
             UPDATE _schema_version:crm SET version = 1, fingerprint = NONE;",
        )
        .bind(("won", won.id.clone()))
        .bind(("lost", lost.id.clone()))
        .bind(("reason", reasons[0].id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    assert!(
        deals::deals(&world.seller, Page::default(), DealFilter::default())
            .await?
            .rows
            .is_empty(),
        "no deal is invented before the bring-forward"
    );
    let brought = xlarge_module_crm::migrate(&world.handle).await?;
    assert!(brought, "an older workspace is brought forward");
    let once = pipeline::stages(&world.handle).await?;
    let again = xlarge_module_crm::migrate(&world.handle).await?;
    assert!(!again, "a second migrate changes the schema nothing");
    let twice = pipeline::stages(&world.handle).await?;
    let pipelines = deals::pipelines(&world.handle).await?;
    assert_eq!(pipelines.len(), 1, "Sales, once");
    assert_eq!(pipelines[0].name, pipeline::SALES);
    assert!(
        once.iter()
            .all(|stage| stage.pipeline.as_deref() == Some(pipelines[0].id.as_str())),
        "every stage belongs to Sales"
    );
    assert_eq!(
        once.iter()
            .map(|stage| (stage.id.clone(), stage.version))
            .collect::<Vec<_>>(),
        twice
            .iter()
            .map(|stage| (stage.id.clone(), stage.version))
            .collect::<Vec<_>>(),
        "the second run does not move a version"
    );
    let won = pipeline::lead_row(&world.handle, &won.id).await?;
    let lost = pipeline::lead_row(&world.handle, &lost.id).await?;
    assert_eq!(won.state, "won");
    assert_eq!(won.stage, stage, "the lead stays in its stage");
    assert_eq!(lost.state, "lost");
    assert!(
        deals::deals(&world.seller, Page::default(), DealFilter::default())
            .await?
            .rows
            .is_empty(),
        "an old win and an old loss get no deal"
    );
    Ok(())
}

/// A deal lives in one pipeline. The other's list does not show it, and it
/// cannot be moved into the other's stage (spec 174).
#[tokio::test]
async fn a_deal_in_one_pipeline_is_absent_from_the_other() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let supplier =
        xlarge_module_partners::published::new_customer(&world.handle, "A mill", None, None)
            .await?;
    world
        .handle
        .conn()
        .query("UPDATE type::record('partner', $id) SET kind = 'supplier', version = version + 1")
        .bind(("id", supplier.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let refused = deals::open_deal(&world.seller, opening("Flour", &supplier, None, None))
        .await
        .expect_err("a supplier is not a customer");
    assert_eq!(code(&refused), "crm.not_a_customer");
    let sales = deals::open_deal(
        &world.seller,
        opening("Equipment", &customer, None, Some("25000")),
    )
    .await?;
    assert!(sales.lead.is_none(), "a walk-in deal has no lead");
    assert_eq!(sales.pipeline_name.as_deref(), Some(pipeline::SALES));
    let other = deals::add_pipeline(
        &world.handle,
        NewPipeline {
            name: "Service".into(),
        },
    )
    .await?;
    let visit = pipeline::add_stage(
        &world.handle,
        NewStage {
            name: "Visit".into(),
            after: None,
            pipeline: Some(other.id.clone()),
        },
    )
    .await?;
    let service = deals::open_deal(
        &world.seller,
        opening("A visit", &customer, Some(other.id.clone()), None),
    )
    .await?;
    assert_eq!(service.stage, visit.id);
    let sales_id = sales.pipeline.clone().expect("Sales");
    let in_sales = deals::deals(
        &world.seller,
        Page::default(),
        DealFilter {
            pipeline: Some(sales_id.clone()),
            state: None,
        },
    )
    .await?;
    assert!(in_sales.rows.iter().any(|row| row.id == sales.id));
    assert!(in_sales.rows.iter().all(|row| row.id != service.id));
    let in_service = deals::deals(
        &world.seller,
        Page::default(),
        DealFilter {
            pipeline: Some(other.id.clone()),
            state: None,
        },
    )
    .await?;
    assert_eq!(in_service.rows.len(), 1);
    assert_eq!(in_service.rows[0].id, service.id);
    let refused = deals::move_deal(
        &world.seller,
        MovingDeal {
            id: sales.id.clone(),
            version: sales.version,
            stage: visit.id.clone(),
        },
    )
    .await
    .expect_err("another pipeline");
    assert_eq!(code(&refused), "crm.stage_other_pipeline");
    let figures = deals::figures(&world.handle).await?;
    let equipment = figures
        .stages
        .iter()
        .find(|row| row.stage_name == "crm.stage.new")
        .expect("the first stage");
    assert_eq!((equipment.deals, equipment.amount), (1, d("25000")));
    let visits = figures
        .stages
        .iter()
        .find(|row| row.stage_name == "Visit")
        .expect("the other pipeline");
    assert_eq!((visits.deals, visits.amount), (1, Decimal::ZERO));
    let leads = pipeline::pipeline(&world.seller).await?;
    assert!(
        leads.stages.iter().all(|stage| stage.name != "Visit"),
        "lead figures stay on Sales"
    );
    let first = pipeline::stages(&world.handle)
        .await?
        .into_iter()
        .next()
        .expect("a stage");
    let bad = deals::set_stage_robot(
        &world.handle,
        StageRobot {
            id: first.id.clone(),
            version: first.version,
            days: Some(-1),
            robot: Some("remind".into()),
        },
    )
    .await
    .expect_err("negative days");
    assert_eq!(code(&bad), "crm.bad_days");
    Ok(())
}

/// Winning a lead that already has a customer opens one deal, in the pipeline
/// that was picked. Sales is not on in this test, so the quote waits for the
/// server walk (spec 174, spec 013).
#[tokio::test]
async fn a_won_lead_opens_one_deal_in_the_pipeline_picked() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let other = deals::add_pipeline(
        &world.handle,
        NewPipeline {
            name: "Service".into(),
        },
    )
    .await?;
    pipeline::add_stage(
        &world.handle,
        NewStage {
            name: "Visit".into(),
            after: None,
            pipeline: Some(other.id.clone()),
        },
    )
    .await?;
    let lead = pipeline::create(
        &world.seller,
        serde_json::from_value(json!({
            "title": "A visit", "partner": customer, "worth": "1000",
        }))
        .expect("a lead"),
    )
    .await?;
    let won = pipeline::win(
        &world.seller,
        Winning {
            id: lead.id.clone(),
            version: lead.version,
            pipeline: Some(other.id.clone()),
        },
    )
    .await?;
    assert_eq!(won.state, "won");
    let listed = deals::deals(&world.seller, Page::default(), DealFilter::default()).await?;
    assert_eq!(listed.rows.len(), 1);
    assert_eq!(listed.rows[0].pipeline.as_deref(), Some(other.id.as_str()));
    assert!(listed.rows[0].quote.is_none());
    let again = pipeline::win(
        &world.seller,
        Winning {
            id: lead.id,
            version: won.version,
            pipeline: None,
        },
    )
    .await?;
    assert_eq!(again.state, "won");
    assert_eq!(
        deals::deals(&world.seller, Page::default(), DealFilter::default())
            .await?
            .rows
            .len(),
        1,
        "one deal for the lead"
    );
    // No customer yet: winning writes no deal. Making the customer does.
    let bare = a_lead(&world.seller, "Equipment", None, None).await?;
    let won = pipeline::win(
        &world.seller,
        Winning {
            id: bare.id.clone(),
            version: bare.version,
            pipeline: None,
        },
    )
    .await?;
    assert_eq!(
        deals::deals(&world.seller, Page::default(), DealFilter::default())
            .await?
            .rows
            .len(),
        1,
        "still only the visit"
    );
    pipeline::make_partner(&world.seller, at(&won)).await?;
    let rows = deals::deals(&world.seller, Page::default(), DealFilter::default()).await?;
    assert_eq!(rows.rows.len(), 2);
    assert!(
        rows.rows
            .iter()
            .any(|row| row.title == "Equipment" && row.quote.is_none())
    );
    Ok(())
}

/// One lead, one deal. A second row for that lead is refused. Many deals may
/// still name no lead. A win that already landed, asked again with the
/// version from before it, does not answer stale: the deal is opened if the
/// first try lost it.
#[tokio::test]
async fn one_lead_keeps_one_deal_and_a_stale_win_opens_it() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    deals::open_deal(&world.seller, opening("Bare one", &customer, None, None)).await?;
    deals::open_deal(&world.seller, opening("Bare two", &customer, None, None)).await?;
    let lead = pipeline::create(
        &world.seller,
        serde_json::from_value(json!({
            "title": "One visit", "partner": customer,
        }))
        .expect("a lead"),
    )
    .await?;
    let won = pipeline::win(
        &world.seller,
        Winning {
            id: lead.id.clone(),
            version: lead.version,
            pipeline: None,
        },
    )
    .await?;
    assert_eq!(won.state, "won");
    let rows = deals::deals(&world.seller, Page::default(), DealFilter::default()).await?;
    assert_eq!(rows.rows.len(), 3, "two with no lead, and the visit");
    let visit = rows
        .rows
        .iter()
        .find(|row| row.lead.as_deref() == Some(lead.id.as_str()))
        .expect("the visit");
    let duplicated = world
        .handle
        .conn()
        .query(
            "CREATE crm_deal SET
                 title = 'A second', partner = type::record('partner', $partner),
                 stage = type::record('crm_stage', $stage),
                 lead = type::record('crm_lead', $lead),
                 entered_on = '2026-11-18'",
        )
        .bind(("partner", customer.clone()))
        .bind(("stage", visit.stage.clone()))
        .bind(("lead", lead.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from);
    assert_eq!(
        code(&duplicated.expect_err("one deal for the lead")),
        "db.duplicate"
    );
    let again = pipeline::win(
        &world.seller,
        Winning {
            id: lead.id.clone(),
            version: lead.version,
            pipeline: None,
        },
    )
    .await?;
    assert_eq!(again.state, "won");
    assert_eq!(
        deals::deals(&world.seller, Page::default(), DealFilter::default())
            .await?
            .rows
            .len(),
        3
    );
    world
        .handle
        .conn()
        .query("DELETE type::record('crm_deal', $id)")
        .bind(("id", visit.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    pipeline::win(
        &world.seller,
        Winning {
            id: lead.id.clone(),
            version: lead.version,
            pipeline: None,
        },
    )
    .await?;
    let after = deals::deals(&world.seller, Page::default(), DealFilter::default()).await?;
    assert_eq!(after.rows.len(), 3, "the lost deal is opened again, once");
    assert_eq!(
        after
            .rows
            .iter()
            .filter(|row| row.lead.as_deref() == Some(lead.id.as_str()))
            .count(),
        1
    );
    Ok(())
}

/// Sales is on, and the tables a quote's schema names exist, so this crate
/// can draft one without taking those modules on as dependencies.
async fn seller_with_sales(world: &World) -> Result<Ctx> {
    xlarge_platform::entitlement::grant(&world.db, "acme", "sales", None, None).await?;
    world
        .handle
        .conn()
        .query(
            "DEFINE TABLE IF NOT EXISTS product SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS product_variant SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS test_panel SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS partner_tag SCHEMALESS;
             DEFINE TABLE IF NOT EXISTS currency SCHEMALESS;
             UPSERT currency:try SET code = 'TRY', name = 'Turkish lira', places = 2, in_use = true;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_sales::migrate(&world.handle).await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &world.token).await
}

async fn quote_ids(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM quote")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// A won lead with a customer gets one quote draft. Asking again, and a
/// crash that forgot the deal's pointer, finds that same draft. An open
/// lead is not quoted, and a stale version is refused.
#[tokio::test]
async fn a_won_lead_keeps_one_quote_draft_and_an_open_lead_is_not_quoted() -> Result<()> {
    let world = ready().await?;
    let seller = seller_with_sales(&world).await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let open = pipeline::create(
        &seller,
        serde_json::from_value(json!({
            "title": "Still talking", "partner": customer,
        }))
        .expect("a lead"),
    )
    .await?;
    let refused = pipeline::quote(&seller, at(&open))
        .await
        .expect_err("an open lead");
    assert_eq!(code(&refused), "crm.not_won");
    assert!(quote_ids(&world.handle).await?.is_empty());

    let lead = pipeline::create(
        &seller,
        serde_json::from_value(json!({
            "title": "A visit", "partner": customer, "worth": "1000",
        }))
        .expect("a lead"),
    )
    .await?;
    let won = win_it(&seller, &lead).await?;
    let deal = deals::deals(&seller, Page::default(), DealFilter::default())
        .await?
        .rows
        .into_iter()
        .find(|row| row.lead.as_deref() == Some(lead.id.as_str()))
        .expect("the deal");
    let draft = deal.quote.clone().expect("the win's draft");
    assert_eq!(quote_ids(&world.handle).await?, vec![draft.clone()]);

    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/lead.toml"))
        .expect("valid screen");
    let button = screen
        .components
        .iter()
        .find(|c| c.id == "quote")
        .expect("screen control");
    for (ctx, allowed) in [(&world.seller, false), (&seller, true)] {
        let data = json!({"lead": pipeline::lead(ctx, &won.id).await?});
        assert_eq!(
            data.pointer(button.properties["when"].as_str().expect("visibility path")),
            Some(&json!(allowed))
        );
    }
    let quoted = pipeline::quote(&seller, at(&won)).await?;
    let again = pipeline::quote(&seller, at(&won)).await?;
    assert_eq!(quoted, draft);
    assert_eq!(again, draft);
    assert_eq!(quote_ids(&world.handle).await?, vec![draft.clone()]);

    let stale = pipeline::quote(
        &seller,
        At {
            id: won.id.clone(),
            version: won.version - 1,
        },
    )
    .await
    .expect_err("the version read");
    assert_eq!(code(&stale), "crm.stale");
    assert_eq!(quote_ids(&world.handle).await?, vec![draft.clone()]);

    // The draft was written and the deal never remembered it.
    world
        .handle
        .conn()
        .query("UPDATE type::record('crm_deal', $id) SET quote = NONE, version = version + 1")
        .bind(("id", deal.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    deals::from_lead(&seller, &lead.id, None).await?;
    let remembered = deals::deal_row(&world.handle, &deal.id).await?;
    assert_eq!(remembered.quote.as_deref(), Some(draft.as_str()));
    assert_eq!(quote_ids(&world.handle).await?, vec![draft]);
    Ok(())
}

/// Choosing none stores no robot action. The column is NONE; the screen's
/// choice reads back as the word none, which is what the form sent.
#[tokio::test]
async fn clearing_the_stage_robot_stores_none() -> Result<()> {
    let world = ready().await?;
    let stage = pipeline::stages(&world.handle)
        .await?
        .into_iter()
        .next()
        .expect("a stage");
    let set = deals::set_stage_robot(
        &world.handle,
        StageRobot {
            id: stage.id.clone(),
            version: stage.version,
            days: Some(0),
            robot: Some("remind".into()),
        },
    )
    .await?;
    assert_eq!(set.robot.as_deref(), Some("remind"));
    assert_eq!(set.days, Some(0));
    let cleared = deals::set_stage_robot(
        &world.handle,
        StageRobot {
            id: stage.id.clone(),
            version: set.version,
            days: Some(0),
            robot: Some("none".into()),
        },
    )
    .await?;
    assert!(cleared.robot.is_none(), "none is not stored as an action");
    assert_eq!(cleared.days, Some(0));
    let again = pipeline::stage(&world.handle, &stage.id).await?;
    assert!(again.robot.is_none());
    let shown = serde_json::to_value(&again).expect("the stage as the screen reads it");
    assert_eq!(shown["robot"], "none");
    assert_eq!(shown["days"], 0);
    let bad = deals::set_stage_robot(
        &world.handle,
        StageRobot {
            id: stage.id,
            version: again.version,
            days: Some(0),
            robot: Some("send".into()),
        },
    )
    .await
    .expect_err("not one of the three");
    assert_eq!(code(&bad), "crm.bad_robot");
    Ok(())
}

/// What a person typed on a to-do is stored as they typed it. A dictionary
/// key is not a to-do: it comes back as the letters they wrote.
#[tokio::test]
async fn a_typed_to_do_comes_back_exactly_as_typed() -> Result<()> {
    let world = ready().await?;
    let lead = a_lead(&world.seller, "Equipment", None, None).await?;
    for typed in ["Call them tomorrow", "crm.robot.todo_text"] {
        pipeline::add_activity(
            &world.seller,
            NewActivity {
                id: lead.id.clone(),
                kind: "todo".into(),
                text: typed.into(),
                due_on: None,
                person: None,
            },
        )
        .await?;
    }
    let shown = pipeline::lead(&world.seller, &lead.id).await?;
    let texts: Vec<&str> = shown
        .activities
        .iter()
        .map(|row| row.text.as_str())
        .collect();
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts.contains(&"Call them tomorrow"), "{texts:?}");
    assert!(texts.contains(&"crm.robot.todo_text"), "{texts:?}");
    Ok(())
}

/// A lead's activity is copied onto the platform activity and the old row
/// stays. A note is a to-do there. A row with nobody named is not copied.
/// Marking it done marks both. A deal's robot to-do is copied as the code
/// it stored, and the deal screen still says that code in the reader's words.
#[tokio::test]
async fn a_lead_activity_is_copied_and_the_old_row_stays() -> Result<()> {
    let world = ready().await?;
    let lead = a_lead(&world.seller, "Equipment", None, None).await?;
    let written = pipeline::add_activity(
        &world.seller,
        NewActivity {
            id: lead.id.clone(),
            kind: "note".into(),
            text: "Call them tomorrow".into(),
            due_on: Some("2026-10-20".into()),
            person: Some("seller@example.com".into()),
        },
    )
    .await?;
    assert_eq!(written.kind, "note");
    assert_eq!(written.text, "Call them tomorrow");
    let long = "x".repeat(250);
    let long_row = pipeline::add_activity(
        &world.seller,
        NewActivity {
            id: lead.id.clone(),
            kind: "call".into(),
            text: long.clone(),
            due_on: None,
            person: Some("seller@example.com".into()),
        },
    )
    .await?;
    let unnamed = xlarge_platform::ids::new_id();
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('crm_activity', $id) SET
                 lead = type::record('crm_lead', $lead), kind = 'call', text = 'nobody'",
        )
        .bind(("id", unnamed.clone()))
        .bind(("lead", lead.id.clone()))
        .await
        .and_then(|response| response.check())
        .expect("a row with nobody named");
    let shown = pipeline::lead(&world.seller, &lead.id).await?;
    assert_eq!(shown.activities.len(), 3, "the old rows stay");
    assert!(shown.activities.iter().any(|row| row.text == long));
    let on_lead = xlarge_platform::activities::of(
        &world.seller,
        &json!({ "id": lead.id, "table": "crm.lead", "period": "today" }),
    )
    .await?;
    let copied = on_lead
        .iter()
        .find(|row| row.id == written.id)
        .expect("the note was copied");
    assert_eq!(copied.type_code, "todo");
    assert_eq!(copied.summary, "Call them tomorrow");
    assert_eq!(copied.record_table.as_deref(), Some("crm.lead"));
    assert!(!copied.done);
    let cut = on_lead
        .iter()
        .find(|row| row.id == long_row.id)
        .expect("the long text was copied");
    assert_eq!(cut.summary.chars().count(), 200);
    assert_eq!(cut.note.as_deref(), Some(long.as_str()));
    assert!(
        on_lead.iter().all(|row| row.summary != "nobody"),
        "nobody to assign, so it stays only on the lead"
    );
    finish_on_card(&world.seller, "lead", &lead.id, &written.id).await?;
    let done = xlarge_platform::activities::of(
        &world.seller,
        &json!({ "id": lead.id, "table": "crm.lead" }),
    )
    .await?;
    assert!(done.iter().any(|row| row.id == written.id && row.done));
    let still = pipeline::lead(&world.seller, &lead.id).await?;
    assert!(
        still
            .activities
            .iter()
            .any(|row| row.id == written.id && row.done && row.kind == "note")
    );

    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let deal = deals::open_deal(
        &world.seller,
        opening("Equipment", &customer, None, Some("100")),
    )
    .await?;
    deals::robot_todo(
        &world.seller,
        DealRef {
            deal: deal.id.clone(),
        },
    )
    .await?;
    let on_deal = xlarge_platform::activities::of(
        &world.seller,
        &json!({ "id": deal.id, "table": "crm.deal" }),
    )
    .await?;
    assert_eq!(on_deal.len(), 1);
    assert_eq!(on_deal[0].summary, "crm.robot.todo_text");
    assert_eq!(on_deal[0].type_code, "todo");
    let said = deals::deal(&world.seller, &deal.id).await?;
    assert_eq!(said.activities.len(), 1);
    assert_eq!(said.activities[0].text, "Move this deal on");
    Ok(())
}

/// One stay is one deal and the day it entered the stage. Calling the to-do
/// twice, with no mark on the deal, writes one to-do, in the reader's words.
/// Moving away and back on a later day is a new stay and writes another.
#[tokio::test]
async fn the_robot_writes_one_to_do_for_a_stay_in_the_reader_s_words() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let deal = deals::open_deal(
        &world.seller,
        opening("Equipment", &customer, None, Some("100")),
    )
    .await?;
    assert!(deal.robot_on.is_none());
    let asked = DealRef {
        deal: deal.id.clone(),
    };
    let turkish = world.seller.clone().with_language("tr");
    deals::robot_todo(&turkish, asked.clone()).await?;
    deals::robot_todo(&turkish, asked.clone()).await?;
    let shown = deals::deal(&turkish, &deal.id).await?;
    assert_eq!(shown.activities.len(), 1, "one stay, one to-do");
    assert_eq!(shown.activities[0].kind, "todo");
    // turkish-on-purpose: this test measures the Turkish dictionary entry.
    assert_eq!(shown.activities[0].text, "Fırsatı ilerletin");
    assert!(
        shown.row.robot_on.is_none(),
        "the mark is not what keeps the second call quiet"
    );

    let english = world.seller.clone().with_language("en");
    let other = deals::open_deal(&english, opening("A second", &customer, None, None)).await?;
    deals::robot_todo(
        &english,
        DealRef {
            deal: other.id.clone(),
        },
    )
    .await?;
    let in_english = deals::deal(&english, &other.id).await?;
    assert_eq!(in_english.activities[0].text, "Move this deal on");
    finish_on_card(&english, "deal", &other.id, &in_english.activities[0].id).await?;

    let stages = pipeline::stages(&world.handle).await?;
    let elsewhere = stages
        .iter()
        .find(|stage| stage.id != deal.stage)
        .expect("another stage of Sales");
    world.db.advance_days(1);
    let moved = deals::move_deal(
        &world.seller,
        MovingDeal {
            id: deal.id.clone(),
            version: shown.row.version,
            stage: elsewhere.id.clone(),
        },
    )
    .await?;
    world.db.advance_days(1);
    let back = deals::move_deal(
        &world.seller,
        MovingDeal {
            id: deal.id.clone(),
            version: moved.version,
            stage: deal.stage.clone(),
        },
    )
    .await?;
    assert_ne!(
        back.entered_on, deal.entered_on,
        "a later day is a new stay"
    );
    let german = world.seller.clone().with_language("de");
    deals::robot_todo(
        &german,
        DealRef {
            deal: deal.id.clone(),
        },
    )
    .await?;
    let again = deals::deal(&german, &deal.id).await?;
    assert_eq!(
        again.activities.len(),
        2,
        "the new stay writes its own to-do"
    );
    assert!(
        again
            .activities
            .iter()
            .any(|row| row.text == "Diesen Deal weiterbringen"),
        "{:?}",
        again
            .activities
            .iter()
            .map(|row| &row.text)
            .collect::<Vec<_>>()
    );
    Ok(())
}

/// The daily job's context has no language set: only the door calls
/// `with_language`, so the job's words are always English. The to-do is
/// stored as a code. Reading the same deal says the words of whoever is
/// reading.
#[tokio::test]
async fn the_robots_to_do_is_read_in_the_readers_language() -> Result<()> {
    let world = ready().await?;
    assert_eq!(
        world.seller.language(),
        "en",
        "the job never calls with_language"
    );
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let deal = deals::open_deal(
        &world.seller,
        opening("Equipment", &customer, None, Some("100")),
    )
    .await?;
    deals::robot_todo(
        &world.seller,
        DealRef {
            deal: deal.id.clone(),
        },
    )
    .await?;
    // turkish-on-purpose: this loop measures each dictionary's translation.
    for (language, words) in [
        ("tr", "Fırsatı ilerletin"),
        ("en", "Move this deal on"),
        ("de", "Diesen Deal weiterbringen"),
    ] {
        let shown = deals::deal(&world.seller.clone().with_language(language), &deal.id).await?;
        assert_eq!(shown.activities.len(), 1, "{language}");
        assert_eq!(shown.activities[0].text, words, "{language}");
    }
    Ok(())
}

#[test]
fn the_stage_robot_is_community_and_names_only_its_three_writes() {
    let manifest = xlarge_module_crm::manifest().expect("the manifest");
    assert_eq!(manifest.edition, Edition::Community);
    assert_eq!(
        deals::ROBOT_GRANTS,
        ["crm.robot_remind", "crm.robot_todo", "crm.robot_quote"]
    );
    assert!(
        !deals::ROBOT_SOURCE.contains("time") && !deals::ROBOT_SOURCE.contains("now"),
        "{}",
        deals::ROBOT_SOURCE
    );
    let defined = xlarge_module_crm::actions::definitions();
    for name in deals::ROBOT_GRANTS {
        let action = defined
            .iter()
            .find(|action| action.name == name)
            .expect(name);
        assert!(action.script_safe, "{name}");
        assert!(!action.confirm, "{name}");
        assert_eq!(action.permission, "crm.write");
    }
}

fn here(row: &xlarge_module_crm::model::DealRow) -> At {
    At {
        id: row.id.clone(),
        version: row.version,
    }
}

/// A deal is active, won or lost, apart from its stage. Won and lost keep
/// the day. The stage stays, so a reopen is back where it was. A second
/// click on the state it is already in does not move the version.
#[tokio::test]
async fn a_deal_is_won_or_lost_and_reopened_where_it_was() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let opened = deals::open_deal(
        &world.seller,
        opening("Equipment", &customer, None, Some("10")),
    )
    .await?;
    assert_eq!(opened.state, "active");
    let stage = opened.stage.clone();
    let day = opened.entered_on.clone();
    let won = deals::win_deal(&world.seller, here(&opened)).await?;
    assert_eq!(won.state, "won");
    assert_eq!(won.stage, stage);
    assert_eq!(won.decided_on.as_deref(), Some(day.as_str()));
    assert!(won.lost_reason.is_none());
    assert!(won.lost_note.is_none());
    assert_eq!(won.entered_on, day, "winning does not start a stay");
    assert_eq!(won.version, opened.version + 1);
    let again = deals::win_deal(&world.seller, here(&won)).await?;
    assert_eq!(again.version, won.version, "already won is left as it is");
    let back = deals::reopen_deal(&world.seller, here(&won)).await?;
    assert_eq!(back.state, "active");
    assert_eq!(back.stage, stage);
    assert!(back.decided_on.is_none());
    assert_eq!(back.entered_on, day, "the same day keeps the stay");
    let reasons = pipeline::reasons(&world.handle).await?;
    let lost = deals::lose_deal(
        &world.seller,
        Losing {
            id: back.id.clone(),
            version: back.version,
            reason: Some(reasons[0].id.clone()),
            note: Some("Too dear".into()),
        },
    )
    .await?;
    assert_eq!(lost.state, "lost");
    assert_eq!(lost.stage, stage);
    assert_eq!(lost.lost_reason.as_deref(), Some(reasons[0].id.as_str()));
    assert_eq!(lost.lost_note.as_deref(), Some("Too dear"));
    assert_eq!(lost.decided_on.as_deref(), Some(day.as_str()));
    let lost_again = deals::lose_deal(&world.seller, here_losing(&lost, &reasons[0].id)).await?;
    assert_eq!(
        lost_again.version, lost.version,
        "already lost is left as it is"
    );
    let reopened = deals::reopen_deal(&world.seller, here(&lost)).await?;
    assert_eq!(reopened.state, "active");
    assert_eq!(
        reopened.stage, stage,
        "a reopened deal is back where it was"
    );
    assert!(reopened.lost_reason.is_none());
    assert!(reopened.lost_note.is_none());
    assert!(reopened.decided_on.is_none());
    let quiet = deals::reopen_deal(&world.seller, here(&reopened)).await?;
    assert_eq!(
        quiet.version, reopened.version,
        "already active is left as it is"
    );
    Ok(())
}

fn here_losing(row: &xlarge_module_crm::model::DealRow, reason: &str) -> Losing {
    Losing {
        id: row.id.clone(),
        version: row.version,
        reason: Some(reason.to_string()),
        note: None,
    }
}

/// Every other move is refused, and a stale version is said before a closed
/// deal is. A direct write of the stage is refused too.
#[tokio::test]
async fn a_deal_refuses_every_other_move() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let opened = deals::open_deal(
        &world.seller,
        opening("Equipment", &customer, None, Some("10")),
    )
    .await?;
    let bare = deals::lose_deal(
        &world.seller,
        Losing {
            id: opened.id.clone(),
            version: opened.version,
            reason: None,
            note: None,
        },
    )
    .await
    .expect_err("a reason");
    assert_eq!(code(&bare), "crm.reason_needed");
    let noted = deals::lose_deal(
        &world.seller,
        Losing {
            id: opened.id.clone(),
            version: opened.version,
            reason: None,
            note: Some("They went quiet".into()),
        },
    )
    .await
    .expect_err("a note is not a reason");
    assert_eq!(code(&noted), "crm.reason_needed");
    let unknown = deals::lose_deal(
        &world.seller,
        Losing {
            id: opened.id.clone(),
            version: opened.version,
            reason: Some("no-such-reason".into()),
            note: None,
        },
    )
    .await
    .expect_err("not on the list");
    assert_eq!(code(&unknown), "crm.no_such_reason");
    let still = deals::deal_row(&world.handle, &opened.id).await?;
    assert_eq!(still.state, "active");
    assert_eq!(still.version, opened.version);
    let won = deals::win_deal(&world.seller, here(&opened)).await?;
    let reasons = pipeline::reasons(&world.handle).await?;
    let sideways = deals::lose_deal(&world.seller, here_losing(&won, &reasons[0].id))
        .await
        .expect_err("won does not become lost");
    assert_eq!(code(&sideways), "crm.deal_cannot_move");
    let lost = {
        let back = deals::reopen_deal(&world.seller, here(&won)).await?;
        let reasons = pipeline::reasons(&world.handle).await?;
        deals::lose_deal(&world.seller, here_losing(&back, &reasons[0].id)).await?
    };
    let other_way = deals::win_deal(&world.seller, here(&lost))
        .await
        .expect_err("lost does not become won");
    assert_eq!(code(&other_way), "crm.deal_cannot_move");
    let elsewhere = pipeline::stages(&world.handle)
        .await?
        .into_iter()
        .find(|stage| stage.id != lost.stage && stage.pipeline == lost.pipeline)
        .expect("another stage of its pipeline");
    let stale = deals::move_deal(
        &world.seller,
        MovingDeal {
            id: lost.id.clone(),
            version: opened.version,
            stage: elsewhere.id.clone(),
        },
    )
    .await
    .expect_err("the old version");
    assert_eq!(code(&stale), "crm.stale");
    let closed = deals::move_deal(
        &world.seller,
        MovingDeal {
            id: lost.id.clone(),
            version: lost.version,
            stage: elsewhere.id.clone(),
        },
    )
    .await
    .expect_err("a closed deal stays");
    assert_eq!(code(&closed), "crm.closed");
    let kept = deals::deal_row(&world.handle, &lost.id).await?;
    assert_eq!(kept.stage, lost.stage);
    assert_eq!(kept.version, lost.version);
    let written = world
        .handle
        .conn()
        .query(
            "UPDATE type::record('crm_deal', $id) SET
                 stage = type::record('crm_stage', $stage), version = version + 1",
        )
        .bind(("id", lost.id.clone()))
        .bind(("stage", elsewhere.id.clone()))
        .await
        .map_err(AppError::from)
        .and_then(|response| response.check().map(|_| ()).map_err(AppError::from));
    assert_eq!(
        code(&written.expect_err("the database refuses it")),
        "crm.closed"
    );
    let after = deals::deal_row(&world.handle, &lost.id).await?;
    assert_eq!(after.stage, lost.stage);
    Ok(())
}

/// A closed deal keeps the to-do it already has. The robot writes nothing
/// more for it. Reopening the same day keeps the stay; a later day is a new
/// one, and the stage is still the one it left.
#[tokio::test]
async fn a_closed_deal_keeps_its_to_do_and_the_robot_writes_nothing() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let opened = deals::open_deal(
        &world.seller,
        opening("Equipment", &customer, None, Some("10")),
    )
    .await?;
    let asked = DealRef {
        deal: opened.id.clone(),
    };
    deals::robot_todo(&world.seller, asked.clone()).await?;
    let won = deals::win_deal(&world.seller, here(&opened)).await?;
    assert!(won.robot_on.is_none(), "closing does not write the mark");
    for act in [
        deals::robot_todo(&world.seller, asked.clone()).await,
        deals::robot_remind(&world.seller, asked.clone())
            .await
            .map(|_| ()),
        deals::robot_quote(&world.seller, asked.clone()).await,
    ] {
        assert_eq!(code(&act.expect_err("a closed deal")), "crm.closed");
    }
    let shown = deals::deal(&world.seller, &opened.id).await?;
    assert_eq!(shown.activities.len(), 1, "the to-do stays");
    let back = deals::reopen_deal(&world.seller, here(&won)).await?;
    assert_eq!(back.stage, opened.stage);
    assert_eq!(back.entered_on, opened.entered_on);
    assert!(back.robot_on.is_none());
    deals::robot_todo(&world.seller, asked.clone()).await?;
    let same = deals::deal(&world.seller, &opened.id).await?;
    assert_eq!(same.activities.len(), 1, "the same day is the same stay");
    world.db.advance_days(1);
    let closed = deals::win_deal(&world.seller, here(&back)).await?;
    world.db.advance_days(1);
    let later = deals::reopen_deal(&world.seller, here(&closed)).await?;
    assert_eq!(later.stage, opened.stage);
    assert_ne!(
        later.entered_on, opened.entered_on,
        "a later day is a new stay"
    );
    assert!(later.robot_on.is_none());
    deals::robot_todo(&world.seller, asked).await?;
    let again = deals::deal(&world.seller, &opened.id).await?;
    assert_eq!(
        again.activities.len(),
        2,
        "the new stay may be written once"
    );
    Ok(())
}

/// The list shows active deals unless won or lost is asked. The figures
/// count active deals and sum won and lost apart, as decimals.
#[tokio::test]
async fn the_list_shows_active_deals_and_the_figures_sum_won_and_lost_apart() -> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let kept = deals::open_deal(&world.seller, opening("Kept", &customer, None, Some("5"))).await?;
    let to_win =
        deals::open_deal(&world.seller, opening("Won", &customer, None, Some("10"))).await?;
    let to_lose =
        deals::open_deal(&world.seller, opening("Lost", &customer, None, Some("20"))).await?;
    deals::win_deal(&world.seller, here(&to_win)).await?;
    let reasons = pipeline::reasons(&world.handle).await?;
    deals::lose_deal(&world.seller, here_losing(&to_lose, &reasons[0].id)).await?;
    let active = deals::deals(&world.seller, Page::default(), DealFilter::default()).await?;
    assert!(active.rows.iter().any(|row| row.id == kept.id));
    assert!(
        active
            .rows
            .iter()
            .all(|row| row.id != to_win.id && row.id != to_lose.id)
    );
    let blank = deals::deals(
        &world.seller,
        Page::default(),
        DealFilter {
            pipeline: None,
            state: Some("  ".into()),
        },
    )
    .await?;
    assert!(blank.rows.iter().any(|row| row.id == kept.id));
    let won = deals::deals(
        &world.seller,
        Page::default(),
        DealFilter {
            pipeline: None,
            state: Some("won".into()),
        },
    )
    .await?;
    assert!(won.rows.iter().any(|row| row.id == to_win.id));
    assert!(won.rows.iter().all(|row| row.id != kept.id));
    let bad = deals::deals(
        &world.seller,
        Page::default(),
        DealFilter {
            pipeline: None,
            state: Some("parked".into()),
        },
    )
    .await
    .expect_err("not a state");
    assert_eq!(code(&bad), "crm.bad_state");
    let figures = deals::figures(&world.handle).await?;
    let stage = figures
        .stages
        .iter()
        .find(|row| row.stage == kept.stage)
        .expect("its stage");
    assert_eq!((stage.deals, stage.amount), (1, d("5")));
    let won_sum = figures
        .outcomes
        .iter()
        .find(|row| row.state == "won")
        .expect("won");
    let lost_sum = figures
        .outcomes
        .iter()
        .find(|row| row.state == "lost")
        .expect("lost");
    assert_eq!((won_sum.deals, won_sum.amount), (1, d("10")));
    assert_eq!((lost_sum.deals, lost_sum.amount), (1, d("20")));
    Ok(())
}

/// A deal written before it had a state reads as active. Applying the
/// schema twice leaves that row where the first apply put it.
#[tokio::test]
async fn a_deal_from_before_the_state_reads_as_active_and_a_second_migrate_is_the_same()
-> Result<()> {
    let world = ready().await?;
    let customer =
        xlarge_module_partners::published::new_customer(&world.handle, "Delta Labs", None, None)
            .await?;
    let opened = deals::open_deal(
        &world.seller,
        opening("From before", &customer, None, Some("10")),
    )
    .await?;
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT crm_deal_a_move_is_one_of_its_ways ON TABLE crm_deal;
             REMOVE EVENT crm_deal_lost_says_why ON TABLE crm_deal;
             REMOVE EVENT crm_deal_a_closed_one_stays ON TABLE crm_deal;
             REMOVE INDEX crm_deal_stage ON TABLE crm_deal;
             REMOVE FIELD state ON TABLE crm_deal;
             REMOVE FIELD lost_reason ON TABLE crm_deal;
             REMOVE FIELD lost_note ON TABLE crm_deal;
             REMOVE FIELD decided_on ON TABLE crm_deal;
             UPDATE _schema_version:crm SET version = 2, fingerprint = NONE;",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let brought = xlarge_module_crm::migrate(&world.handle).await?;
    assert!(brought, "an older workspace is brought forward");
    let once = deals::deal_row(&world.handle, &opened.id).await?;
    assert_eq!(once.state, "active");
    // The list index is not unique, so taking it away and bringing the schema
    // forward builds it behind the server. Until it is ready the file stays
    // unrecorded and a migrate is offered again (spec 139). The recompute has
    // already filled this row, so every later run leaves it, and once the
    // index is ready a migrate changes the schema nothing.
    let mut settled = false;
    for _ in 0..16 {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let again = xlarge_module_crm::migrate(&world.handle).await?;
        let row = deals::deal_row(&world.handle, &opened.id).await?;
        assert_eq!(row.state, "active");
        assert_eq!(
            row.version, once.version,
            "a later migrate does not move it"
        );
        if !again {
            settled = true;
            break;
        }
    }
    assert!(settled, "a second migrate changes the schema nothing");
    Ok(())
}

fn at_clock(db: &Db, instant: &str) {
    db.set_clock(Clock::fixed(instant).expect("an instant"));
}

async fn opened(ctx: &Ctx, title: &str, fields: serde_json::Value) -> Result<LeadRow> {
    let mut body = json!({ "title": title });
    if let serde_json::Value::Object(extra) = fields {
        for (key, value) in extra {
            body[key] = value;
        }
    }
    pipeline::create(ctx, serde_json::from_value(body).expect("a lead")).await
}

/// The older lead stays. Empty fields are filled, a clash keeps the lead
/// written later, and notes, activities, files and tags are joined. The
/// other lead is archived, not deleted, and a merge row keeps the pair.
#[tokio::test]
async fn the_older_lead_is_kept_and_the_rest_is_joined() -> Result<()> {
    let world = ready().await?;
    xlarge_platform::activities::ensure_types(&world.handle).await?;
    at_clock(&world.db, "2026-10-13T09:00:00Z");
    let older = opened(
        &world.seller,
        "Older mill",
        json!({
            "company": "Older Mill",
            "phone": "0212 555 00 01",
            "note": "Kept note",
            "worth": "0",
            "likelihood": 0,
        }),
    )
    .await?;
    at_clock(&world.db, "2026-10-14T09:00:00Z");
    let newer = opened(
        &world.seller,
        "Newer mill",
        json!({
            "company": "Newer Mill",
            "phone": "0212 555 00 02",
            "email": "buyer@example.com",
            "note": "Other note",
            "worth": "80",
            "likelihood": 40,
        }),
    )
    .await?;
    merge::tag(
        &world.seller,
        NewTag {
            id: older.id.clone(),
            name: "warm".into(),
        },
    )
    .await?;
    merge::tag(
        &world.seller,
        NewTag {
            id: newer.id.clone(),
            name: "warm".into(),
        },
    )
    .await?;
    merge::tag(
        &world.seller,
        NewTag {
            id: newer.id.clone(),
            name: "tender".into(),
        },
    )
    .await?;
    let activity = pipeline::add_activity(
        &world.seller,
        NewActivity {
            id: newer.id.clone(),
            kind: "call".into(),
            text: "Ask for the drawing".into(),
            due_on: Some("2026-10-20".into()),
            person: Some("seller@example.com".into()),
        },
    )
    .await?;
    xlarge_platform::activities::schedule(
        &world.seller,
        xlarge_platform::activities::Schedule {
            type_code: "todo".into(),
            summary: "Bring the sample".into(),
            note: None,
            due_on: Some("2026-10-20".into()),
            assignee: Some(world.seller.principal().user.clone()),
            record_table: Some("crm.lead".into()),
            record_id: Some(newer.id.clone()),
        },
    )
    .await?;
    xlarge_platform::files::attach(
        &world.handle,
        world.seller.files(),
        world.seller.tenant(),
        world.seller.actor(),
        xlarge_platform::files::NewAttachment {
            name: "brief.txt",
            content_type: "text/plain",
            bytes: b"hello".to_vec(),
            about: Some(format!("crm_lead:{}", newer.id)),
            retention: xlarge_platform::files::Retention::Ordinary,
        },
    )
    .await?;
    // The older card is written again, after the newer one, so a clash keeps it.
    at_clock(&world.db, "2026-10-15T09:00:00Z");
    let older = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": older.id,
            "version": older.version,
            "company": "Older Mill",
        }))
        .expect("a change"),
    )
    .await?;

    let same = merge::merge(&world.seller, pairing(&older, &older))
        .await
        .expect_err("a lead is not merged with itself");
    assert_eq!(code(&same), "crm.merge_same");

    let kept = merge::merge(&world.seller, pairing(&newer, &older)).await?;
    assert_eq!(kept.row.id, older.id, "the older lead is the one kept");
    assert_eq!(kept.row.company.as_deref(), Some("Older Mill"));
    assert_eq!(kept.row.phone.as_deref(), Some("+902125550001"));
    assert_eq!(kept.row.email.as_deref(), Some("buyer@example.com"));
    assert_eq!(kept.row.worth, d("80"));
    assert_eq!(kept.row.likelihood, 40);
    assert_eq!(kept.row.note.as_deref(), Some("Kept note\nOther note"));
    assert_eq!(kept.tags, vec!["tender".to_string(), "warm".to_string()]);
    assert!(kept.activities.iter().any(|row| row.id == activity.id));
    assert!(kept.row.merged_into.is_none());

    let archived = pipeline::lead(&world.seller, &newer.id).await?;
    assert_eq!(archived.row.merged_into.as_deref(), Some(older.id.as_str()));
    assert_eq!(
        archived.row.title, "Newer mill",
        "the other lead is not deleted"
    );
    assert!(!archived.active);

    let on_kept =
        xlarge_platform::files::about(&world.handle, &format!("crm_lead:{}", older.id)).await?;
    assert_eq!(on_kept.len(), 1);
    assert!(
        xlarge_platform::files::about(&world.handle, &format!("crm_lead:{}", newer.id))
            .await?
            .is_empty()
    );
    let copied = xlarge_platform::activities::of(
        &world.seller,
        &json!({ "table": "crm.lead", "id": older.id }),
    )
    .await?;
    assert!(copied.iter().any(|row| row.summary == "Bring the sample"));
    assert!(copied.iter().any(|row| row.id == activity.id));
    assert!(
        xlarge_platform::activities::of(
            &world.seller,
            &json!({ "table": "crm.lead", "id": newer.id }),
        )
        .await?
        .is_empty()
    );

    #[derive(Deserialize, SurrealValue)]
    struct Pair {
        kept: String,
        merged: String,
        kept_note: Option<String>,
        merged_note: Option<String>,
    }
    let mut rows = world
        .handle
        .conn()
        .query(
            "SELECT record::id(kept) AS kept, record::id(merged) AS merged,
                 kept_note, merged_note
             FROM crm_lead_merge WHERE merged = type::record('crm_lead', $merged)",
        )
        .bind(("merged", newer.id.clone()))
        .await
        .map_err(AppError::from)?;
    let pair: Option<Pair> = rows.take(0).map_err(AppError::from)?;
    let pair = pair.expect("a merge row");
    assert_eq!(pair.kept, older.id);
    assert_eq!(pair.merged, newer.id);
    assert_eq!(pair.kept_note.as_deref(), Some("Kept note"));
    assert_eq!(pair.merged_note.as_deref(), Some("Other note"));

    let again = merge::merge(&world.seller, pairing(&older, &archived.row))
        .await
        .expect_err("already merged");
    assert_eq!(code(&again), "crm.merged_already");

    let listed = pipeline::leads(&world.seller, Page::default(), Default::default()).await?;
    assert!(listed.rows.iter().any(|row| row.id == older.id));
    assert!(listed.rows.iter().all(|row| row.id != newer.id));
    let figures = pipeline::pipeline(&world.seller).await?;
    let active: i64 = figures.stages.iter().map(|stage| stage.leads).sum();
    assert_eq!(active, 1);

    let changed = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": newer.id,
            "version": archived.row.version,
            "company": "Should stay",
        }))
        .expect("a change"),
    )
    .await
    .expect_err("an archived lead is not edited");
    assert_eq!(code(&changed), "crm.merged_already");
    Ok(())
}

/// Won does not become lost. The newer lead's state is kept on the merge row.
#[tokio::test]
async fn a_state_the_books_refuse_stays_and_is_remembered() -> Result<()> {
    let world = ready().await?;
    at_clock(&world.db, "2026-10-13T09:00:00Z");
    let older = opened(&world.seller, "Won first", json!({})).await?;
    at_clock(&world.db, "2026-10-14T09:00:00Z");
    let older = win_it(&world.seller, &older).await?;
    at_clock(&world.db, "2026-10-15T09:00:00Z");
    let newer = opened(&world.seller, "Lost later", json!({})).await?;
    at_clock(&world.db, "2026-10-16T09:00:00Z");
    let newer = lose_it(&world.seller, &world.handle, &newer).await?;
    let kept = merge::merge(&world.seller, pairing(&older, &newer)).await?;
    assert_eq!(kept.row.id, older.id);
    assert_eq!(kept.row.state, "won");
    #[derive(Deserialize, SurrealValue)]
    struct Remembered {
        other_state: Option<String>,
    }
    let mut rows = world
        .handle
        .conn()
        .query(
            "SELECT other_state FROM crm_lead_merge
             WHERE merged = type::record('crm_lead', $merged)",
        )
        .bind(("merged", newer.id))
        .await
        .map_err(AppError::from)?;
    let row: Option<Remembered> = rows.take(0).map_err(AppError::from)?;
    assert_eq!(
        row.expect("a merge row").other_state.as_deref(),
        Some("lost")
    );
    Ok(())
}

/// A lead changed after it was read is not overwritten, and neither lead is
/// marked merged.
#[tokio::test]
async fn a_merge_refuses_a_lead_that_changed_after_it_was_read() -> Result<()> {
    let world = ready().await?;
    let older = opened(&world.seller, "Older mill", json!({})).await?;
    let newer = opened(&world.seller, "Newer mill", json!({})).await?;
    let changed = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": older.id,
            "version": older.version,
            "company": "Changed Mill",
        }))
        .expect("a change"),
    )
    .await?;
    let stale = merge::merge(
        &world.seller,
        MergePair {
            id: older.id.clone(),
            version: older.version,
            other: newer.id.clone(),
            other_version: Some(newer.version),
        },
    )
    .await
    .expect_err("the lead changed");
    assert_eq!(code(&stale), "crm.stale");
    let still = pipeline::lead(&world.seller, &older.id).await?;
    assert_eq!(still.row.company.as_deref(), Some("Changed Mill"));
    assert!(still.row.merged_into.is_none());
    assert_eq!(still.row.version, changed.version);
    let other = pipeline::lead(&world.seller, &newer.id).await?;
    assert!(other.row.merged_into.is_none());
    let kept = merge::merge(&world.seller, pairing(&changed, &newer)).await?;
    assert_eq!(kept.row.id, older.id);
    assert_eq!(kept.row.company.as_deref(), Some("Changed Mill"));
    Ok(())
}

/// A lead starts at low priority with nobody named as the referrer. A person
/// sets both, the list keeps only that priority, a name that is not one of
/// the four is refused, and a merge fills an empty referrer and a low
/// priority from the other lead (spec 196).
#[tokio::test]
async fn a_lead_keeps_its_priority_and_who_referred_it() -> Result<()> {
    let world = ready().await?;
    let plain = opened(&world.seller, "Quiet mill", json!({})).await?;
    assert_eq!(plain.priority, "low");
    assert_eq!(plain.referred_by, None);

    let hot = opened(
        &world.seller,
        "Hot mill",
        json!({ "priority": "high", "referredBy": "  Kemal Yilmaz  " }),
    )
    .await?;
    assert_eq!(hot.priority, "high");
    assert_eq!(hot.referred_by.as_deref(), Some("Kemal Yilmaz"));

    let raised = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": plain.id,
            "version": plain.version,
            "priority": "very_high",
            "referredBy": "Ayse Demir",
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(raised.priority, "very_high");
    assert_eq!(raised.referred_by.as_deref(), Some("Ayse Demir"));

    let cleared = pipeline::update(
        &world.seller,
        serde_json::from_value(json!({
            "id": plain.id,
            "version": raised.version,
            "referredBy": null,
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(cleared.priority, "very_high");
    assert_eq!(cleared.referred_by, None);

    let refused = opened(
        &world.seller,
        "No such heat",
        json!({ "priority": "urgent" }),
    )
    .await
    .expect_err("not a priority");
    assert_eq!(code(&refused), "crm.bad_priority");

    let only_high = pipeline::leads(
        &world.seller,
        Page::default(),
        LeadFilter {
            priority: Some("high".into()),
            ..Default::default()
        },
    )
    .await?;
    assert!(only_high.rows.iter().any(|row| row.id == hot.id));
    assert!(only_high.rows.iter().all(|row| row.priority == "high"));

    at_clock(&world.db, "2026-10-13T09:00:00Z");
    let older = opened(&world.seller, "Older referral", json!({})).await?;
    at_clock(&world.db, "2026-10-14T09:00:00Z");
    let newer = opened(
        &world.seller,
        "Newer referral",
        json!({ "priority": "medium", "referredBy": "Deniz Ak" }),
    )
    .await?;
    let kept = merge::merge(&world.seller, pairing(&older, &newer)).await?;
    assert_eq!(kept.row.priority, "medium");
    assert_eq!(kept.row.referred_by.as_deref(), Some("Deniz Ak"));
    Ok(())
}
