//! Work orders stay inside their company, including a raw record session (spec 199).

use xlarge_module_work_orders::jobs;
use xlarge_module_work_orders::model::{At, Giving, JobChange, JobFilter, NewJob};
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
    a: Ctx,
    b: Ctx,
    multi: Ctx,
}

async fn open_again(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

async fn person(db: &Db, handle: &Handle, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    open_again(db, handle, email).await
}

async fn ready() -> Result<World> {
    let db = Db::in_memory().await?;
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
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_work_orders::migrate(&handle).await?;
    let owner = person(&db, &handle, "owner@example.com").await?;
    let owner_id = owner.principal().user.clone();
    let session = owner.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &owner_id,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &owner_id, "the").await?;
    let multi = open_again(&db, &handle, "owner@example.com").await?;
    let a = person(&db, &handle, "a@example.com").await?;
    let b = person(&db, &handle, "b@example.com").await?;
    identity::add_company_member(&handle, "the", &a.principal().user).await?;
    identity::add_company_member(&handle, "south", &b.principal().user).await?;
    let a = open_again(&db, &handle, "a@example.com").await?;
    let b = open_again(&db, &handle, "b@example.com").await?;
    Ok(World {
        db,
        handle,
        a,
        b,
        multi,
    })
}

fn new_job(title: &str, person: Option<String>) -> NewJob {
    NewJob {
        title: title.into(),
        kind: "inspection".into(),
        priority: None,
        due_on: None,
        description: None,
        person,
        people: Vec::new(),
        instrument: None,
    }
}

#[tokio::test]
async fn jobs_and_their_people_stay_inside_the_company() -> Result<()> {
    let world = ready().await?;
    let a = jobs::create(&world.a, new_job("A job", Some("a@example.com".into()))).await?;
    let b = jobs::create(&world.b, new_job("B job", Some("b@example.com".into()))).await?;
    assert_eq!(a.listed.row.company, "the");
    assert_eq!(b.listed.row.company, "south");
    assert_eq!(a.listed.row.code, b.listed.row.code);

    let a_list = jobs::list(&world.a, JobFilter::default()).await?;
    assert_eq!(a_list.rows.len(), 1);
    assert_eq!(a_list.rows[0].row.id, a.listed.row.id);
    assert!(jobs::row(world.a.handle(), &b.listed.row.id).await.is_err());
    assert!(
        jobs::list(&world.b, JobFilter::default())
            .await?
            .rows
            .iter()
            .all(|job| job.row.id == b.listed.row.id)
    );
    assert_eq!(jobs::figures(&world.a).await?.live, 1);
    assert!(
        jobs::update(
            &world.a,
            JobChange {
                id: b.listed.row.id.clone(),
                version: b.listed.row.version,
                title: Some("Stolen".into()),
                kind: None,
                priority: None,
                due_on: None,
                description: None,
                instrument: None,
            },
        )
        .await
        .is_err()
    );
    assert!(
        jobs::start(
            &world.a,
            At {
                id: b.listed.row.id.clone(),
                version: b.listed.row.version
            },
        )
        .await
        .is_err()
    );
    assert!(
        jobs::create(
            &world.a,
            new_job("Wrong person", Some("b@example.com".into()))
        )
        .await
        .is_err()
    );
    assert_eq!(
        jobs::row(world.multi.handle(), &b.listed.row.id)
            .await?
            .title,
        "B job"
    );

    let reading = world.a.handle().company_read();
    reading
        .conn()
        .query("UPDATE type::record('work_order', $id) SET title = 'Raw', version = version + 1")
        .bind(("id", b.listed.row.id.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut raw = reading
        .conn()
        .query("CREATE work_order SET company = company:south, code = 'RAW', title = 'Raw', kind = 'general', people = [], created_by = type::record('app_user', $by)")
        .bind(("by", world.a.principal().user.clone()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let created: Vec<serde_json::Value> = raw.take(0).map_err(AppError::from)?;
    assert!(created.is_empty());
    assert_eq!(
        jobs::row(world.b.handle(), &b.listed.row.id).await?.title,
        "B job"
    );
    Ok(())
}

#[tokio::test]
async fn old_jobs_migrate_to_the_first_company() -> Result<()> {
    let world = ready().await?;
    let made = jobs::create(&world.a, new_job("Old", None)).await?;
    world
        .handle
        .conn()
        .query("UPDATE work_order SET company = NONE, version = version + 1; REMOVE FIELD company ON work_order;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    world
        .handle
        .conn()
        .query("UPDATE _schema_version:work_orders SET fingerprint = NONE")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    xlarge_module_work_orders::migrate(&world.handle).await?;
    assert_eq!(
        jobs::row(world.a.handle(), &made.listed.row.id)
            .await?
            .company,
        "the"
    );
    assert!(
        jobs::row(world.b.handle(), &made.listed.row.id)
            .await
            .is_err()
    );
    assert_eq!(
        jobs::people(world.a.handle(), &Page::default(), Default::default())
            .await?
            .rows
            .len(),
        2
    );
    Ok(())
}

/// Somebody of both companies, working in the first, gives south's job to
/// south's people alone, and the picker offers nobody else.
#[tokio::test]
async fn a_job_is_given_to_the_people_of_its_own_company() -> Result<()> {
    let world = ready().await?;
    let job = jobs::create(&world.b, new_job("South job", None)).await?;
    let giving = |person: &str, version: i64| -> Giving {
        serde_json::from_value(serde_json::json!({
            "id": job.listed.row.id, "version": version, "person": person,
        }))
        .expect("a giving")
    };
    let refused = jobs::give(
        &world.multi,
        giving("a@example.com", job.listed.row.version),
    )
    .await
    .expect_err("somebody of the first company alone");
    assert_eq!(refused.code, "work_orders.no_such_person");
    let given = jobs::give(
        &world.multi,
        giving("b@example.com", job.listed.row.version),
    )
    .await?;
    assert_eq!(given.listed.row.people.len(), 1);

    let offered = jobs::people(
        world.multi.handle(),
        &Page::default(),
        identity::WorkOf {
            id: Some(job.listed.row.id.clone()),
        },
    )
    .await?;
    let mut offered: Vec<String> = offered.rows.into_iter().map(|row| row.email).collect();
    offered.sort();
    assert_eq!(offered, ["b@example.com", "owner@example.com"]);
    Ok(())
}

/// A job names an instrument of its own company: another's is not there, when
/// the job is made, when it is changed and when its approval asks whose it is.
#[tokio::test]
async fn a_job_names_an_instrument_of_its_own_company() -> Result<()> {
    let world = ready().await?;
    xlarge_module_equipment::migrate(&world.handle).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "equipment", None, None).await?;
    let grant =
        identity::sign_in(&world.handle, "owner@example.com", "a long enough password").await?;
    let multi = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let session = multi.principal().session.clone().expect("a session");
    identity::set_current_company(&world.handle, &session, multi.actor(), "the").await?;
    let multi = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let a = open_again(&world.db, &world.handle, "a@example.com").await?;
    let b = open_again(&world.db, &world.handle, "b@example.com").await?;
    for (ctx, code) in [(&a, "FIRST-1"), (&b, "SOUTH-1")] {
        xlarge_module_equipment::actions::create(
            ctx.handle(),
            serde_json::from_value(serde_json::json!({ "code": code, "name": code }))
                .expect("an instrument"),
        )
        .await?;
    }
    let on = |code: &str| NewJob {
        instrument: Some(code.into()),
        ..new_job("On an instrument", None)
    };
    let refused = jobs::create(&multi, on("SOUTH-1"))
        .await
        .expect_err("another company's instrument");
    assert_eq!(refused.code, "work_orders.no_such_instrument");
    let made = jobs::create(&multi, on("FIRST-1")).await?;
    assert_eq!(made.instrument_code.as_deref(), Some("FIRST-1"));
    let change = |code: &str| -> JobChange {
        serde_json::from_value(serde_json::json!({
            "id": made.listed.row.id, "version": made.listed.row.version, "instrument": code,
        }))
        .expect("a change")
    };
    let refused = jobs::update(&multi, change("SOUTH-1"))
        .await
        .expect_err("another company's instrument");
    assert_eq!(refused.code, "work_orders.no_such_instrument");

    let asked = xlarge_module_work_orders::actions::COMPANIES
        .lookups
        .iter()
        .find(|lookup| lookup.action == "work_orders.create")
        .expect("whose managers are asked");
    let whose = (asked.resolve)(&multi, serde_json::json!({ "instrument": "FIRST-1" })).await?;
    assert_eq!(whose.as_deref(), Some("the"));
    Ok(())
}

/// A quality record is named on a job of its own company, and on no other's.
#[tokio::test]
async fn a_job_is_linked_to_a_record_of_its_own_company() -> Result<()> {
    let world = ready().await?;
    xlarge_module_partners::migrate(&world.handle).await?;
    xlarge_module_quality::migrate(&world.handle).await?;
    xlarge_platform::entitlement::grant(&world.db, "acme", "quality", None, None).await?;
    let multi = open_again(&world.db, &world.handle, "owner@example.com").await?;
    let b = open_again(&world.db, &world.handle, "b@example.com").await?;
    let job = jobs::create(&b, new_job("South job", None)).await?;
    let mut found = Vec::new();
    for (ctx, title) in [(&world.a, "First's"), (&b, "South's")] {
        found.push(
            xlarge_module_quality::issues::open_nonconformity(
                ctx,
                serde_json::from_value(serde_json::json!({ "title": title }))
                    .expect("a nonconformity"),
            )
            .await?
            .row
            .id,
        );
    }
    let linking = |record: &str| {
        serde_json::from_value(serde_json::json!({
            "id": job.listed.row.id, "nonconformity": record,
        }))
        .expect("a link")
    };
    let refused = jobs::link(&multi, linking(&found[0]))
        .await
        .expect_err("another company's record");
    assert_eq!(refused.code, "work_orders.no_such_record");
    assert_eq!(jobs::link(&multi, linking(&found[1])).await?.named.len(), 1);
    Ok(())
}
