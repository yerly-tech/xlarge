//! Every rule this module promises (spec 115), with a test that tries to break
//! it: an incident reported by anybody and numbered; who was hurt and how read
//! by the health readers alone, the owner too only when named; the workflow one
//! step at a time and closed only when its work orders are done; a risk scored
//! and banded, reviewed, and rung a week before its review, once.

use xlarge_module_ohs::model::{
    At, Causing, HealthChange, IncidentFilter, Investigating, NewAction, NewRisk, Reopening,
    Reporting, Reviewing, RiskChange,
};
use xlarge_module_ohs::{incidents, risks};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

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
    for module in [
        "ohs",
        "work_orders",
        "employees",
        "departments",
        "equipment",
        "quality",
        "partners",
    ] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_equipment::migrate(&handle).await?;
    xlarge_module_quality::migrate(&handle).await?;
    xlarge_module_work_orders::migrate(&handle).await?;
    xlarge_module_ohs::migrate(&handle).await?;
    xlarge_module_ohs::seed(&handle).await?;
    Ok(handle)
}

struct Ready {
    db: Db,
    handle: Handle,
    owner: Ctx,
    manager: Ctx,
    other_manager: Ctx,
    staff: Ctx,
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn ready() -> Result<Ready> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let owner = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let other_manager = signed_in(&db, &handle, "acme", "max@example.com", Role::Manager).await?;
    let staff = signed_in(&db, &handle, "acme", "sam@example.com", Role::Staff).await?;
    Ok(Ready {
        db,
        handle,
        owner,
        manager,
        other_manager,
        staff,
    })
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

fn a_near_miss(injury: Option<&str>) -> Reporting {
    Reporting {
        kind: if injury.is_some() {
            "injury"
        } else {
            "near_miss"
        }
        .into(),
        occurred_at: "2026-10-14T10:30".into(),
        department: None,
        place: Some("Loading bay 2".into()),
        what: "A pallet slipped from the forklift".into(),
        hurt_employee: None,
        hurt_other: injury.map(|_| "A visiting driver".to_string()),
        injury: injury.map(str::to_string),
        photo: None,
    }
}

async fn told(handle: &Handle, user: &str) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE code FROM notification WHERE user = $user ORDER BY created_at")
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

#[tokio::test]
async fn anybody_reports_an_incident_numbered_and_the_managers_are_told() -> Result<()> {
    let ready = ready().await?;
    // The fixed clock is noon where the workspace is (Istanbul).
    let mut early = a_near_miss(None);
    early.occurred_at = "2026-10-14T08:30".into();
    let first = incidents::report(&ready.staff, early).await?;
    assert!(
        first.listed.code.starts_with("ISG-"),
        "{}",
        first.listed.code
    );
    assert!(first.listed.code.ends_with("-0001"));
    assert!(first.reported);
    let mut second = a_near_miss(None);
    second.occurred_at = "2026-10-13T16:00".into();
    let second = incidents::report(&ready.staff, second).await?;
    assert!(second.listed.code.ends_with("-0002"));
    let mut later = a_near_miss(None);
    later.occurred_at = "2026-10-14T13:30".into();
    refused_with(
        incidents::report(&ready.staff, later).await,
        "ohs.in_the_future",
    );
    let mut bad = a_near_miss(None);
    bad.kind = "fire".into();
    refused_with(incidents::report(&ready.staff, bad).await, "ohs.bad_kind");
    // A staff member reports; the managers hear of it, by its number alone.
    let unread =
        xlarge_platform::notify::unread(&ready.handle, ready.manager.actor(), Role::Manager)
            .await?;
    assert!(
        unread.iter().any(|note| note.code == "ohs.alert.reported"),
        "{unread:?}"
    );
    let mine = incidents::list(&ready.staff, IncidentFilter::default(), true).await?;
    assert_eq!(mine.rows.len(), 2);
    assert!(xlarge_platform::permission::allows(Role::Staff, "ohs.own"));
    assert!(!xlarge_platform::permission::allows(
        Role::Staff,
        "ohs.write"
    ));
    Ok(())
}

#[tokio::test]
async fn who_was_hurt_and_how_is_read_by_the_health_readers_alone() -> Result<()> {
    let ready = ready().await?;
    let mut hurt = a_near_miss(Some("A bruised left hand"));
    hurt.occurred_at = "2026-10-14T08:30".into();
    let reported = incidents::report(&ready.staff, hurt).await?;
    let id = reported.listed.id.clone();
    // Nobody is named yet: written, read by nobody, and the screen says so.
    assert!(reported.no_health_readers);
    for ctx in [&ready.staff, &ready.manager, &ready.owner] {
        let seen = incidents::incident(ctx, &id).await?;
        assert_eq!(
            (
                seen.listed.injury.as_deref(),
                seen.listed.hurt_other.as_deref()
            ),
            (None, None)
        );
        assert!(!seen.health_reader);
    }
    let listed = incidents::list(&ready.owner, IncidentFilter::default(), false).await?;
    assert_eq!(listed.rows[0].injury, None);
    // Only the owner names a reader; a manager may not, even themself.
    refused_with(
        incidents::name_reader(&ready.manager, "mia@example.com", true).await,
        "ohs.owner_names_readers",
    );
    incidents::name_reader(&ready.owner, "mia@example.com", true).await?;
    refused_with(
        incidents::name_reader(&ready.owner, "mia@example.com", true).await,
        "ohs.reads_already",
    );
    let seen = incidents::incident(&ready.manager, &id).await?;
    assert_eq!(seen.listed.injury.as_deref(), Some("A bruised left hand"));
    assert_eq!(seen.listed.hurt_other.as_deref(), Some("A visiting driver"));
    assert!(!seen.no_health_readers);
    // The owner, who holds every permission, still reads nothing.
    let by_owner = incidents::incident(&ready.owner, &id).await?;
    assert_eq!(by_owner.listed.injury, None);
    refused_with(
        incidents::set_health(
            &ready.other_manager,
            HealthChange {
                id: id.clone(),
                version: reported.listed.version,
                hurt_employee: None,
                hurt_other: None,
                injury: Some("Nothing".into()),
            },
        )
        .await,
        "ohs.not_a_health_reader",
    );
    let changed = incidents::set_health(
        &ready.manager,
        HealthChange {
            id: id.clone(),
            version: reported.listed.version,
            hurt_employee: None,
            hurt_other: None,
            injury: Some("A bruised left hand, two days off".into()),
        },
    )
    .await?;
    assert_eq!(
        changed.listed.injury.as_deref(),
        Some("A bruised left hand, two days off")
    );
    // Taken off, and they read nothing again.
    incidents::name_reader(&ready.owner, "mia@example.com", false).await?;
    assert_eq!(
        incidents::incident(&ready.manager, &id)
            .await?
            .listed
            .injury,
        None
    );
    // Counts carry no name and no injury.
    let figures = incidents::figures(&ready.manager, None).await?;
    assert_eq!((figures.injury, figures.near_miss, figures.open), (1, 0, 1));
    let said = serde_json::to_string(&figures).map_err(|_| AppError::internal("x"))?;
    assert!(
        !said.contains("bruised") && !said.contains("driver"),
        "{said}"
    );
    Ok(())
}

#[tokio::test]
async fn health_details_keep_the_version_the_reader_had() -> Result<()> {
    let ready = ready().await?;
    let mut hurt = a_near_miss(Some("A bruise"));
    hurt.occurred_at = "2026-10-14T08:30".into();
    let reported = incidents::report(&ready.staff, hurt).await?;
    let id = reported.listed.id.clone();
    let version = reported.listed.version;
    incidents::name_reader(&ready.owner, "mia@example.com", true).await?;
    let first = incidents::set_health(
        &ready.manager,
        HealthChange {
            id: id.clone(),
            version,
            hurt_employee: None,
            hurt_other: None,
            injury: Some("One day off".into()),
        },
    )
    .await?;
    assert_eq!(first.listed.injury.as_deref(), Some("One day off"));
    refused_with(
        incidents::set_health(
            &ready.manager,
            HealthChange {
                id: id.clone(),
                version,
                hurt_employee: None,
                hurt_other: None,
                injury: Some("Two days off".into()),
            },
        )
        .await,
        "ohs.stale",
    );
    assert_eq!(
        incidents::incident(&ready.manager, &id)
            .await?
            .listed
            .injury
            .as_deref(),
        Some("One day off")
    );
    Ok(())
}

#[tokio::test]
async fn an_incident_is_investigated_one_step_at_a_time_and_closed_when_its_jobs_are_done()
-> Result<()> {
    let ready = ready().await?;
    let mut early = a_near_miss(None);
    early.occurred_at = "2026-10-14T08:30".into();
    let reported = incidents::report(&ready.staff, early).await?;
    let id = reported.listed.id.clone();
    let at = |version: i64| At {
        id: id.clone(),
        version,
    };
    refused_with(
        incidents::close(&ready.manager, at(reported.listed.version)).await,
        "ohs.not_now",
    );
    refused_with(
        incidents::investigate(
            &ready.staff,
            Investigating {
                id: id.clone(),
                version: reported.listed.version,
                investigator: "max@example.com".into(),
            },
        )
        .await,
        "ohs.not_yours",
    );
    let looking = incidents::investigate(
        &ready.manager,
        Investigating {
            id: id.clone(),
            version: reported.listed.version,
            investigator: "max@example.com".into(),
        },
    )
    .await?;
    assert!(looking.investigating);
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/incident.toml"))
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
    let check = |item: &xlarge_module_ohs::model::Incident, causes: bool, add: bool| {
        let data = serde_json::json!({"incident":item});
        for (button, allowed) in [("causes", causes), ("add_action", add)] {
            assert_eq!(
                data.pointer(control(button)["when"].as_str().expect("visibility")),
                Some(&serde_json::json!(allowed)),
                "{button}"
            );
        }
    };
    let other = signed_in(
        &ready.db,
        &ready.handle,
        "acme",
        "writer@example.com",
        Role::Operator,
    )
    .await?;
    check(&incidents::incident(&other, &id).await?, false, false);
    check(&looking, true, false);
    xlarge_platform::entitlement::revoke(&ready.db, "acme", "work_orders").await?;
    let without = signed_in(
        &ready.db,
        &ready.handle,
        "acme",
        "supervisor@example.com",
        Role::Manager,
    )
    .await?;
    check(&incidents::incident(&without, &id).await?, true, false);
    xlarge_platform::entitlement::grant(&ready.db, "acme", "work_orders", None, None).await?;

    assert!(
        told(&ready.handle, ready.other_manager.actor())
            .await?
            .contains(&"ohs.alert.investigate".to_string())
    );
    refused_with(
        incidents::to_actions(
            &ready.other_manager,
            Causing {
                id: id.clone(),
                version: looking.listed.version,
                causes: " ".into(),
            },
        )
        .await,
        "ohs.causes_needed",
    );
    let acting = incidents::to_actions(
        &ready.other_manager,
        Causing {
            id: id.clone(),
            version: looking.listed.version,
            causes: "The pallet was wrapped loosely and the ramp was wet".into(),
        },
    )
    .await?;
    assert!(acting.in_actions);
    check(&acting, false, true);
    check(&incidents::incident(&without, &id).await?, false, false);
    check(&incidents::incident(&other, &id).await?, false, false);

    for title in ["Anti-slip mats on ramp 2", "Wrap pallets twice"] {
        incidents::add_action(
            &ready.other_manager,
            NewAction {
                id: id.clone(),
                title: title.into(),
                kind: None,
                person: Some("sam@example.com".into()),
                due_on: Some("2026-10-31".into()),
            },
        )
        .await?;
    }
    let with_jobs = incidents::incident(&ready.manager, &id).await?;
    assert_eq!(with_jobs.actions.len(), 2);
    assert!(
        with_jobs.actions[0]
            .title
            .starts_with(&with_jobs.listed.code)
    );
    // Not while a job is open.
    refused_with(
        incidents::close(&ready.manager, at(with_jobs.listed.version)).await,
        "ohs.actions_open",
    );
    // Both done: one cancelled, one closed by another after its close was asked.
    let first =
        xlarge_module_work_orders::jobs::job(&ready.manager, &with_jobs.actions[0].id).await?;
    xlarge_module_work_orders::jobs::cancel(
        &ready.manager,
        xlarge_module_work_orders::model::Saying {
            id: first.listed.row.id.clone(),
            version: first.listed.row.version,
            reason: "Done another way".into(),
        },
    )
    .await?;
    let second =
        xlarge_module_work_orders::jobs::job(&ready.manager, &with_jobs.actions[1].id).await?;
    let started = xlarge_module_work_orders::jobs::start(
        &ready.manager,
        xlarge_module_work_orders::model::At {
            id: second.listed.row.id.clone(),
            version: second.listed.row.version,
        },
    )
    .await?;
    let asked = xlarge_module_work_orders::jobs::ask_close(
        &ready.manager,
        xlarge_module_work_orders::model::Saying {
            id: started.listed.row.id.clone(),
            version: started.listed.row.version,
            reason: "Pallets wrapped twice from now on".into(),
        },
    )
    .await?;
    xlarge_module_work_orders::jobs::approve(
        &ready.other_manager,
        xlarge_module_work_orders::model::At {
            id: asked.listed.row.id.clone(),
            version: asked.listed.row.version,
        },
    )
    .await?;
    let closed = incidents::close(&ready.manager, at(with_jobs.listed.version)).await?;
    assert!(closed.closed);
    refused_with(
        incidents::reopen(
            &ready.manager,
            Reopening {
                id: id.clone(),
                version: closed.listed.version,
                reason: "".into(),
            },
        )
        .await,
        "ohs.reason_needed",
    );
    let again = incidents::reopen(
        &ready.manager,
        Reopening {
            id: id.clone(),
            version: closed.listed.version,
            reason: "It happened again".into(),
        },
    )
    .await?;
    assert!(again.investigating);

    // The assigned investigator need not be a manager.
    let mut second = a_near_miss(None);
    second.occurred_at = "2026-10-14T08:30".into();
    let second = incidents::report(&ready.staff, second).await?;
    let assigned = incidents::investigate(
        &ready.manager,
        Investigating {
            id: second.listed.id.clone(),
            version: second.listed.version,
            investigator: "writer@example.com".into(),
        },
    )
    .await?;
    check(
        &incidents::incident(&other, &assigned.listed.id).await?,
        true,
        false,
    );
    let acting = incidents::to_actions(
        &other,
        Causing {
            id: assigned.listed.id.clone(),
            version: assigned.listed.version,
            causes: "Wet floor".into(),
        },
    )
    .await?;
    check(&acting, false, true);
    Ok(())
}

#[tokio::test]
async fn a_risk_is_scored_banded_reviewed_and_rung_a_week_before_once() -> Result<()> {
    let ready = ready().await?;
    let risk = risks::create(
        &ready.manager,
        NewRisk {
            hazard: "Slipping on a wet ramp".into(),
            place: "Loading bays".into(),
            likelihood_before: 4,
            severity_before: 4,
            likelihood_after: 2,
            severity_after: 2,
            controls: Some("Mats and a roof".into()),
            owner: Some("max@example.com".into()),
            cycle_months: Some(1),
        },
    )
    .await?;
    assert_eq!(
        (risk.listed.score_before, risk.listed.band_before.as_str()),
        (16, "high")
    );
    assert_eq!(
        (risk.listed.score_after, risk.listed.band_after.as_str()),
        (4, "low")
    );
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/risk.toml"))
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
    let other = signed_in(
        &ready.db,
        &ready.handle,
        "acme",
        "writer@example.com",
        Role::Operator,
    )
    .await?;
    for (ctx, allowed) in [
        (&other, false),
        (&ready.manager, true),
        (&ready.other_manager, true),
    ] {
        let data = serde_json::json!({"risk":risks::risk(ctx,&risk.listed.row.id).await?});
        assert_eq!(
            data.pointer(control("review")["when"].as_str().expect("visibility")),
            Some(&serde_json::json!(allowed))
        );
    }
    assert_eq!(risk.listed.row.next_review, "2026-11-14");
    assert_eq!(risks::band(12), "medium");
    let mut bad = NewRisk {
        hazard: "Noise".into(),
        place: "Workshop".into(),
        likelihood_before: 6,
        severity_before: 1,
        likelihood_after: 1,
        severity_after: 1,
        controls: None,
        owner: None,
        cycle_months: None,
    };
    refused_with(
        risks::create(&ready.manager, bad.clone()).await,
        "ohs.bad_score",
    );
    bad.likelihood_before = 1;
    bad.cycle_months = Some(0);
    refused_with(risks::create(&ready.manager, bad).await, "ohs.bad_cycle");

    // A week before its review, on the 7th of November: its owner is told,
    // once however often the rules run.
    xlarge_platform::notify::evaluate(&ready.manager).await?;
    assert!(
        told(&ready.handle, ready.other_manager.actor())
            .await?
            .iter()
            .all(|c| c != "ohs.alert.review_due")
    );
    let later = ready
        .db
        .clone()
        .with_clock(Clock::fixed("2026-11-07T09:00:00Z").expect("an instant"));
    let grant =
        identity::sign_in(&ready.handle, "mia@example.com", "a long enough password").await?;
    let manager_later = Ctx::open(&later, &Store::in_memory(), "acme", &grant.token).await?;
    xlarge_platform::notify::evaluate(&manager_later).await?;
    xlarge_platform::notify::evaluate(&manager_later).await?;
    let codes = told(&ready.handle, ready.other_manager.actor()).await?;
    assert_eq!(
        codes
            .iter()
            .filter(|c| *c == "ohs.alert.review_due")
            .count(),
        1,
        "{codes:?}"
    );

    // Reviewed by its owner: kept, and the next a cycle on.
    let reviewed = risks::review(
        &ready.other_manager,
        Reviewing {
            id: risk.listed.row.id.clone(),
            version: risk.listed.row.version,
            day: Some("2026-11-10".into()),
            note: Some("Mats in place".into()),
        },
    )
    .await?;
    assert_eq!(reviewed.listed.row.next_review, "2026-12-10");
    assert_eq!(reviewed.reviews.len(), 1);
    refused_with(
        risks::review(
            &ready.staff,
            Reviewing {
                id: risk.listed.row.id.clone(),
                version: reviewed.listed.row.version,
                day: None,
                note: None,
            },
        )
        .await,
        "ohs.not_yours",
    );
    let archived = risks::set_archived(&ready.manager, &risk.listed.row.id, true).await?;
    assert!(!archived.may_review);
    Ok(())
}

// invariant 988
#[tokio::test]
async fn one_workspaces_incidents_are_another_workspaces_never() -> Result<()> {
    let ready = ready().await?;
    let mut early = a_near_miss(Some("A cut"));
    early.occurred_at = "2026-10-14T08:30".into();
    let reported = incidents::report(&ready.staff, early).await?;
    let other = workspace(&ready.db, "globex").await?;
    let stranger = signed_in(&ready.db, &other, "globex", "zoe@example.com", Role::Owner).await?;
    refused_with(
        incidents::incident(&stranger, &reported.listed.id).await,
        "ohs.no_such_incident",
    );
    assert!(
        incidents::list(&stranger, IncidentFilter::default(), false)
            .await?
            .rows
            .is_empty()
    );
    assert!(
        risks::list(&stranger, xlarge_module_ohs::model::RiskFilter::default())
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_blood_group_is_the_health_readers_alone_and_nobody_s_with_none_named() -> Result<()> {
    use xlarge_module_ohs::health::{self, BloodGroup};
    let ready = ready().await?;
    let card = xlarge_module_employees::actions::create(
        &ready.handle,
        ready.owner.actor(),
        serde_json::from_value(serde_json::json!({ "name": "Ada Lovelace" })).expect("a card"),
    )
    .await?
    .id;
    let writing = |version: i64, group: &str| BloodGroup {
        id: card.clone(),
        version,
        blood_group: Some(group.into()),
    };
    // Nobody named: nobody writes it, the owner and a manager included, and
    // the card says so.
    let seen = health::of_card(&ready.owner, &card).await?;
    assert!(seen.no_readers && !seen.reader && seen.blood_group.is_none());
    refused_with(
        health::set_blood_group(&ready.owner, writing(0, "a_pos")).await,
        "ohs.not_a_health_reader",
    );
    refused_with(
        health::set_blood_group(&ready.manager, writing(0, "a_pos")).await,
        "ohs.not_a_health_reader",
    );
    // The owner names a manager: she writes and reads it, the owner, not
    // named, neither.
    incidents::name_reader(&ready.owner, "mia@example.com", true).await?;
    let written = health::set_blood_group(&ready.manager, writing(0, "a_pos")).await?;
    assert_eq!(written.blood_group.as_deref(), Some("a_pos"));
    let owner_sees = health::of_card(&ready.owner, &card).await?;
    assert!(!owner_sees.no_readers && !owner_sees.reader && owner_sees.blood_group.is_none());
    refused_with(
        health::set_blood_group(&ready.other_manager, writing(1, "b_neg")).await,
        "ohs.not_a_health_reader",
    );
    refused_with(
        health::set_blood_group(&ready.manager, writing(1, "z_pos")).await,
        "ohs.no_such_blood_group",
    );
    refused_with(
        health::set_blood_group(&ready.manager, writing(0, "b_neg")).await,
        "ohs.stale",
    );
    // Taken off the list, she reads it no more.
    incidents::name_reader(&ready.owner, "mia@example.com", false).await?;
    assert!(
        health::of_card(&ready.manager, &card)
            .await?
            .blood_group
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn a_risk_update_without_a_version_is_refused() -> Result<()> {
    let ready = ready().await?;
    let risk = risks::create(
        &ready.manager,
        NewRisk {
            hazard: "Slipping on a wet ramp".into(),
            place: "Loading bays".into(),
            likelihood_before: 4,
            severity_before: 4,
            likelihood_after: 2,
            severity_after: 2,
            controls: None,
            owner: None,
            cycle_months: None,
        },
    )
    .await?;
    let id = risk.listed.row.id.clone();
    refused_with(
        risks::update(
            &ready.manager,
            RiskChange {
                id: id.clone(),
                version: None,
                hazard: Some("A different hazard".into()),
                place: None,
                likelihood_before: None,
                severity_before: None,
                likelihood_after: None,
                severity_after: None,
                controls: None,
                owner: None,
                cycle_months: None,
            },
        )
        .await,
        "ohs.stale",
    );
    assert_eq!(
        risks::risk(&ready.manager, &id).await?.listed.row.hazard,
        "Slipping on a wet ramp"
    );
    Ok(())
}

#[tokio::test]
async fn closing_stamps_the_workspace_clock() -> Result<()> {
    let ready = ready().await?;
    let mut early = a_near_miss(None);
    early.occurred_at = "2026-10-14T08:30".into();
    let reported = incidents::report(&ready.staff, early).await?;
    let id = reported.listed.id.clone();
    let looking = incidents::investigate(
        &ready.manager,
        Investigating {
            id: id.clone(),
            version: reported.listed.version,
            investigator: "max@example.com".into(),
        },
    )
    .await?;
    let acting = incidents::to_actions(
        &ready.other_manager,
        Causing {
            id: id.clone(),
            version: looking.listed.version,
            causes: "The ramp was wet".into(),
        },
    )
    .await?;
    let closed = incidents::close(
        &ready.manager,
        At {
            id,
            version: acting.listed.version,
        },
    )
    .await?;
    let at = closed.listed.closed_at.expect("a stamp");
    assert_eq!(
        at.format("%Y-%m-%dT%H:%M:%S").to_string(),
        "2026-10-14T09:00:00"
    );
    Ok(())
}

#[tokio::test]
async fn a_failed_bell_still_returns_the_numbered_incident() -> Result<()> {
    let ready = ready().await?;
    ready
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE bell_down ON TABLE notification
                 WHEN $event = 'CREATE'
                 THEN { THROW '{\"code\":\"notify.down\"}' };",
        )
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut early = a_near_miss(None);
    early.occurred_at = "2026-10-14T08:30".into();
    let reported = incidents::report(&ready.staff, early).await?;
    assert!(reported.listed.code.ends_with("-0001"));
    let mut counted = ready
        .handle
        .conn()
        .query("SELECT count() AS n FROM ohs_incident GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = counted.take(0).map_err(AppError::from)?;
    assert_eq!(rows[0]["n"], 1, "a failed bell is not a second number");
    Ok(())
}

#[tokio::test]
async fn a_failed_incident_link_rolls_back_the_work_order() -> Result<()> {
    let ready = ready().await?;
    let reported = incidents::report(&ready.staff, a_near_miss(None)).await?;
    let id = reported.listed.id.clone();
    let looking = incidents::investigate(
        &ready.manager,
        Investigating {
            id: id.clone(),
            version: reported.listed.version,
            investigator: "max@example.com".into(),
        },
    )
    .await?;
    let acting = incidents::to_actions(
        &ready.other_manager,
        Causing {
            id: id.clone(),
            version: looking.listed.version,
            causes: "The pallet was wrapped loosely".into(),
        },
    )
    .await?;
    assert!(acting.in_actions);
    let action = || NewAction {
        id: id.clone(),
        title: "Wrap pallets twice".into(),
        kind: None,
        person: None,
        due_on: None,
    };
    ready
        .handle
        .conn()
        .query(
            "DEFINE EVENT OVERWRITE test_refuses_incident_link ON TABLE ohs_incident
             WHEN $event = 'UPDATE'
               AND array::len($after.jobs ?? []) > array::len($before.jobs ?? [])
             THEN { THROW '{\"code\":\"test.link_failed\"}' };",
        )
        .await?
        .check()?;

    let failed = incidents::add_action(&ready.other_manager, action())
        .await
        .expect_err("the incident link is forced to fail");
    assert_eq!(failed.code, "test.link_failed");
    assert!(
        incidents::incident(&ready.manager, &id)
            .await?
            .actions
            .is_empty()
    );
    let mut response = ready
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM work_order")
        .await?;
    let jobs: Vec<String> = response.take(0)?;
    assert!(jobs.is_empty(), "the unlinked job was rolled back");

    ready
        .handle
        .conn()
        .query("REMOVE EVENT test_refuses_incident_link ON TABLE ohs_incident;")
        .await?
        .check()?;
    let linked = incidents::add_action(&ready.other_manager, action()).await?;
    assert_eq!(linked.actions.len(), 1);
    let mut response = ready
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM work_order")
        .await?;
    let jobs: Vec<String> = response.take(0)?;
    assert_eq!(jobs.len(), 1, "the retry creates one job");
    assert_eq!(linked.actions[0].id, jobs[0]);
    Ok(())
}

#[tokio::test]
async fn late_documents_date_incidents_locally() -> Result<()> {
    let world = ready().await?;
    let mut report = a_near_miss(None);
    report.occurred_at = "2025-12-31T20:30:00Z".into();
    assert_eq!(
        incidents::report(&world.staff, report).await?.listed.code,
        "ISG-2025-0001"
    );
    Ok(())
}
