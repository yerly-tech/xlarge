//! Projects and timesheets (spec 089): every rule with a test that tries to
//! break it. Billing, which writes a sales order through the registry and is
//! undone by its cancellation, is walked in the server (`project_walks.rs`).

use rust_decimal::Decimal;
use xlarge_module_project::model::{
    At, HoursChange, NewHours, NewProject, NewStatus, NewTask, ProjectChange, TaskChange, Week,
};
use xlarge_module_project::work;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
    clerk: Ctx,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

fn code(err: &AppError) -> &str {
    err.code.as_str()
}

async fn person(db: &Db, tenant: &str, email: &str, role: Role) -> Result<Ctx> {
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
    Ctx::open(db, &Store::in_memory(), tenant, &grant.token).await
}

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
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
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_project::migrate(&handle).await?;
    Ok(handle)
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let owner = person(&db, "acme", "owner@example.com", Role::Owner).await?;
    let clerk = person(&db, "acme", "clerk@example.com", Role::Operator).await?;
    Ok(World {
        db,
        handle,
        owner,
        clerk,
    })
}

fn a_project(name: &str) -> NewProject {
    serde_json::from_value(serde_json::json!({ "name": name })).expect("a project")
}

fn a_task(project: &str, name: &str) -> NewTask {
    serde_json::from_value(serde_json::json!({ "id": project, "name": name })).expect("a task")
}

fn a_status(project: &str, status: &str, title: &str) -> NewStatus {
    serde_json::from_value(serde_json::json!({
        "id": project,
        "status": status,
        "title": title,
        "day": "2026-11-17",
        "note": "The span is late",
    }))
    .expect("a status")
}

fn hours(task: &str, hours: &str) -> NewHours {
    serde_json::from_value(serde_json::json!({ "task": task, "hours": hours })).expect("hours")
}

fn moved(id: &str, version: i64, state: &str) -> TaskChange {
    serde_json::from_value(serde_json::json!({ "id": id, "version": version, "state": state }))
        .expect("a change")
}

#[tokio::test]
async fn a_new_project_is_active_and_a_new_task_is_to_do() -> Result<()> {
    // invariant 1118
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    assert_eq!(project.state, "active");
    assert_eq!(project.manager.as_deref(), Some("owner@example.com"));
    let mut input = a_task(&project.id, "Home page");
    input.planned_hours = Some(d("7.5"));
    let task = work::add_task(&world.owner, input).await?;
    assert_eq!(task.state, "todo");
    assert_eq!(
        task.planned_hours,
        d("7.5"),
        "its planned hours stored as given"
    );
    Ok(())
}

#[tokio::test]
async fn a_task_is_only_made_under_a_project_this_workspace_has() -> Result<()> {
    // invariant 1092
    let world = ready().await?;
    let refused = work::add_task(&world.owner, a_task("nothing", "Lost"))
        .await
        .expect_err("no such project");
    assert_eq!(code(&refused), "project.no_such_project");
    // Nor past the code: the schema refuses a task of no project.
    let written = world
        .handle
        .conn()
        .query("CREATE project_task SET project = project:nothing, name = 'Lost'")
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(
        written.is_err(),
        "a task of no project is refused: {written:?}"
    );
    let mut response = world
        .handle
        .conn()
        .query("RETURN count(SELECT id FROM project_task)")
        .await
        .map_err(AppError::from)?;
    let tasks: Option<i64> = response.take(0).map_err(AppError::from)?;
    assert_eq!(tasks, Some(0), "no task was made");
    Ok(())
}

#[tokio::test]
async fn hours_are_only_logged_on_a_task_this_workspace_has() -> Result<()> {
    // invariant 1091
    let world = ready().await?;
    let refused = work::log(&world.clerk, hours("nothing", "2"))
        .await
        .expect_err("no such task");
    assert_eq!(code(&refused), "project.no_such_task");
    let mut response = world
        .handle
        .conn()
        .query("RETURN count(SELECT id FROM project_hours)")
        .await
        .map_err(AppError::from)?;
    let lines: Option<i64> = response.take(0).map_err(AppError::from)?;
    assert_eq!(lines, Some(0), "nothing was recorded");
    Ok(())
}

#[tokio::test]
async fn a_task_goes_to_do_doing_done_and_back_and_the_project_counts_the_done() -> Result<()> {
    // invariant 1124
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let first = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    work::add_task(&world.owner, a_task(&project.id, "Contact page")).await?;
    let doing = work::update_task(&world.clerk, moved(&first.id, first.version, "doing")).await?;
    assert_eq!(doing.state, "doing");
    let done = work::update_task(&world.clerk, moved(&first.id, doing.version, "done")).await?;
    assert_eq!(done.state, "done");
    let stands = work::project(&world.owner, &project.id).await?;
    assert_eq!((stands.done, stands.tasks), (1, 2), "1 of 2 tasks done");
    assert_eq!(stands.progress, "1 / 2");
    let back = work::update_task(&world.clerk, moved(&first.id, done.version, "doing")).await?;
    assert_eq!(back.state, "doing", "a step back is allowed");
    let refused = work::update_task(&world.clerk, moved(&first.id, back.version, "lost"))
        .await
        .expect_err("no such state");
    assert_eq!(code(&refused), "project.bad_state");
    // Nor past the code.
    let written = world
        .handle
        .conn()
        .query("UPDATE type::record('project_task', $id) SET state = 'lost', version = version + 1")
        .bind(("id", first.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(
        written.is_err(),
        "the schema refuses a fourth state: {written:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_task_is_edited_in_place_at_the_version_read() -> Result<()> {
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let mut input = a_task(&project.id, "Home page");
    input.planned_hours = Some(d("8"));
    input.note = Some("With the new logo".into());
    let task = work::add_task(&world.owner, input).await?;
    let renamed = work::update_task(
        &world.clerk,
        serde_json::from_value(serde_json::json!({
            "id": task.id, "version": task.version, "name": "Landing page", "plannedHours": "12"
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(renamed.name, "Landing page");
    assert_eq!(renamed.planned_hours, d("12"));
    assert_eq!(
        renamed.note.as_deref(),
        Some("With the new logo"),
        "a field nobody mentioned is kept"
    );
    let stale = work::update_task(
        &world.clerk,
        serde_json::from_value(serde_json::json!({
            "id": task.id, "version": task.version, "name": "Late"
        }))
        .expect("a change"),
    )
    .await
    .expect_err("a stale edit");
    assert_eq!(code(&stale), "project.stale");
    Ok(())
}

#[tokio::test]
async fn the_person_a_task_is_given_to_is_told_once() -> Result<()> {
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let mut input = a_task(&project.id, "Home page");
    input.assignee = Some("clerk@example.com".into());
    let task = work::add_task(&world.owner, input).await?;
    let told = |notices: Vec<xlarge_platform::notify::Notification>| {
        notices
            .into_iter()
            .filter(|notice| notice.code == "project.told.task_given")
            .count()
    };
    let clerk = world.clerk.principal().user.clone();
    assert_eq!(
        told(xlarge_platform::notify::unread(&world.handle, &clerk, Role::Operator).await?),
        1,
        "told when given"
    );
    // Given away and back: still told once about this task.
    let away = work::update_task(
        &world.owner,
        serde_json::from_value(serde_json::json!({
            "id": task.id, "version": task.version, "assignee": "owner@example.com"
        }))
        .expect("a change"),
    )
    .await?;
    work::update_task(
        &world.owner,
        serde_json::from_value(serde_json::json!({
            "id": task.id, "version": away.version, "assignee": "clerk@example.com"
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(
        told(xlarge_platform::notify::unread(&world.handle, &clerk, Role::Operator).await?),
        1,
        "once"
    );
    Ok(())
}

#[tokio::test]
async fn one_person_s_day_never_passes_24_hours() -> Result<()> {
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    work::log(&world.clerk, hours(&task.id, "6")).await?;
    let three = work::log(&world.clerk, hours(&task.id, "3")).await?;
    let refused = work::log(&world.clerk, hours(&task.id, "16"))
        .await
        .expect_err("past 24");
    assert_eq!(code(&refused), "project.day_full");
    // A correction that would pass it is refused the same way.
    let refused = work::correct(
        &world.clerk,
        HoursChange {
            id: three.id.clone(),
            version: three.version,
            hours: Some(d("19")),
            text: None,
        },
    )
    .await
    .expect_err("past 24");
    assert_eq!(code(&refused), "project.day_full");
    // Another day is another 24.
    let mut tomorrow = hours(&task.id, "16");
    tomorrow.day = Some("2026-10-14".into());
    work::log(&world.clerk, tomorrow).await?;
    // Only in quarters.
    let refused = work::log(&world.clerk, hours(&task.id, "0.3"))
        .await
        .expect_err("not a quarter");
    assert_eq!(code(&refused), "project.bad_hours");
    // And the day's own row refuses what the code did not.
    let written = world
        .handle
        .conn()
        .query("UPSERT project_day:past SET hours = 25dec")
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(
        written.is_err(),
        "a day of 25 hours is refused: {written:?}"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn eight_lines_at_once_for_one_day_leave_at_most_24_hours() -> Result<()> {
    // The guard is the person's day row, moved in each line's transaction;
    // the in-memory store is no oracle for two writers, so this is proved
    // again on a real one by `just rehearse timesheets`.
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    let mut writers = Vec::new();
    for _ in 0..8 {
        let clerk = world.clerk.clone();
        let task = task.id.clone();
        writers.push(tokio::spawn(async move {
            work::log(&clerk, hours(&task, "4")).await
        }));
    }
    let mut written = 0;
    for writer in writers {
        match writer.await.expect("a writer") {
            Ok(_) => written += 1,
            Err(err) => assert!(
                ["project.day_full", "db.conflict", "db.busy"].contains(&err.code.as_str()),
                "{err:?}"
            ),
        }
    }
    let week = work::timesheet(&world.clerk, Week::default()).await?;
    assert!(week.total <= d("24"), "{} hours in one day", week.total);
    assert_eq!(week.total, Decimal::from(written * 4));
    Ok(())
}

#[tokio::test]
async fn a_timesheet_reads_the_hand_entered_hour_cost_of_each_day() -> Result<()> {
    let world = ready().await?;
    xlarge_module_departments::migrate(&world.handle).await?;
    xlarge_module_employees::migrate(&world.handle).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "departments", None, None).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "employees", None, None).await?;
    let card = xlarge_module_employees::actions::create(
        &world.handle,
        "system",
        serde_json::from_value(serde_json::json!({"name": "Clerk"})).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        &world.handle,
        xlarge_module_employees::model::Linking {
            id: card.id.clone(),
            version: card.version,
            user: Some(Some(world.clerk.principal().user.clone())),
        },
    )
    .await?;
    for (kurus, day) in [(10_000, "2026-01-01"), (20_000, "2026-10-14")] {
        xlarge_module_employees::actions::set_hour_cost(
            &world.handle,
            serde_json::from_value(serde_json::json!({
                "employee": card.id, "kurus": kurus, "validFrom": day
            }))
            .expect("a rate"),
        )
        .await?;
    }
    let grant =
        identity::sign_in(&world.handle, "clerk@example.com", "a long enough password").await?;
    let clerk = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let week = work::timesheet(&clerk, Week::default()).await?;
    let cost = |day: &str| {
        week.days
            .iter()
            .find(|row| row.day == day)
            .map(|row| row.hour_cost_kurus)
    };
    // The clock is 2026-10-13, so the week is the 12th to the 18th.
    assert_eq!(cost("2026-10-12"), Some(Some(10_000)));
    assert_eq!(cost("2026-10-13"), Some(Some(10_000)));
    assert_eq!(cost("2026-10-14"), Some(Some(20_000)));
    assert_eq!(cost("2026-10-18"), Some(Some(20_000)));
    Ok(())
}

#[tokio::test]
async fn the_hours_on_a_task_and_a_project_show_their_cost() -> Result<()> {
    let world = ready().await?;
    xlarge_module_departments::migrate(&world.handle).await?;
    xlarge_module_employees::migrate(&world.handle).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "departments", None, None).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "employees", None, None).await?;
    let card = xlarge_module_employees::actions::create(
        &world.handle,
        "system",
        serde_json::from_value(serde_json::json!({"name": "Clerk"})).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        &world.handle,
        xlarge_module_employees::model::Linking {
            id: card.id.clone(),
            version: card.version,
            user: Some(Some(world.clerk.principal().user.clone())),
        },
    )
    .await?;
    // A hundred lira an hour from the first of the year.
    xlarge_module_employees::actions::set_hour_cost(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "employee": card.id, "kurus": 10_000, "validFrom": "2026-01-01"
        }))
        .expect("a rate"),
    )
    .await?;
    let grant =
        identity::sign_in(&world.handle, "clerk@example.com", "a long enough password").await?;
    let clerk = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let project = work::create(&owner, a_project("Website")).await?;
    let task = work::add_task(&owner, a_task(&project.id, "Home page")).await?;
    work::log(&clerk, hours(&task.id, "2")).await?;

    let one = work::task(&owner, &task.id).await?;
    assert_eq!(one["costKurus"], 20_000, "two hours at a hundred lira");
    let all = work::project(&owner, &project.id).await?;
    assert_eq!(all.cost_kurus, 20_000);
    let by_person = all
        .by_person
        .iter()
        .find(|row| row.person == "clerk@example.com")
        .expect("the clerk");
    assert_eq!(by_person.cost_kurus, 20_000);
    Ok(())
}

/// Two hours at the largest hourly kuruş do not fit in a whole kuruş total.
/// That is `formula.overflow`, the same refusal a price that does not fit gets.
#[tokio::test]
async fn a_cost_that_does_not_fit_is_refused() -> Result<()> {
    let world = ready().await?;
    xlarge_module_departments::migrate(&world.handle).await?;
    xlarge_module_employees::migrate(&world.handle).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "departments", None, None).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "employees", None, None).await?;
    let card = xlarge_module_employees::actions::create(
        &world.handle,
        "system",
        serde_json::from_value(serde_json::json!({"name": "Clerk"})).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        &world.handle,
        xlarge_module_employees::model::Linking {
            id: card.id.clone(),
            version: card.version,
            user: Some(Some(world.clerk.principal().user.clone())),
        },
    )
    .await?;
    xlarge_module_employees::actions::set_hour_cost(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "employee": card.id, "kurus": i64::MAX, "validFrom": "2026-01-01"
        }))
        .expect("a rate"),
    )
    .await?;
    let grant =
        identity::sign_in(&world.handle, "clerk@example.com", "a long enough password").await?;
    let clerk = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let project = work::create(&owner, a_project("Website")).await?;
    let task = work::add_task(&owner, a_task(&project.id, "Home page")).await?;
    work::log(&clerk, hours(&task.id, "2")).await?;
    let refused = work::project(&owner, &project.id)
        .await
        .expect_err("two hours at i64::MAX kuruş");
    assert_eq!(code(&refused), "formula.overflow");
    Ok(())
}

/// Other people's hour lines are a manager's and the owner's (`project.admin`).
/// An operator reads the project, the task and a line and sees only their own.
#[tokio::test]
async fn hour_lines_are_the_caller_s_unless_they_run_the_project() -> Result<()> {
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    let clerk_line = work::log(&world.clerk, hours(&task.id, "2")).await?;
    let owner_line = work::log(&world.owner, hours(&task.id, "1")).await?;

    let as_clerk = work::project(&world.clerk, &project.id).await?;
    assert_eq!(
        as_clerk
            .hours
            .iter()
            .map(|line| line.id.as_str())
            .collect::<Vec<_>>(),
        vec![clerk_line.id.as_str()]
    );
    let as_owner = work::project(&world.owner, &project.id).await?;
    assert_eq!(as_owner.hours.len(), 2);

    let task_as_clerk = work::task(&world.clerk, &task.id).await?;
    let items = task_as_clerk["items"].as_array().expect("the lines");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], clerk_line.id);

    let hidden = work::line(&world.clerk, &owner_line.id)
        .await
        .expect_err("another person's line");
    assert_eq!(code(&hidden), "project.no_such_hours");
    let shown = work::line(&world.owner, &clerk_line.id).await?;
    assert_eq!(shown["id"], clerk_line.id);
    Ok(())
}

#[tokio::test]
async fn a_person_logs_their_own_hours_and_a_manager_anybody_s() -> Result<()> {
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    let mut for_another = hours(&task.id, "2");
    for_another.person = Some("owner@example.com".into());
    let refused = work::log(&world.clerk, for_another.clone())
        .await
        .expect_err("not theirs");
    assert_eq!(code(&refused), "project.not_your_hours");
    let mut for_the_clerk = hours(&task.id, "2");
    for_the_clerk.person = Some("clerk@example.com".into());
    let written = work::log(&world.owner, for_the_clerk).await?;
    assert_eq!(written.person, "clerk@example.com");
    assert_eq!(
        written.written_by, "owner@example.com",
        "the line names who wrote it"
    );
    // The clerk did not write it, so the clerk does not correct it.
    let refused = work::correct(
        &world.clerk,
        HoursChange {
            id: written.id.clone(),
            version: written.version,
            hours: Some(d("3")),
            text: None,
        },
    )
    .await
    .expect_err("not theirs to correct");
    assert_eq!(code(&refused), "project.not_yours_to_correct");
    // Their own, on the day they wrote it, they do.
    let own = work::log(&world.clerk, hours(&task.id, "1")).await?;
    let corrected = work::correct(
        &world.clerk,
        HoursChange {
            id: own.id.clone(),
            version: own.version,
            hours: Some(d("1.25")),
            text: Some(Some("Fixed the header".into())),
        },
    )
    .await?;
    assert_eq!(corrected.hours, d("1.25"));
    assert_eq!(corrected.text.as_deref(), Some("Fixed the header"));
    Ok(())
}

#[tokio::test]
async fn where_a_project_stands_is_read_from_its_tasks_and_hours() -> Result<()> {
    // invariant 1070
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let mut input = a_task(&project.id, "Home page");
    input.assignee = Some("clerk@example.com".into());
    input.planned_hours = Some(d("10"));
    let task = work::add_task(&world.owner, input).await?;
    work::log(&world.clerk, hours(&task.id, "6")).await?;
    let three = work::log(&world.clerk, hours(&task.id, "3")).await?;
    let stands = work::project(&world.owner, &project.id).await?;
    assert_eq!((stands.planned, stands.logged), (d("10"), d("9")));
    let clerk = stands
        .by_person
        .iter()
        .find(|row| row.person == "clerk@example.com")
        .expect("the clerk's row");
    assert_eq!((clerk.planned, clerk.logged), (d("10"), d("9")));
    // A line taken away lowers what is logged at once: nothing kept it.
    work::remove(&world.clerk, &three.id).await?;
    let stands = work::project(&world.owner, &project.id).await?;
    assert_eq!(stands.logged, d("6"));
    // And no column on a project or a task holds a total.
    for field in ["logged_hours", "done", "tasks", "logged", "planned"] {
        assert!(
            !xlarge_module_project::SCHEMA.contains(&format!("FIELD OVERWRITE {field} ON project")),
            "{field} is stored"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_task_shows_the_hours_left_and_the_hours_over_its_plan() -> Result<()> {
    // Remaining and over are read, never stored. No hourly cost exists, so
    // nothing here multiplies hours into a project cost.
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let mut under = a_task(&project.id, "Home page");
    under.planned_hours = Some(d("8"));
    let under = work::add_task(&world.owner, under).await?;
    work::log(&world.clerk, hours(&under.id, "2")).await?;
    let mut over = a_task(&project.id, "Checkout");
    over.planned_hours = Some(d("1"));
    let over = work::add_task(&world.owner, over).await?;
    work::log(&world.clerk, hours(&over.id, "1.5")).await?;
    let stands = work::project(&world.owner, &project.id).await?;
    let shown = |id: &str| {
        stands
            .all
            .iter()
            .find(|task| task.row.id == id)
            .expect("the task")
    };
    let home = shown(&under.id);
    assert_eq!((home.remaining_hours, home.over_hours), (d("6"), d("0")));
    let checkout = shown(&over.id);
    assert_eq!(
        (checkout.remaining_hours, checkout.over_hours),
        (d("-0.5"), d("0.5"))
    );
    let card = work::task(&world.owner, &over.id).await?;
    let number = |key: &str| {
        Decimal::from_str_exact(card[key].as_str().expect("a decimal")).expect("the hours as text")
    };
    assert_eq!(
        (number("remainingHours"), number("overHours")),
        (d("-0.5"), d("0.5"))
    );
    assert!(card.get("cost").is_none());
    for field in ["remaining_hours", "over_hours"] {
        assert!(
            !xlarge_module_project::SCHEMA.contains(field),
            "{field} is stored"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_project_shows_the_records_it_links_and_no_other_projects() -> Result<()> {
    use xlarge_module_project::links::{self, NewLink};
    let world = ready().await?;
    let website = work::create(&world.owner, a_project("Website")).await?;
    let other = work::create(&world.owner, a_project("Catalogue")).await?;
    let mut made = Vec::new();
    for (kind, foreign_id, label) in [
        ("purchase", "PO1", "Paper"),
        ("transfer", "TR1", "Shelves"),
        ("manufacturing", "MO1", "Boxes"),
        ("expense", "EX1", "Taxi"),
    ] {
        made.push(
            links::add_link(
                &world.handle,
                NewLink {
                    project: website.id.clone(),
                    kind: kind.into(),
                    foreign_id: foreign_id.into(),
                    label: label.into(),
                },
            )
            .await?,
        );
    }
    assert_eq!(
        made.iter()
            .map(|link| link.kind.as_str())
            .collect::<Vec<_>>(),
        ["purchase", "transfer", "manufacturing", "expense"]
    );
    let on_website = links::links(&world.handle, &Page::default(), Some(&website.id)).await?;
    assert_eq!(on_website.rows.len(), 4);
    let on_other = links::links(&world.handle, &Page::default(), Some(&other.id)).await?;
    assert!(on_other.rows.is_empty(), "the other project has no links");
    links::add_link(
        &world.handle,
        NewLink {
            project: other.id.clone(),
            kind: "expense".into(),
            foreign_id: "EX9".into(),
            label: "Lunch".into(),
        },
    )
    .await?;
    let on_website = links::links(&world.handle, &Page::default(), Some(&website.id)).await?;
    assert!(
        on_website
            .rows
            .iter()
            .all(|link| link.project == website.id)
    );
    assert_eq!(on_website.rows.len(), 4);
    let refused = links::add_link(
        &world.handle,
        NewLink {
            project: website.id.clone(),
            kind: "loan".into(),
            foreign_id: "NO1".into(),
            label: "Nope".into(),
        },
    )
    .await
    .expect_err("not a kind this project links");
    assert_eq!(code(&refused), "project.bad_link_kind");
    let again = links::add_link(
        &world.handle,
        NewLink {
            project: website.id,
            kind: "purchase".into(),
            foreign_id: "PO1".into(),
            label: "Paper again".into(),
        },
    )
    .await
    .expect_err("the same record twice");
    assert_eq!(code(&again), "project.link_already");
    for name in [
        "purchase_order",
        "stock_transfer",
        "mfg_order",
        "expense_claim",
    ] {
        assert!(
            !include_str!("../src/links.rs").contains(name),
            "{name} is read"
        );
    }
    Ok(())
}

#[tokio::test]
async fn hours_removed_twice_are_removed_once() -> Result<()> {
    // invariant 1077
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    let line = work::log(&world.clerk, hours(&task.id, "2")).await?;
    assert!(work::remove(&world.clerk, &line.id).await?.removed);
    assert!(
        !work::remove(&world.clerk, &line.id).await?.removed,
        "the second time says nothing was removed, and does not fail"
    );
    // And the day it was on is free again.
    work::log(&world.clerk, hours(&task.id, "24")).await?;
    Ok(())
}

#[tokio::test]
async fn billed_hours_are_kept_as_they_were() -> Result<()> {
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    let line = work::log(&world.clerk, hours(&task.id, "2")).await?;
    world
        .handle
        .conn()
        .query("UPDATE type::record('project_hours', $id) SET billed_by = 'ORDER', version = version + 1")
        .bind(("id", line.id.clone()))
        .await
        .map_err(AppError::from)?;
    let refused = work::correct(
        &world.owner,
        HoursChange {
            id: line.id.clone(),
            version: line.version + 1,
            hours: Some(d("3")),
            text: None,
        },
    )
    .await
    .expect_err("billed");
    assert_eq!(code(&refused), "project.billed");
    let refused = work::remove(&world.owner, &line.id)
        .await
        .expect_err("billed");
    assert_eq!(code(&refused), "project.billed");
    // Nor past the code: the schema keeps a billed line's hours and words.
    for statement in [
        "UPDATE type::record('project_hours', $id) SET hours = 5dec, version = version + 1",
        "DELETE type::record('project_hours', $id)",
    ] {
        let written = world
            .handle
            .conn()
            .query(statement)
            .bind(("id", line.id.clone()))
            .await
            .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
        assert!(written.is_err(), "{statement}: {written:?}");
    }
    // Billing needs a workspace with sales.
    let refused = work::bill(
        &world.owner,
        serde_json::from_value(serde_json::json!({ "id": project.id, "version": project.version }))
            .expect("a bill"),
    )
    .await
    .expect_err("no sales here");
    assert_eq!(code(&refused), "project.no_sales");
    Ok(())
}

#[tokio::test]
async fn a_project_closes_and_reopens_but_not_with_a_task_in_progress() -> Result<()> {
    // invariant 1123
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    let doing = work::update_task(&world.clerk, moved(&task.id, task.version, "doing")).await?;
    let refused = work::step(
        &world.owner,
        At {
            id: project.id.clone(),
            version: project.version,
        },
        "active",
        "closed",
    )
    .await
    .expect_err("a task in progress");
    assert_eq!(code(&refused), "project.task_in_progress");
    work::update_task(&world.clerk, moved(&task.id, doing.version, "done")).await?;
    let closed = work::step(
        &world.owner,
        At {
            id: project.id.clone(),
            version: project.version,
        },
        "active",
        "closed",
    )
    .await?;
    assert_eq!(closed.state, "closed");
    // A closed project takes no hours and no task.
    let refused = work::log(&world.clerk, hours(&task.id, "1"))
        .await
        .expect_err("closed");
    assert_eq!(code(&refused), "project.closed");
    let refused = work::add_task(&world.owner, a_task(&project.id, "More"))
        .await
        .expect_err("closed");
    assert_eq!(code(&refused), "project.closed");
    // Nor past the code.
    let written = world
        .handle
        .conn()
        .query("CREATE project_task SET project = type::record('project', $id), name = 'More'")
        .bind(("id", project.id.clone()))
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    assert!(
        written.is_err(),
        "a closed project takes no task: {written:?}"
    );
    let reopened = work::step(
        &world.owner,
        At {
            id: closed.id.clone(),
            version: closed.version,
        },
        "closed",
        "active",
    )
    .await?;
    assert_eq!(reopened.state, "active");
    work::log(&world.clerk, hours(&task.id, "1")).await?;
    Ok(())
}

#[tokio::test]
async fn a_project_s_card_changes_only_what_is_named() -> Result<()> {
    let world = ready().await?;
    let mut input = a_project("Website");
    input.note = Some("For the spring".into());
    let project = work::create(&world.owner, input).await?;
    let changed = work::update(
        &world.owner,
        serde_json::from_value::<ProjectChange>(serde_json::json!({
            "id": project.id, "version": project.version, "rate": "1500"
        }))
        .expect("a change"),
    )
    .await?;
    assert_eq!(changed.rate, Some(d("1500")));
    assert_eq!(changed.note.as_deref(), Some("For the spring"), "kept");
    let refused = work::update(
        &world.owner,
        serde_json::from_value::<ProjectChange>(serde_json::json!({
            "id": project.id, "version": project.version, "rate": "-1"
        }))
        .expect("a change"),
    )
    .await
    .expect_err("below nought");
    assert_eq!(code(&refused), "project.bad_rate");
    Ok(())
}

#[tokio::test]
async fn one_workspace_never_reads_another_s_projects_tasks_or_hours() -> Result<()> {
    // invariant 1112
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    let line = work::log(&world.clerk, hours(&task.id, "2")).await?;
    let other = workspace(&world.db, "beta").await?;
    let theirs = person(&world.db, "beta", "owner@beta.example", Role::Owner).await?;
    let listed = work::projects(&other, Page::default(), Default::default()).await?;
    assert!(listed.rows.is_empty(), "another workspace's list is empty");
    for (found, what) in [
        (
            work::project_row(&other, &project.id).await.err(),
            "project",
        ),
        (work::task_row(&other, &task.id).await.err(), "task"),
        (work::hours_row(&other, &line.id).await.err(), "hours"),
    ] {
        assert!(
            found.is_some_and(|err| err.code.starts_with("project.no_such")),
            "{what}"
        );
    }
    let refused = work::log(&theirs, hours(&task.id, "1"))
        .await
        .expect_err("not theirs");
    assert_eq!(code(&refused), "project.no_such_task");
    Ok(())
}

#[tokio::test]
async fn projects_and_their_tasks_never_touch_work_orders() -> Result<()> {
    // invariant 764: the project module's tables are its own, and
    // nothing it runs names a work order; its tasks are a list of their own.
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Website")).await?;
    let task = work::add_task(&world.owner, a_task(&project.id, "Home page")).await?;
    work::update_task(&world.clerk, moved(&task.id, task.version, "doing")).await?;
    let defined: Vec<&str> = xlarge_module_project::SCHEMA
        .lines()
        .filter_map(|line| line.strip_prefix("DEFINE TABLE OVERWRITE "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    assert_eq!(
        defined,
        [
            "project",
            "project_task",
            "project_hours",
            "project_day",
            "project_sale_line",
            "project_stage",
            "project_tag",
            "project_task_tag",
            "project_task_assignee",
            "project_link",
            "project_task_dependency",
            "project_dependency_lock",
            "project_milestone",
            "project_recurrence",
            "project_template",
            "project_template_line",
            "project_share",
            "project_update",
        ]
    );
    for source in [
        include_str!("../src/work.rs"),
        include_str!("../src/actions.rs"),
        include_str!("../src/hooks.rs"),
        include_str!("../src/plan.rs"),
        include_str!("../src/links.rs"),
        include_str!("../src/slice.rs"),
        include_str!("../src/slice/definitions.rs"),
        include_str!("../src/slice/dependencies.rs"),
        include_str!("../src/slice/milestones.rs"),
        include_str!("../src/slice/recurrences.rs"),
        include_str!("../src/slice/templates.rs"),
        include_str!("../src/share.rs"),
        include_str!("../src/published.rs"),
        xlarge_module_project::SCHEMA,
    ] {
        assert!(!source.contains("work_order"), "a work order is named");
    }
    Ok(())
}

#[tokio::test]
async fn the_latest_status_is_the_one_written_last_and_an_earlier_one_stays() -> Result<()> {
    let world = ready().await?;
    let project = work::create(&world.owner, a_project("Bridge")).await?;
    let open = work::project(&world.owner, &project.id).await?;
    assert_eq!(open.latest_status, None);
    let first =
        work::add_status(&world.owner, a_status(&project.id, "on_track", "Piers in")).await?;
    assert_eq!(first.status, "on_track");
    assert_eq!(first.day, "2026-11-17");
    assert_eq!(first.note.as_deref(), Some("The span is late"));
    let second = work::add_status(
        &world.owner,
        a_status(&project.id, "at_risk", "The span is late"),
    )
    .await?;
    let card = work::project(&world.owner, &project.id).await?;
    assert_eq!(card.latest_status.as_deref(), Some("at_risk"));
    assert_eq!(card.latest_title.as_deref(), Some("The span is late"));
    assert_eq!(card.latest_day.as_deref(), Some("2026-11-17"));
    assert_eq!(card.latest_note.as_deref(), Some("The span is late"));
    assert_ne!(first.id, second.id);
    let refused = work::add_status(
        &world.owner,
        a_status(&project.id, "late", "No such standing"),
    )
    .await
    .expect_err("no such standing");
    assert_eq!(code(&refused), "project.bad_status");
    let removed = world
        .handle
        .conn()
        .query("DELETE project_update")
        .await
        .and_then(|mut answer| answer.take::<Vec<serde_json::Value>>(0));
    let err = removed.expect_err("an update is kept");
    assert!(err.to_string().contains("project.update_kept"), "{err}");
    Ok(())
}
