//! Every rule this module promises (spec 110), with a test that tries to break
//! it: a job given to people who are told once, moved one step at a time from
//! the state it names and at the version read, closed by somebody other than
//! whoever asked for the close, overdue when due before today and still to be
//! done, invisible to another workspace, and named by quality's records.

use xlarge_module_work_orders::jobs;
use xlarge_module_work_orders::model::{At, Giving, JobChange, JobFilter, NewJob, Saying};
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
    Ok(handle)
}

struct Ready {
    db: Db,
    handle: Handle,
    manager: Ctx,
    other_manager: Ctx,
    ada: Ctx,
    ben: Ctx,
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
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let other_manager = signed_in(&db, &handle, "acme", "max@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let ben = signed_in(&db, &handle, "acme", "ben@example.com", Role::Operator).await?;
    Ok(Ready {
        db,
        handle,
        manager,
        other_manager,
        ada,
        ben,
    })
}

fn new_job(title: &str, people: &[&str]) -> NewJob {
    NewJob {
        title: title.into(),
        kind: "inspection".into(),
        priority: None,
        due_on: None,
        description: None,
        person: None,
        people: people.iter().map(|person| person.to_string()).collect(),
        instrument: None,
    }
}

impl Ready {
    /// What one person's bell holds, by code, oldest first.
    async fn told(&self, person: &Ctx) -> Result<Vec<String>> {
        let mut found = self
            .handle
            .conn()
            .query("SELECT VALUE code FROM notification WHERE user = $user ORDER BY created_at")
            .bind(("user", person.actor().to_string()))
            .await
            .map_err(AppError::from)?;
        found.take(0).map_err(AppError::from)
    }
}

fn at(job: &xlarge_module_work_orders::model::Job) -> At {
    At {
        id: job.listed.row.id.clone(),
        version: job.listed.row.version,
    }
}

fn saying(job: &xlarge_module_work_orders::model::Job, reason: &str) -> Saying {
    Saying {
        id: job.listed.row.id.clone(),
        version: job.listed.row.version,
        reason: reason.into(),
    }
}

// invariant 789
#[tokio::test]
async fn a_new_job_is_open_numbered_and_its_people_are_told_once() -> Result<()> {
    let ready = ready().await?;
    let job = jobs::create(
        &ready.manager,
        new_job(
            "Inspect the fume hoods",
            &["ada@example.com", "ben@example.com"],
        ),
    )
    .await?;
    let row = &job.listed.row;
    assert_eq!(row.state, "open");
    assert!(
        row.code.starts_with("IS-") && row.code.ends_with("-0001"),
        "{}",
        row.code
    );
    assert_eq!(row.people.len(), 2);
    for person in [&ready.ada, &ready.ben] {
        assert_eq!(ready.told(person).await?, ["work_orders.alert.given"]);
    }
    assert!(
        ready.told(&ready.manager).await?.is_empty(),
        "not the one who wrote it"
    );

    // The state is never the caller's to send.
    let sent: std::result::Result<NewJob, _> = serde_json::from_value(serde_json::json!({
        "title": "Sneaky", "kind": "general", "state": "closed",
    }));
    assert!(sent.is_err(), "a new job takes no state");
    for (bad, code) in [
        (
            serde_json::json!({ "title": "x", "kind": "repair" }),
            "work_orders.bad_kind",
        ),
        (
            serde_json::json!({ "title": "x", "kind": "general", "priority": "now" }),
            "work_orders.bad_priority",
        ),
        (
            serde_json::json!({ "title": "x", "kind": "general", "dueOn": "31.10.2026" }),
            "work_orders.bad_day",
        ),
        (
            serde_json::json!({ "title": "x", "kind": "general", "person": "nobody@example.com" }),
            "work_orders.no_such_person",
        ),
    ] {
        let asked: NewJob = serde_json::from_value(bad).expect("shaped");
        let refused = jobs::create(&ready.manager, asked).await.expect_err(code);
        assert_eq!(refused.code, code);
    }
    let second = jobs::create(&ready.manager, new_job("Second", &[])).await?;
    assert!(second.listed.row.code.ends_with("-0002"));
    Ok(())
}

// invariant 788
#[tokio::test]
async fn one_taken_off_is_told_and_the_people_emptied_leave_the_state() -> Result<()> {
    let ready = ready().await?;
    let job = jobs::create(
        &ready.manager,
        new_job("Inspect", &["ada@example.com", "ben@example.com"]),
    )
    .await?;
    let job = jobs::start(&ready.ada, at(&job)).await?;
    let take = |job: &xlarge_module_work_orders::model::Job, who: &str| Giving {
        id: job.listed.row.id.clone(),
        version: job.listed.row.version,
        person: who.into(),
    };
    let job = jobs::take_off(&ready.manager, take(&job, "ben@example.com")).await?;
    assert_eq!(job.listed.row.people.len(), 1);
    assert!(
        ready
            .told(&ready.ben)
            .await?
            .contains(&"work_orders.alert.taken_off".to_string())
    );
    let refused = jobs::take_off(&ready.manager, take(&job, "ben@example.com"))
        .await
        .expect_err("not on it");
    assert_eq!(refused.code, "work_orders.not_given");
    let refused = jobs::give(&ready.ada, take(&job, "ben@example.com"))
        .await
        .expect_err("an operator gives no job");
    assert_eq!(refused.code, "work_orders.not_yours");
    let job = jobs::take_off(&ready.manager, take(&job, "ada@example.com")).await?;
    assert!(job.listed.row.people.is_empty());
    assert_eq!(job.listed.row.state, "in_progress", "the state is left");
    let job = jobs::give(&ready.manager, take(&job, "ben@example.com")).await?;
    assert_eq!(job.listed.row.people[0].email, "ben@example.com");
    let refused = jobs::give(&ready.manager, take(&job, "ben@example.com"))
        .await
        .expect_err("given once");
    assert_eq!(refused.code, "work_orders.already_given");
    Ok(())
}

#[tokio::test]
async fn a_job_is_asked_to_close_sent_back_and_closed_by_somebody_else() -> Result<()> {
    let ready = ready().await?;
    let job = jobs::create(&ready.manager, new_job("Inspect", &["ada@example.com"])).await?;
    let refused = jobs::start(&ready.ben, at(&job))
        .await
        .expect_err("not ben's");
    assert_eq!(refused.code, "work_orders.not_yours");
    let job = jobs::start(&ready.ada, at(&job)).await?;
    assert!(job.listed.row.started_at.is_some());
    let refused = jobs::ask_close(&ready.ada, saying(&job, "  "))
        .await
        .expect_err("a note");
    assert_eq!(refused.code, "work_orders.note_needed");
    let job = jobs::ask_close(&ready.ada, saying(&job, "All six hoods pass")).await?;
    assert_eq!(job.listed.row.state, "waiting");
    let job = jobs::send_back(&ready.manager, saying(&job, "Hood 4's label is missing")).await?;
    assert_eq!(job.listed.row.state, "in_progress");
    assert_eq!(
        job.listed.row.reason.as_deref(),
        Some("Hood 4's label is missing")
    );
    assert!(
        ready
            .told(&ready.ada)
            .await?
            .contains(&"work_orders.alert.sent_back".to_string())
    );
    let job = jobs::ask_close(&ready.ada, saying(&job, "Labelled")).await?;
    let job = jobs::approve(&ready.manager, at(&job)).await?;
    assert_eq!(job.listed.row.state, "closed");
    assert!(
        ready
            .told(&ready.ada)
            .await?
            .contains(&"work_orders.alert.closed".to_string())
    );

    // A manager's own close: asked by them, approved by another.
    let own = jobs::create(&ready.manager, new_job("Mine", &["mia@example.com"])).await?;
    let own = jobs::start(&ready.manager, at(&own)).await?;
    let own = jobs::ask_close(&ready.manager, saying(&own, "Done")).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/order.toml"))
        .expect("valid screen");
    let approve = screen
        .components
        .iter()
        .find(|c| c.id == "approve")
        .expect("screen control");
    let path = approve.properties["when"]
        .as_str()
        .expect("visibility path");
    for (who, offered) in [(&ready.manager, false), (&ready.other_manager, true)] {
        let card = jobs::job(who, &own.listed.row.id).await?;
        assert_eq!(
            serde_json::json!({"job": card}).pointer(path),
            Some(&serde_json::json!(offered))
        );
    }
    let refused = jobs::approve(&ready.manager, at(&own))
        .await
        .expect_err("four eyes");
    assert_eq!(refused.code, "work_orders.needs_another");
    // And the database says the same of a write that went round the code.
    let Err(refused) = ready
        .handle
        .guarded(format!(
            "UPDATE work_order:`{}` SET state = 'closed', closed_by = asked_by, version += 1",
            own.listed.row.id
        ))
        .run()
        .await
    else {
        panic!("closed by whoever asked");
    };
    assert_eq!(refused.code, "work_orders.needs_another");
    let own = jobs::approve(&ready.other_manager, at(&own)).await?;
    assert_eq!(own.listed.row.state, "closed");
    Ok(())
}

// invariant 771
#[tokio::test]
async fn a_move_out_of_turn_or_at_an_old_version_changes_nothing() -> Result<()> {
    let ready = ready().await?;
    let job = jobs::create(&ready.manager, new_job("Inspect", &["ada@example.com"])).await?;
    let refused = jobs::approve(&ready.manager, at(&job))
        .await
        .expect_err("not waiting");
    assert_eq!(refused.code, "work_orders.not_now");
    let refused = jobs::ask_close(&ready.ada, saying(&job, "Done"))
        .await
        .expect_err("not begun");
    assert_eq!(refused.code, "work_orders.not_now");
    let old = At {
        id: job.listed.row.id.clone(),
        version: job.listed.row.version - 1,
    };
    let refused = jobs::start(&ready.ada, old)
        .await
        .expect_err("an old version");
    assert_eq!(refused.code, "work_orders.stale");
    let kept = jobs::row(&ready.handle, &job.listed.row.id).await?;
    assert_eq!(
        (kept.state.as_str(), kept.version),
        ("open", job.listed.row.version)
    );
    // The database refuses a move that is not one of the job's ways, and any
    // change to a cancelled job.
    let Err(refused) = ready
        .handle
        .guarded(format!(
            "UPDATE work_order:`{}` SET state = 'waiting', version += 1",
            job.listed.row.id
        ))
        .run()
        .await
    else {
        panic!("open to waiting");
    };
    assert_eq!(refused.code, "work_orders.not_now");
    let cancelled = jobs::cancel(&ready.manager, saying(&job, "Not needed")).await?;
    assert_eq!(cancelled.listed.row.state, "cancelled");
    let refused = jobs::update(
        &ready.manager,
        JobChange {
            id: job.listed.row.id.clone(),
            version: cancelled.listed.row.version,
            title: Some("Again".into()),
            kind: None,
            priority: None,
            due_on: None,
            description: None,
            instrument: None,
        },
    )
    .await
    .expect_err("kept as it is");
    assert_eq!(refused.code, "work_orders.final");
    let Err(refused) = ready
        .handle
        .guarded(format!("DELETE work_order:`{}`", job.listed.row.id))
        .run()
        .await
    else {
        panic!("deleted");
    };
    assert_eq!(refused.code, "work_orders.kept");
    Ok(())
}

// invariant 763
#[tokio::test]
async fn a_change_applies_its_fields_and_leaves_the_state_and_the_people() -> Result<()> {
    let ready = ready().await?;
    let job = jobs::create(&ready.manager, new_job("Inspect", &["ada@example.com"])).await?;
    let job = jobs::start(&ready.ada, at(&job)).await?;
    let changed = jobs::update(
        &ready.manager,
        JobChange {
            id: job.listed.row.id.clone(),
            version: job.listed.row.version,
            title: None,
            kind: None,
            priority: Some("urgent".into()),
            due_on: Some(Some("2026-11-02".into())),
            description: None,
            instrument: None,
        },
    )
    .await?;
    let row = &changed.listed.row;
    assert_eq!(row.priority, "urgent");
    assert_eq!(row.due_on.as_deref(), Some("2026-11-02"));
    assert_eq!(row.state, "in_progress");
    assert_eq!(row.people.len(), 1);
    assert_eq!(row.title, "Inspect");
    Ok(())
}

// invariant 290
#[tokio::test]
async fn a_job_due_before_today_and_still_to_be_done_is_overdue() -> Result<()> {
    let ready = ready().await?;
    let today = ready.manager.today().date;
    let yesterday = (today - chrono::Days::new(1))
        .format("%Y-%m-%d")
        .to_string();
    let tomorrow = (today + chrono::Days::new(1))
        .format("%Y-%m-%d")
        .to_string();
    let due = |title: &str, day: &str| NewJob {
        due_on: Some(day.into()),
        ..new_job(title, &["ada@example.com"])
    };
    let late = jobs::create(&ready.manager, due("Late", &yesterday)).await?;
    jobs::create(&ready.manager, due("Coming", &tomorrow)).await?;
    jobs::create(&ready.manager, new_job("No day", &["ada@example.com"])).await?;
    let done = jobs::create(&ready.manager, due("Done late", &yesterday)).await?;
    jobs::cancel(&ready.manager, saying(&done, "Not needed")).await?;
    assert!(late.listed.overdue);
    assert_eq!(late.listed.standing, "overdue");
    let listed = jobs::list(&ready.manager, JobFilter::default()).await?;
    let overdue: Vec<&str> = listed
        .rows
        .iter()
        .filter(|row| row.overdue)
        .map(|row| row.row.title.as_str())
        .collect();
    assert_eq!(overdue, ["Late"]);
    let figures = jobs::figures(&ready.manager).await?;
    assert_eq!((figures.live, figures.overdue), (3, 1));
    Ok(())
}

#[tokio::test]
async fn jobs_are_found_by_number_title_state_kind_and_person() -> Result<()> {
    let ready = ready().await?;
    let first = jobs::create(&ready.manager, new_job("Fume hoods", &["ada@example.com"])).await?;
    jobs::create(
        &ready.manager,
        NewJob {
            kind: "calibration".into(),
            ..new_job("Balances", &["ben@example.com"])
        },
    )
    .await?;
    let find = |filter: JobFilter| jobs::list(&ready.manager, filter);
    let titles =
        |listing: xlarge_platform::page::Listing<xlarge_module_work_orders::model::Listed>| {
            listing
                .rows
                .into_iter()
                .map(|row| row.row.title)
                .collect::<Vec<_>>()
        };
    let code = first.listed.row.code.clone();
    assert_eq!(
        titles(
            find(JobFilter {
                query: Some(code[3..].to_lowercase()),
                ..JobFilter::default()
            })
            .await?
        ),
        ["Fume hoods"]
    );
    assert_eq!(
        titles(
            find(JobFilter {
                query: Some("BALANCE".into()),
                ..JobFilter::default()
            })
            .await?
        ),
        ["Balances"]
    );
    assert_eq!(
        titles(
            find(JobFilter {
                kind: Some("calibration".into()),
                ..JobFilter::default()
            })
            .await?
        ),
        ["Balances"]
    );
    assert_eq!(
        titles(
            find(JobFilter {
                person: Some("ada@example.com".into()),
                ..JobFilter::default()
            })
            .await?
        ),
        ["Fume hoods"]
    );
    assert_eq!(
        titles(
            find(JobFilter {
                state: Some("all".into()),
                ..JobFilter::default()
            })
            .await?
        )
        .len(),
        2
    );
    Ok(())
}

// invariant 37
// invariant 768
// invariant 777
#[tokio::test]
async fn another_workspace_sees_no_job_and_none_is_given_to_its_people() -> Result<()> {
    let ready = ready().await?;
    let job = jobs::create(&ready.manager, new_job("Inspect", &["ada@example.com"])).await?;
    let elsewhere = workspace(&ready.db, "globex").await?;
    let theirs = signed_in(
        &ready.db,
        &elsewhere,
        "globex",
        "gus@example.com",
        Role::Manager,
    )
    .await?;
    let refused = jobs::row(&elsewhere, &job.listed.row.id)
        .await
        .expect_err("invisible");
    assert_eq!(refused.code, "work_orders.no_such_job");
    assert!(
        jobs::list(&theirs, JobFilter::default())
            .await?
            .rows
            .is_empty()
    );
    let refused = jobs::create(&ready.manager, new_job("Theirs", &["gus@example.com"]))
        .await
        .expect_err("a person of another workspace");
    assert_eq!(refused.code, "work_orders.no_such_person");
    Ok(())
}

#[tokio::test]
async fn a_person_s_open_jobs_are_on_their_card_and_quality_names_a_job() -> Result<()> {
    let ready = ready().await?;
    let job = jobs::create(&ready.manager, new_job("Inspect", &["ada@example.com"])).await?;
    jobs::create(
        &ready.manager,
        new_job("Somebody else's", &["ben@example.com"]),
    )
    .await?;
    let card = xlarge_module_employees::actions::create(
        &ready.handle,
        ready.manager.actor(),
        serde_json::from_value(serde_json::json!({ "name": "Ada" })).expect("a card"),
    )
    .await?;
    let shown = jobs::of_card(&ready.manager, &card.id).await?;
    assert_eq!(shown["any"], false, "a card with no account");
    xlarge_module_employees::actions::link_user(
        &ready.handle,
        serde_json::from_value(serde_json::json!({
            "id": card.id, "version": card.version, "user": ready.ada.actor(),
        }))
        .expect("a link"),
    )
    .await?;
    let shown = jobs::of_card(&ready.manager, &card.id).await?;
    let titles: Vec<&str> = shown["items"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| row["title"].as_str().expect("a title"))
        .collect();
    assert_eq!(titles, ["Inspect"]);
    xlarge_platform::entitlement::revoke(&ready.db, "acme", "employees").await?;
    let off = Ctx::system(&ready.db, &Store::in_memory(), "acme").await?;
    assert_eq!(jobs::of_card(&off, &card.id).await?, shown);

    let found = xlarge_module_quality::issues::open_nonconformity(
        &ready.manager,
        serde_json::from_value(serde_json::json!({ "title": "Hood 4 unlabelled" }))
            .expect("a nonconformity"),
    )
    .await?;
    // Named on the job's screen, written by quality on its own record.
    let linked = jobs::link(
        &ready.manager,
        serde_json::from_value(serde_json::json!({
            "id": job.listed.row.id, "nonconformity": found.row.id,
        }))
        .expect("a link"),
    )
    .await?;
    assert_eq!(linked.named.len(), 1);
    let refused = jobs::link(
        &ready.manager,
        serde_json::from_value(
            serde_json::json!({ "id": job.listed.row.id, "complaint": "nosuch" }),
        )
        .expect("a link"),
    )
    .await
    .expect_err("no such complaint");
    assert_eq!(refused.code, "work_orders.no_such_record");
    let opened = jobs::job(&ready.manager, &job.listed.row.id).await?;
    assert_eq!(opened.named.len(), 1);
    assert_eq!(opened.named[0].kind, "nonconformity");
    assert_eq!(opened.named[0].title, "Hood 4 unlabelled");
    Ok(())
}

/// The row has moved. A bell that cannot be written does not pretend otherwise.
#[tokio::test]
async fn a_failed_bell_still_returns_the_job() -> Result<()> {
    let ready = ready().await?;
    let broken = ready
        .handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE code ON notification TYPE string ASSERT string::len($value) = 0;",
        )
        .await
        .map_err(AppError::from)?;
    broken.check().map_err(AppError::from)?;
    let made = jobs::create(
        &ready.manager,
        new_job("Inspect the fume hoods", &["ada@example.com"]),
    )
    .await?;
    assert_eq!(made.listed.row.state, "open");
    let stored = jobs::job(&ready.manager, &made.listed.row.id).await?;
    assert_eq!(stored.listed.row.state, "open");
    assert!(ready.told(&ready.ada).await?.is_empty());
    Ok(())
}

/// Twenty people is the job's limit, and the twenty-first is named as that.
#[tokio::test]
async fn the_twenty_first_person_is_named() -> Result<()> {
    let ready = ready().await?;
    let mut emails = Vec::new();
    for n in 0..21 {
        let email = format!("p{n}@example.com");
        identity::create_user(
            &ready.handle,
            NewUser {
                email: email.clone(),
                name: format!("P{n}"),
                role: Role::Operator,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
        emails.push(email);
    }
    let twenty: Vec<&str> = emails.iter().take(20).map(String::as_str).collect();
    let job = jobs::create(&ready.manager, new_job("A full crew", &twenty)).await?;
    assert_eq!(job.listed.row.people.len(), 20);
    let refused = jobs::give(
        &ready.manager,
        Giving {
            id: job.listed.row.id.clone(),
            version: job.listed.row.version,
            person: emails[20].clone(),
        },
    )
    .await
    .expect_err("the twenty-first");
    assert_eq!(refused.code, "work_orders.too_many_people");
    let all: Vec<&str> = emails.iter().map(String::as_str).collect();
    let refused = jobs::create(&ready.manager, new_job("Too many at once", &all))
        .await
        .expect_err("twenty-one on a new job");
    assert_eq!(refused.code, "work_orders.too_many_people");
    Ok(())
}

/// Fifty jobs on a card is not the end of them: the card says there are more.
#[tokio::test]
async fn a_card_says_when_fifty_jobs_are_not_all() -> Result<()> {
    let ready = ready().await?;
    let user = ready.ada.actor().to_string();
    let inserted = ready
        .handle
        .conn()
        .query(
            "FOR $n IN 0..=50 {
                 CREATE work_order SET code = type::string($n),
                     title = 'Card ' + type::string($n), kind = 'general',
                     due_on = '2026-12-01',
                     people = [type::record('app_user', $user)],
                     created_by = type::record('app_user', $user);
             };",
        )
        .bind(("user", user))
        .await
        .map_err(AppError::from)?;
    inserted.check().map_err(AppError::from)?;
    let card = xlarge_module_employees::actions::create(
        &ready.handle,
        ready.manager.actor(),
        serde_json::from_value(serde_json::json!({ "name": "Ada" })).expect("a card"),
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        &ready.handle,
        serde_json::from_value(serde_json::json!({
            "id": card.id, "version": card.version, "user": ready.ada.actor(),
        }))
        .expect("a link"),
    )
    .await?;
    let shown = jobs::of_card(&ready.manager, &card.id).await?;
    assert_eq!(shown["items"].as_array().expect("rows").len(), 50);
    assert_eq!(shown["more"], true);
    Ok(())
}

/// An instrument set on a job can be corrected, or cleared, later.
#[tokio::test]
async fn an_instrument_can_be_set_and_cleared() -> Result<()> {
    let ready = ready().await?;
    let balance = xlarge_module_equipment::actions::create(
        &ready.handle,
        serde_json::from_value(serde_json::json!({ "code": "BAL-1", "name": "Balance" }))
            .expect("an instrument"),
    )
    .await?;
    let job = jobs::create(&ready.manager, new_job("Weigh", &["ada@example.com"])).await?;
    assert!(job.listed.row.instrument.is_none());
    let set = jobs::update(
        &ready.manager,
        JobChange {
            id: job.listed.row.id.clone(),
            version: job.listed.row.version,
            title: None,
            kind: None,
            priority: None,
            due_on: None,
            description: None,
            instrument: Some(Some("BAL-1".into())),
        },
    )
    .await?;
    assert_eq!(
        set.listed.row.instrument.as_deref(),
        Some(balance.id.as_str())
    );
    assert_eq!(set.instrument_code.as_deref(), Some("BAL-1"));
    let kept = jobs::update(
        &ready.manager,
        JobChange {
            id: job.listed.row.id.clone(),
            version: set.listed.row.version,
            title: None,
            kind: None,
            priority: Some("high".into()),
            due_on: None,
            description: None,
            instrument: None,
        },
    )
    .await?;
    assert_eq!(kept.instrument_code.as_deref(), Some("BAL-1"));
    let cleared = jobs::update(
        &ready.manager,
        JobChange {
            id: job.listed.row.id.clone(),
            version: kept.listed.row.version,
            title: None,
            kind: None,
            priority: None,
            due_on: None,
            description: None,
            instrument: Some(None),
        },
    )
    .await?;
    assert!(cleared.listed.row.instrument.is_none());
    assert!(cleared.instrument_code.is_none());
    Ok(())
}

#[tokio::test]
async fn one_keyed_create_form_submit_makes_one_is_number() -> Result<()> {
    let ready = ready().await?;
    let mut registry = xlarge_platform::registry::Registry::new();
    registry.add(xlarge_module_work_orders::actions::definitions())?;
    registry.about(xlarge_module_work_orders::actions::SUBJECTS)?;
    let input = serde_json::json!({
        "title": "Inspect the fume hoods",
        "kind": "inspection"
    });
    let first = xlarge_platform::once::call(
        &registry,
        &ready.manager,
        "work_orders.create",
        input.clone(),
        Some("one-job-form"),
    )
    .await?;
    let second = xlarge_platform::once::call(
        &registry,
        &ready.manager,
        "work_orders.create",
        input,
        Some("one-job-form"),
    )
    .await?;
    assert_eq!(second["id"], first["id"]);
    assert_eq!(second["repeated"], true);
    assert!(
        first["code"]
            .as_str()
            .is_some_and(|code| code.starts_with("IS-")),
        "{first}"
    );
    let mut response = ready
        .handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM work_order")
        .await?;
    let jobs: Vec<String> = response.take(0)?;
    assert_eq!(jobs.len(), 1, "the repeated submit writes no second job");
    Ok(())
}
