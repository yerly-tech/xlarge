//! One CAPA per source, closed only when the work and the check are done,
//! and the six cause categories kept once each (spec 100, decisions 1 and 3).

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_qms::actions;
use xlarge_module_qms::capa;
use xlarge_module_qms::model::{At, CATEGORIES, Filter, NewAction, NewCause, NewEffectiveness};
use xlarge_module_qms::{bridges, events, hooks};
use xlarge_module_quality::model::At as QualityAt;
use xlarge_module_quality::model::{
    Closing, NewCheck, NewComplaint, NewIncident, NewNonconformity, NewPoint, StateFilter,
};
use xlarge_module_quality::{complaints, issues as quality_issues};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::notify;
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_quality::migrate(&handle).await?;
    xlarge_module_qms::migrate(&handle).await?;
    for (email, role) in [
        ("owner@example.com", Role::Owner),
        ("operator@example.com", Role::Operator),
    ] {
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
    }
    let store = Store::in_memory();
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&db, &store, "acme", &grant.token).await?;
    Ok(World { db, handle, owner })
}

fn code(err: AppError) -> String {
    err.code
}

async fn nonconformity(world: &World, title: &str) -> Result<String> {
    Ok(quality_issues::open_nonconformity(
        &world.owner,
        NewNonconformity {
            title: title.into(),
            description: None,
            severity: None,
        },
    )
    .await?
    .row
    .id)
}

async fn numbers(handle: &Handle) -> Result<Vec<String>> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE number FROM capa ORDER BY number")
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn ask(ctx: &Ctx, name: &str, input: serde_json::Value) -> Result<serde_json::Value> {
    let action = actions::definitions()
        .into_iter()
        .find(|action| action.name == name)
        .expect(name);
    (action.handler)(ctx.clone(), input).await
}

/// A nonconformity opens one CAPA. The second attempt is no fault and points
/// at the first, and it does not take a second number.
#[tokio::test]
async fn a_nonconformity_opens_one_capa_and_the_second_points_at_the_first() -> Result<()> {
    let world = ready().await?;
    let source = nonconformity(&world, "The scale drifted").await?;
    let absent = capa::for_source(&world.owner, "nonconformity", &source).await?;
    assert!(absent.absent);
    assert!(!absent.present);

    let first = ask(
        &world.owner,
        "qms.open",
        json!({ "kind": "nonconformity", "id": source }),
    )
    .await?;
    assert_eq!(first["already"], false);
    assert_eq!(first["number"], "CAPA-2026-0001");
    assert_eq!(first["capa"]["title"], "The scale drifted");
    assert_eq!(first["capa"]["state"], "open");
    assert_eq!(first["next"]["screen"], "screen:qms.capa");
    assert_eq!(first["next"]["about"]["id"], first["id"]);
    assert!(first.get("said").is_none());

    let second = ask(
        &world.owner,
        "qms.open",
        json!({ "kind": "nonconformity", "id": source }),
    )
    .await?;
    assert_eq!(second["already"], true);
    assert_eq!(second["id"], first["id"]);
    assert_eq!(second["number"], "CAPA-2026-0001");
    assert_eq!(second["said"]["code"], "qms.already_open");
    assert_eq!(second["said"]["params"]["number"], "CAPA-2026-0001");
    assert_eq!(second["next"]["about"]["id"], first["id"]);

    let other = nonconformity(&world, "The log was late").await?;
    let next = capa::open_for(&world.owner, "nonconformity", &other).await?;
    assert!(!next.already);
    assert_eq!(next.number, "CAPA-2026-0002");
    assert_eq!(
        numbers(&world.handle).await?,
        vec!["CAPA-2026-0001".to_string(), "CAPA-2026-0002".to_string()]
    );

    let record = quality_issues::nonconformity(&world.handle, &source).await?;
    assert!(record.row.capa_opened);

    let present = capa::for_source(&world.owner, "nonconformity", &source).await?;
    assert!(present.present);
    assert_eq!(present.number.as_deref(), Some("CAPA-2026-0001"));
    assert_eq!(
        code(
            capa::open_for(&world.owner, "audit_finding", &source)
                .await
                .unwrap_err()
        ),
        "qms.no_such_source"
    );
    Ok(())
}

/// Open refuses a close. In progress refuses until the action is done and
/// effectiveness is recorded. Then it closes, and a closed one takes no more.
#[tokio::test]
async fn a_capa_closes_only_after_its_actions_and_its_effectiveness() -> Result<()> {
    let world = ready().await?;
    let source = nonconformity(&world, "A record sat unsigned").await?;
    let opened = capa::open_for(&world.owner, "nonconformity", &source).await?;
    let err = capa::close(
        &world.owner,
        At {
            id: opened.id.clone(),
            version: opened.capa.row.version,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.cannot_move");

    let started = capa::start(
        &world.owner,
        At {
            id: opened.id.clone(),
            version: opened.capa.row.version,
        },
    )
    .await?;
    assert_eq!(started.row.state, "in_progress");
    assert!(!started.ready);
    let err = capa::close(
        &world.owner,
        At {
            id: started.row.id.clone(),
            version: started.row.version,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.not_ready");

    let with_action = capa::add_action(
        &world.owner,
        NewAction {
            id: started.row.id.clone(),
            version: started.row.version,
            kind: "corrective".into(),
            what: "Sign the record and retrain the clerk".into(),
            assignee: "operator@example.com".into(),
            due_on: "2026-10-07".into(),
        },
    )
    .await?;
    assert_eq!(with_action.actions.len(), 1);
    assert!(!with_action.actions[0].done);
    let err = capa::close(
        &world.owner,
        At {
            id: with_action.row.id.clone(),
            version: with_action.row.version,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.not_ready");

    let finished = capa::finish_action(&world.owner, &with_action.actions[0].id).await?;
    assert!(finished.actions[0].done);
    assert!(finished.actions[0].done_at.is_some());
    let err = capa::close(
        &world.owner,
        At {
            id: finished.row.id.clone(),
            version: finished.row.version,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.not_ready");

    let checked = capa::record_effectiveness(
        &world.owner,
        NewEffectiveness {
            id: finished.row.id.clone(),
            version: finished.row.version,
            effective: true,
            note: Some("The next ten records were signed".into()),
            checked_on: None,
        },
    )
    .await?;
    assert!(checked.ready);
    assert_eq!(
        checked
            .effectiveness
            .as_ref()
            .map(|row| row.checked_on.as_str()),
        Some("2026-09-30")
    );
    assert_eq!(
        checked
            .effectiveness
            .as_ref()
            .map(|row| row.checked_by.as_str()),
        Some("owner@example.com")
    );

    let closed = capa::close(
        &world.owner,
        At {
            id: checked.row.id.clone(),
            version: checked.row.version,
        },
    )
    .await?;
    assert_eq!(closed.row.state, "closed");
    assert!(!closed.open);
    assert!(closed.row.closed_at.is_some());

    let err = capa::add_action(
        &world.owner,
        NewAction {
            id: closed.row.id.clone(),
            version: closed.row.version,
            kind: "preventive".into(),
            what: "Too late".into(),
            assignee: "operator@example.com".into(),
            due_on: "2026-10-08".into(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.closed");
    let err = capa::add_cause(
        &world.owner,
        NewCause {
            id: closed.row.id.clone(),
            version: closed.row.version,
            category: "man".into(),
            note: Some("Too late".into()),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.closed");

    let open_ones = capa::list(
        &world.owner,
        Filter {
            cursor: None,
            limit: None,
            query: None,
            state: None,
        },
    )
    .await?;
    assert!(open_ones.rows.is_empty());
    let all = capa::list(
        &world.owner,
        Filter {
            cursor: None,
            limit: None,
            query: None,
            state: Some("all".into()),
        },
    )
    .await?;
    assert_eq!(all.rows.len(), 1);
    Ok(())
}

/// Each of the six categories once. A repeat is refused, and so is a word
/// that is not one of them.
#[tokio::test]
async fn the_six_cause_categories_are_kept_once_each() -> Result<()> {
    let world = ready().await?;
    let source = nonconformity(&world, "The method was the old one").await?;
    let mut capa = capa::open_for(&world.owner, "nonconformity", &source)
        .await?
        .capa;
    for category in CATEGORIES {
        capa = capa::add_cause(
            &world.owner,
            NewCause {
                id: capa.row.id.clone(),
                version: capa.row.version,
                category: category.into(),
                note: Some(format!("Seen in {category}")),
            },
        )
        .await?;
    }
    let kept: Vec<&str> = capa
        .causes
        .iter()
        .map(|cause| cause.category.as_str())
        .collect();
    let mut expected = CATEGORIES.to_vec();
    expected.sort_unstable();
    assert_eq!(kept, expected);
    let err = capa::add_cause(
        &world.owner,
        NewCause {
            id: capa.row.id.clone(),
            version: capa.row.version,
            category: "man".into(),
            note: Some("Again".into()),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.cause_kept");
    let err = capa::add_cause(
        &world.owner,
        NewCause {
            id: capa.row.id.clone(),
            version: capa.row.version,
            category: "weather".into(),
            note: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.no_such_category");
    Ok(())
}

/// Finishing an action twice is refused.
#[tokio::test]
async fn an_action_is_finished_once() -> Result<()> {
    let world = ready().await?;
    let source = nonconformity(&world, "A torque wrench was shared").await?;
    let opened = capa::open_for(&world.owner, "nonconformity", &source).await?;
    let with_action = capa::add_action(
        &world.owner,
        NewAction {
            id: opened.id,
            version: opened.capa.row.version,
            kind: "preventive".into(),
            what: "Give each bench its own wrench".into(),
            assignee: "owner@example.com".into(),
            due_on: "2026-10-01".into(),
        },
    )
    .await?;
    let err = capa::add_action(
        &world.owner,
        NewAction {
            id: with_action.row.id.clone(),
            version: with_action.row.version,
            kind: "sideways".into(),
            what: "No".into(),
            assignee: "owner@example.com".into(),
            due_on: "2026-10-01".into(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(err), "qms.no_such_kind");
    let action = with_action.actions[0].id.clone();
    capa::finish_action(&world.owner, &action).await?;
    let err = capa::finish_action(&world.owner, &action)
        .await
        .unwrap_err();
    assert_eq!(code(err), "qms.action_done");
    Ok(())
}

/// An incident and a complaint each open one. A closed nonconformity still
/// opens one; its own row is left as it was, because a closed record refuses
/// every later write.
#[tokio::test]
async fn each_quality_source_opens_one_and_a_closed_one_still_can() -> Result<()> {
    let world = ready().await?;
    let incident = quality_issues::report_incident(
        &world.owner,
        NewIncident {
            title: "The fridge alarm".into(),
            description: None,
            severity: None,
            happened_on: None,
        },
    )
    .await?;
    let from_incident = capa::open_for(&world.owner, "incident", &incident.row.id).await?;
    assert_eq!(from_incident.capa.row.title, "The fridge alarm");
    let again = capa::open_for(&world.owner, "incident", &incident.row.id).await?;
    assert!(again.already);
    assert_eq!(again.id, from_incident.id);

    let complaint = complaints::receive(
        &world.owner,
        NewComplaint {
            partner: None,
            customer_name: Some("Deniz Su".into()),
            title: "The report was late".into(),
            description: None,
            about: None,
            received_on: None,
        },
    )
    .await?;
    let from_complaint = capa::open_for(&world.owner, "complaint", &complaint.row.id).await?;
    assert!(from_complaint.capa.row.source_kind == "complaint");
    let complaint = complaints::get(&world.handle, &complaint.row.id).await?;
    assert!(complaint.row.capa_opened);

    let source = nonconformity(&world, "Already answered").await?;
    let opened = quality_issues::nonconformity(&world.handle, &source).await?;
    let moved = quality_issues::step_nonconformity(
        &world.owner,
        QualityAt {
            id: opened.row.id.clone(),
            version: opened.row.version,
        },
        "open",
        "investigating",
        None,
    )
    .await?;
    quality_issues::close_nonconformity(
        &world.owner,
        Closing {
            id: moved.row.id.clone(),
            version: moved.row.version,
            state: Some("closed".into()),
            closing_note: Some("Answered before the CAPA".into()),
        },
    )
    .await?;
    let late = capa::open_for(&world.owner, "nonconformity", &source).await?;
    assert_eq!(late.capa.row.title, "Already answered");
    let kept = quality_issues::nonconformity(&world.handle, &source).await?;
    assert!(!kept.row.capa_opened);
    assert_eq!(kept.row.state, "closed");
    Ok(())
}

/// A CAPA is not deleted, and it does not skip from open to closed.
#[tokio::test]
async fn a_capa_is_kept_and_moves_one_step() -> Result<()> {
    let world = ready().await?;
    let source = nonconformity(&world, "Kept").await?;
    let opened = capa::open_for(&world.owner, "nonconformity", &source).await?;
    let deleted = world
        .handle
        .conn()
        .query("DELETE type::record('capa', $id)")
        .bind(("id", opened.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from);
    assert_eq!(code(deleted.unwrap_err()), "qms.kept");
    let skipped = world
        .handle
        .conn()
        .query("UPDATE type::record('capa', $id) SET state = 'closed', version = version + 1")
        .bind(("id", opened.id))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from);
    assert_eq!(code(skipped.unwrap_err()), "qms.cannot_move");
    Ok(())
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
}

async fn follow_the_check(ctx: &Ctx, answer: serde_json::Value) -> Result<()> {
    let hook = hooks::definitions()
        .into_iter()
        .find(|hook| hook.name == "qms.follows_a_failing_check")
        .expect("the hook");
    (hook.handler)(ctx.clone(), json!({}), Some(answer)).await
}

/// A failing check opens one nonconformity and one CAPA. The hook again is
/// the same CAPA. A second check is a second source. A pass opens neither.
#[tokio::test]
async fn a_failing_check_opens_one_capa_and_a_pass_opens_none() -> Result<()> {
    let world = ready().await?;
    let point = quality_issues::add_point(
        &world.owner,
        NewPoint {
            name: "Fridge".into(),
            unit: Some("C".into()),
            min_value: Some(d("2")),
            max_value: Some(d("8")),
            note: None,
            scope: None,
        },
    )
    .await?;
    let pass = quality_issues::record_check(
        &world.owner,
        NewCheck {
            id: point.id.clone(),
            value: d("5"),
            made_on: None,
            note: None,
        },
    )
    .await?;
    assert!(pass.passed);
    follow_the_check(
        &world.owner,
        serde_json::to_value(&pass).expect("the check"),
    )
    .await?;
    assert!(numbers(&world.handle).await?.is_empty());

    let fail = quality_issues::record_check(
        &world.owner,
        NewCheck {
            id: point.id.clone(),
            value: d("12"),
            made_on: None,
            note: None,
        },
    )
    .await?;
    assert!(!fail.passed);
    let answer = serde_json::to_value(&fail).expect("the check");
    follow_the_check(&world.owner, answer.clone()).await?;
    follow_the_check(&world.owner, answer).await?;
    let opened =
        quality_issues::nonconformities(&world.handle, Page::default(), StateFilter::default())
            .await?;
    assert_eq!(opened.rows.len(), 1);
    let capa = capa::for_source(&world.owner, "nonconformity", &opened.rows[0].id).await?;
    assert_eq!(capa.number.as_deref(), Some("CAPA-2026-0001"));
    assert!(opened.rows[0].capa_opened);
    let row = capa::get(&world.owner, capa.id.as_deref().expect("the capa")).await?;
    assert_eq!(row.row.title, opened.rows[0].title);
    assert_eq!(row.row.source_id, opened.rows[0].id);

    let again = quality_issues::record_check(
        &world.owner,
        NewCheck {
            id: point.id,
            value: d("13"),
            made_on: None,
            note: None,
        },
    )
    .await?;
    follow_the_check(
        &world.owner,
        serde_json::to_value(&again).expect("the check"),
    )
    .await?;
    assert_eq!(
        numbers(&world.handle).await?,
        vec!["CAPA-2026-0001".to_string(), "CAPA-2026-0002".to_string()]
    );
    Ok(())
}

/// The core listens for no vertical's event: a result out of specification
/// is a vertical's, and its glue follows it (spec 207 step 3.C). Quality
/// opens the nonconformity from the result's payload; `follow_result` then
/// opens one CAPA, however many times the glue calls it, and a result with no
/// nonconformity follows nothing.
#[tokio::test]
async fn a_result_out_of_specification_followed_by_a_vertical_opens_one_capa() -> Result<()> {
    assert!(
        events::definitions().is_empty(),
        "the core subscribes to no vertical's event"
    );
    let world = ready().await?;
    bridges::follow_result(&world.owner, "01JNOTHING").await?;
    bridges::follow_result(&world.owner, "  ").await?;
    assert!(numbers(&world.handle).await?.is_empty());

    let payload = json!({
        "sampleTest": "01JTEST",
        "sample": "01JSAMPLE",
        "sampleCode": "N-2026-0412",
        "parameter": "Lead",
        "value": "0.12",
        "minValue": null,
        "maxValue": "0.01",
    });
    quality_issues::from_result(&world.owner, &payload).await?;
    quality_issues::from_result(&world.owner, &payload).await?;
    bridges::follow_result(&world.owner, "01JTEST").await?;
    bridges::follow_result(&world.owner, "01JTEST").await?;

    let opened =
        quality_issues::nonconformities(&world.handle, Page::default(), StateFilter::default())
            .await?;
    assert_eq!(opened.rows.len(), 1);
    assert_eq!(opened.rows[0].title, "N-2026-0412 · Lead · 0.12");
    assert_eq!(
        numbers(&world.handle).await?,
        vec!["CAPA-2026-0001".to_string()]
    );
    let capa = capa::for_source(&world.owner, "nonconformity", &opened.rows[0].id).await?;
    assert!(capa.present);
    let row = capa::get(&world.owner, capa.id.as_deref().expect("the capa")).await?;
    assert_eq!(row.row.source_id, opened.rows[0].id);
    assert_eq!(row.row.title, "N-2026-0412 · Lead · 0.12");
    Ok(())
}

async fn action(world: &World, id: &str, version: i64, what: &str, due_on: &str) -> Result<i64> {
    let capa = capa::add_action(
        &world.owner,
        NewAction {
            id: id.into(),
            version,
            kind: "corrective".into(),
            what: what.into(),
            assignee: "operator@example.com".into(),
            due_on: due_on.into(),
        },
    )
    .await?;
    Ok(capa.row.version)
}

fn dues(rows: &[serde_json::Value]) -> Vec<String> {
    let mut found: Vec<String> = rows
        .iter()
        .map(|row| {
            row["params"]["dueOn"]
                .as_str()
                .expect("a due day")
                .to_string()
        })
        .collect();
    found.sort();
    found
}

async fn bells(handle: &Handle, rule: &str) -> Result<Vec<serde_json::Value>> {
    let mut response = handle
        .conn()
        .query("SELECT user, role, params FROM notification WHERE rule = $rule")
        .bind(("rule", rule.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn escalate_query(handle: &Handle) -> Result<String> {
    let mut response = handle
        .conn()
        .query("SELECT VALUE query FROM type::record('alert_rule', 'qms.escalate')")
        .await
        .map_err(AppError::from)?;
    let query: Option<String> = response.take(0).map_err(AppError::from)?;
    query.ok_or_else(|| AppError::internal("qms.rule_missing"))
}

/// An action past its due day tells its person once. After the owner's days
/// it tells the manager once. A day that has not arrived, and an action
/// already done, tell nobody. Setting the days is what the clock hears next,
/// and sowing the rules again does not put the old number back.
#[tokio::test]
async fn an_overdue_action_rings_its_person_once_and_then_the_manager() -> Result<()> {
    let world = ready().await?;
    let source = nonconformity(&world, "The probe drifted").await?;
    let opened = capa::open_for(&world.owner, "nonconformity", &source).await?;
    let mut version = opened.capa.row.version;
    version = action(
        &world,
        &opened.id,
        version,
        "Call the supplier",
        "2026-09-29",
    )
    .await?;
    version = action(
        &world,
        &opened.id,
        version,
        "Replace the probe",
        "2026-09-22",
    )
    .await?;
    version = action(&world, &opened.id, version, "File the note", "2026-09-30").await?;
    version = action(
        &world,
        &opened.id,
        version,
        "Retire the old form",
        "2026-09-23",
    )
    .await?;
    version = action(
        &world,
        &opened.id,
        version,
        "Already finished",
        "2026-09-22",
    )
    .await?;
    let capa = capa::get(&world.owner, &opened.id).await?;
    assert_eq!(capa.row.version, version);
    let finished = capa
        .actions
        .iter()
        .find(|action| action.what == "Already finished")
        .expect("the finished action");
    capa::finish_action(&world.owner, &finished.id).await?;

    xlarge_module_qms::seed(&world.handle).await?;
    let setting = xlarge_module_qms::alerts::escalation(&world.handle).await?;
    assert_eq!(setting.days, 7);
    assert!(
        escalate_query(&world.handle).await?.contains("'7d'"),
        "seven days until somebody sets another number"
    );
    xlarge_platform::entitlement::grant(&world.db, "acme", "qms", None, None).await?;
    let person = identity::get_user(&world.handle, "operator@example.com").await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;

    let first = notify::evaluate(&machine).await?;
    // The third rule is the risk review (spec 101). This fixture has none due.
    assert_eq!(first.rules, 3);
    assert_eq!(first.broken, 0);
    assert_eq!(first.skipped, 0);
    assert_eq!(first.raised, 4);
    let second = notify::evaluate(&machine).await?;
    assert_eq!(second.raised, 0);
    assert_eq!(second.already_known, 4);

    let overdue = bells(&world.handle, "qms.overdue").await?;
    assert_eq!(
        dues(&overdue),
        vec![
            "2026-09-22".to_string(),
            "2026-09-23".to_string(),
            "2026-09-29".to_string(),
        ]
    );
    assert!(overdue.iter().all(|row| row["user"] == person.id));
    assert!(overdue.iter().all(|row| row["role"].is_null()));

    let escalated = bells(&world.handle, "qms.escalate").await?;
    assert_eq!(dues(&escalated), vec!["2026-09-22".to_string()]);
    assert!(escalated.iter().all(|row| row["user"].is_null()));
    assert!(escalated.iter().all(|row| row["role"] == "manager"));

    assert_eq!(
        code(
            ask(&world.owner, "qms.set_escalation", json!({ "days": 0 }))
                .await
                .unwrap_err()
        ),
        "qms.bad_days"
    );
    assert_eq!(
        code(
            ask(&world.owner, "qms.set_escalation", json!({ "days": 366 }))
                .await
                .unwrap_err()
        ),
        "qms.bad_days"
    );
    let set = ask(&world.owner, "qms.set_escalation", json!({ "days": 6 })).await?;
    assert_eq!(set["days"], 6);
    assert!(escalate_query(&world.handle).await?.contains("'6d'"));
    xlarge_module_qms::seed(&world.handle).await?;
    assert!(
        escalate_query(&world.handle).await?.contains("'6d'"),
        "sowing again leaves the days somebody set"
    );

    let third = notify::evaluate(&machine).await?;
    assert_eq!(third.raised, 1);
    let fourth = notify::evaluate(&machine).await?;
    assert_eq!(fourth.raised, 0);
    assert_eq!(
        dues(&bells(&world.handle, "qms.escalate").await?),
        vec!["2026-09-22".to_string(), "2026-09-23".to_string()]
    );
    assert_eq!(bells(&world.handle, "qms.overdue").await?.len(), 3);
    Ok(())
}

/// A CAPA is every company's, so its action is given to anybody the person
/// opening it shares a company with, whichever one they are working in. The
/// picker asks as the screen asks it.
#[tokio::test]
async fn a_capa_offers_the_people_of_every_company_of_whoever_opens_it() -> Result<()> {
    let world = ready().await?;
    let session = world.owner.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        world.owner.actor(),
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    let operator = identity::get_user(&world.handle, "operator@example.com").await?;
    identity::add_company_member(&world.handle, "the", &operator.id).await?;
    identity::set_current_company(&world.handle, &session, world.owner.actor(), "south").await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let session = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token)
        .await?
        .principal()
        .session
        .clone()
        .expect("a session");
    identity::set_current_company(&world.handle, &session, world.owner.actor(), "south").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    assert_eq!(south.current_company().as_deref(), Some("south"));

    let (_, screen) = xlarge_module_qms::SURFACES
        .iter()
        .find(|(name, _)| *name == "qms.capa")
        .expect("the screen");
    let screen = xlarge_catalog::surface::SurfaceDef::parse(screen).expect("it parses");
    let mut asked = json!({ "limit": 200 });
    for (name, value) in screen
        .reads
        .iter()
        .filter(|read| read.key() == "quality.people")
        .flat_map(|read| read.with.iter().flatten())
    {
        asked[name] = serde_json::to_value(value).expect("a constant");
        asked["id"] = json!("the CAPA it is about");
    }
    let people = xlarge_module_quality::actions::definitions()
        .into_iter()
        .find(|action| action.name == "quality.people")
        .expect("the picker");
    let offered = (people.handler)(south, asked).await?;
    let mut offered: Vec<&str> = offered["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| row["email"].as_str())
        .collect();
    offered.sort_unstable();
    assert_eq!(offered, ["operator@example.com", "owner@example.com"]);
    Ok(())
}
