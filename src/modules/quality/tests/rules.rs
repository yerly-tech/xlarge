//! Check points and checks, nonconformities and incidents, complaints and
//! checklists (spec 022), with a test for each thing that must not happen: a
//! verdict that is not the tolerance's, a check rewritten by a later change
//! to its point, a step skipped or taken twice, a closed complaint changed, a
//! log rewritten, a run completed with a required item left.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_quality::model::{
    At, Closing, ComplaintChange, NewCheck, NewComplaint, NewIncident, NewItem, NewMessage,
    NewNonconformity, NewPoint, NewTemplate, PointChange, Rejecting, TemplateChange, Ticking,
};
use xlarge_module_quality::{checklists, complaints, issues};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
    operator: Ctx,
    partner: String,
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a number")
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
    let mut contexts = Vec::new();
    for email in ["owner@example.com", "operator@example.com"] {
        let grant = identity::sign_in(&handle, email, "a long enough password").await?;
        contexts.push(Ctx::open(&db, &store, "acme", &grant.token).await?);
    }
    let operator = contexts.pop().expect("operator");
    let owner = contexts.pop().expect("owner");
    let partner = xlarge_module_partners::actions::create(
        &handle,
        serde_json::from_value(json!({ "name": "Deniz Su", "kind": "customer" }))
            .expect("a partner"),
    )
    .await?
    .id;
    Ok(World {
        db,
        handle,
        owner,
        operator,
        partner,
    })
}

async fn direct(handle: &Handle, statement: &str, id: &str) -> Result<()> {
    handle
        .conn()
        .query(statement)
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map(|_| ())
        .map_err(AppError::from)
}

fn refused_with(result: Result<()>, code: &str) {
    match result {
        Ok(()) => panic!("expected {code}, but the write went through"),
        Err(err) => assert!(
            err.code == code || format!("{err:?}").contains(code),
            "expected {code}, got {err:?}"
        ),
    }
}

/// A check passes inside its point's tolerance, the ends included, by the
/// server's word; the tolerance is copied onto it, so a later change to the
/// point rewrites no check; a failing check opens a nonconformity, once.
// invariant 731
// invariant 753
#[tokio::test]
async fn a_check_is_judged_by_its_tolerance_and_keeps_it() -> Result<()> {
    let world = ready().await?;
    let err = issues::add_point(
        &world.owner,
        NewPoint {
            name: "No limits".into(),
            unit: None,
            min_value: None,
            max_value: None,
            note: None,
            scope: None,
        },
    )
    .await
    .expect_err("a tolerance");
    assert_eq!(err.code, "quality.no_tolerance");
    let point = issues::add_point(
        &world.owner,
        NewPoint {
            name: "pH of buffer".into(),
            unit: Some("pH".into()),
            min_value: Some(d("6.5")),
            max_value: Some(d("7.5")),
            note: None,
            scope: Some("scope-item-1".into()),
        },
    )
    .await?;
    assert_eq!(point.scope.as_deref(), Some("scope-item-1"));
    let checking = |value: &str| NewCheck {
        id: point.id.clone(),
        value: d(value),
        made_on: Some("Batch L-14".into()),
        note: None,
    };
    for (value, passed) in [("6.5", true), ("7.5", true), ("7.0", true), ("6.49", false)] {
        let check = issues::record_check(&world.operator, checking(value)).await?;
        assert_eq!(check.passed, passed, "{value}");
        assert_eq!(check.min_value, Some(d("6.5")));
        assert_eq!(check.nonconformity.is_some(), !passed, "{value}");
    }
    let changed = issues::update_point(
        &world.owner,
        PointChange {
            id: point.id.clone(),
            version: point.version,
            name: None,
            unit: None,
            min_value: Some(Some(d("6.0"))),
            max_value: None,
            note: None,
            scope: Some(None),
            active: None,
        },
    )
    .await?;
    assert_eq!(changed.min_value, Some(d("6.0")));
    assert_eq!(changed.scope, None, "naming none takes the binding off");
    let point_now = issues::point(&world.handle, &point.id).await?;
    assert!(
        point_now
            .checks
            .iter()
            .all(|check| check.min_value == Some(d("6.5"))),
        "the checks kept the tolerance they were judged by"
    );
    let failed = point_now
        .checks
        .iter()
        .find(|check| !check.passed)
        .expect("the failing check");
    assert_eq!(failed.nonconformity.as_deref(), Some("UYG-2026-0001"));
    let opened =
        issues::nonconformities(&world.handle, Default::default(), Default::default()).await?;
    assert_eq!(opened.rows.len(), 1);
    assert_eq!(opened.rows[0].source, "check");
    assert_eq!(opened.rows[0].title, "pH of buffer · 6.49 · Batch L-14");

    // Straight to the database: no verdict but the tolerance's, no other
    // tolerance, no change and no second nonconformity for one check.
    refused_with(
        direct(
            &world.handle,
            "CREATE quality_check SET point = type::record('check_point', $id), value = 9dec,
                 min_value = 6.0dec, max_value = 7.5dec, passed = true,
                 checked_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
            &point.id,
        )
        .await,
        "quality.verdict_is_the_server_s",
    );
    refused_with(
        direct(
            &world.handle,
            "CREATE quality_check SET point = type::record('check_point', $id), value = 7dec,
                 min_value = 1dec, max_value = 7.5dec, passed = true,
                 checked_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0]",
            &point.id,
        )
        .await,
        "quality.tolerance_as_it_is",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE type::record('quality_check', $id)",
            &failed.id,
        )
        .await,
        "quality.check_kept",
    );
    refused_with(
        direct(
            &world.handle,
            "CREATE nonconformity SET number = 'UYG-2026-9999', title = 'Again', source = 'check',
                 from_check = type::record('quality_check', $id)",
            &failed.id,
        )
        .await,
        "nonconformity_from_check",
    );
    Ok(())
}

/// Nonconformities and incidents are numbered per year and step one state at
/// a time from the state the person saw; closing says what was done,
/// cancelling is a manager's; an incident is escalated once, its words and
/// severity carried onto the nonconformity.
// invariant 732
// invariant 734
// invariant 735
// invariant 754
#[tokio::test]
async fn a_nonconformity_and_an_incident_step_one_state_at_a_time() -> Result<()> {
    let world = ready().await?;
    let opened = issues::open_nonconformity(
        &world.operator,
        NewNonconformity {
            title: "Sample stored warm".into(),
            description: None,
            severity: Some("major".into()),
        },
    )
    .await?;
    async fn outcomes(ctx: &Ctx, id: &str, expected: &[&str]) -> Result<()> {
        let screen =
            xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/nonconformity.toml"))
                .expect("valid screen");
        let control = |id: &str| {
            serde_json::json!(
                &screen
                    .components
                    .iter()
                    .find(|c| c.id == id)
                    .expect("screen control")
                    .properties
            )
        };
        let action = xlarge_module_quality::actions::definitions()
            .into_iter()
            .find(|a| a.name == "quality.nonconformity")
            .expect("read");
        let data = json!({"nonconformity":(action.handler)(ctx.clone(),json!({"id":id})).await?});
        assert_eq!(
            data.pointer(control("close")["when"].as_str().expect("visibility path")),
            Some(&json!(!expected.is_empty()))
        );
        assert_eq!(
            data.pointer(control("outcome")["options_at"].as_str().expect("choices")),
            Some(&json!(expected))
        );
        for field in ["closing_note", "outcome"] {
            assert_eq!(control(field)["checks"], json!(["required"]));
        }
        Ok(())
    }
    outcomes(&world.operator, &opened.row.id, &[]).await?;
    outcomes(&world.owner, &opened.row.id, &["cancelled"]).await?;
    assert_eq!(opened.row.number, "UYG-2026-0001");
    let closing = |found: &xlarge_module_quality::model::Nonconformity,
                   state: &str,
                   note: Option<&str>| Closing {
        id: found.row.id.clone(),
        version: found.row.version,
        state: Some(state.into()),
        closing_note: note.map(str::to_string),
    };
    let err =
        issues::close_nonconformity(&world.operator, closing(&opened, "closed", Some("Done")))
            .await
            .expect_err("open is not closed in one jump");
    assert_eq!(err.code, "quality.cannot_move");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('nonconformity', $id) SET state = 'closed',
                 closing_note = 'x', version = version + 1",
            &opened.row.id,
        )
        .await,
        "quality.cannot_move",
    );
    let at = |found: &xlarge_module_quality::model::Nonconformity| At {
        id: found.row.id.clone(),
        version: found.row.version,
    };
    let investigating =
        issues::step_nonconformity(&world.operator, at(&opened), "open", "investigating", None)
            .await?;
    let err =
        issues::step_nonconformity(&world.operator, at(&opened), "open", "investigating", None)
            .await
            .expect_err("the state the person saw has gone");
    assert_eq!(err.code, "quality.stale");
    outcomes(&world.operator, &opened.row.id, &["closed"]).await?;
    outcomes(&world.owner, &opened.row.id, &["closed", "cancelled"]).await?;
    let err = issues::close_nonconformity(&world.operator, closing(&investigating, "closed", None))
        .await
        .expect_err("closing says what was done");
    assert_eq!(err.code, "quality.closing_needs_a_note");
    let err = issues::close_nonconformity(
        &world.operator,
        closing(&investigating, "cancelled", Some("No")),
    )
    .await
    .expect_err("an operator does not cancel");
    assert_eq!(err.code, "quality.managers_cancel");
    let closed = issues::close_nonconformity(
        &world.operator,
        closing(&investigating, "closed", Some("Samples re-tested")),
    )
    .await?;
    assert_eq!(closed.row.state, "closed");
    assert!(closed.done);
    outcomes(&world.owner, &opened.row.id, &[]).await?;
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('nonconformity', $id) SET title = 'Changed', version = version + 1",
            &closed.row.id,
        )
        .await,
        "quality.closed",
    );

    let incident = issues::report_incident(
        &world.operator,
        NewIncident {
            title: "Fridge door open".into(),
            description: Some("Found at 08:00".into()),
            severity: Some("critical".into()),
            happened_on: None,
        },
    )
    .await?;
    assert_eq!(incident.row.number, "OLY-2026-0001");
    assert_eq!(incident.row.happened_on, "2026-09-30");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('incident', $id) SET state = 'escalated', version = version + 1",
            &incident.row.id,
        )
        .await,
        "quality.escalated_once",
    );
    let escalated = issues::escalate(
        &world.operator,
        At {
            id: incident.row.id.clone(),
            version: incident.row.version,
        },
    )
    .await?;
    assert_eq!(escalated.row.number, "UYG-2026-0002");
    assert_eq!(escalated.row.source, "incident");
    assert_eq!(escalated.row.title, "Fridge door open");
    assert_eq!(escalated.row.severity, "critical");
    assert_eq!(
        escalated.row.from_incident_number.as_deref(),
        Some("OLY-2026-0001")
    );
    let incident = issues::incident(&world.handle, &incident.row.id).await?;
    assert_eq!(incident.row.state, "escalated");
    assert_eq!(
        incident.row.nonconformity_number.as_deref(),
        Some("UYG-2026-0002")
    );
    let err = issues::escalate(
        &world.operator,
        At {
            id: incident.row.id.clone(),
            version: incident.row.version,
        },
    )
    .await
    .expect_err("once");
    assert_eq!(err.code, "quality.escalated_once");
    Ok(())
}

/// A laboratory result out of specification opens a major nonconformity
/// through the laboratory's event, once, however many times it arrives.
#[tokio::test]
async fn a_result_out_of_specification_opens_a_nonconformity_once() -> Result<()> {
    let world = ready().await?;
    let payload = json!({
        "sampleTest": "01JTEST", "sample": "01JSAMPLE", "sampleCode": "N-2026-0412",
        "parameter": "Lead", "value": "0.12", "minValue": null, "maxValue": "0.01",
    });
    issues::from_result(&world.owner, &payload).await?;
    issues::from_result(&world.owner, &payload).await?;
    let opened =
        issues::nonconformities(&world.handle, Default::default(), Default::default()).await?;
    assert_eq!(opened.rows.len(), 1);
    let row = &opened.rows[0];
    assert_eq!(row.source, "result");
    assert_eq!(row.severity, "major");
    assert_eq!(row.from_result.as_deref(), Some("01JTEST"));
    assert_eq!(row.title, "N-2026-0412 · Lead · 0.12");
    Ok(())
}

/// Two deliveries of one laboratory result at the same moment open one
/// nonconformity. The delivery that loses the unique key is done: the row
/// the other wrote is the one that stands, and the loser is not an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_deliveries_of_one_result_at_once_open_one_nonconformity() -> Result<()> {
    let world = ready().await?;
    for round in 0..8 {
        let sample_test = format!("01JRACE{round:02}");
        let payload = json!({
            "sampleTest": sample_test,
            "sampleCode": "N-2026-0412",
            "parameter": "Lead",
            "value": "0.12",
        });
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let ctx = world.owner.clone();
            let payload = payload.clone();
            tasks.push(tokio::spawn(async move {
                issues::from_result(&ctx, &payload).await.map(|_| ())
            }));
        }
        for task in tasks {
            match task.await.expect("a writer panicked") {
                Ok(()) => {}
                Err(err) => panic!("round {round}: {}", err.code),
            }
        }
        let opened: Option<i64> = world
            .handle
            .conn()
            .query(
                "SELECT VALUE count() FROM nonconformity
                 WHERE from_result = $test GROUP ALL",
            )
            .bind(("test", sample_test))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        assert_eq!(opened, Some(1), "round {round}");
    }
    Ok(())
}

/// A complaint is numbered per year and moves new → in review →
/// investigating → action → resolved → closed from the state the person saw,
/// or is rejected with a reason; closed or rejected, it changes no more, and
/// its log is never rewritten.
// invariant 713
// invariant 722
// invariant 733
// invariant 737
#[tokio::test]
async fn a_complaint_moves_step_by_step_and_its_log_is_kept() -> Result<()> {
    let world = ready().await?;
    let complaint = complaints::receive(
        &world.operator,
        NewComplaint {
            partner: Some(world.partner.clone()),
            customer_name: None,
            title: "Report two days late".into(),
            description: None,
            about: Some("N-2026-0412".into()),
            received_on: None,
        },
    )
    .await?;
    assert_eq!(complaint.row.number, "SK-2026-0001");
    assert_eq!(complaint.row.customer_name, "Deniz Su");
    assert_eq!(complaint.next_state.as_deref(), Some("in_review"));
    let message = complaints::log_message(
        &world.operator,
        NewMessage {
            id: complaint.row.id.clone(),
            happened_on: None,
            direction: "from_customer".into(),
            channel: "phone".into(),
            text: "Customer called".into(),
        },
    )
    .await?;
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('complaint_message', $id) SET text = 'Rewritten'",
            &message.id,
        )
        .await,
        "readonly",
    );
    refused_with(
        direct(
            &world.handle,
            "DELETE type::record('complaint_message', $id)",
            &message.id,
        )
        .await,
        "quality.message_kept",
    );
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('complaint', $id) SET state = 'resolved', version = version + 1",
            &complaint.row.id,
        )
        .await,
        "quality.cannot_move",
    );

    let mut now = complaint;
    for expected in ["in_review", "investigating", "action", "resolved", "closed"] {
        let stale = At {
            id: now.row.id.clone(),
            version: now.row.version,
        };
        now = complaints::advance(&world.operator, stale).await?;
        assert_eq!(now.row.state, expected);
    }
    assert!(!now.open);
    assert!(
        now.row.closed_at.is_some(),
        "the closed step stamps close time"
    );
    let err = complaints::advance(
        &world.operator,
        At {
            id: now.row.id.clone(),
            version: now.row.version - 1,
        },
    )
    .await
    .expect_err("an old version");
    assert_eq!(err.code, "quality.stale");
    let err = complaints::update(
        &world.operator,
        ComplaintChange {
            id: now.row.id.clone(),
            version: now.row.version,
            title: None,
            description: None,
            about: None,
            answer: Some(Some("Too late".into())),
        },
    )
    .await
    .expect_err("closed");
    assert_eq!(err.code, "quality.closed");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('complaint', $id) SET answer = 'Too late', version = version + 1",
            &now.row.id,
        )
        .await,
        "quality.closed",
    );

    let other = complaints::receive(
        &world.operator,
        NewComplaint {
            partner: None,
            customer_name: Some("A walk-in".into()),
            title: "Wrong price".into(),
            description: None,
            about: None,
            received_on: Some("2026-09-29".into()),
        },
    )
    .await?;
    assert_eq!(other.row.number, "SK-2026-0002");
    let err = complaints::reject(
        &world.owner,
        Rejecting {
            id: other.row.id.clone(),
            version: other.row.version,
            reject_reason: None,
        },
    )
    .await
    .expect_err("a reason");
    assert_eq!(err.code, "quality.reject_needs_a_reason");
    let rejected = complaints::reject(
        &world.owner,
        Rejecting {
            id: other.row.id.clone(),
            version: other.row.version,
            reject_reason: Some("The price agreed was charged".into()),
        },
    )
    .await?;
    assert_eq!(rejected.row.state, "rejected");
    assert_eq!(rejected.row.closed_at, None, "rejected is not closed");
    let err = complaints::log_message(
        &world.operator,
        NewMessage {
            id: rejected.row.id.clone(),
            happened_on: None,
            direction: "to_customer".into(),
            channel: "email".into(),
            text: "After the end".into(),
        },
    )
    .await
    .expect_err("rejected");
    assert_eq!(err.code, "quality.closed");
    Ok(())
}

/// A template's items are kept in order; a run copies them as they are when
/// it starts, so a later change to the template changes no run; a template
/// put away starts no run; a run is completed once, only with every required
/// item ticked.
// invariant 1079
// invariant 1082
// invariant 1083
// invariant 1094
#[tokio::test]
async fn a_checklist_run_keeps_its_items_and_completes_once() -> Result<()> {
    let world = ready().await?;
    let template = checklists::add_template(
        &world.owner,
        NewTemplate {
            name: "Weekly balance check".into(),
            description: None,
        },
    )
    .await?;
    for (text, required) in [
        ("Balance is level", true),
        ("Calibration sticker in date", true),
        ("Bench is clean", false),
    ] {
        checklists::add_item(
            &world.owner,
            NewItem {
                id: template.row.id.clone(),
                text: text.into(),
                required: Some(required),
            },
        )
        .await?;
    }
    let template = checklists::template(&world.handle, &template.row.id).await?;
    let positions: Vec<i64> = template.items.iter().map(|item| item.position).collect();
    assert_eq!(positions, [1, 2, 3]);
    let run = checklists::start_run(&world.operator, &template.row.id).await?;
    assert_eq!(run.items.len(), 3);
    assert_eq!(run.row.template_name, "Weekly balance check");
    // The template changes: the run started keeps what it had.
    checklists::add_item(
        &world.owner,
        NewItem {
            id: template.row.id.clone(),
            text: "Added later".into(),
            required: Some(true),
        },
    )
    .await?;
    assert_eq!(
        checklists::run(&world.handle, &run.row.id)
            .await?
            .items
            .len(),
        3
    );

    let at = |run: &xlarge_module_quality::model::Run| At {
        id: run.row.id.clone(),
        version: run.version,
    };
    let err = checklists::complete(&world.operator, at(&run))
        .await
        .expect_err("required items left");
    assert_eq!(err.code, "quality.required_items_left");
    refused_with(
        direct(
            &world.handle,
            "UPDATE type::record('checklist_run', $id) SET state = 'completed',
                 completed_at = time::now(), completed_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0],
                 version = version + 1",
            &run.row.id,
        )
        .await,
        "quality.required_items_left",
    );
    for position in [1, 2] {
        let ticked = checklists::tick(
            &world.operator,
            Ticking {
                id: run.row.id.clone(),
                position,
                note: Some("Fine".into()),
            },
        )
        .await?;
        assert!(ticked.ticked);
    }
    let run = checklists::run(&world.handle, &run.row.id).await?;
    let done = checklists::complete(&world.operator, at(&run)).await?;
    assert_eq!(done.row.state, "completed");
    assert_eq!(done.completed_by.as_deref(), Some("operator@example.com"));
    let err = checklists::complete(&world.operator, at(&done))
        .await
        .expect_err("once");
    assert_eq!(err.code, "quality.run_completed");
    let err = checklists::tick(
        &world.operator,
        Ticking {
            id: done.row.id.clone(),
            position: 3,
            note: None,
        },
    )
    .await
    .expect_err("completed");
    assert_eq!(err.code, "quality.run_completed");

    // Put away, a template starts no run.
    let template = checklists::template(&world.handle, &template.row.id).await?;
    checklists::update_template(
        &world.owner,
        TemplateChange {
            id: template.row.id.clone(),
            version: template.row.version,
            name: None,
            description: None,
            active: Some(false),
        },
    )
    .await?;
    let err = checklists::start_run(&world.operator, &template.row.id)
        .await
        .expect_err("put away");
    assert_eq!(err.code, "quality.template_put_away");
    Ok(())
}

/// A place the count does not expect — the same unique key a lost race hits —
/// is refused with a typed code, not the database's own `db.duplicate`.
#[tokio::test]
async fn an_item_on_a_taken_place_is_told_so() -> Result<()> {
    let world = ready().await?;
    let template = checklists::add_template(
        &world.owner,
        NewTemplate {
            name: "Taken place".into(),
            description: None,
        },
    )
    .await?;
    // One item at position 2, none at 1. The next place is the count plus one,
    // which is 2, and that place is already taken.
    direct(
        &world.handle,
        "CREATE checklist_item SET template = type::record('checklist_template', $id),
             position = 2, text = 'Already here', required = true",
        &template.row.id,
    )
    .await?;
    let err = checklists::add_item(
        &world.owner,
        NewItem {
            id: template.row.id,
            text: "Second".into(),
            required: Some(true),
        },
    )
    .await
    .expect_err("the place is taken");
    assert_eq!(err.code, "quality.item_taken");
    Ok(())
}

/// Every rule this module names as held has a test above that says so.
#[test]
fn every_rule_held_is_tested() {
    let manifest = xlarge_module_quality::manifest().expect("a manifest");
    let source = include_str!("rules.rs");
    for rule in &manifest.invariants.held {
        assert!(
            source.contains(&format!("// invariant {rule}\n")),
            "rule {rule} is held without a test"
        );
    }
}

/// One incident escalated by two people at once opens one nonconformity, and
/// the second is told it was escalated: the unique key on the nonconformity's
/// incident kept it to one, and answered the second with the database's own
/// `db.duplicate` (spec 072).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_incident_escalated_twice_at_once_opens_one_nonconformity() -> Result<()> {
    let world = ready().await?;
    for round in 0..10 {
        let incident = issues::report_incident(
            &world.operator,
            NewIncident {
                title: format!("Fridge door open {round}"),
                description: None,
                severity: Some("major".into()),
                happened_on: None,
            },
        )
        .await?;
        let mut tasks = Vec::new();
        for _ in 0..2 {
            let ctx = world.operator.clone();
            let at = At {
                id: incident.row.id.clone(),
                version: incident.row.version,
            };
            tasks.push(tokio::spawn(async move {
                issues::escalate(&ctx, at).await.map(|_| ())
            }));
        }
        let mut outcomes = Vec::new();
        for task in tasks {
            outcomes.push(
                task.await
                    .expect("a writer panicked")
                    .map_err(|err| err.code),
            );
        }
        outcomes.sort();
        assert_eq!(outcomes[0], Ok(()), "round {round}: {outcomes:?}");
        let refused = outcomes[1].clone().expect_err("one is refused");
        assert!(
            ["quality.stale", "quality.escalated_once"].contains(&refused.as_str()),
            "round {round}: {refused}"
        );
        let opened: Option<i64> = world
            .handle
            .conn()
            .query(
                "SELECT VALUE count() FROM nonconformity
                 WHERE from_incident = type::record('incident', $id) GROUP ALL",
            )
            .bind(("id", incident.row.id.clone()))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        assert_eq!(opened, Some(1), "round {round}");
    }
    Ok(())
}

/// The schema file's header names the version the manifest applies.
#[test]
fn the_schema_header_names_the_manifest_version() {
    let manifest = xlarge_module_quality::manifest().expect("a manifest");
    let header = xlarge_module_quality::SCHEMA
        .lines()
        .next()
        .expect("a header");
    assert!(
        header.contains(&format!("schema version {}", manifest.schema_version)),
        "{header} against {}",
        manifest.schema_version
    );
}

/// Quality keeps no manufacturing order of its own (roadmap P4, ADR 0027): a
/// check is about a check point, and manufacturing adds what it needs to a
/// check through the extension point, from its own module.
#[test]
fn quality_keeps_no_manufacturing_order_column() {
    let fields: Vec<&str> = xlarge_module_quality::SCHEMA
        .lines()
        .filter_map(|line| line.trim().strip_prefix("DEFINE FIELD OVERWRITE "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect();
    assert!(!fields.is_empty(), "the schema was read");
    for field in fields {
        let plain = field.to_lowercase();
        assert!(
            !plain.contains("manufactur") && plain != "mo" && !plain.starts_with("mo_"),
            "quality defines {field}"
        );
    }
}

#[tokio::test]
async fn quality_records_are_kept_inside_their_company() -> Result<()> {
    let world = ready().await?;
    let complaint = complaints::receive(
        &world.operator,
        NewComplaint {
            partner: None,
            customer_name: Some("North customer".into()),
            title: "North complaint".into(),
            description: None,
            about: None,
            received_on: None,
        },
    )
    .await?;
    let nonconformity = issues::open_nonconformity(
        &world.operator,
        NewNonconformity {
            title: "North nonconformity".into(),
            description: None,
            severity: None,
        },
    )
    .await?;
    let incident = issues::report_incident(
        &world.operator,
        NewIncident {
            title: "North incident".into(),
            description: None,
            severity: None,
            happened_on: None,
        },
    )
    .await?;
    let template = checklists::add_template(
        &world.owner,
        NewTemplate {
            name: "Shared template".into(),
            description: None,
        },
    )
    .await?;
    let run = checklists::start_run(&world.operator, &template.row.id).await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let south_user = identity::create_user(
        &world.handle,
        NewUser {
            email: "south@example.com".into(),
            name: "South".into(),
            role: Role::Operator,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&world.handle, "south", &south_user.id).await?;
    let grant =
        identity::sign_in(&world.handle, "south@example.com", "a long enough password").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;

    assert!(
        complaints::get(south.handle(), &complaint.row.id)
            .await
            .is_err()
    );
    assert!(
        issues::nonconformity(south.handle(), &nonconformity.row.id)
            .await
            .is_err()
    );
    assert!(
        issues::incident(south.handle(), &incident.row.id)
            .await
            .is_err()
    );
    assert!(checklists::run(south.handle(), &run.row.id).await.is_err());
    assert!(
        checklists::template(south.handle(), &template.row.id)
            .await?
            .runs
            .is_empty()
    );
    assert!(
        complaints::list(south.handle(), Default::default(), Default::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        issues::nonconformities(south.handle(), Default::default(), Default::default())
            .await?
            .rows
            .is_empty()
    );
    assert!(
        issues::incidents(south.handle(), Default::default(), Default::default())
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn an_open_escalation_keeps_the_incidents_company() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890';
             CREATE type::record('incident', 'south') SET
                 company = type::record('company', 'south'), number = 'OLY-2026-9999',
                 title = 'South incident', happened_on = '2026-09-30',
                 created_by = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];",
        )
        .await?
        .check()?;
    let system = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    let escalated = issues::escalate(
        &system,
        At {
            id: "south".into(),
            version: 1,
        },
    )
    .await?;
    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT VALUE record::id(company ?? type::record('company', 'the'))
                 FROM type::record('nonconformity', $id)",
        )
        .bind(("id", escalated.row.id))
        .await?;
    let companies: Vec<String> = response.take(0)?;
    assert_eq!(companies, ["south"]);
    Ok(())
}

/// A result names the company of what was measured, and its nonconformity is
/// opened there; it is owned by somebody of that company.
#[tokio::test]
async fn a_result_s_nonconformity_belongs_to_the_company_measured() -> Result<()> {
    let world = ready().await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let session = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token)
        .await?
        .principal()
        .session
        .clone()
        .expect("a session");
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
    identity::add_company_member(&world.handle, "the", world.operator.actor()).await?;
    identity::set_current_company(&world.handle, &session, world.owner.actor(), "the").await?;
    let both = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let server = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    for (test, company) in [("01JSOUTH", Some("south")), ("01JNONE", None)] {
        issues::from_result(
            &server,
            &json!({ "sampleTest": test, "parameter": "Lead", "company": company }),
        )
        .await?;
    }
    let mut found = world
        .handle
        .conn()
        .query("SELECT VALUE [from_result, record::id(company)] FROM nonconformity")
        .await
        .map_err(AppError::from)?;
    let mut opened: Vec<Vec<String>> = found.take(0).map_err(AppError::from)?;
    opened.sort();
    assert_eq!(opened, [["01JNONE", "the"], ["01JSOUTH", "south"]]);

    let listed = issues::nonconformities(both.handle(), Default::default(), Default::default())
        .await?
        .rows;
    let south = listed
        .iter()
        .find(|row| row.from_result.as_deref() == Some("01JSOUTH"))
        .expect("south's");
    let owning = |email: &str| {
        serde_json::from_value(json!({
            "id": south.id, "version": south.version, "owner": email,
        }))
        .expect("a change")
    };
    let refused = issues::update_nonconformity(&both, owning("operator@example.com"))
        .await
        .expect_err("somebody of the first company alone");
    assert_eq!(refused.field.as_deref(), Some("owner"));
    issues::update_nonconformity(&both, owning("owner@example.com")).await?;
    let offered = issues::people(
        both.handle(),
        &Default::default(),
        identity::WorkOf {
            id: Some(south.id.clone()),
        },
    )
    .await?;
    let offered: Vec<String> = offered.rows.into_iter().map(|row| row.email).collect();
    assert_eq!(offered, ["owner@example.com"]);
    Ok(())
}

#[tokio::test]
async fn late_documents_date_complaints_when_received() -> Result<()> {
    let world = ready().await?;
    let item = complaints::receive(
        &world.operator,
        NewComplaint {
            partner: None,
            customer_name: Some("Walk-in".into()),
            title: "Price".into(),
            description: None,
            about: None,
            received_on: Some("2025-12-31".into()),
        },
    )
    .await?;
    assert_eq!(item.row.number, "SK-2025-0001");
    Ok(())
}

#[tokio::test]
async fn late_documents_date_incidents_when_they_happen() -> Result<()> {
    let world = ready().await?;
    let item = issues::report_incident(
        &world.operator,
        NewIncident {
            title: "Door".into(),
            description: None,
            severity: None,
            happened_on: Some("2025-12-31".into()),
        },
    )
    .await?;
    assert_eq!(item.row.number, "OLY-2025-0001");
    Ok(())
}
