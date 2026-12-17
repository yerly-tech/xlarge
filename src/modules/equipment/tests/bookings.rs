//! Bookings (spec 034): an instrument booked from one instant to another,
//! never twice for one moment, never while it is put away or out of service,
//! and cancelled rather than deleted. Through the registry, as a screen calls
//! it, so the booker is the session and the times are read where the
//! workspace is.

use serde_json::{Value, json};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

const PASSWORD: &str = "a long enough password";

/// The workspace's clock in these tests: 09:00 on 9 October 2026 in
/// Istanbul. A booking is over or not by this, never by the wall.
const NOW: &str = "2026-10-09T06:00:00Z";

struct World {
    db: Db,
    key: String,
    handle: Handle,
    registry: Registry,
}

impl World {
    async fn new() -> Result<Self> {
        Self::on(Self::db().await?, "acme", None).await
    }

    async fn db() -> Result<Db> {
        Ok(Db::in_memory()
            .await?
            .with_clock(Clock::fixed(NOW).expect("an instant")))
    }

    async fn on(db: Db, key: &str, timezone: Option<&str>) -> Result<Self> {
        tenant::create(
            &db,
            tenant::NewTenant {
                key: key.into(),
                name: key.into(),
                timezone: timezone.map(str::to_string),
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&TenantId::parse(key)?).await?;
        identity::migrate(&handle).await?;
        xlarge_module_departments::migrate(&handle).await?;
        xlarge_module_employees::migrate(&handle).await?;
        xlarge_module_equipment::migrate(&handle).await?;
        xlarge_module_equipment::seed(&handle).await?;
        for module in ["employees", "equipment"] {
            xlarge_platform::entitlement::grant(&db, key, module, None, None).await?;
        }
        for (who, role) in [
            ("owner", Role::Owner),
            ("manager", Role::Manager),
            ("operator", Role::Operator),
            ("staff", Role::Staff),
        ] {
            identity::create_user(
                &handle,
                NewUser {
                    email: format!("{who}@{key}.test"),
                    name: who.into(),
                    role,
                    password: Some(PASSWORD.into()),
                },
            )
            .await?;
        }
        let mut registry = Registry::new();
        registry.add(xlarge_module_equipment::actions::definitions())?;
        Ok(Self {
            db,
            key: key.to_string(),
            handle,
            registry,
        })
    }

    async fn as_(&self, who: &str) -> Result<Ctx> {
        let key = &self.key;
        let grant = identity::sign_in(&self.handle, &format!("{who}@{key}.test"), PASSWORD).await?;
        Ctx::open(&self.db, &Store::in_memory(), key, &grant.token).await
    }

    async fn call(&self, ctx: &Ctx, action: &str, input: Value) -> Result<Value> {
        self.registry.call(ctx, action, input).await
    }

    /// An instrument, by its code; answers its id.
    async fn instrument(&self, code: &str) -> Result<String> {
        let owner = self.as_("owner").await?;
        let made = self
            .call(
                &owner,
                "equipment.create",
                json!({ "code": code, "name": code }),
            )
            .await?;
        Ok(made["id"].as_str().expect("an id").to_string())
    }

    async fn book(&self, who: &str, id: &str, from: &str, to: &str) -> Result<Value> {
        let ctx = self.as_(who).await?;
        self.call(
            &ctx,
            "equipment.book",
            json!({ "id": id, "startsAt": from, "endsAt": to, "purpose": "Sample 2451" }),
        )
        .await
    }

    async fn id_of(&self, who: &str) -> Result<String> {
        let key = &self.key;
        Ok(
            identity::get_user(&self.handle, &format!("{who}@{key}.test"))
                .await?
                .id,
        )
    }
}

fn refused(outcome: Result<Value>, why: &str) -> AppError {
    match outcome {
        Ok(value) => panic!("{why}: it went through: {value}"),
        Err(err) => err,
    }
}

async fn notices_for(handle: &Handle, person: &str, code: &str) -> Result<i64> {
    let n: Option<i64> = handle
        .conn()
        .query("RETURN count(SELECT id FROM notification WHERE user = $person AND code = $code)")
        .bind(("person", person.to_string()))
        .bind(("code", code.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(n.unwrap_or(0))
}

// invariant 779
// invariant 784
/// Back to back is booked, an overlap is refused in words, and a cancelled
/// booking frees its time; cancelling is once, at the version read, and a
/// booker somebody else cancelled for is told (invariants 779, 784).
#[tokio::test]
async fn back_to_back_is_booked_an_overlap_is_not_and_a_cancel_frees_the_time() -> Result<()> {
    let world = World::new().await?;
    let hplc = world.instrument("HPLC-1").await?;
    let first = world
        .book("operator", &hplc, "2026-10-10T10:00", "2026-10-10T12:00")
        .await?;
    assert_eq!(first["state"], "booked");
    assert_eq!(first["live"], true);
    assert_eq!(first["bookedBy"], world.id_of("operator").await?);
    assert_eq!(first["equipment"], "HPLC-1");
    // Who booked it, by the address the platform publishes: the operator has
    // no employee's card here to give a name.
    assert_eq!(first["bookedByName"], "operator@acme.test");
    // Up to and not including its end: noon is free for the next one.
    // The manager has a card, and is named by it.
    let manager_id = world.id_of("manager").await?;
    let card = xlarge_module_employees::actions::create(
        &world.handle,
        &manager_id,
        serde_json::from_value(json!({ "name": "Ada Novak" })).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        &world.handle,
        serde_json::from_value(
            json!({ "id": card.id, "version": card.version, "user": manager_id }),
        )
        .expect("a link"),
    )
    .await?;
    let named = world
        .book("manager", &hplc, "2026-10-10T12:00", "2026-10-10T14:00")
        .await?;
    assert_eq!(named["bookedByName"], "Ada Novak");
    world
        .book("manager", &hplc, "2026-10-10T08:00", "2026-10-10T10:00")
        .await?;
    for (from, to) in [
        ("2026-10-10T11:00", "2026-10-10T13:00"),
        ("2026-10-10T09:00", "2026-10-10T10:01"),
        ("2026-10-10T10:30", "2026-10-10T11:00"),
        ("2026-10-10T07:00", "2026-10-10T15:00"),
    ] {
        let err = refused(
            world.book("operator", &hplc, from, to).await,
            "an overlapping booking",
        );
        assert_eq!(err.code, "equipment.booking_overlaps", "{from}–{to}");
    }
    // Another instrument at the same time is another matter.
    let gc = world.instrument("GC-1").await?;
    world
        .book("operator", &gc, "2026-10-10T10:00", "2026-10-10T12:00")
        .await?;

    // The manager cancels the operator's booking: once, at the version read.
    let manager = world.as_("manager").await?;
    let stale = refused(
        world
            .call(
                &manager,
                "equipment.cancel_booking",
                json!({ "id": first["id"], "version": 7 }),
            )
            .await,
        "a cancel at a version nobody read",
    );
    assert_eq!(stale.code, "equipment.stale");
    let cancelled = world
        .call(
            &manager,
            "equipment.cancel_booking",
            json!({ "id": first["id"], "version": first["version"] }),
        )
        .await?;
    assert_eq!(cancelled["state"], "cancelled");
    assert_eq!(cancelled["live"], false);
    assert_eq!(cancelled["cancelledBy"], world.id_of("manager").await?);
    let again = refused(
        world
            .call(
                &manager,
                "equipment.cancel_booking",
                json!({ "id": first["id"], "version": cancelled["version"] }),
            )
            .await,
        "cancelling twice",
    );
    assert_eq!(again.code, "equipment.booking_cancelled_already");
    let operator = world.id_of("operator").await?;
    assert_eq!(
        notices_for(
            &world.handle,
            &operator,
            "equipment.notice.booking_cancelled"
        )
        .await?,
        1,
        "the booker is told somebody else cancelled"
    );

    // Its time is free again (784).
    let again = world
        .book("operator", &hplc, "2026-10-10T10:30", "2026-10-10T11:30")
        .await?;
    // A booker cancelling their own is told nothing.
    world
        .call(
            &world.as_("operator").await?,
            "equipment.cancel_booking",
            json!({ "id": again["id"], "version": again["version"] }),
        )
        .await?;
    assert_eq!(
        notices_for(
            &world.handle,
            &operator,
            "equipment.notice.booking_cancelled"
        )
        .await?,
        1
    );

    // A booking is never deleted, nor changed but by cancelling.
    let err = world
        .handle
        .guarded("DELETE equipment_booking")
        .run()
        .await
        .err()
        .expect("deleting is refused");
    assert_eq!(err.code, "equipment.never_deleted");
    let err = world
        .handle
        .guarded("UPDATE equipment_booking SET version += 1 WHERE state = 'booked'")
        .run()
        .await
        .err()
        .expect("changing a booking is refused");
    assert_eq!(err.code, "equipment.booking_only_cancelled");
    Ok(())
}

// invariant 773
/// A booking is refused for an instrument put away, one out of service, and
/// one that is already over; one made before its instrument stopped is kept
/// and marked; staff may not book; a key the form does not send is refused.
#[tokio::test]
async fn a_booking_needs_an_instrument_in_use_and_in_service_and_a_time_to_come() -> Result<()> {
    let world = World::new().await?;
    let hplc = world.instrument("HPLC-1").await?;
    let kept = world
        .book("operator", &hplc, "2026-10-12T10:00", "2026-10-12T12:00")
        .await?;
    assert_eq!(kept["outOfService"], false);

    // Over by the workspace's clock: 09:00 in Istanbul. One under way is not.
    let err = refused(
        world
            .book("operator", &hplc, "2026-10-09T07:00", "2026-10-09T09:00")
            .await,
        "a booking already over",
    );
    assert_eq!(err.code, "equipment.booking_in_the_past");
    world
        .book("operator", &hplc, "2026-10-09T08:00", "2026-10-09T10:00")
        .await?;
    let err = refused(
        world
            .book("operator", &hplc, "2026-10-13T12:00", "2026-10-13T12:00")
            .await,
        "a booking with no length",
    );
    assert_eq!(err.code, "equipment.booking_ends_before_it_starts");
    let err = refused(
        world
            .book("operator", &hplc, "tomorrow", "2026-10-13T12:00")
            .await,
        "a time nobody can read",
    );
    assert_eq!(err.code, "equipment.booking_time_unreadable");
    assert_eq!(err.field.as_deref(), Some("startsAt"));
    let err = refused(
        world
            .book("staff", &hplc, "2026-10-13T10:00", "2026-10-13T12:00")
            .await,
        "staff booking",
    );
    assert_eq!(err.code, "action.not_allowed");
    let operator = world.as_("operator").await?;
    for smuggled in [
        json!({ "id": hplc, "startsAt": "2026-10-13T10:00", "endsAt": "2026-10-13T11:00",
                "purpose": "x", "state": "cancelled" }),
        json!({ "id": hplc, "startsAt": "2026-10-13T10:00", "endsAt": "2026-10-13T11:00",
                "purpose": "x", "bookedBy": "someone" }),
    ] {
        let err = refused(
            world.call(&operator, "equipment.book", smuggled).await,
            "a key the form does not send",
        );
        assert_eq!(err.code, "action.bad_input");
    }

    // A fault that stops it puts it out of service: no new booking, and the
    // one made before is kept and marked.
    let fault = world
        .call(
            &world.as_("staff").await?,
            "equipment.report_fault",
            json!({ "title": "Pump seized", "equipment": "HPLC-1", "stopsUse": true }),
        )
        .await?;
    let err = refused(
        world
            .book("operator", &hplc, "2026-10-14T10:00", "2026-10-14T12:00")
            .await,
        "an instrument out of service",
    );
    assert_eq!(err.code, "equipment.out_of_service");
    let marked = world
        .call(&operator, "equipment.booking", json!({ "id": kept["id"] }))
        .await?;
    assert_eq!(marked["state"], "booked");
    assert_eq!(marked["outOfService"], true);
    // A fault that does not stop it stops nothing.
    let gc = world.instrument("GC-1").await?;
    world
        .call(
            &world.as_("staff").await?,
            "equipment.report_fault",
            json!({ "title": "Label faded", "equipment": "GC-1" }),
        )
        .await?;
    world
        .book("operator", &gc, "2026-10-14T10:00", "2026-10-14T12:00")
        .await?;
    // Resolved, it is in service again.
    world
        .call(
            &world.as_("manager").await?,
            "equipment.resolve_fault",
            json!({ "id": fault["id"], "version": fault["version"] }),
        )
        .await?;
    world
        .book("operator", &hplc, "2026-10-14T10:00", "2026-10-14T12:00")
        .await?;

    // Put away, it is not booked (773).
    let item = world
        .call(&operator, "equipment.get", json!({ "id": gc }))
        .await?;
    world
        .call(
            &world.as_("owner").await?,
            "equipment.archive",
            json!({ "id": gc, "version": item["version"] }),
        )
        .await?;
    let err = refused(
        world
            .book("operator", &gc, "2026-10-15T10:00", "2026-10-15T12:00")
            .await,
        "an instrument put away",
    );
    assert_eq!(err.code, "equipment.instrument_archived");
    let err = refused(
        world
            .book(
                "operator",
                "nothing-here",
                "2026-10-15T10:00",
                "2026-10-15T12:00",
            )
            .await,
        "no such instrument",
    );
    assert_eq!(err.code, "equipment.no_such_equipment");
    Ok(())
}

/// A booking's times are typed and shown where the workspace is: half past two
/// in New York is 18:30 UTC, and the list is the coming thirty days by the
/// workspace's clock, the soonest first, narrowed to one instrument.
#[tokio::test]
async fn a_booking_s_times_are_the_workspace_s() -> Result<()> {
    let world = World::on(World::db().await?, "acme", Some("America/New_York")).await?;
    let hplc = world.instrument("HPLC-1").await?;
    let gc = world.instrument("GC-1").await?;
    let booked = world
        .book("operator", &hplc, "2026-10-09T14:30", "2026-10-09T16:00")
        .await?;
    assert_eq!(booked["startsAt"], "2026-10-09T18:30:00Z");
    assert_eq!(booked["endsAt"], "2026-10-09T20:00:00Z");
    // A time sent with its own offset is taken as written; and the bookings
    // screen names the instrument by its code, in any case.
    let operator = world.as_("operator").await?;
    let by_code = world
        .call(
            &operator,
            "equipment.book",
            json!({ "equipment": "gc-1", "startsAt": "2026-10-20T13:00:00Z",
                    "endsAt": "2026-10-20T15:00:00Z", "purpose": "Sample 2452" }),
        )
        .await?;
    assert_eq!(by_code["equipmentId"], gc.as_str());
    assert_eq!(by_code["startsAt"], "2026-10-20T13:00:00Z");
    // Beyond the thirty days, and cancelled: neither is listed.
    world
        .book("operator", &gc, "2026-11-20T10:00", "2026-11-20T11:00")
        .await?;
    let dropped = world
        .book("operator", &gc, "2026-10-21T10:00", "2026-10-21T11:00")
        .await?;
    world
        .call(
            &operator,
            "equipment.cancel_booking",
            json!({ "id": dropped["id"], "version": dropped["version"] }),
        )
        .await?;
    let listed = world
        .call(&operator, "equipment.bookings", json!({}))
        .await?;
    let codes: Vec<&str> = listed["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["equipment"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(codes, ["HPLC-1", "GC-1"]);
    let narrowed = world
        .call(
            &operator,
            "equipment.bookings",
            json!({ "equipment": "gc-1" }),
        )
        .await?;
    assert_eq!(narrowed["rows"].as_array().map(Vec::len), Some(1));
    let own = world
        .call(&operator, "equipment.bookings", json!({ "of": hplc }))
        .await?;
    assert_eq!(own["rows"][0]["id"], booked["id"]);
    Ok(())
}

// invariant 773
/// One workspace's bookings and readings are nobody else's: not listed, not
/// read, not cancelled, and its instruments are not booked from another
/// (invariants 773, 986, 987, 990).
#[tokio::test]
async fn one_workspace_s_bookings_and_readings_are_nobody_else_s() -> Result<()> {
    let db = World::db().await?;
    let acme = World::on(db.clone(), "acme", None).await?;
    let globex = World::on(db, "globex", None).await?;
    acme.instrument("HPLC-1").await?;
    let theirs_instrument = globex.instrument("HPLC-1").await?;
    let owner = globex.as_("owner").await?;
    let unit = globex
        .call(&owner, "equipment.get", json!({ "id": theirs_instrument }))
        .await?;
    globex
        .call(
            &owner,
            "equipment.update",
            json!({ "id": theirs_instrument, "version": unit["version"], "meterUnit": "hours" }),
        )
        .await?;
    let their_reading = globex
        .call(
            &globex.as_("operator").await?,
            "equipment.record_reading",
            json!({ "id": theirs_instrument, "value": "120" }),
        )
        .await?;
    let theirs = globex
        .book(
            "operator",
            &theirs_instrument,
            "2026-10-10T10:00",
            "2026-10-10T12:00",
        )
        .await?;

    let operator = acme.as_("operator").await?;
    let listed = acme
        .call(&operator, "equipment.bookings", json!({}))
        .await?;
    assert_eq!(listed["rows"].as_array().map(Vec::len), Some(0));
    let err = refused(
        acme.call(
            &operator,
            "equipment.booking",
            json!({ "id": theirs["id"] }),
        )
        .await,
        "another workspace's booking",
    );
    assert_eq!(err.code, "equipment.booking_not_found");
    let err = refused(
        acme.call(
            &operator,
            "equipment.cancel_booking",
            json!({ "id": theirs["id"], "version": theirs["version"] }),
        )
        .await,
        "cancelling another workspace's booking",
    );
    assert_eq!(err.code, "equipment.booking_not_found");
    // Their instrument's id names nothing here.
    let err = refused(
        acme.book(
            "operator",
            &theirs_instrument,
            "2026-10-10T10:00",
            "2026-10-10T12:00",
        )
        .await,
        "booking another workspace's instrument",
    );
    assert_eq!(err.code, "equipment.no_such_equipment");
    let readings = acme
        .call(
            &operator,
            "equipment.readings",
            json!({ "id": theirs_instrument }),
        )
        .await?;
    assert_eq!(readings["rows"].as_array().map(Vec::len), Some(0));
    let err = refused(
        acme.call(
            &operator,
            "equipment.record_reading",
            json!({ "id": theirs_instrument, "value": "130" }),
        )
        .await,
        "reading another workspace's meter",
    );
    assert_eq!(err.code, "equipment.no_such_equipment");
    assert!(their_reading["id"].is_string());
    // And the same moment is still free for their own instrument here.
    let ours = acme.handle.clone();
    let mine: Option<String> = ours
        .conn()
        .query("RETURN (SELECT VALUE record::id(id) FROM equipment ORDER BY id LIMIT 1)[0]")
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    acme.book(
        "operator",
        &mine.expect("acme's instrument"),
        "2026-10-10T10:00",
        "2026-10-10T12:00",
    )
    .await?;
    Ok(())
}

/// Two people booking one instrument for overlapping times at once: one gets
/// it, the other is told it is taken, forty times over, as the parts tree is
/// raced; and with the two transactions held open side by side (invariant 779).
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_people_booking_one_slot_at_once_cannot_both_win() -> Result<()> {
    for window in [false, true] {
        for round in 0..20 {
            let world = World::on(World::db().await?, &format!("acme{round}"), None).await?;
            let hplc = world.instrument("HPLC-1").await?;
            let pause = if window { "SLEEP 15ms;" } else { "" };
            let mut tasks = Vec::new();
            for (from, to) in [("10:00", "12:00"), ("11:00", "13:00")] {
                let own = world.handle.own_session().await?;
                let body = format!(
                    "{pause} CREATE equipment_booking SET
                         equipment = type::record('equipment', '{hplc}'), purpose = 'x',
                         starts_at = d'2026-10-10T{from}:00Z', ends_at = d'2026-10-10T{to}:00Z',
                         booked_by = app_user:someone"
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
            assert_eq!(refusals, vec!["equipment.booking_overlaps".to_string()]);
        }
    }
    Ok(())
}

/// A booking and the fault that stops its instrument, written at once, do not
/// both pass unseen: a fault that commits while a booking is still open makes
/// the booking run again, see it, and be refused. Without the key both rows
/// land and the booking never saw the fault.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn a_booking_does_not_slip_past_the_fault_that_stops_its_instrument() -> Result<()> {
    for round in 0..20 {
        let world = World::on(World::db().await?, &format!("acme{round}"), None).await?;
        let hplc = world.instrument("HPLC-1").await?;
        // Open both sessions before the race: opening one is a round trip, and
        // paying for it after the writers are released staggered their start by
        // however long the server took that time.
        let booking_session = world.handle.own_session().await?;
        let fault_session = world.handle.own_session().await?;
        // The booking reads first and commits last. Its CREATE writes the key,
        // then the transaction stays open in its SLEEP; the fault is started
        // only after that query has gone out and commits while the booking is
        // still asleep. So the fault is the writer whose row is there when the
        // booking commits, the booking loses the key and runs again, and this
        // time sees the fault and is refused.
        // The old fixed 20ms/150ms offsets made the fault's start depend on the
        // scheduler; under a loaded gate it could start after the booking had
        // already committed, and both rows landed. Waiting for the booking's
        // query to be polled removes that start-up race, and the second leaves
        // the fault room to commit under load without slowing the retry: a
        // booking that lost the key runs again and throws before its SLEEP.
        let booking = format!(
            "CREATE equipment_booking SET
                 equipment = type::record('equipment', '{hplc}'), purpose = 'x',
                 starts_at = d'2026-10-10T10:00:00Z', ends_at = d'2026-10-10T12:00:00Z',
                 booked_by = app_user:someone;
             SLEEP 1000ms;"
        );
        let fault = format!(
            "CREATE equipment_fault SET title = 'Seized',
                 equipment = type::record('equipment', '{hplc}'), stops_use = true,
                 reporter = app_user:someone"
        );
        // Signal after the booking's query has been polled, which is when the
        // driver sends it. The booking cannot commit during its SLEEP, so the
        // fault has the whole second to write the key and commit.
        let (started, booking_started) = tokio::sync::oneshot::channel();
        let booking_task = tokio::spawn(async move {
            let own = booking_session;
            let run = own.guarded(booking).run();
            tokio::pin!(run);
            let mut started = Some(started);
            std::future::poll_fn(move |cx| {
                let polled = std::future::Future::poll(run.as_mut(), cx);
                if let Some(started) = started.take() {
                    let _ = started.send(());
                }
                polled
            })
            .await
            .map(|_| ())
        });
        booking_started
            .await
            .expect("the booking writer sent its query");
        let fault_task = tokio::spawn(async move {
            let own = fault_session;
            own.guarded(fault).run().await.map(|_| ())
        });
        let booking_outcome = booking_task
            .await
            .expect("the booking writer panicked")
            .map_err(|err| err.code);
        let fault_outcome = fault_task
            .await
            .expect("the fault writer panicked")
            .map_err(|err| err.code);
        assert_eq!(
            vec![booking_outcome, fault_outcome],
            vec![Err("equipment.out_of_service".to_string()), Ok(())],
            "round {round}"
        );
    }
    Ok(())
}

/// `equipment_booking_starts` ranges `starts_ns`. A booking on a whole
/// millisecond is inside a bound 200µs later; one 500µs after that whole
/// millisecond is not. Two that overlap inside the millisecond are refused
/// (ADR 0043).
#[tokio::test]
async fn a_booking_on_a_whole_millisecond_is_in_the_coming_list() -> Result<()> {
    use chrono::{DateTime, Duration, Utc};
    let world = World::new().await?;
    let hplc = world.instrument("HPLC-1").await?;
    let gc = world.instrument("GC-1").await?;
    let who = world.id_of("owner").await?;
    let whole = "2026-01-01T00:00:05.120Z"
        .parse::<DateTime<Utc>>()
        .expect("a millisecond");
    let bound = whole + Duration::microseconds(200);
    let later = whole + Duration::microseconds(500);
    let now = bound - Duration::days(30);
    let stamp = |at: DateTime<Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    world
        .handle
        .conn()
        .query(
            "CREATE equipment_booking:whole SET equipment = type::record('equipment', $hplc),
                 purpose = 'whole', starts_at = <datetime> $whole, ends_at = <datetime> $ends,
                 booked_by = type::record('app_user', $who);
             CREATE equipment_booking:later SET equipment = type::record('equipment', $gc),
                 purpose = 'later', starts_at = <datetime> $later, ends_at = <datetime> $ends,
                 booked_by = type::record('app_user', $who);",
        )
        .bind(("hplc", hplc.clone()))
        .bind(("gc", gc))
        .bind(("who", who))
        .bind(("whole", stamp(whole)))
        .bind(("later", stamp(later)))
        .bind(("ends", stamp(whole + Duration::hours(1))))
        .await?
        .check()?;
    let listed = xlarge_module_equipment::bookings::list(
        &world.handle,
        now,
        xlarge_platform::page::Page::default(),
        xlarge_module_equipment::model::BookingFilter::default(),
    )
    .await?;
    let purposes: Vec<&str> = listed.rows.iter().map(|row| row.purpose.as_str()).collect();
    assert_eq!(purposes, vec!["whole"]);
    let coming =
        xlarge_module_equipment::published::coming_bookings(&world.handle, now, bound).await?;
    let purposes: Vec<&str> = coming.iter().map(|row| row.purpose.as_str()).collect();
    assert_eq!(purposes, vec!["whole"]);

    let overlap = world
        .handle
        .conn()
        .query(
            "CREATE equipment_booking:overlap SET equipment = type::record('equipment', $hplc),
                 purpose = 'overlap', starts_at = <datetime> $later,
                 ends_at = <datetime> $ends, booked_by = type::record('app_user', $who)",
        )
        .bind(("hplc", hplc))
        .bind(("who", world.id_of("owner").await?))
        .bind(("later", stamp(later)))
        .bind(("ends", stamp(whole + Duration::microseconds(900))))
        .await?
        .check();
    let message = format!("{overlap:?}");
    assert!(message.contains("equipment.booking_overlaps"), "{message}");
    Ok(())
}
