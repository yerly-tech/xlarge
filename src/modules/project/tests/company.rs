//! Projects, tasks and hours stay inside their company (spec 199).

use rust_decimal::Decimal;
use xlarge_module_project::model::{HoursChange, NewHours, NewProject, NewTask, ProjectFilter};
use xlarge_module_project::{plan, share, slice, work};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    _db: Db,
    handle: Handle,
    a: Ctx,
    b: Ctx,
    multi: Ctx,
}

struct Filled {
    project: String,
    task: String,
    hours: String,
}

async fn open_again(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    open_again(db, handle, email).await
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_project::migrate(&handle).await?;
    xlarge_module_project::seed(&handle).await?;
    let owner = person(&db, &handle, "owner@example.com").await?;
    let owner_id = owner.principal().user.clone();
    let session = owner.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &owner_id,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &owner_id, "the").await?;
    let multi = open_again(&db, &handle, "owner@example.com").await?;
    let a = person(&db, &handle, "a@example.com").await?;
    let b = person(&db, &handle, "b@example.com").await?;
    identity::add_company_member(&handle, "the", &a.principal().user).await?;
    identity::add_company_member(&handle, "south", &b.principal().user).await?;
    let a = open_again(&db, &handle, "a@example.com").await?;
    let b = open_again(&db, &handle, "b@example.com").await?;
    Ok(World {
        _db: db,
        handle,
        a,
        b,
        multi,
    })
}

async fn fill(ctx: &Ctx, name: &str) -> Result<Filled> {
    let project = work::create(
        ctx,
        NewProject {
            name: name.into(),
            partner: None,
            manager: None,
            starts_on: None,
            deadline: None,
            note: None,
            rate: Some(Decimal::new(125, 0)),
            service: None,
        },
    )
    .await?;
    let task = work::add_task(
        ctx,
        NewTask {
            id: project.id.clone(),
            name: format!("{name} task"),
            assignee: None,
            parent: None,
            priority: None,
            planned_hours: Some(Decimal::new(8, 0)),
            deadline: None,
            note: None,
        },
    )
    .await?;
    let hours = work::log(
        ctx,
        NewHours {
            task: task.id.clone(),
            hours: Decimal::new(15, 1),
            day: None,
            text: Some(name.into()),
            person: None,
        },
    )
    .await?;
    Ok(Filled {
        project: project.id,
        task: task.id,
        hours: hours.id,
    })
}

#[tokio::test]
async fn boards_hours_rates_and_writes_stop_at_the_company_wall() -> Result<()> {
    let world = ready().await?;
    let a = fill(&world.a, "A project").await?;
    let b = fill(&world.b, "B project").await?;
    assert_eq!(
        work::project_row(world.a.handle(), &a.project)
            .await?
            .company,
        "the"
    );
    assert_eq!(
        work::project_row(world.b.handle(), &b.project)
            .await?
            .company,
        "south"
    );
    let list = work::projects(
        world.a.handle(),
        Page::default(),
        ProjectFilter { state: None },
    )
    .await?;
    assert_eq!(list.rows.len(), 1);
    assert_eq!(list.rows[0].row.id, a.project);
    assert!(
        work::project_row(world.a.handle(), &b.project)
            .await
            .is_err()
    );
    assert!(work::task_row(world.a.handle(), &b.task).await.is_err());
    assert!(work::hours_row(world.a.handle(), &b.hours).await.is_err());
    assert!(
        work::add_task(
            &world.a,
            NewTask {
                id: b.project.clone(),
                name: "Stolen".into(),
                assignee: None,
                parent: None,
                priority: None,
                planned_hours: None,
                deadline: None,
                note: None,
            },
        )
        .await
        .is_err()
    );
    assert!(
        work::correct(
            &world.a,
            HoursChange {
                id: b.hours.clone(),
                version: 1,
                hours: Some(Decimal::ONE),
                text: None
            },
        )
        .await
        .is_err()
    );
    assert!(share::share(world.a.handle(), &b.project).await.is_err());
    assert_eq!(
        work::project_row(world.multi.handle(), &b.project)
            .await?
            .name,
        "B project"
    );
    assert_eq!(
        plan::tags(world.a.handle(), &Page::default())
            .await?
            .rows
            .len(),
        0
    );

    let reading = world.a.handle().company_read();
    reading
        .conn()
        .query("UPDATE type::record('project', $id) SET name = 'Raw', version = version + 1")
        .bind(("id", b.project.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut raw = reading
        .conn()
        .query("CREATE project SET company = company:south, name = 'Raw', state = 'active'")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let created: Vec<serde_json::Value> = raw.take(0).map_err(AppError::from)?;
    assert!(created.is_empty());
    assert_eq!(
        work::project_row(world.b.handle(), &b.project).await?.name,
        "B project"
    );
    Ok(())
}

#[tokio::test]
async fn old_project_rows_migrate_to_the_first_company() -> Result<()> {
    let world = ready().await?;
    let made = fill(&world.a, "Old project").await?;
    for table in ["project", "project_task", "project_hours", "project_stage"] {
        world
            .handle
            .conn()
            .query(format!("UPDATE {table} SET company = NONE, version = version + 1; REMOVE FIELD company ON {table};"))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:project SET fingerprint = NONE")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_project::migrate(&world.handle).await?;
    assert_eq!(
        work::project_row(world.a.handle(), &made.project)
            .await?
            .company,
        "the"
    );
    assert_eq!(
        work::task_row(world.a.handle(), &made.task).await?.company,
        "the"
    );
    assert_eq!(
        work::hours_row(world.a.handle(), &made.hours)
            .await?
            .company,
        "the"
    );
    assert!(
        work::project_row(world.b.handle(), &made.project)
            .await
            .is_err()
    );
    Ok(())
}

/// What a task waits for is read inside the person's own company session too.
/// A query in a computed field that names a table with a company rule made
/// SurrealDB answer that session with an internal error, on a read of the
/// whole task and on any write of it. The rule still picks the edges.
#[tokio::test]
async fn a_company_session_reads_and_writes_a_task_that_waits_on_another() -> Result<()> {
    let world = ready().await?;
    let first = fill(&world.a, "First").await?;
    let made = fill(&world.a, "Second").await?;
    let next = work::add_task(
        &world.a,
        NewTask {
            id: made.project.clone(),
            name: "Next".into(),
            assignee: None,
            parent: None,
            priority: None,
            planned_hours: None,
            deadline: None,
            note: None,
        },
    )
    .await?;
    slice::add_dependency(
        &world.handle,
        slice::NewDependency {
            task: next.id.clone(),
            waits_on: made.task.clone(),
        },
    )
    .await?;
    // An edge of the other company on the same task, written past the
    // events that keep a task's edges inside its project and its company.
    world
        .handle
        .conn()
        .query(
            "REMOVE EVENT project_task_dependency_is_sound ON project_task_dependency;
             REMOVE EVENT project_dependency_is_in_its_company ON project_task_dependency;
             CREATE project_task_dependency SET company = company:south,
                 task = type::record('project_task', $task),
                 waits_on = type::record('project_task', $other);",
        )
        .bind(("task", next.id.clone()))
        .bind(("other", first.task.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    const WAITING: &str = "SELECT VALUE array::sort(waiting_on.map(|$one| record::id($one))) \
         FROM type::record('project_task', $task)";
    let reading = world.a.handle().company_read();
    let mut answer = reading
        .conn()
        .query(WAITING)
        .query("SELECT VALUE name FROM (SELECT * FROM type::record('project_task', $task))")
        .query(
            "UPDATE type::record('project_task', $task) SET note = 'seen', version = version + 1
                 RETURN VALUE note",
        )
        .bind(("task", next.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let waiting: Vec<Vec<String>> = answer.take(0).map_err(AppError::from)?;
    assert_eq!(waiting, [[made.task.clone()]], "only its own company's");
    let names: Vec<String> = answer.take(1).map_err(AppError::from)?;
    assert_eq!(names, ["Next"]);
    let notes: Vec<String> = answer.take(2).map_err(AppError::from)?;
    assert_eq!(notes, ["seen"]);

    let mut whole = world
        .handle
        .conn()
        .query(WAITING)
        .bind(("task", next.id.clone()))
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<Vec<String>> = whole.take(0).map_err(AppError::from)?;
    let mut both = vec![made.task, first.task];
    both.sort();
    assert_eq!(waiting, [both], "the server reads every company's");
    Ok(())
}

/// A project's manager and its tasks' people are of the project's company,
/// whichever company the person giving the work is in.
#[tokio::test]
async fn a_project_s_work_is_given_to_the_people_of_its_own_company() -> Result<()> {
    let world = ready().await?;
    let south = fill(&world.b, "South").await?;
    let task = |assignee: &str| -> NewTask {
        serde_json::from_value(serde_json::json!({
            "id": south.project, "name": "Another", "assignee": assignee,
        }))
        .expect("a task")
    };
    let refused = work::add_task(&world.multi, task("a@example.com"))
        .await
        .expect_err("somebody of the first company alone");
    assert_eq!(refused.code, "project.no_such_person");
    work::add_task(&world.multi, task("b@example.com")).await?;

    for about in [
        serde_json::json!({ "id": south.project }),
        serde_json::json!({ "task": south.task }),
    ] {
        let offered = work::people(
            world.multi.handle(),
            &Page::default(),
            serde_json::from_value(about).expect("whose work"),
        )
        .await?;
        let mut offered: Vec<String> = offered.rows.into_iter().map(|row| row.email).collect();
        offered.sort();
        assert_eq!(offered, ["b@example.com", "owner@example.com"]);
    }
    Ok(())
}
