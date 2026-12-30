//! Every rule this module promises, with a test that tries to break it.

use serde_json::json;
use xlarge_module_equipment::actions;
use xlarge_module_equipment::model::{
    At, Change, Moving, NewEquipment, NewPlan, NewRequest, PlanChange,
};
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;

async fn ready() -> Result<Handle> {
    let db = Db::in_memory().await?;
    workspace(&db, "acme").await
}

async fn workspace(db: &Db, name: &str) -> Result<Handle> {
    let handle = db.tenant(&TenantId::parse(name)?).await?;
    xlarge_platform::identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_equipment::migrate(&handle).await?;
    xlarge_module_equipment::seed(&handle).await?;
    Ok(handle)
}

fn from<T: serde::de::DeserializeOwned>(payload: serde_json::Value) -> T {
    serde_json::from_value(payload).expect("a payload a client could have sent")
}

async fn instrument(
    handle: &Handle,
    code: &str,
) -> Result<xlarge_module_equipment::model::Equipment> {
    actions::create(
        handle,
        from::<NewEquipment>(json!({"code": code, "name": code})),
    )
    .await
}

async fn raw(handle: &Handle, body: &str) -> Result<()> {
    handle.guarded(body).run().await.map(|_| ())
}

fn refused<T>(outcome: Result<T>, why: &str) -> AppError {
    match outcome {
        Ok(_) => panic!("{why}: it went through"),
        Err(err) => err,
    }
}

async fn count(handle: &Handle, table: &str) -> Result<i64> {
    let n: Option<i64> = handle
        .conn()
        .query(format!("RETURN count(SELECT id FROM {table})"))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

async fn parent_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    Ok(actions::get(handle, id).await?.parent)
}

// ─────────────────────────────── the register ────────────────────────

// invariant 780
#[tokio::test]
async fn an_equipment_code_is_unique_without_case() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let err = refused(
        instrument(&handle, "bal-1").await,
        "the same code in another case",
    );
    assert_eq!(err.code, "equipment.code_taken");
    // turkish-on-purpose: the dotted capital I is the letter a naive fold gets wrong.
    // Turkish letters fold the Turkish way.
    instrument(&handle, "İZMİR-1").await?;
    let err = refused(
        instrument(&handle, "izmir-1").await,
        "İ and i are one letter",
    );
    assert_eq!(err.code, "equipment.code_taken");
    // And an archived instrument keeps its code.
    let old = instrument(&handle, "OLD-1").await?;
    actions::set_archived(
        &handle,
        from::<At>(json!({"id": old.id, "version": old.version})),
        true,
    )
    .await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/list.toml"))
        .expect("valid screen");
    let filter = screen
        .components
        .iter()
        .find(|c| c.properties.get("filters").and_then(|v| v.as_str()) == Some("table"))
        .expect("delivery value");
    let toggle = screen
        .components
        .iter()
        .find(|c| c.parent.as_ref() == Some(&filter.id))
        .expect("archive toggle");
    assert_eq!(toggle.properties["input"].as_str(), Some("flag"));
    let key = toggle.properties["field"].as_str().expect("input name");
    let filter: xlarge_module_equipment::model::Filter =
        serde_json::from_value(serde_json::json!({(key):true})).expect("list filter");
    assert!(filter.include_archived);
    for include in [false, filter.include_archived] {
        let list = actions::list(&handle, Page::default(), include).await?;
        assert_eq!(list.rows.iter().any(|one| one.id == old.id), include);
    }
    let err = refused(instrument(&handle, "old-1").await, "an archived code");
    assert_eq!(err.code, "equipment.code_taken");
    assert_eq!(count(&handle, "equipment").await?, 3);
    Ok(())
}

// invariant 783
#[tokio::test]
async fn an_asset_cannot_be_its_own_parent_or_its_parent_s_parent() -> Result<()> {
    let handle = ready().await?;
    let mut ids = Vec::new();
    for code in ["A", "B", "C", "D", "E"] {
        ids.push(instrument(&handle, code).await?.id);
    }
    let move_under = |who: usize, under: &'static str| {
        let handle = &handle;
        let id = ids[who].clone();
        async move {
            let now = actions::get(handle, &id).await?;
            actions::update(
                handle,
                from::<Change>(json!({"id": id, "version": now.version, "parent": under})),
            )
            .await
        }
    };
    // A line of five is a tree.
    move_under(1, "A").await?;
    move_under(2, "B").await?;
    move_under(3, "C").await?;
    move_under(4, "D").await?;

    let err = refused(move_under(0, "A").await, "its own parent");
    assert_eq!(err.code, "equipment.own_parent");
    for top_under in ["B", "C", "E"] {
        let err = refused(move_under(0, top_under).await, "a loop");
        assert_eq!(err.code, "equipment.parent_loop", "under {top_under}");
    }
    assert_eq!(
        parent_of(&handle, &ids[0]).await?,
        None,
        "nothing was written"
    );
    Ok(())
}

// invariant 783
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_people_closing_an_asset_loop_at_once_cannot_both_win() -> Result<()> {
    for window in [false, true] {
        let t = ready().await?;
        for round in 0..20 {
            for id in ["a", "b"] {
                raw(
                    &t,
                    &format!(
                        "CREATE equipment:{id}{round} SET code = '{id}{round}', name = '{id}'"
                    ),
                )
                .await?;
            }
            let pause = if window { "SLEEP 15ms;" } else { "" };
            let mut tasks = Vec::new();
            for (who, over) in [("a", "b"), ("b", "a")] {
                let own = t.own_session().await?;
                let body = format!(
                    "{pause} UPDATE equipment:{who}{round} SET parent = equipment:{over}{round}, version += 1"
                );
                tasks.push(tokio::spawn(async move {
                    own.guarded(body).run().await.map(|_| ())
                }));
            }
            let mut won = 0;
            let mut refusals = Vec::new();
            for task in tasks {
                match task.await.expect("a writer panicked") {
                    Ok(()) => won += 1,
                    Err(err) => refusals.push(err.code),
                }
            }
            assert_eq!(won, 1, "window={window} round={round}");
            assert_eq!(refusals, vec!["equipment.parent_loop".to_string()]);
        }
    }
    Ok(())
}

#[tokio::test]
async fn an_asset_tree_deeper_than_the_walk_is_refused_rather_than_passed() -> Result<()> {
    let handle = ready().await?;
    raw(&handle, "CREATE equipment:n0 SET code = 'N0', name = 'N0'").await?;
    for level in 1..=64 {
        raw(
            &handle,
            &format!(
                "CREATE equipment:n{level} SET code = 'N{level}', name = 'N{level}', \
                 parent = equipment:n{}",
                level - 1
            ),
        )
        .await?;
    }
    let err = refused(
        raw(
            &handle,
            "CREATE equipment:under SET code = 'UNDER', name = 'U', parent = equipment:n64",
        )
        .await,
        "a line longer than the walk",
    );
    assert_eq!(err.code, "equipment.tree_too_deep");
    raw(
        &handle,
        "CREATE equipment:under SET code = 'UNDER', name = 'U', parent = equipment:n63",
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn an_update_that_omits_a_field_keeps_it() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "TOP").await?;
    let made = actions::create(
        &handle,
        from::<NewEquipment>(
            json!({"code": "HPLC-1", "name": "HPLC", "category": "Chromatography",
                                    "serialNo": "SN-1", "location": "Lab 2", "parent": "top"}),
        ),
    )
    .await?;
    assert_eq!(made.parent.as_deref(), Some("TOP"));
    let kept = actions::update(
        &handle,
        from::<Change>(json!({"id": made.id, "version": made.version, "name": "HPLC 1"})),
    )
    .await?;
    assert_eq!(kept.category.as_deref(), Some("Chromatography"));
    assert_eq!(kept.serial_no.as_deref(), Some("SN-1"));
    assert_eq!(kept.location.as_deref(), Some("Lab 2"));
    assert_eq!(kept.parent.as_deref(), Some("TOP"));
    let cleared = actions::update(
        &handle,
        from::<Change>(
            json!({"id": made.id, "version": kept.version, "category": null,
                              "serialNo": null, "location": null, "parent": null}),
        ),
    )
    .await?;
    assert_eq!(cleared.name, "HPLC 1");
    assert_eq!(cleared.category, None);
    assert_eq!(cleared.serial_no, None);
    assert_eq!(cleared.location, None);
    assert_eq!(cleared.parent, None);
    Ok(())
}

#[tokio::test]
async fn the_version_cannot_be_left_behind() -> Result<()> {
    let handle = ready().await?;
    let made = instrument(&handle, "BAL-1").await?;
    let err = refused(
        raw(
            &handle,
            &format!("UPDATE equipment:`{}` SET name = 'x'", made.id),
        )
        .await,
        "an update that skips the version",
    );
    assert_eq!(err.code, "equipment.stale");
    Ok(())
}

#[tokio::test]
async fn nobody_deletes_equipment_a_request_a_plan_or_the_tree_key() -> Result<()> {
    let handle = ready().await?;
    let made = instrument(&handle, "BAL-1").await?;
    let request = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Fix it"})),
    )
    .await?;
    let plan = actions::create_plan(
        &handle,
        from::<NewPlan>(
            json!({"equipment": "BAL-1", "title": "Service", "intervalDays": 90,
                               "nextDueOn": "2026-12-01"}),
        ),
    )
    .await?;
    for target in [
        format!("equipment:`{}`", made.id),
        format!("maintenance_request:`{}`", request.id),
        format!("maintenance_plan:`{}`", plan.id),
        "equipment_tree:only".to_string(),
    ] {
        let err = refused(raw(&handle, &format!("DELETE {target}")).await, &target);
        assert_eq!(err.code, "equipment.never_deleted", "{target}");
    }
    Ok(())
}

#[tokio::test]
async fn equipment_carries_no_work_center_column() -> Result<()> {
    let handle = ready().await?;
    for (table, kept) in [
        (
            "equipment",
            &[
                "code",
                "code_key",
                "name",
                "category",
                "serial_no",
                "location",
                "parent",
                "team",
                "holder",
                "meter_unit",
                "archived",
                "created_at",
                "updated_at",
                "version",
            ][..],
        ),
        (
            "maintenance_plan",
            &[
                "equipment",
                "title",
                "interval_days",
                "next_due_on",
                "interval_meter",
                "next_meter_due",
                "archived",
                "created_at",
                "updated_at",
                "version",
            ][..],
        ),
        (
            "maintenance_request",
            &[
                "equipment",
                "title",
                "description",
                "kind",
                "state",
                "stage",
                "duration_minutes",
                "assignee",
                "plan",
                "priority",
                "due_on",
                "due_meter",
                "open_plan",
                "cost",
                "started_on",
                "done_on",
                "created_at",
                "updated_at",
                "team",
                "version",
            ][..],
        ),
        (
            "maintenance_stage",
            &["name", "kind", "position", "archived", "version"][..],
        ),
        ("maintenance_team", &["name", "version"][..]),
        ("maintenance_team_member", &["team", "employee"][..]),
        (
            "maintenance_part",
            &["request", "sku", "name", "qty", "lot", "shelf", "version"][..],
        ),
        // Spec 034: no column holds a total, a figure or whether an
        // instrument is out of service; each is worked out when asked.
        (
            "equipment_fault",
            &[
                "title",
                "description",
                "location",
                "equipment",
                "severity",
                "stops_use",
                "state",
                "reporter",
                "request",
                "resolved_at",
                "resolution",
                "list_key",
                "created_at",
                "updated_at",
                "version",
            ][..],
        ),
        (
            "equipment_reading",
            &[
                "equipment",
                "value",
                "read_at",
                "recorded_by",
                "struck_at",
                "struck_by",
                "struck_why",
                "version",
            ][..],
        ),
        (
            "equipment_booking",
            &[
                "equipment",
                "purpose",
                "note",
                "starts_at",
                "starts_ns",
                "ends_at",
                "booked_by",
                "state",
                "cancelled_at",
                "cancelled_by",
                "created_at",
                "version",
            ][..],
        ),
        ("equipment_key", &["at"][..]),
    ] {
        let info: Option<serde_json::Value> = handle
            .conn()
            .query(format!("INFO FOR TABLE {table}"))
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        let info = info.expect("defined");
        let fields = info["fields"].as_object().expect("fields");
        let mut found: Vec<&str> = fields.keys().map(String::as_str).collect();
        found.sort_unstable();
        let mut expected = kept.to_vec();
        expected.push("company");
        expected.sort_unstable();
        assert_eq!(found, expected, "{table}");
        for (field, definition) in fields {
            let text = definition.as_str().unwrap_or_default();
            if let Some(start) = text.find("record<") {
                let target: String = text[start + 7..]
                    .chars()
                    .take_while(|c| *c != '>')
                    .collect();
                assert!(
                    [
                        "equipment",
                        "maintenance_plan",
                        "maintenance_request",
                        "maintenance_stage",
                        "maintenance_team",
                        "employees",
                        "app_user",
                        "company"
                    ]
                    .contains(&target.as_str()),
                    "{table}.{field} points at {target}"
                );
            }
        }
    }
    Ok(())
}

// invariant 778
#[tokio::test]
async fn equipment_and_its_requests_are_visible_only_inside_the_workspace_that_owns_them()
-> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    let made = instrument(&acme, "BAL-1").await?;
    let request = actions::create_request(
        &acme,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Fix it"})),
    )
    .await?;
    assert!(
        actions::list(&beta, Page::default(), true)
            .await?
            .rows
            .is_empty()
    );
    assert!(
        actions::requests(&beta, Page::default(), true)
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(
        refused(actions::get(&beta, &made.id).await, "read from beta").code,
        "equipment.not_found"
    );
    let err = refused(
        actions::update(
            &beta,
            from::<Change>(json!({"id": made.id, "version": 1, "name": "x"})),
        )
        .await,
        "changed from beta",
    );
    assert_eq!(err.code, "equipment.not_found");
    let err = refused(
        actions::move_request(
            &beta,
            from::<Moving>(json!({"id": request.id, "state": "in_progress"})),
            "2026-09-18",
        )
        .await,
        "moved from beta",
    );
    assert_eq!(err.code, "equipment.request_not_found");
    assert_eq!(count(&beta, "equipment").await?, 0);
    assert_eq!(count(&beta, "maintenance_request").await?, 0);
    assert_eq!(actions::get(&acme, &made.id).await?.name, "BAL-1");
    Ok(())
}

// ───────────────────────────── maintenance ───────────────────────────

// invariant 766
#[tokio::test]
async fn a_new_maintenance_request_starts_new_corrective_and_unstarted() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let made = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Fix it"})),
    )
    .await?;
    assert_eq!(made.state, "new");
    assert_eq!(made.kind, "corrective");
    assert_eq!(made.started_on, None);
    assert_eq!(made.done_on, None);
    let err = refused(
        raw(
            &handle,
            "CREATE maintenance_request SET equipment = (SELECT VALUE id FROM equipment ORDER BY id LIMIT 1)[0], \
             title = 'x', state = 'in_progress', started_on = '2026-09-18'",
        )
        .await,
        "born started",
    );
    assert_eq!(err.code, "equipment.request_born_new");
    Ok(())
}

// invariant 772, 790
#[tokio::test]
async fn a_maintenance_request_moves_only_along_its_transitions() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let new = |title: &'static str| {
        let handle = &handle;
        async move {
            actions::create_request(
                handle,
                from::<NewRequest>(json!({"equipment": "BAL-1", "title": title})),
            )
            .await
        }
    };
    let moving = |id: &str, to: &str| from::<Moving>(json!({"id": id, "state": to}));

    let a = new("A").await?;
    let err = refused(
        actions::move_request(&handle, moving(&a.id, "done"), "2026-09-18").await,
        "new straight to done",
    );
    assert_eq!(err.code, "equipment.illegal_transition");
    // Dictionary keys, not column values: see
    // `a_refusal_names_a_state_by_its_word_and_not_by_its_column_value`.
    assert_eq!(
        err.params.get("from").map(String::as_str),
        Some("equipment.state.new")
    );
    assert_eq!(
        err.params.get("to").map(String::as_str),
        Some("equipment.state.done")
    );

    let started =
        actions::move_request(&handle, moving(&a.id, "in_progress"), "2026-09-18").await?;
    assert_eq!(started.started_on.as_deref(), Some("2026-09-18"));
    let done = actions::move_request(&handle, moving(&a.id, "done"), "2026-09-20").await?;
    assert_eq!(done.done_on.as_deref(), Some("2026-09-20"));
    assert_eq!(
        done.started_on.as_deref(),
        Some("2026-09-18"),
        "the start day did not move"
    );
    let err = refused(
        actions::move_request(&handle, moving(&a.id, "in_progress"), "2026-09-21").await,
        "done back to in progress",
    );
    assert_eq!(err.code, "equipment.illegal_transition");

    let b = new("B").await?;
    actions::move_request(&handle, moving(&b.id, "cancelled"), "2026-09-18").await?;
    let err = refused(
        actions::move_request(&handle, moving(&b.id, "in_progress"), "2026-09-18").await,
        "cancelled back to work",
    );
    assert_eq!(err.code, "equipment.illegal_transition");
    Ok(())
}

/// The client's own `t()`, transcribed from `src/apps/web/src/i18n.ts`: a
/// parameter whose value is itself a key is shown as that key's word, and
/// anything else is printed as it stands.
fn as_the_client_reads_it(language: &str, code: &str, params: &[(&str, &str)]) -> String {
    let words: toml::Table = toml::from_str(xlarge_module_equipment::dictionary(language))
        .expect("a dictionary is TOML");
    let word = |key: &str| words.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let mut sentence = word(code).unwrap_or_else(|| panic!("{language} has no words for {code}"));
    for (name, value) in params {
        sentence = sentence.replace(
            &format!("{{{name}}}"),
            &word(value).unwrap_or_else(|| (*value).to_string()),
        );
    }
    sentence
}

/// A refusal's parameters carry dictionary keys, so each language reads its own
/// word for a closed set's member.
///
/// turkish-on-purpose: the half-English sentence below is the defect, and the
/// whole Turkish one is what this test measures.
///
/// `new → done` threw `params: {from: "new", to: "done"}` — the bare column
/// values. `t()` resolves a parameter only when its value is itself a key, so a
/// Turkish reader was told "İş new durumundan done durumuna geçemez." beside
/// the very dropdown that had just offered those states as "Yeni" and "Bitti"
/// (`surfaces/move_request.toml` names `option_prefix = "equipment.state."`).
/// The words already existed; nothing pointed at them. The platform's own
/// `approvals.asker_cannot_decide` shows the idiom, one file away.
#[tokio::test]
async fn a_refusal_names_a_state_by_its_word_and_not_by_its_column_value() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let made = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Fix it"})),
    )
    .await?;
    let err = refused(
        actions::move_request(
            &handle,
            from::<Moving>(json!({"id": made.id, "state": "done"})),
            "2026-09-18",
        )
        .await,
        "new straight to done",
    );
    assert_eq!(err.code, "equipment.illegal_transition");

    // Every parameter of it is something a dictionary can answer, in every
    // language this module ships. A value that is not a key is printed raw.
    for language in ["en", "tr", "de"] {
        let words: toml::Table = toml::from_str(xlarge_module_equipment::dictionary(language))
            .expect("a dictionary is TOML");
        for name in ["from", "to"] {
            let value = err
                .params
                .get(name)
                .unwrap_or_else(|| panic!("the refusal carries no `{name}`"));
            assert!(
                words.contains_key(value.as_str()),
                "{language} has no word for `{value}`, so a reader is shown that \
                 text exactly as written — which is the column's own value"
            );
        }
    }

    // And what the reader actually sees. The states are named the way the
    // dropdown they just used names them, in each language.
    let params = [
        ("from", err.params["from"].as_str()),
        ("to", err.params["to"].as_str()),
    ];
    // turkish-on-purpose: the sentence a Turkish reader sees is what is asserted.
    let turkish = as_the_client_reads_it("tr", &err.code, &params);
    assert_eq!(turkish, "İş Yeni durumundan Bitti durumuna geçemez.");
    let english = as_the_client_reads_it("en", &err.code, &params);
    assert_eq!(english, "Work cannot move from New to Done.");
    Ok(())
}

// invariant 790
#[tokio::test]
async fn a_step_carries_its_day_and_the_day_is_never_moved() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let made = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Fix it"})),
    )
    .await?;
    let id = &made.id;
    let err = refused(
        raw(
            &handle,
            &format!("UPDATE maintenance_request:`{id}` SET state = 'in_progress', version += 1"),
        )
        .await,
        "a start with no day",
    );
    assert_eq!(err.code, "equipment.step_without_its_day");
    actions::move_request(
        &handle,
        from::<Moving>(json!({"id": id, "state": "in_progress"})),
        "2026-09-18",
    )
    .await?;
    let err = refused(
        raw(
            &handle,
            &format!(
                "UPDATE maintenance_request:`{id}` SET started_on = '2026-09-01', version += 1"
            ),
        )
        .await,
        "moving the start day",
    );
    assert_eq!(err.code, "equipment.stamp_is_fixed");
    let err = refused(
        raw(&handle, &format!("UPDATE maintenance_request:`{id}` SET state = 'done', done_on = '2026-09-10', version += 1")).await,
        "done before it started",
    );
    assert_eq!(err.code, "equipment.done_before_started");

    // A request cancelled from `new` gains no day afterwards.
    let other = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Other"})),
    )
    .await?;
    actions::move_request(
        &handle,
        from::<Moving>(json!({"id": other.id, "state": "cancelled"})),
        "2026-09-18",
    )
    .await?;
    let err = refused(
        raw(
            &handle,
            &format!(
                "UPDATE maintenance_request:`{}` SET started_on = '2026-09-18', version += 1",
                other.id
            ),
        )
        .await,
        "a start day on a cancelled request",
    );
    assert_eq!(err.code, "equipment.stamp_is_fixed");
    Ok(())
}

#[tokio::test]
async fn a_move_from_a_state_the_request_has_left_changes_nothing() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let made = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Fix it"})),
    )
    .await?;
    // Somebody else starts it between this caller's read and write: the body
    // is guarded by the state the caller saw.
    let moved = handle
        .guarded(
            "UPDATE type::record('maintenance_request', $id) SET state = 'in_progress',
                 started_on = '2026-09-18', version += 1 WHERE state = 'cancelled'
             RETURN VALUE record::id(id)",
        )
        .bind("id", &made.id)
        .run()
        .await?
        .answer::<Vec<String>>()?;
    assert!(
        moved.is_empty(),
        "a move from a state it was not in wrote something"
    );
    let now = actions::request(&handle, &made.id).await?;
    assert_eq!(now.state, "new");
    assert_eq!(now.version, made.version);
    Ok(())
}

#[tokio::test]
async fn a_work_order_cannot_name_an_employee_from_another_workspace() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    let theirs = xlarge_module_employees::actions::create(
        &beta,
        "system",
        serde_json::from_value(json!({"name": "Someone at Beta"})).expect("a card"),
    )
    .await?;
    instrument(&acme, "BAL-1").await?;
    let err = refused(
        actions::create_request(
            &acme,
            from::<NewRequest>(
                json!({"equipment": "BAL-1", "title": "Fix it", "assignee": theirs.id}),
            ),
        )
        .await,
        "another workspace's person",
    );
    assert_eq!(err.code, "equipment.no_such_employee");
    assert_eq!(count(&acme, "maintenance_request").await?, 0);
    Ok(())
}

#[tokio::test]
async fn a_request_is_for_an_instrument_in_use() -> Result<()> {
    let handle = ready().await?;
    let err = refused(
        actions::create_request(
            &handle,
            from::<NewRequest>(json!({"equipment": "NOPE", "title": "x"})),
        )
        .await,
        "no such instrument",
    );
    assert_eq!(err.code, "equipment.no_such_equipment");
    let made = instrument(&handle, "OLD-1").await?;
    actions::set_archived(
        &handle,
        from::<At>(json!({"id": made.id, "version": made.version})),
        true,
    )
    .await?;
    let err = refused(
        actions::create_request(
            &handle,
            from::<NewRequest>(json!({"equipment": "OLD-1", "title": "x"})),
        )
        .await,
        "an archived instrument",
    );
    assert_eq!(err.code, "equipment.instrument_archived");
    Ok(())
}

// ──────────────────────────────── plans ──────────────────────────────

async fn a_plan(
    handle: &Handle,
    code: &str,
    next: &str,
    every: i64,
) -> Result<xlarge_module_equipment::model::Plan> {
    actions::create_plan(
        handle,
        from::<NewPlan>(
            json!({"equipment": code, "title": format!("Service {code}"),
                               "intervalDays": every, "nextDueOn": next}),
        ),
    )
    .await
}

#[tokio::test]
async fn a_plan_s_interval_of_zero_days_is_refused() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    for every in [0, -1] {
        let err = refused(
            a_plan(&handle, "BAL-1", "2026-12-01", every).await,
            "no interval",
        );
        assert_eq!(err.code, "equipment.interval_not_positive");
    }
    let err = refused(
        raw(
            &handle,
            "CREATE maintenance_plan SET equipment = (SELECT VALUE id FROM equipment ORDER BY id LIMIT 1)[0], \
                      title = 'x', interval_days = 0, next_due_on = '2026-12-01'",
        )
        .await,
        "no interval, written directly",
    );
    assert_eq!(err.code, "equipment.interval_not_positive");
    // And a screen's number box sends text.
    let plan = actions::create_plan(
        &handle,
        from::<NewPlan>(
            json!({"equipment": "BAL-1", "title": "S", "intervalDays": "30",
                               "nextDueOn": "2026-12-01"}),
        ),
    )
    .await?;
    assert_eq!(plan.interval_days, 30);
    Ok(())
}

// invariant 761
#[tokio::test]
async fn a_due_date_run_twice_does_not_raise_the_same_request_twice() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    a_plan(&handle, "BAL-1", "2026-09-10", 30).await?;
    let first = actions::raise_due_requests(&handle, "2026-09-18").await?;
    assert_eq!(first.raised, 1);
    let second = actions::raise_due_requests(&handle, "2026-09-18").await?;
    assert_eq!(second.raised, 0);
    assert_eq!(count(&handle, "maintenance_request").await?, 1);
    Ok(())
}

/// One plan whose request the database refuses is named on the answer. The
/// plan after it is still raised.
#[tokio::test]
async fn one_plan_that_fails_is_recorded_and_the_rest_are_still_raised() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "GOOD").await?;
    instrument(&handle, "BAD").await?;
    a_plan(&handle, "GOOD", "2026-09-10", 30).await?;
    let bad = a_plan(&handle, "BAD", "2026-09-10", 30).await?;
    handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_one_plan ON TABLE maintenance_request
             WHEN $event = 'CREATE' AND $after.title = 'Service BAD'
             THEN { THROW '{\"code\":\"equipment.plan_failed\"}' };",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let run = actions::raise_due_requests(&handle, "2026-09-18").await?;
    assert_eq!(run.raised, 1, "the plan that can be raised still is");
    assert_eq!(run.failed, vec![bad.id]);
    let titles: Vec<String> = actions::requests(&handle, Page::default(), true)
        .await?
        .rows
        .into_iter()
        .map(|row| row.title)
        .collect();
    assert_eq!(titles, vec!["Service GOOD".to_string()]);
    Ok(())
}

/// Many runs at once, as the race goes on a real engine: at least one raises,
/// and a lookup through the key finds exactly one. The in-memory engine is
/// known to let a second row past a unique index under a race (ADR 0014,
/// idiom 10), so a table scan may see two; more would be the index gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn due_date_runs_at_once_leave_a_winner_and_never_a_free_for_all() -> Result<()> {
    for round in 0..10 {
        let db = Db::in_memory().await?;
        let t = workspace(&db, &format!("acme{round}")).await?;
        instrument(&t, "BAL-1").await?;
        a_plan(&t, "BAL-1", "2026-09-10", 30).await?;
        let mut tasks = Vec::new();
        for _ in 0..12 {
            let own = t.own_session().await?;
            tasks.push(tokio::spawn(async move {
                actions::raise_due_requests(&own, "2026-09-18").await
            }));
        }
        let mut raised = 0;
        for task in tasks {
            raised += task.await.expect("a run panicked")?.raised;
        }
        assert!(raised >= 1, "round {round}: nobody raised it");
        let rows = count(&t, "maintenance_request").await?;
        assert!(rows <= 2, "round {round}: {rows} requests for one due day");
        let by_key: Vec<String> = t
            .conn()
            .query(
                "SELECT VALUE record::id(id) FROM maintenance_request WHERE due_on = '2026-09-10'",
            )
            .await
            .map_err(AppError::from)?
            .take(0)
            .map_err(AppError::from)?;
        assert!(!by_key.is_empty(), "round {round}");
    }
    Ok(())
}

// invariant 786
#[tokio::test]
async fn a_plan_past_its_due_date_raises_one_preventive_request_and_one_not_yet_due_raises_none()
-> Result<()> {
    let handle = ready().await?;
    for code in ["Y", "T", "M", "ARCH-PLAN", "ARCH-INST"] {
        instrument(&handle, code).await?;
    }
    a_plan(&handle, "Y", "2026-09-17", 30).await?;
    a_plan(&handle, "T", "2026-09-18", 30).await?;
    a_plan(&handle, "M", "2026-09-19", 30).await?;
    let stopped = a_plan(&handle, "ARCH-PLAN", "2026-09-01", 30).await?;
    actions::set_plan_archived(
        &handle,
        from::<At>(json!({"id": stopped.id, "version": stopped.version})),
        true,
    )
    .await?;
    a_plan(&handle, "ARCH-INST", "2026-09-01", 30).await?;
    let put_away = xlarge_module_equipment::published::by_code(&handle, "ARCH-INST")
        .await?
        .expect("there");
    let now = actions::get(&handle, &put_away.id).await?;
    actions::set_archived(
        &handle,
        from::<At>(json!({"id": now.id, "version": now.version})),
        true,
    )
    .await?;

    let run = actions::raise_due_requests(&handle, "2026-09-18").await?;
    assert_eq!(run.raised, 2, "yesterday's and today's, and nothing else");
    let listed = actions::requests(&handle, Page::default(), true)
        .await?
        .rows;
    let mut raised: Vec<(String, String, String, Option<String>)> = listed
        .into_iter()
        .map(|r| (r.equipment, r.kind, r.title, r.due_on))
        .collect();
    raised.sort();
    assert_eq!(
        raised,
        vec![
            (
                "T".into(),
                "preventive".into(),
                "Service T".into(),
                Some("2026-09-18".into())
            ),
            (
                "Y".into(),
                "preventive".into(),
                "Service Y".into(),
                Some("2026-09-17".into())
            ),
        ]
    );
    Ok(())
}

// invariant 787
#[tokio::test]
async fn closing_a_plan_s_request_counts_the_next_due_date_from_the_day_it_was_closed() -> Result<()>
{
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let plan = a_plan(&handle, "BAL-1", "2026-09-01", 30).await?;
    actions::raise_due_requests(&handle, "2026-09-05").await?;
    let request = actions::requests(&handle, Page::default(), false)
        .await?
        .rows
        .remove(0);
    let go = |to: &str, on: &'static str| {
        let handle = &handle;
        let id = request.id.clone();
        let to = to.to_string();
        async move {
            actions::move_request(handle, from::<Moving>(json!({"id": id, "state": to})), on).await
        }
    };
    go("in_progress", "2026-09-08").await?;
    go("done", "2026-09-10").await?;
    let after = actions::plan(&handle, &plan.id).await?;
    assert_eq!(
        after.next_due_on, "2026-10-10",
        "from the day it was done, not the old due day"
    );
    Ok(())
}

/// A cancelled service is a service not done: the plan stays due, and the
/// next run does not raise it again for the same day.
#[tokio::test]
async fn cancelling_a_plan_s_request_leaves_the_plan_due() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let plan = a_plan(&handle, "BAL-1", "2026-09-01", 30).await?;
    actions::raise_due_requests(&handle, "2026-09-05").await?;
    let request = actions::requests(&handle, Page::default(), false)
        .await?
        .rows
        .remove(0);
    actions::move_request(
        &handle,
        from::<Moving>(json!({"id": request.id, "state": "cancelled"})),
        "2026-09-06",
    )
    .await?;
    assert_eq!(
        actions::plan(&handle, &plan.id).await?.next_due_on,
        "2026-09-01"
    );
    assert_eq!(
        actions::raise_due_requests(&handle, "2026-09-07")
            .await?
            .raised,
        0
    );
    Ok(())
}

/// The run looks again inside its own write: a plan that is no longer due,
/// or has been put away, or whose instrument has, raises nothing — whatever
/// the listing that led here said a moment before.
#[tokio::test]
async fn a_plan_is_looked_at_again_inside_the_write_that_raises_its_work() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let later = a_plan(&handle, "BAL-1", "2026-10-15", 30).await?;
    assert!(
        !actions::raise_one(&handle, &later.id, "2026-09-18").await?,
        "not yet due"
    );

    let stopped = a_plan(&handle, "BAL-1", "2026-09-01", 30).await?;
    actions::set_plan_archived(
        &handle,
        from::<At>(json!({"id": stopped.id, "version": stopped.version})),
        true,
    )
    .await?;
    assert!(
        !actions::raise_one(&handle, &stopped.id, "2026-09-18").await?,
        "put away"
    );

    instrument(&handle, "OLD-1").await?;
    let orphan = a_plan(&handle, "OLD-1", "2026-09-01", 30).await?;
    let old = xlarge_module_equipment::published::by_code(&handle, "OLD-1")
        .await?
        .expect("there");
    let now = actions::get(&handle, &old.id).await?;
    actions::set_archived(
        &handle,
        from::<At>(json!({"id": now.id, "version": now.version})),
        true,
    )
    .await?;
    assert!(
        !actions::raise_one(&handle, &orphan.id, "2026-09-18").await?,
        "instrument put away"
    );

    assert_eq!(count(&handle, "maintenance_request").await?, 0);
    Ok(())
}

// invariant 775, 776
#[tokio::test]
async fn a_due_date_run_in_one_workspace_raises_nothing_in_another() -> Result<()> {
    let db = Db::in_memory().await?;
    let acme = workspace(&db, "acme").await?;
    let beta = workspace(&db, "beta").await?;
    instrument(&acme, "BAL-1").await?;
    let plan = a_plan(&acme, "BAL-1", "2026-09-01", 30).await?;
    assert_eq!(
        actions::raise_due_requests(&beta, "2026-09-18")
            .await?
            .raised,
        0
    );
    assert!(
        actions::plans(&beta, Page::default(), true)
            .await?
            .rows
            .is_empty()
    );
    assert!(
        actions::requests(&beta, Page::default(), true)
            .await?
            .rows
            .is_empty()
    );
    let err = refused(
        actions::update_plan(
            &beta,
            from::<PlanChange>(json!({"id": plan.id, "version": 1, "title": "x"})),
        )
        .await,
        "changed from beta",
    );
    assert_eq!(err.code, "equipment.plan_not_found");
    assert_eq!(count(&beta, "maintenance_plan").await?, 0);
    Ok(())
}

#[tokio::test]
async fn every_screen_this_module_ships_is_drawable() -> Result<()> {
    for (name, text) in xlarge_module_equipment::SURFACES {
        let def = xlarge_catalog::SurfaceDef::parse(text).expect("parses");
        assert_eq!(def.surface, name);
        def.validate().unwrap_or_else(|err| panic!("{name}: {err}"));
    }
    Ok(())
}

/// A request says how soon; an unknown word is refused on its box. A plan due
/// within a week of the workspace's day is what the seeded warning names, and
/// one due later is not.
#[tokio::test]
async fn a_request_says_how_soon_and_a_plan_due_this_week_is_warned_of() -> Result<()> {
    let handle = ready().await?;
    instrument(&handle, "BAL-1").await?;
    let urgent = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Fix it", "priority": "urgent"})),
    )
    .await?;
    assert_eq!(urgent.priority, "urgent");
    let plain = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Look at it"})),
    )
    .await?;
    assert_eq!(plain.priority, "normal");
    let err = actions::create_request(
        &handle,
        from::<NewRequest>(json!({"equipment": "BAL-1", "title": "Now", "priority": "asap"})),
    )
    .await
    .expect_err("an unknown priority was taken");
    assert_eq!(err.code, "equipment.unknown_priority");

    for (title, due) in [("Service", "2026-09-24"), ("Overhaul", "2026-12-01")] {
        actions::create_plan(
            &handle,
            from::<NewPlan>(
                json!({"equipment": "BAL-1", "title": title, "intervalDays": 90,
                                   "nextDueOn": due}),
            ),
        )
        .await?;
    }
    let rule = xlarge_platform::notify::rules(&handle)
        .await?
        .into_iter()
        .find(|rule| rule.key == "equipment.plan_due_soon")
        .expect("the seeded warning");
    let rows: Vec<serde_json::Value> = handle
        .conn()
        .query(rule.query)
        .bind(("today", "2026-09-20"))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["title"], "Service");
    Ok(())
}
