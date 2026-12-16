//! The workspace's own maintenance stages, a request's duration, and the
//! month of preventive work (spec 178).

use serde_json::json;
use xlarge_module_equipment::actions;
use xlarge_module_equipment::calendar;
use xlarge_module_equipment::model::{
    Moving, NewEquipment, NewRequest, NewStage, RequestChange, StageChange,
};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    handle: Handle,
    owner: Ctx,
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
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_stock::migrate(&handle).await?;
    xlarge_module_equipment::migrate(&handle).await?;
    xlarge_module_equipment::seed(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok(World { handle, owner })
}

fn refused<T>(outcome: Result<T>) -> AppError {
    match outcome {
        Ok(_) => panic!("it went through"),
        Err(err) => err,
    }
}

async fn an_instrument(world: &World) -> Result<String> {
    Ok(actions::create(
        &world.handle,
        NewEquipment {
            code: "BAL-01".into(),
            name: "Balance".into(),
            category: None,
            serial_no: None,
            location: None,
            parent: None,
            team: None,
            meter_unit: None,
        },
    )
    .await?
    .code)
}

#[tokio::test]
async fn a_stage_is_the_workspace_s_own_and_a_move_lands_on_it() -> Result<()> {
    let world = ready().await?;
    // The four sown stages, each named by the dictionary.
    let sown = actions::stages(&world.handle).await?;
    assert_eq!(sown.len(), 4);
    assert!(
        sown.iter()
            .any(|stage| stage.label == "equipment.stage.new")
    );

    let waiting = actions::add_stage(
        &world.handle,
        NewStage {
            name: "Waiting for a part".into(),
            kind: Some("in_progress".into()),
            position: None,
        },
    )
    .await?;
    assert_eq!(waiting.name.as_deref(), Some("Waiting for a part"));
    assert_eq!(waiting.label, "Waiting for a part");

    let _ = an_instrument(&world).await?;
    let request = actions::create_request(
        &world.handle,
        NewRequest {
            equipment: "BAL-01".into(),
            title: "Balance drifts".into(),
            description: None,
            kind: None,
            priority: None,
            assignee: None,
            team: None,
        },
    )
    .await?;
    assert_eq!(request.stage.as_deref(), Some("new"));

    let moved = actions::move_request(
        &world.handle,
        Moving {
            id: request.id.clone(),
            state: None,
            stage: Some(waiting.id.clone()),
            cost: None,
        },
        "2026-11-13",
    )
    .await?;
    assert_eq!(moved.state, "in_progress");
    assert_eq!(moved.stage.as_deref(), Some(waiting.id.as_str()));
    assert_eq!(moved.stage_label.as_deref(), Some("Waiting for a part"));

    // Renamed and moved: the work keeps its stage, and the list says so.
    let renamed = actions::update_stage(
        &world.handle,
        StageChange {
            id: waiting.id.clone(),
            version: Some(waiting.version),
            name: Some("Awaiting part".into()),
            kind: None,
            position: Some(15),
        },
    )
    .await?;
    assert_eq!(renamed.id, waiting.id);
    assert_eq!(renamed.label, "Awaiting part");

    // A stage put away cannot be moved into.
    let _ = actions::set_stage_archived(
        &world.handle,
        xlarge_module_equipment::model::At {
            id: waiting.id.clone(),
            version: renamed.version,
        },
        true,
    )
    .await?;
    let refused_move = refused(
        actions::move_request(
            &world.handle,
            Moving {
                id: request.id.clone(),
                state: None,
                stage: Some(waiting.id.clone()),
                cost: None,
            },
            "2026-11-14",
        )
        .await,
    );
    assert_eq!(refused_move.code, "equipment.stage_archived");

    // Brought back, it is offered again.
    let archived = actions::stages(&world.handle)
        .await?
        .into_iter()
        .find(|stage| stage.id == waiting.id)
        .expect("the stage");
    let restored = actions::set_stage_archived(
        &world.handle,
        xlarge_module_equipment::model::At {
            id: waiting.id.clone(),
            version: archived.version,
        },
        false,
    )
    .await?;
    assert_eq!(restored.id, waiting.id);
    assert!(!restored.archived);
    let moved_again = actions::move_request(
        &world.handle,
        Moving {
            id: request.id.clone(),
            state: None,
            stage: Some(waiting.id.clone()),
            cost: None,
        },
        "2026-11-14",
    )
    .await?;
    assert_eq!(moved_again.stage.as_deref(), Some(waiting.id.as_str()));

    // How long it took, in whole minutes.
    let updated = actions::update_request(
        &world.handle,
        RequestChange {
            id: request.id.clone(),
            version: actions::request(&world.handle, &request.id).await?.version,
            title: None,
            description: None,
            assignee: None,
            duration_minutes: Some(75),
        },
    )
    .await?;
    assert_eq!(updated.duration_minutes, Some(75));
    Ok(())
}

#[tokio::test]
async fn the_month_holds_preventive_work_on_its_due_day() -> Result<()> {
    let world = ready().await?;
    let _ = an_instrument(&world).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE maintenance_request SET equipment = (SELECT VALUE id FROM equipment ORDER BY id LIMIT 1)[0],
                 title = 'Yearly service', kind = 'preventive', due_on = '2026-11-20',
                 stage = type::record('maintenance_stage', 'new');",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    world
        .handle
        .conn()
        .query(
            "CREATE maintenance_request SET equipment = (SELECT VALUE id FROM equipment ORDER BY id LIMIT 1)[0],
                 title = 'A repair, not a plan', kind = 'corrective', due_on = '2026-11-20',
                 stage = type::record('maintenance_stage', 'new');",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let month = calendar::month(&world.owner, json!({ "month": "2026-11" })).await?;
    assert_eq!(month.month, "2026-11");
    assert_eq!(
        month.items.len(),
        1,
        "only the preventive work is on the month"
    );
    assert_eq!(month.items[0].day, "2026-11-20");
    assert_eq!(month.items[0].title, "Yearly service");
    assert_eq!(month.sources[0].module, "equipment");
    assert_eq!(month.sources[0].count, 1);

    let other = calendar::month(&world.owner, json!({ "month": "2026-12" })).await?;
    assert!(other.items.is_empty(), "another month is another month");
    Ok(())
}
