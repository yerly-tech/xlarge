//! A programme and its readings belong to the company of their instrument
//! (specs 189 and 199). Two companies, one person in each, and one in both:
//! every door of the module, asked about the other company's instrument.

use serde_json::{Value, json};
use xlarge_module_calibration::published;
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention, Store};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::registry::{ActionKind, Registry};
use xlarge_platform::{company, tenant};

const PASSWORD: &str = "a long enough password";

/// What one company has: an instrument, its programme and its reading.
struct Held {
    code: &'static str,
    equipment: String,
    programme: Value,
    reading: String,
}

impl Held {
    fn programme(&self) -> &str {
        self.programme["id"].as_str().expect("an id")
    }

    /// Every word that would say this company's instrument was shown.
    fn words(&self) -> [&str; 4] {
        [
            self.code,
            &self.equipment,
            self.programme(),
            self.reading.as_str(),
        ]
    }
}

struct World {
    handle: Handle,
    registry: Registry,
    store: Store,
    tenant: TenantId,
    /// In `the`, the workspace's first company, and in no other.
    first: Ctx,
    /// In `south` and in no other.
    south: Ctx,
    /// In both, working in `the`.
    both: Ctx,
    of_first: Held,
    of_south: Held,
}

async fn member(db: &Db, store: &Store, handle: &Handle, companies: &[&str]) -> Result<Ctx> {
    let email = format!("{}@acme.test", companies.join("-"));
    let user = identity::create_user(
        handle,
        NewUser {
            email: email.clone(),
            name: "Somebody".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    for company in companies {
        identity::add_company_member(handle, company, &user.id).await?;
    }
    let grant = identity::sign_in(handle, &email, PASSWORD).await?;
    Ctx::open(db, store, "acme", &grant.token).await
}

/// An instrument of the company this person works in, booked over the day its
/// reading runs out.
async fn held(registry: &Registry, ctx: &Ctx, code: &'static str) -> Result<Held> {
    let equipment = registry
        .call(ctx, "equipment.create", json!({"code": code, "name": code}))
        .await?;
    let programme = registry
        .call(
            ctx,
            "calibration.enrol",
            json!({"equipment": code, "intervalDays": 365, "note": format!("note of {code}")}),
        )
        .await?;
    let recorded = registry
        .call(
            ctx,
            "calibration.record",
            json!({"equipment": code, "calibratedOn": "2026-10-02",
                   "dueOn": "2026-10-20", "outcome": "pass"}),
        )
        .await?;
    registry
        .call(
            ctx,
            "equipment.book",
            json!({"id": equipment["id"], "startsAt": "2026-10-19T09:00:00Z",
                   "endsAt": "2026-10-22T09:00:00Z", "purpose": format!("work on {code}")}),
        )
        .await?;
    Ok(Held {
        code,
        equipment: equipment["id"].as_str().expect("an id").to_string(),
        programme,
        reading: recorded["record"].as_str().expect("a reading").to_string(),
    })
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T05:00:00Z").expect("an instant"));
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
    let tenant = TenantId::parse("acme")?;
    let handle = db.tenant(&tenant).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_equipment::migrate(&handle).await?;
    xlarge_module_calibration::migrate(&handle).await?;
    for module in ["equipment", "calibration"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    handle
        .conn()
        .query("CREATE type::record('company', 'south') SET name = 'South'")
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let mut registry = Registry::new();
    registry.add(xlarge_module_equipment::actions::definitions())?;
    registry.add(xlarge_module_calibration::actions::definitions())?;
    let store = Store::in_memory();
    let first = member(&db, &store, &handle, &["the"]).await?;
    let south = member(&db, &store, &handle, &["south"]).await?;
    let both = member(&db, &store, &handle, &["the", "south"]).await?;
    let of_first = held(&registry, &first, "FIRST-1").await?;
    let of_south = held(&registry, &south, "SOUTH-1").await?;
    Ok(World {
        handle,
        registry,
        store,
        tenant,
        first,
        south,
        both,
        of_first,
        of_south,
    })
}

/// Everything the two tables hold, to see that a refused write left it alone.
async fn everything(handle: &Handle) -> Result<Vec<Value>> {
    let mut response = handle
        .conn()
        .query(
            "RETURN array::concat(
                 (SELECT record::id(id) AS id, * OMIT updated_at FROM calibration ORDER BY id),
                 (SELECT record::id(id) AS id, * FROM calibration_record ORDER BY id))
                 .map(|$row| <string> $row)",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Every read the module has. One added tomorrow has to say here what it is
/// asked, or this test does not run it and says so.
fn asked(action: &str, about: &Held) -> Value {
    match action {
        "calibration.calendar" => json!({"from": "2026-10-01", "to": "2026-10-31"}),
        "calibration.list" => json!({"includeRetired": true}),
        "calibration.lock_status" => json!({"equipment": about.code}),
        "calibration.get" => json!({"id": about.programme()}),
        "calibration.readings" => json!({"calibration": about.programme()}),
        "calibration.due"
        | "calibration.usable"
        | "calibration.figures"
        | "calibration.overview"
        | "calibration.due_in_bookings" => json!({}),
        other => panic!("{other} is not asked here about another company's instrument"),
    }
}

#[tokio::test]
async fn every_read_shows_a_person_their_own_company_s_instruments_only() -> Result<()> {
    let world = ready().await?;
    let mut wrong = Vec::new();
    for (who, own, other) in [
        (&world.first, &world.of_first, &world.of_south),
        (&world.south, &world.of_south, &world.of_first),
    ] {
        for def in xlarge_module_calibration::actions::definitions() {
            if def.kind != ActionKind::Read {
                continue;
            }
            // About their own: answered.
            let mine = world
                .registry
                .call(who, def.name, asked(def.name, own))
                .await?;
            // About the other's: the same as about one that is not there.
            let theirs = world
                .registry
                .call(who, def.name, asked(def.name, other))
                .await;
            let theirs = match theirs {
                Ok(answer) => answer,
                Err(err) if err.code == "calibration.not_found" => continue,
                Err(err) => return Err(err),
            };
            for answer in [&mine, &theirs] {
                let text = answer.to_string();
                for word in other.words() {
                    // A question is not an answer: the lock repeats no code.
                    if text.contains(word) {
                        wrong.push(format!("{} shows {}: {text}", def.name, other.code));
                    }
                }
            }
        }
        let figures = world
            .registry
            .call(who, "calibration.figures", json!({}))
            .await?;
        assert_eq!(
            figures["byStatus"],
            json!([{"label": "in_date", "value": 1}])
        );
        let overview = world
            .registry
            .call(who, "calibration.overview", json!({}))
            .await?;
        assert_eq!(
            (&overview["done"], &overview["dueSoon"]),
            (&json!(1), &json!(1))
        );
        assert_eq!(
            published::out_of_calibration(who.handle(), "2027-01-01").await?,
            1
        );
        let theirs = published::lock_status(who.handle(), &other.equipment, "2026-10-14").await?;
        assert_eq!(published::word(&theirs), "no_such_equipment");
        let listed = world
            .registry
            .call(who, "calibration.list", json!({}))
            .await?;
        assert_eq!(listed["rows"].as_array().map(Vec::len), Some(1), "{listed}");
        let readings = world
            .registry
            .call(
                who,
                "calibration.readings",
                json!({"calibration": other.programme()}),
            )
            .await?;
        assert_eq!(readings["rows"], json!([]));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    Ok(())
}

#[tokio::test]
async fn every_write_refuses_another_company_s_instrument() -> Result<()> {
    let world = ready().await?;
    let mut wrong = Vec::new();
    for (who, other) in [
        (&world.first, &world.of_south),
        (&world.south, &world.of_first),
    ] {
        let before = everything(&world.handle).await?;
        let version = published_version(&world, other).await?;
        for def in xlarge_module_calibration::actions::definitions() {
            if def.kind != ActionKind::Write {
                continue;
            }
            let (input, refusal) = match def.name {
                "calibration.enrol" => (
                    json!({"equipment": other.code, "intervalDays": 5}),
                    "calibration.no_such_equipment",
                ),
                "calibration.update" => (
                    json!({"id": other.programme(), "version": version, "intervalDays": 5}),
                    "calibration.not_found",
                ),
                "calibration.record" => (
                    json!({"equipment": other.code, "calibratedOn": "2026-10-03", "outcome": "fail"}),
                    "calibration.no_such_equipment",
                ),
                "calibration.reissue" => (
                    json!({"record": other.reading, "outcome": "fail", "reason": "not theirs"}),
                    "calibration.record_not_found",
                ),
                "calibration.retire" => (
                    json!({"id": other.programme(), "version": version}),
                    "calibration.not_found",
                ),
                name => panic!("{name} is not tried here on another company's instrument"),
            };
            match world.registry.call(who, def.name, input).await {
                Err(err) if err.code == refusal => {}
                Err(err) => wrong.push(format!("{}: {}", def.name, err.code)),
                Ok(answer) => wrong.push(format!("{} went through: {answer}", def.name)),
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        // The module's own functions refuse too, whoever calls them.
        let change = serde_json::from_value(
            json!({"id": other.programme(), "version": version, "intervalDays": 5}),
        )
        .expect("a change");
        let refused = xlarge_module_calibration::actions::update(who.handle(), change).await;
        assert_eq!(
            refused.err().map(|err| err.code),
            Some("calibration.not_found".into())
        );
        let at = serde_json::from_value(json!({"id": other.programme(), "version": version}))
            .expect("a programme");
        let refused = xlarge_module_calibration::actions::retire(who.handle(), at).await;
        assert_eq!(
            refused.err().map(|err| err.code),
            Some("calibration.not_found".into())
        );
        assert_eq!(everything(&world.handle).await?, before);
    }
    Ok(())
}

async fn published_version(world: &World, of: &Held) -> Result<i64> {
    let now = world
        .registry
        .call(
            &world.both,
            "calibration.get",
            json!({"id": of.programme()}),
        )
        .await?;
    Ok(now["version"].as_i64().expect("a version"))
}

/// Somebody in both companies sees and changes both; so does the machine.
#[tokio::test]
async fn a_person_of_both_companies_works_in_both() -> Result<()> {
    let world = ready().await?;
    let listed = world
        .registry
        .call(&world.both, "calibration.list", json!({}))
        .await?;
    assert_eq!(listed["rows"].as_array().map(Vec::len), Some(2), "{listed}");
    for of in [&world.of_first, &world.of_south] {
        let version = published_version(&world, of).await?;
        let changed = world
            .registry
            .call(
                &world.both,
                "calibration.update",
                json!({"id": of.programme(), "version": version, "intervalDays": 90}),
            )
            .await?;
        assert_eq!(changed["intervalDays"], 90);
        world
            .registry
            .call(
                &world.both,
                "calibration.reissue",
                json!({"record": of.reading, "reason": "a typing mistake"}),
            )
            .await?;
        world
            .registry
            .call(
                &world.both,
                "calibration.retire",
                json!({"id": of.programme(), "version": version + 2}),
            )
            .await?;
    }
    assert_eq!(
        published::out_of_calibration(&world.handle, "2026-10-14").await?,
        0
    );
    Ok(())
}

fn certificate(about: String) -> NewAttachment<'static> {
    NewAttachment {
        name: "certificate.pdf",
        content_type: "application/pdf",
        bytes: b"certificate".to_vec(),
        about: Some(about),
        retention: Retention::Ordinary,
    }
}

/// A certificate kept about a programme or a reading is its company's file,
/// whichever company the person who attached it was working in.
#[tokio::test]
async fn a_file_about_a_programme_or_a_reading_is_its_company_s() -> Result<()> {
    let world = ready().await?;
    for about in [
        format!("calibration:{}", world.of_south.programme()),
        format!("calibration_record:{}", world.of_south.reading),
    ] {
        let refused = files::attach(
            world.first.handle(),
            &world.store,
            &world.tenant,
            &world.first.principal().user,
            certificate(about.clone()),
        )
        .await;
        assert_eq!(
            refused.err().map(|err| err.code),
            Some("identity.not_in_company".into()),
            "{about}"
        );
        files::attach(
            world.both.handle(),
            &world.store,
            &world.tenant,
            &world.both.principal().user,
            certificate(about.clone()),
        )
        .await?;
        assert!(files::about(world.first.handle(), &about).await?.is_empty());
        assert_eq!(files::about(world.south.handle(), &about).await?.len(), 1);
    }
    Ok(())
}

/// What the workspace keeps about a record — its history, its activities — is
/// read by the people of the record's company.
#[tokio::test]
async fn what_is_kept_about_a_programme_is_read_in_its_company() -> Result<()> {
    let world = ready().await?;
    let (first, south) = (world.first.handle(), world.south.handle());
    for (kind, id) in [
        ("calibration", world.of_south.programme()),
        ("calibration_record", world.of_south.reading.as_str()),
    ] {
        assert!(!company::may_read_record(first, kind, id).await?, "{kind}");
        assert!(company::may_read_record(south, kind, id).await?, "{kind}");
        world
            .handle
            .conn()
            .query(
                "CREATE activity SET record_table = $table, record_id = $id,
                     type = type::record('activity_type', 'call'), summary = 'Send it out',
                     due_on = '2026-10-20', assignee = type::record('app_user', $user)",
            )
            .bind(("table", kind))
            .bind(("id", id.to_string()))
            .bind(("user", world.south.principal().user.clone()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
        let input = json!({"table": kind, "id": id});
        assert_eq!(
            xlarge_platform::activities::of(&world.south, &input)
                .await?
                .len(),
            1
        );
        assert!(
            xlarge_platform::activities::of(&world.first, &input)
                .await?
                .is_empty(),
            "{kind}"
        );
    }
    Ok(())
}

/// The questions that may name another company's instrument: the action, what
/// it is asked, and the id or the code that stands where THEIRS is written.
fn questions(about: &Held, version: i64) -> Vec<(&'static str, Value, &str)> {
    let (code, programme) = (about.code, about.programme());
    vec![
        ("calibration.get", json!({"id": "THEIRS"}), programme),
        (
            "calibration.readings",
            json!({"calibration": "THEIRS"}),
            programme,
        ),
        (
            "calibration.lock_status",
            json!({"equipment": "THEIRS"}),
            code,
        ),
        (
            "calibration.lock_status",
            json!({"equipment": "THEIRS"}),
            about.equipment.as_str(),
        ),
        ("calibration.usable", json!({"query": "THEIRS"}), code),
        (
            "calibration.enrol",
            json!({"equipment": "THEIRS", "intervalDays": 5}),
            code,
        ),
        (
            "calibration.record",
            json!({"equipment": "THEIRS", "calibratedOn": "2026-10-03", "outcome": "fail"}),
            code,
        ),
        (
            "calibration.update",
            json!({"id": "THEIRS", "version": version, "intervalDays": 5}),
            programme,
        ),
        (
            "calibration.retire",
            json!({"id": "THEIRS", "version": version}),
            programme,
        ),
        (
            "calibration.reissue",
            json!({"record": "THEIRS", "outcome": "fail", "reason": "not theirs"}),
            about.reading.as_str(),
        ),
        (
            "equipment.get",
            json!({"id": "THEIRS"}),
            about.equipment.as_str(),
        ),
        (
            "equipment.book",
            json!({"id": "THEIRS", "startsAt": "2026-11-19T09:00:00Z",
                   "endsAt": "2026-11-20T09:00:00Z", "purpose": "not theirs"}),
            about.equipment.as_str(),
        ),
    ]
}

/// Another company's instrument is answered word for word as one that is not
/// there: the same code, status, field and words, in every door that is
/// handed an id or a code.
#[tokio::test]
async fn another_company_s_instrument_is_answered_as_one_that_is_not_there() -> Result<()> {
    let mut world = ready().await?;
    world
        .registry
        .add_hooks(xlarge_module_calibration::hooks::definitions())?;
    let mut wrong = Vec::new();
    let before = everything(&world.handle).await?;
    for (who, other) in [
        (&world.first, &world.of_south),
        (&world.south, &world.of_first),
    ] {
        let version = published_version(&world, other).await?;
        for (action, asked, theirs) in questions(other, version) {
            let mut told = Vec::new();
            for about in [theirs, "not-there"] {
                let asked = asked.to_string().replace("THEIRS", about);
                let asked = serde_json::from_str(&asked).expect("an input");
                told.push(match world.registry.call(who, action, asked).await {
                    Ok(answer) => format!("answered {answer}").replace(about, "it"),
                    Err(err) => format!(
                        "{} {} {:?} {:?}",
                        err.code, err.status, err.field, err.params
                    )
                    .replace(about, "it"),
                });
            }
            if told[0] != told[1] {
                wrong.push(format!("{action} of {}: {told:?}", other.code));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(everything(&world.handle).await?, before);
    // The same questions of one's own, and of either by somebody of both.
    for (who, own) in [
        (&world.first, &world.of_first),
        (&world.south, &world.of_south),
        (&world.both, &world.of_first),
        (&world.both, &world.of_south),
    ] {
        for (action, asked, theirs) in questions(own, 0).into_iter().take(2) {
            let asked = asked.to_string().replace("THEIRS", theirs);
            let asked = serde_json::from_str(&asked).expect("an input");
            let told = world.registry.call(who, action, asked).await?.to_string();
            assert!(
                own.words().iter().any(|word| told.contains(word)),
                "{action}: {told}"
            );
        }
    }
    Ok(())
}
