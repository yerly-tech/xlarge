//! Meters (spec 034): a reading needs a meter and counts up, a plan falls due
//! by its meter as well as its day, and a plan has at most one open request.

use rust_decimal::Decimal;
use serde_json::json;
use xlarge_module_equipment::model::{Change, Moving, NewEquipment, NewPlan, NewReading, Striking};
use xlarge_module_equipment::{actions, meters};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};

fn from<T: serde::de::DeserializeOwned>(payload: serde_json::Value) -> T {
    serde_json::from_value(payload).expect("a payload a client could have sent")
}

/// A workspace, and the person who reads the meters.
async fn ready() -> Result<(Handle, String)> {
    let db = Db::in_memory().await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_equipment::migrate(&handle).await?;
    xlarge_module_equipment::seed(&handle).await?;
    let me = identity::create_user(
        &handle,
        NewUser {
            email: "tech@acme.test".into(),
            name: "Tech".into(),
            role: Role::Operator,
            password: None,
        },
    )
    .await?;
    Ok((handle, me.id))
}

async fn instrument(handle: &Handle, code: &str, unit: Option<&str>) -> Result<String> {
    Ok(actions::create(
        handle,
        from::<NewEquipment>(json!({ "code": code, "name": code, "meterUnit": unit })),
    )
    .await?
    .id)
}

async fn read(handle: &Handle, me: &str, id: &str, value: &str) -> Result<Decimal> {
    Ok(meters::record(
        handle,
        me,
        from::<NewReading>(json!({ "id": id, "value": value })),
    )
    .await?
    .value)
}

fn n(text: &str) -> Decimal {
    text.parse().expect("a number")
}

async fn requests(handle: &Handle) -> Result<Vec<serde_json::Value>> {
    handle
        .conn()
        .query("SELECT state, due_on, due_meter, kind FROM maintenance_request ORDER BY created_at")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)
}

/// A reading needs a meter, is never lower than the last still counted, is
/// stamped by the server, and a reading struck out stops counting; the
/// meter's unit is fixed once it has a reading.
#[tokio::test]
async fn a_reading_needs_a_meter_counts_up_and_is_struck_out_not_changed() -> Result<()> {
    let (handle, me) = ready().await?;
    let none = instrument(&handle, "OVEN-1", None).await?;
    let err = meters::record(&handle, &me, from(json!({ "id": none, "value": "5" })))
        .await
        .expect_err("no meter");
    assert_eq!(err.code, "equipment.meter_unit_needed");

    let pump = instrument(&handle, "PUMP-1", Some("hours")).await?;
    assert_eq!(read(&handle, &me, &pump, "100").await?, n("100"));
    let err = read(&handle, &me, &pump, "90").await.expect_err("lower");
    assert_eq!(err.code, "equipment.reading_below_last");
    assert_eq!(read(&handle, &me, &pump, "100").await?, n("100"));

    // Stamped by the server: a moment written by hand is not kept.
    handle
        .guarded(
            "CREATE equipment_reading SET equipment = type::record('equipment', $id),
                 value = 120dec, read_at = d'2020-01-01T00:00:00Z',
                 recorded_by = type::record('app_user', $me)",
        )
        .bind("id", &pump)
        .bind("me", &me)
        .run()
        .await?;
    let listed = meters::list(&handle, &pump, from(json!({}))).await?;
    let newest = &listed.rows[0];
    assert_eq!(newest.value, n("120"));
    assert!(
        newest.read_at.timestamp() > 1_700_000_000,
        "{:?}",
        newest.read_at
    );

    // A wrong reading, too high, blocks the honest ones until it is struck.
    read(&handle, &me, &pump, "5000").await?;
    assert!(read(&handle, &me, &pump, "150").await.is_err());
    let struck = meters::strike_last(
        &handle,
        &me,
        from::<Striking>(json!({ "id": pump, "struckWhy": "A digit too many" })),
    )
    .await?;
    assert_eq!(struck.value, n("5000"));
    assert!(!struck.counted);
    assert_eq!(read(&handle, &me, &pump, "150").await?, n("150"));
    let item = actions::get(&handle, &pump).await?;
    assert_eq!(item.last_reading, Some(n("150")));
    // Never changed or deleted.
    let err = handle
        .guarded("UPDATE equipment_reading SET value = 1dec")
        .run()
        .await
        .err()
        .expect("a reading changed");
    assert!(!err.code.is_empty());
    let err = handle
        .guarded("DELETE equipment_reading")
        .run()
        .await
        .err()
        .expect("a reading deleted");
    assert_eq!(err.code, "equipment.never_deleted");

    // The unit is fixed now.
    let err = actions::update(
        &handle,
        from::<Change>(json!({ "id": pump, "version": item.version, "meterUnit": "km" })),
    )
    .await
    .expect_err("a unit changed under its readings");
    assert_eq!(err.code, "equipment.meter_unit_fixed");
    Ok(())
}

/// A meter interval with no reading waits; its first mark comes from the
/// first reading the run sees and raises nothing; a smaller rise raises
/// nothing; reaching the mark raises one preventive request however often the
/// run runs (invariants 760, 785).
// invariant 760 785
#[tokio::test]
async fn a_meter_plan_s_first_mark_raises_nothing_and_reaching_it_raises_one() -> Result<()> {
    let (handle, me) = ready().await?;
    let pump = instrument(&handle, "PUMP-1", Some("hours")).await?;
    let plan = actions::create_plan(
        &handle,
        from::<NewPlan>(json!({ "equipment": "PUMP-1", "title": "Service",
                                "intervalDays": 365, "nextDueOn": "2027-01-01",
                                "intervalMeter": "500" })),
    )
    .await?;
    assert_eq!(plan.interval_meter, Some(n("500")));
    assert_eq!(plan.next_meter_due, None, "no reading yet: it waits");
    let today = "2026-10-08";
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 0);

    read(&handle, &me, &pump, "1000").await?;
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 0);
    assert_eq!(
        actions::plan(&handle, &plan.id).await?.next_meter_due,
        Some(n("1500")),
        "the first mark from the first reading"
    );
    read(&handle, &me, &pump, "1400").await?;
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 0);
    read(&handle, &me, &pump, "1500").await?;
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 1);
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 0);
    let raised = requests(&handle).await?;
    assert_eq!(raised.len(), 1);
    assert_eq!(raised[0]["kind"], "preventive");
    assert_eq!(
        raised[0]["due_on"], today,
        "raised by the meter on this day"
    );
    assert_eq!(
        raised[0]["due_meter"]
            .as_str()
            .map(n)
            .or_else(|| raised[0]["due_meter"].as_f64().map(|f| n(&f.to_string()))),
        Some(n("1500"))
    );

    // A plan made once readings exist takes its mark at once.
    let later = actions::create_plan(
        &handle,
        from::<NewPlan>(json!({ "equipment": "PUMP-1", "title": "Filter",
                                "intervalDays": 365, "nextDueOn": "2027-01-01",
                                "intervalMeter": "200" })),
    )
    .await?;
    assert_eq!(later.next_meter_due, Some(n("1700")));
    Ok(())
}

/// A plan has at most one open request: due by its day and its meter in one
/// run, it raises one; finishing it moves both marks, the day from the day
/// the work was done and the meter from the last reading.
#[tokio::test]
async fn a_plan_has_one_open_request_and_finishing_moves_both_marks() -> Result<()> {
    let (handle, me) = ready().await?;
    let pump = instrument(&handle, "PUMP-1", Some("hours")).await?;
    read(&handle, &me, &pump, "1000").await?;
    let plan = actions::create_plan(
        &handle,
        from::<NewPlan>(json!({ "equipment": "PUMP-1", "title": "Service",
                                "intervalDays": 30, "nextDueOn": "2026-09-10",
                                "intervalMeter": "500" })),
    )
    .await?;
    read(&handle, &me, &pump, "1600").await?;
    let today = "2026-10-08";
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 1);
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 0);
    let raised = requests(&handle).await?;
    assert_eq!(raised.len(), 1, "{raised:?}");
    assert_eq!(
        raised[0]["due_on"], "2026-09-10",
        "its day, since the day was due"
    );

    // Even written by hand, a second open request for the plan is refused.
    let err = handle
        .guarded(
            "CREATE maintenance_request SET equipment = type::record('equipment', $e),
                 title = 'x', kind = 'preventive',
                 plan = type::record('maintenance_plan', $p), due_on = '2026-10-01'",
        )
        .bind("e", &pump)
        .bind("p", &plan.id)
        .run()
        .await
        .err()
        .expect("two open for one plan");
    assert_eq!(err.code, "db.duplicate");

    let request: String = handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM maintenance_request ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?
        .take::<Vec<String>>(0)
        .map_err(AppError::from)?
        .remove(0);
    for state in ["in_progress", "done"] {
        actions::move_request(
            &handle,
            from::<Moving>(json!({ "id": request, "state": state })),
            today,
        )
        .await?;
    }
    let moved = actions::plan(&handle, &plan.id).await?;
    assert_eq!(moved.next_due_on, "2026-11-07");
    assert_eq!(moved.next_meter_due, Some(n("2100")));
    // Done, so the plan may raise again when it falls due.
    read(&handle, &me, &pump, "2100").await?;
    assert_eq!(actions::raise_due_requests(&handle, today).await?.raised, 1);
    Ok(())
}

/// Runs at once over a plan due by its day and by its meter leave one open
/// request, never two: the open-request key is a unique index only open work
/// carries, whichever way the plan fell due (invariant 760).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn runs_at_once_over_a_plan_due_both_ways_leave_one_open_request() -> Result<()> {
    for round in 0..20 {
        let (handle, me) = ready().await?;
        let pump = instrument(&handle, "PUMP-1", Some("hours")).await?;
        read(&handle, &me, &pump, "1000").await?;
        actions::create_plan(
            &handle,
            from::<NewPlan>(json!({ "equipment": "PUMP-1", "title": "Service",
                                    "intervalDays": 30, "nextDueOn": "2026-09-10",
                                    "intervalMeter": "500" })),
        )
        .await?;
        read(&handle, &me, &pump, "1600").await?;
        let mut tasks = Vec::new();
        for _ in 0..8 {
            let own = handle.own_session().await?;
            tasks.push(tokio::spawn(async move {
                actions::raise_due_requests(&own, "2026-10-08").await
            }));
        }
        let mut raised = 0;
        for task in tasks {
            raised += task.await.expect("a run panicked")?.raised;
        }
        let open: Vec<serde_json::Value> = requests(&handle)
            .await?
            .into_iter()
            .filter(|row| row["state"] == "new")
            .collect();
        assert_eq!(open.len(), 1, "round {round}: {open:?}");
        assert_eq!(
            raised, 1,
            "round {round}: the runs say they raised {raised}"
        );
    }
    Ok(())
}
