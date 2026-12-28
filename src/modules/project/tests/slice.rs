//! Dependencies, milestones, recurring tasks and templates (spec 183).
//! A milestone stores a day and no amount.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use xlarge_module_project::model::{NewProject, NewTask, TaskChange};
use xlarge_module_project::slice::{
    self, ApplyTemplate, NewDependency, NewMilestone, NewTemplate, NewTemplateLine, PlaceMilestone,
    ReachMilestone, SetRecurrence,
};
use xlarge_module_project::work;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

async fn ready() -> Result<(Handle, Ctx)> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-13T09:00:00Z").expect("an instant"));
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_uom::migrate(&handle).await?;
    xlarge_module_uom::actions::seed(&handle).await?;
    xlarge_module_products::migrate(&handle).await?;
    xlarge_module_project::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "owner@example.com".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((handle, owner))
}

fn refused(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

fn page() -> Page {
    Page {
        cursor: None,
        limit: None,
        query: None,
    }
}

async fn project(owner: &Ctx, name: &str) -> Result<xlarge_module_project::model::ProjectRow> {
    work::create(
        owner,
        NewProject {
            name: name.into(),
            partner: None,
            manager: None,
            starts_on: None,
            deadline: None,
            note: None,
            rate: None,
            service: None,
        },
    )
    .await
}

async fn task(
    owner: &Ctx,
    project: &str,
    name: &str,
    deadline: Option<&str>,
) -> Result<xlarge_module_project::model::TaskRow> {
    work::add_task(
        owner,
        NewTask {
            id: project.into(),
            name: name.into(),
            assignee: None,
            parent: None,
            priority: None,
            planned_hours: None,
            deadline: deadline.map(str::to_string),
            note: None,
        },
    )
    .await
}

#[tokio::test]
async fn the_task_picker_searches_the_whole_label_in_a_company_session() -> Result<()> {
    let (_, owner) = ready().await?;
    // turkish-on-purpose: the picker folds both Turkish forms of I across the label.
    let project = project(&owner, "İzmir").await?;
    let wanted = task(&owner, &project.id, "Yazı", None).await?;
    task(&owner, &project.id, "Review", None).await?;
    let found = work::open_tasks(
        owner.handle(),
        Page {
            query: Some("IZMIR: YAZI".into()),
            ..page()
        },
    )
    .await?;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].id, wanted.id);
    Ok(())
}

async fn finish(
    owner: &Ctx,
    id: &str,
    version: i64,
) -> Result<xlarge_module_project::model::TaskRow> {
    work::update_task(
        owner,
        TaskChange {
            id: id.into(),
            version,
            name: None,
            assignee: None,
            state: Some("done".into()),
            priority: None,
            planned_hours: None,
            deadline: None,
            note: None,
        },
    )
    .await
}

#[test]
fn a_milestone_stores_no_amount() {
    let schema = xlarge_module_project::SCHEMA;
    let start = schema
        .find("DEFINE TABLE OVERWRITE project_milestone")
        .expect("the milestone table");
    let rest = &schema[start..];
    let end = rest
        .find("DEFINE TABLE OVERWRITE project_recurrence")
        .expect("the next table");
    let table = &rest[..end];
    assert!(!table.contains("decimal"), "{table}");
    assert!(!table.contains("amount") && !table.contains("price") && !table.contains("rate"));
    let refused = serde_json::from_str::<ReachMilestone>(
        r#"{"id":"x","version":1,"reachedOn":"2026-11-01","amount":"1"}"#,
    );
    assert!(refused.is_err(), "{refused:?}");
}

#[tokio::test]
async fn a_task_waits_on_another_and_is_not_done_while_that_one_is_open() -> Result<()> {
    let (handle, owner) = ready().await?;
    let site = project(&owner, "Website").await?;
    let other = project(&owner, "Other").await?;
    let build = task(&owner, &site.id, "Build", None).await?;
    let review = task(&owner, &site.id, "Review", None).await?;
    let ship = task(&owner, &site.id, "Ship", None).await?;
    let abroad = task(&owner, &other.id, "Abroad", None).await?;

    refused(
        slice::add_dependency(
            &handle,
            NewDependency {
                task: build.id.clone(),
                waits_on: build.id.clone(),
            },
        )
        .await,
        "project.bad_dependency",
    );
    refused(
        slice::add_dependency(
            &handle,
            NewDependency {
                task: build.id.clone(),
                waits_on: abroad.id.clone(),
            },
        )
        .await,
        "project.bad_dependency",
    );

    slice::add_dependency(
        &handle,
        NewDependency {
            task: review.id.clone(),
            waits_on: build.id.clone(),
        },
    )
    .await?;
    slice::add_dependency(
        &handle,
        NewDependency {
            task: ship.id.clone(),
            waits_on: review.id.clone(),
        },
    )
    .await?;
    refused(
        slice::add_dependency(
            &handle,
            NewDependency {
                task: build.id.clone(),
                waits_on: ship.id.clone(),
            },
        )
        .await,
        "project.dependency_cycle",
    );
    refused(
        slice::add_dependency(
            &handle,
            NewDependency {
                task: review.id.clone(),
                waits_on: build.id.clone(),
            },
        )
        .await,
        "project.dependency_already",
    );

    let review = work::task_row(&handle, &review.id).await?;
    refused(
        finish(&owner, &review.id, review.version).await,
        "project.blocked",
    );
    let build = work::task_row(&handle, &build.id).await?;
    finish(&owner, &build.id, build.version).await?;
    let review = work::task_row(&handle, &review.id).await?;
    let review = finish(&owner, &review.id, review.version).await?;
    assert_eq!(review.state, "done");

    let waiting = slice::dependencies(&handle, &ship.id).await?;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].state, "done");
    let cleared = slice::remove_dependency(
        &handle,
        NewDependency {
            task: ship.id.clone(),
            waits_on: review.id.clone(),
        },
    )
    .await?;
    assert!(cleared.removed);
    assert!(slice::dependencies(&handle, &ship.id).await?.is_empty());
    Ok(())
}

/// A circle of three tasks is kept by the database, not only by the action.
///
/// The action loads every edge, checks, then creates in a later transaction.
/// A writer that skips the action, and two writers whose checks both passed,
/// close the circle unless the create itself refuses it.
#[tokio::test]
async fn a_circle_of_three_tasks_is_refused_by_the_database() -> Result<()> {
    let (handle, owner) = ready().await?;
    let site = project(&owner, "Website").await?;
    let first = task(&owner, &site.id, "First", None).await?;
    let second = task(&owner, &site.id, "Second", None).await?;
    let third = task(&owner, &site.id, "Third", None).await?;
    slice::add_dependency(
        &handle,
        NewDependency {
            task: second.id.clone(),
            waits_on: first.id.clone(),
        },
    )
    .await?;
    slice::add_dependency(
        &handle,
        NewDependency {
            task: third.id.clone(),
            waits_on: second.id.clone(),
        },
    )
    .await?;
    let closed = raw_dependency(&handle, &first.id, &third.id).await;
    refused(closed, "project.dependency_cycle");
    assert!(
        slice::dependencies(&handle, &first.id).await?.is_empty(),
        "the edge that closed the circle was kept"
    );
    Ok(())
}

/// Two adds at once close a circle the action's earlier read cannot see.
///
/// A already waits on B. One writer makes C wait on A, the other makes B
/// wait on C. Neither edge is the reverse of an edge that exists yet, so
/// each circle check passes. Together they are A, B, C, A. The create is
/// what must let only one through.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_adds_cannot_close_a_circle_together() -> Result<()> {
    for window in [false, true] {
        let (handle, owner) = ready().await?;
        xlarge_module_project::seed(&handle).await?;
        for round in 0..20 {
            let site = project(&owner, &format!("Website {round}")).await?;
            let first = task(&owner, &site.id, "First", None).await?;
            let second = task(&owner, &site.id, "Second", None).await?;
            let third = task(&owner, &site.id, "Third", None).await?;
            slice::add_dependency(
                &handle,
                NewDependency {
                    task: first.id.clone(),
                    waits_on: second.id.clone(),
                },
            )
            .await?;

            let pause = if window { "SLEEP 15ms;" } else { "" };
            let mut writers = Vec::new();
            for (task_id, waits_id) in [
                (third.id.clone(), first.id.clone()),
                (second.id.clone(), third.id.clone()),
            ] {
                let own = handle.own_session().await?;
                let body = format!(
                    "{pause} CREATE project_task_dependency SET
                         task = type::record('project_task', $task),
                         waits_on = type::record('project_task', $waits)"
                );
                writers.push(tokio::spawn(async move {
                    own.guarded(body)
                        .bind("task", task_id)
                        .bind("waits", waits_id)
                        .run()
                        .await
                        .map(|_| ())
                }));
            }
            let mut won = 0;
            let mut refusals = Vec::new();
            for writer in writers {
                match writer.await.expect("a writer panicked") {
                    Ok(()) => won += 1,
                    Err(err) => refusals.push(err.code),
                }
            }
            assert_eq!(
                won, 1,
                "window={window} round={round}: both edges landed and the tasks wait in a circle"
            );
            assert_eq!(
                refusals,
                vec!["project.dependency_cycle".to_string()],
                "window={window} round={round}: the loser was not refused for the circle"
            );
        }
    }
    Ok(())
}

/// A later grant still finds the dependency lock, and does not move its clock.
///
/// The row has to appear on a workspace granted before it existed. A second
/// apply must leave it, because the migration rehearsal compares that row.
#[tokio::test]
async fn granting_again_leaves_the_dependency_lock_clock() -> Result<()> {
    let (handle, _owner) = ready().await?;
    xlarge_module_project::seed(&handle).await?;
    let first = lock_clock(&handle).await?;
    xlarge_module_project::seed(&handle).await?;
    let second = lock_clock(&handle).await?;
    assert_eq!(first, second);
    Ok(())
}

async fn lock_clock(handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE <string> at FROM ONLY project_dependency_lock:only")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let clock: Option<String> = response
        .take(0usize)
        .map_err(xlarge_platform::error::AppError::from)?;
    Ok(clock.expect("the dependency lock"))
}

async fn raw_dependency(handle: &Handle, task: &str, waits: &str) -> Result<()> {
    handle
        .guarded(
            "CREATE project_task_dependency SET
                 task = type::record('project_task', $task),
                 waits_on = type::record('project_task', $waits)",
        )
        .bind("task", task.to_string())
        .bind("waits", waits.to_string())
        .run()
        .await
        .map(|_| ())
}

#[tokio::test]
async fn a_milestone_is_a_day_on_its_project_and_a_task_stands_on_it() -> Result<()> {
    let (handle, owner) = ready().await?;
    let site = project(&owner, "Website").await?;
    let other = project(&owner, "Other").await?;
    let launch = slice::add_milestone(
        &handle,
        NewMilestone {
            project: site.id.clone(),
            name: " Launch ".into(),
            deadline: Some("2026-11-01".into()),
        },
    )
    .await?;
    assert_eq!(launch.name, "Launch");
    assert!(launch.reached_on.is_none());
    refused(
        slice::add_milestone(
            &handle,
            NewMilestone {
                project: site.id.clone(),
                name: "launch".into(),
                deadline: None,
            },
        )
        .await,
        "project.milestone_taken",
    );
    let reached = slice::reach_milestone(
        &handle,
        ReachMilestone {
            id: launch.id.clone(),
            version: launch.version,
            reached_on: Some(Some("2026-11-02".into())),
        },
    )
    .await?;
    assert_eq!(reached.reached_on.as_deref(), Some("2026-11-02"));

    let home = task(&owner, &site.id, "Home", None).await?;
    let placed = slice::place_milestone(
        &owner,
        PlaceMilestone {
            id: home.id.clone(),
            version: home.version,
            milestone: Some(Some(launch.id.clone())),
        },
    )
    .await?;
    assert_eq!(placed.version, home.version + 1);
    let abroad = task(&owner, &other.id, "Abroad", None).await?;
    refused(
        slice::place_milestone(
            &owner,
            PlaceMilestone {
                id: abroad.id,
                version: abroad.version,
                milestone: Some(Some(launch.id)),
            },
        )
        .await,
        "project.milestone_other_project",
    );
    let listed = slice::milestones(&handle, &page(), Some(&site.id)).await?;
    assert_eq!(listed.rows.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_done_task_opens_the_next_one_until_its_day() -> Result<()> {
    let (handle, owner) = ready().await?;
    let site = project(&owner, "Website").await?;
    let first = task(&owner, &site.id, "Standup", Some("2026-10-13")).await?;
    let rule = slice::set_recurrence(
        &owner,
        SetRecurrence {
            task: first.id.clone(),
            every: "week".into(),
            step: 1,
            until: Some("2026-10-27".into()),
        },
    )
    .await?;
    assert!(!rule.ended);
    refused(
        slice::set_recurrence(
            &owner,
            SetRecurrence {
                task: first.id.clone(),
                every: "year".into(),
                step: 1,
                until: None,
            },
        )
        .await,
        "project.bad_every",
    );

    let mut current = first;
    let mut seen = BTreeMap::from([("2026-10-13".to_string(), "todo".to_string())]);
    for _ in 0..3 {
        current = work::task_row(&handle, &current.id).await?;
        current = finish(&owner, &current.id, current.version).await?;
        let shown = work::project(&owner, &site.id).await?;
        seen = shown
            .all
            .iter()
            .map(|task| {
                (
                    task.row.deadline.clone().unwrap_or_default(),
                    task.row.state.clone(),
                )
            })
            .collect();
        current = shown
            .all
            .iter()
            .filter(|task| task.row.state != "done")
            .map(|task| task.row.clone())
            .next()
            .unwrap_or(current);
    }
    assert_eq!(seen.get("2026-10-13").map(String::as_str), Some("done"));
    assert_eq!(seen.get("2026-10-20").map(String::as_str), Some("done"));
    assert_eq!(seen.get("2026-10-27").map(String::as_str), Some("done"));
    assert!(!seen.contains_key("2026-11-03"));
    let mut response = handle
        .conn()
        .query("SELECT ended FROM project_recurrence")
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let rows: Vec<serde_json::Value> = response
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["ended"], true);
    Ok(())
}

/// Setting the rule after the task is already done must return the rule
/// that now sits on the next task. The old read looked at the finished
/// task, found nothing, and reported failure after the next task existed.
#[tokio::test]
async fn a_repeat_set_on_a_finished_task_returns_the_rule_on_the_next_one() -> Result<()> {
    let (_handle, owner) = ready().await?;
    let site = project(&owner, "Website").await?;
    let first = task(&owner, &site.id, "Standup", Some("2026-10-13")).await?;
    let done = finish(&owner, &first.id, first.version).await?;
    assert_eq!(done.state, "done");
    let rule = slice::set_recurrence(
        &owner,
        SetRecurrence {
            task: first.id.clone(),
            every: "week".into(),
            step: 1,
            until: None,
        },
    )
    .await?;
    assert!(!rule.ended);
    assert_ne!(rule.task, first.id);
    let shown = work::project(&owner, &site.id).await?;
    let open: Vec<_> = shown
        .all
        .iter()
        .filter(|task| task.row.state != "done")
        .collect();
    assert_eq!(open.len(), 1);
    assert_eq!(rule.task, open[0].row.id);
    assert_eq!(open[0].row.deadline.as_deref(), Some("2026-10-20"));
    Ok(())
}

#[tokio::test]
async fn a_template_fills_a_project_with_one_level_of_tasks() -> Result<()> {
    let (handle, owner) = ready().await?;
    let site = project(&owner, "Website").await?;
    let template = slice::add_template(
        &handle,
        NewTemplate {
            name: " Launch ".into(),
        },
    )
    .await?;
    assert_eq!(template.name, "Launch");
    refused(
        slice::apply_template(
            &owner,
            ApplyTemplate {
                project: site.id.clone(),
                template: template.id.clone(),
            },
        )
        .await,
        "project.template_empty",
    );
    slice::add_template_line(
        &handle,
        NewTemplateLine {
            template: template.id.clone(),
            name: "Design".into(),
            place: 0,
            parent_place: None,
            planned_hours: Some(Decimal::new(2, 0)),
            priority: Some(1),
        },
    )
    .await?;
    refused(
        slice::add_template_line(
            &handle,
            NewTemplateLine {
                template: template.id.clone(),
                name: "Nested".into(),
                place: 1,
                parent_place: Some(9),
                planned_hours: None,
                priority: None,
            },
        )
        .await,
        "project.bad_template_parent",
    );
    slice::add_template_line(
        &handle,
        NewTemplateLine {
            template: template.id.clone(),
            name: "Review".into(),
            place: 1,
            parent_place: Some(0),
            planned_hours: None,
            priority: None,
        },
    )
    .await?;
    let applied = slice::apply_template(
        &owner,
        ApplyTemplate {
            project: site.id.clone(),
            template: template.id.clone(),
        },
    )
    .await?;
    assert_eq!(applied.tasks.len(), 2);
    let shown = work::project(&owner, &site.id).await?;
    let design = shown
        .all
        .iter()
        .find(|task| task.row.name == "Design")
        .expect("design");
    let review = shown
        .all
        .iter()
        .find(|task| task.row.name == "Review")
        .expect("review");
    assert!(design.row.parent.is_none());
    assert_eq!(review.row.parent.as_deref(), Some(design.row.id.as_str()));
    assert_eq!(design.row.planned_hours, Decimal::new(2, 0));
    assert_eq!(design.row.priority, 1);
    Ok(())
}
