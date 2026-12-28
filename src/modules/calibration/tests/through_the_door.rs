//! The rules that only exist at the door: who may do what, what a caller may
//! not send, whose day the gate asks about, and the alert the seed sows.

use serde_json::{Value, json};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;
use xlarge_platform::{audit, notify, tenant};

struct World {
    db: Db,
    handle: Handle,
    registry: Registry,
}

impl World {
    async fn new(clock: Clock, timezone: &str) -> Result<Self> {
        let db = Db::in_memory().await?.with_clock(clock);
        tenant::create(
            &db,
            tenant::NewTenant {
                key: "acme".into(),
                name: "Acme".into(),
                timezone: Some(timezone.into()),
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&TenantId::parse("acme")?).await?;
        identity::migrate(&handle).await?;
        xlarge_module_departments::migrate(&handle).await?;
        xlarge_module_employees::migrate(&handle).await?;
        xlarge_module_equipment::migrate(&handle).await?;
        xlarge_module_calibration::migrate(&handle).await?;
        xlarge_module_calibration::seed(&handle).await?;
        for module in ["equipment", "calibration"] {
            xlarge_platform::entitlement::grant(
                &db,
                "acme",
                module,
                Some("for a test".into()),
                None,
            )
            .await?;
        }
        for (email, role) in [
            ("owner@acme.test", Role::Owner),
            ("manager@acme.test", Role::Manager),
            ("operator@acme.test", Role::Operator),
            ("staff@acme.test", Role::Staff),
        ] {
            identity::create_user(
                &handle,
                NewUser {
                    email: email.into(),
                    name: format!("{role:?}"),
                    role,
                    password: Some("a long enough password".into()),
                },
            )
            .await?;
        }
        let mut registry = Registry::new();
        registry.add(xlarge_module_equipment::actions::definitions())?;
        registry.add(xlarge_module_calibration::actions::definitions())?;
        registry.about(xlarge_module_calibration::actions::SUBJECTS)?;
        Ok(Self {
            db,
            handle,
            registry,
        })
    }

    async fn as_(&self, who: &str) -> Result<Ctx> {
        let grant = identity::sign_in(
            &self.handle,
            &format!("{who}@acme.test"),
            "a long enough password",
        )
        .await?;
        Ctx::open(&self.db, &Store::in_memory(), "acme", &grant.token).await
    }

    async fn call(&self, ctx: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(ctx, action, input).await
    }

    /// An instrument, under calibration, with a reading due on `due`.
    async fn calibrated(&self, code: &str, calibrated: &str, due: &str) -> Result<Value> {
        let owner = self.as_("owner").await?;
        self.call(
            &owner,
            "equipment.create",
            json!({"code": code, "name": code}),
        )
        .await?;
        let programme = self
            .call(
                &owner,
                "calibration.enrol",
                json!({"equipment": code, "intervalDays": 365}),
            )
            .await?;
        self.call(
            &owner,
            "calibration.record",
            json!({"equipment": code, "calibratedOn": calibrated, "dueOn": due, "outcome": "pass"}),
        )
        .await?;
        Ok(programme)
    }
}

#[tokio::test]
async fn recording_a_reading_from_the_form_is_idempotent() -> Result<()> {
    let world = World::new(Clock::System, "Europe/Istanbul").await?;
    let owner = world.as_("owner").await?;
    world
        .call(
            &owner,
            "equipment.create",
            json!({"code": "BAL-1", "name": "Balance"}),
        )
        .await?;
    world
        .call(
            &owner,
            "calibration.enrol",
            json!({"equipment": "BAL-1", "intervalDays": 365}),
        )
        .await?;
    let input = json!({"idempotencyKey": "record-walk", "equipment": "BAL-1", "calibratedOn": "2026-01-01",
                       "dueOn": "2027-01-01", "outcome": "pass"});
    let first = xlarge_platform::once::call(
        &world.registry,
        &owner,
        "calibration.record",
        input.clone(),
        Some("record-walk"),
    )
    .await?;
    let second = xlarge_platform::once::call(
        &world.registry,
        &owner,
        "calibration.record",
        input,
        Some("record-walk"),
    )
    .await?;
    assert_eq!(second["id"], first["id"]);
    assert_eq!(second["repeated"], true);
    let form = xlarge_module_calibration::SURFACES
        .iter()
        .find(|(name, _)| *name == "calibration.record_form")
        .expect("record form")
        .1;
    assert!(form.contains("once = true"), "{form}");
    Ok(())
}

// invariant 796
#[tokio::test]
async fn a_state_cannot_be_changed_through_the_general_update() -> Result<()> {
    let world = World::new(Clock::System, "Europe/Istanbul").await?;
    let owner = world.as_("owner").await?;
    let programme = world
        .calibrated("BAL-1", "2026-01-01", "2027-01-01")
        .await?;
    let now = world
        .call(&owner, "calibration.get", json!({"id": programme["id"]}))
        .await?;
    let err = world
        .call(
            &owner,
            "calibration.update",
            json!({"id": now["id"], "version": now["version"], "state": "retired"}),
        )
        .await
        .expect_err("a state through the general update");
    assert_eq!(err.code, "action.bad_input");
    assert_eq!(err.field.as_deref(), Some("state"));
    let after = world
        .call(&owner, "calibration.get", json!({"id": programme["id"]}))
        .await?;
    assert_eq!(after["state"], "active");
    assert!(
        !audit::all(&world.handle)
            .await?
            .iter()
            .any(|e| e.action == "calibration.update"),
        "a refused write is not recorded"
    );
    Ok(())
}

// invariant 791
#[tokio::test]
async fn a_calibration_records_who_made_it_from_the_session() -> Result<()> {
    let world = World::new(Clock::System, "Europe/Istanbul").await?;
    let manager = world.as_("manager").await?;
    let owner = world.as_("owner").await?;
    world
        .call(
            &owner,
            "equipment.create",
            json!({"code": "BAL-1", "name": "Balance"}),
        )
        .await?;
    let err = world
        .call(
            &manager,
            "calibration.enrol",
            json!({"equipment": "BAL-1", "intervalDays": 365, "createdBy": "someone-else"}),
        )
        .await
        .expect_err("a creator named by the caller");
    assert_eq!(err.code, "action.bad_input");
    let made = world
        .call(
            &manager,
            "calibration.enrol",
            json!({"equipment": "BAL-1", "intervalDays": 365}),
        )
        .await?;
    let by: Vec<String> = world
        .handle
        .conn()
        .query("SELECT VALUE record::id(created_by) FROM type::record('calibration', $id)")
        .bind(("id", made["id"].as_str().unwrap_or_default().to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    let manager_id = identity::get_user(&world.handle, "manager@acme.test")
        .await?
        .id;
    assert_eq!(by, vec![manager_id]);
    Ok(())
}

#[tokio::test]
async fn recording_a_reading_is_the_lab_s_work_and_retiring_a_programme_is_a_manager_s()
-> Result<()> {
    let world = World::new(Clock::System, "Europe/Istanbul").await?;
    let programme = world
        .calibrated("BAL-1", "2026-01-01", "2027-01-01")
        .await?;
    let operator = world.as_("operator").await?;
    world
        .call(
            &operator,
            "calibration.record",
            json!({"equipment": "BAL-1", "calibratedOn": "2026-02-01", "outcome": "pass"}),
        )
        .await?;
    world
        .call(
            &operator,
            "calibration.lock_status",
            json!({"equipment": "BAL-1"}),
        )
        .await?;
    for (action, input) in [
        (
            "calibration.enrol",
            json!({"equipment": "BAL-1", "intervalDays": 30}),
        ),
        (
            "calibration.retire",
            json!({"id": programme["id"], "version": 3}),
        ),
    ] {
        let err = world
            .call(&operator, action, input)
            .await
            .expect_err(action);
        assert_eq!(err.code, "action.not_allowed", "{action}");
    }
    let staff = world.as_("staff").await?;
    world.call(&staff, "calibration.list", json!({})).await?;
    let err = world
        .call(
            &staff,
            "calibration.record",
            json!({"equipment": "BAL-1", "calibratedOn": "2026-03-01", "outcome": "pass"}),
        )
        .await
        .expect_err("staff recording");
    assert_eq!(err.code, "action.not_allowed");
    Ok(())
}

/// 21:30 UTC on the 16th is the 17th in Istanbul. A reading due on the 16th
/// is overdue there and still in date in a UTC workspace.
#[tokio::test]
async fn the_lock_asks_the_workspace_s_day_not_the_server_s() -> Result<()> {
    for (timezone, answer, day) in [
        ("Europe/Istanbul", "denied", "2026-09-17"),
        ("UTC", "allowed", "2026-09-16"),
    ] {
        let world = World::new(
            Clock::fixed("2026-09-16T21:30:00Z").expect("an instant"),
            timezone,
        )
        .await?;
        world
            .calibrated("BAL-1", "2026-01-01", "2026-09-16")
            .await?;
        let owner = world.as_("owner").await?;
        let lock = world
            .call(
                &owner,
                "calibration.lock_status",
                json!({"equipment": "BAL-1"}),
            )
            .await?;
        assert_eq!(lock["answer"], answer, "{timezone}: {lock}");
        assert_eq!(lock["onDay"], day, "{timezone}");
    }
    Ok(())
}

/// A week before a reading runs out the managers are told, once, on the
/// workspace's day; what is due within thirty days, or already overdue, is
/// listed soonest first.
#[tokio::test]
async fn a_calibration_due_within_a_week_is_warned_of_and_listed() -> Result<()> {
    let world = World::new(
        Clock::fixed("2026-09-20T09:00:00Z").expect("an instant"),
        "Europe/Istanbul",
    )
    .await?;
    world
        .calibrated("BAL-1", "2025-09-24", "2026-09-24")
        .await?;
    world
        .calibrated("BAL-2", "2026-09-01", "2027-09-01")
        .await?;
    world
        .calibrated("BAL-3", "2025-09-01", "2026-09-10")
        .await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    for _ in 0..2 {
        notify::evaluate(&machine).await?;
    }
    let told: Vec<Value> = world
        .handle
        .conn()
        .query("SELECT params FROM notification WHERE rule = 'calibration.due_soon'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["params"]["equipment"], "BAL-1");

    let first = xlarge_module_calibration::actions::due(
        &world.handle,
        "2026-09-20",
        30,
        Page {
            limit: Some(1),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(first.rows[0].equipment, "BAL-3");
    assert!(first.next_cursor.is_some());
    let second = xlarge_module_calibration::actions::due(
        &world.handle,
        "2026-09-20",
        30,
        Page {
            cursor: first.next_cursor,
            limit: Some(1),
            ..Default::default()
        },
    )
    .await?;
    assert_eq!(second.rows[0].equipment, "BAL-1");
    assert!(second.next_cursor.is_none());
    Ok(())
}

/// The seed sows the overdue alert; it rings once per reading on the
/// workspace's day, and the lock — not the bell — is what refuses.
#[tokio::test]
async fn the_overdue_alert_rings_once_per_reading() -> Result<()> {
    let world = World::new(
        Clock::fixed("2026-09-20T09:00:00Z").expect("an instant"),
        "Europe/Istanbul",
    )
    .await?;
    world
        .calibrated("BAL-1", "2025-09-01", "2026-09-10")
        .await?;
    world
        .calibrated("BAL-2", "2026-09-01", "2027-09-01")
        .await?;
    let machine = Ctx::system(&world.db, &Store::in_memory(), "acme").await?;
    for _ in 0..2 {
        notify::evaluate(&machine).await?;
    }
    let told: Vec<Value> = world
        .handle
        .conn()
        .query("SELECT params FROM notification WHERE rule = 'calibration.overdue'")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["params"]["equipment"], "BAL-1");
    assert_eq!(told[0]["params"]["dueOn"], "2026-09-10");
    Ok(())
}

/// A programme's history card finds who enrolled it, recorded a reading,
/// reissued that reading, and retired it.
#[tokio::test]
async fn a_programmes_history_finds_enrol_record_reissue_and_retire() -> Result<()> {
    let world = World::new(Clock::System, "Europe/Istanbul").await?;
    let owner = world.as_("owner").await?;
    world
        .call(
            &owner,
            "equipment.create",
            json!({"code": "BAL-1", "name": "Balance"}),
        )
        .await?;
    let programme = world
        .call(
            &owner,
            "calibration.enrol",
            json!({"equipment": "BAL-1", "intervalDays": 365}),
        )
        .await?;
    let id = programme["id"].as_str().expect("a programme").to_string();
    let recorded = world
        .call(
            &owner,
            "calibration.record",
            json!({
                "equipment": "BAL-1",
                "calibratedOn": "2026-01-01",
                "dueOn": "2027-01-01",
                "outcome": "pass"
            }),
        )
        .await?;
    world
        .call(
            &owner,
            "calibration.reissue",
            json!({
                "record": recorded["record"],
                "reason": "wrong number",
                "certificateNo": "C-2"
            }),
        )
        .await?;
    world
        .call(
            &owner,
            "calibration.retire",
            json!({"id": id, "version": 3}),
        )
        .await?;

    let history = audit::read_back(
        &world.handle,
        &audit::Asked {
            subject_kind: Some("calibration".into()),
            subject_id: Some(id),
            ..audit::Asked::default()
        },
        "UTC",
        &xlarge_platform::page::Page::default(),
    )
    .await?;
    let named: Vec<&str> = history.rows.iter().map(|row| row.action.as_str()).collect();
    for action in [
        "calibration.enrol",
        "calibration.record",
        "calibration.reissue",
        "calibration.retire",
    ] {
        assert!(named.contains(&action), "{named:?}");
    }
    Ok(())
}
