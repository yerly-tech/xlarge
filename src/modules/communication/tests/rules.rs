//! Every rule this module promises (spec 128), with a test that tries to break
//! it: an announcement's audience read through the doors, a department's
//! people seeing it and another's not; read once however often opened, two
//! opens at once leaving one receipt; pinned on the first screen while it
//! runs; changed only before its first day; the audience told once; its
//! writer seeing who has read it; and one workspace's never another's.

use xlarge_module_communication::board;
use xlarge_module_communication::model::{At, Change, Filter, NewAnnouncement};
use xlarge_module_employees::model::{Linking, NewEmployee};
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
            timezone: Some("UTC".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["communication", "employees", "departments", "teams"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_teams::migrate(&handle).await?;
    xlarge_module_communication::migrate(&handle).await?;
    Ok(handle)
}

async fn signed_in(db: &Db, handle: &Handle, key: &str, email: &str, role: Role) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.into(),
            role,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), key, &grant.token).await
}

async fn at(db: &Db, handle: &Handle, instant: &str, email: &str) -> Result<Ctx> {
    let later = db
        .clone()
        .with_clock(Clock::fixed(instant).expect("an instant"));
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(&later, &Store::in_memory(), "acme", &grant.token).await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

async fn a_department(handle: &Handle, code: &str) -> Result<String> {
    Ok(xlarge_module_departments::actions::create(
        handle,
        xlarge_module_departments::model::NewRecord {
            code: code.into(),
            name: code.into(),
            description: None,
        },
    )
    .await?
    .id)
}

/// A staff card in a department, linked to a person's account.
async fn in_department(handle: &Handle, person: &Ctx, department: &str) -> Result<()> {
    let made = xlarge_module_employees::actions::create(
        handle,
        "system",
        NewEmployee {
            name: person.actor().into(),
            phone: None,
            position: None,
            department: Some(department.into()),
            manager: None,
            hired_at: Some("2020-01-01".into()),
        },
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        handle,
        Linking {
            id: made.id.clone(),
            version: made.version,
            user: Some(Some(person.actor().to_string())),
        },
    )
    .await?;
    Ok(())
}

fn an_announcement(title: &str, department: Option<&str>) -> NewAnnouncement {
    NewAnnouncement {
        title: title.into(),
        body: "The canteen closes at 14:00 on Friday.".into(),
        audience: Some(
            if department.is_some() {
                "department"
            } else {
                "all"
            }
            .into(),
        ),
        department: department.map(str::to_string),
        team: None,
        from_on: None,
        // An empty start is today. A written last day falls behind that and
        // create refuses it. Thirty days on the wall clock stays ahead of
        // today, and of the fixed clocks in this file.
        until_on: Some(Clock::days_ahead(30).today("UTC").to_string()),
        pinned: Some(true),
    }
}

async fn told(handle: &Handle, user: &str) -> Result<usize> {
    let mut found = handle
        .conn()
        .query("SELECT count() AS n FROM notification WHERE user = $user AND code = 'communication.alert.new' GROUP ALL")
        .bind(("user", user.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(rows.first().and_then(|row| row["n"].as_u64()).unwrap_or(0) as usize)
}

#[tokio::test]
async fn a_department_s_announcement_reaches_its_people_once_and_its_writer_sees_who_read_it()
-> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let bob = signed_in(&db, &handle, "acme", "bob@example.com", Role::Staff).await?;
    let cem = signed_in(&db, &handle, "acme", "cem@example.com", Role::Staff).await?;
    let lab = a_department(&handle, "LAB").await?;
    let office = a_department(&handle, "OFFICE").await?;
    // A staff card names its department by code.
    for person in [&ada, &bob] {
        in_department(&handle, person, "LAB").await?;
    }
    in_department(&handle, &cem, "OFFICE").await?;
    let _ = office;

    // invariant 943: a department of this workspace only.
    refused_with(
        board::create(&mia, an_announcement("Nowhere", Some("nothing"))).await,
        "communication.no_such_department",
    );
    // invariant 1035: for everybody names nobody, whatever was sent.
    let mut for_all = an_announcement("For all", None);
    for_all.department = Some(lab.clone());
    // The helper's last day follows the wall clock, so it would still be up
    // when this test's clock steps to the 21st. This one ends the day before.
    for_all.until_on = Some("2026-10-20".into());
    let everybody = board::create(&mia, for_all).await?;
    assert_eq!(everybody.row.target, None);

    let made = board::create(&mia, an_announcement("Canteen", Some(&lab))).await?;
    let id = made.row.id.clone();
    // Its audience told once, however often the bell runs; Cem is not in it.
    board::tell(&mia).await?;
    assert_eq!(
        (
            told(&handle, ada.actor()).await?,
            told(&handle, cem.actor()).await?
        ),
        (2, 1)
    );
    // Ada and Bob see it, Cem does not.
    let adas = board::list(&ada, Filter::default()).await?.rows;
    assert!(adas.iter().any(|one| one.row.id == id && !one.read));
    assert!(
        !board::list(&cem, Filter::default())
            .await?
            .rows
            .iter()
            .any(|one| one.row.id == id)
    );
    refused_with(
        board::open(&cem, &id).await,
        "communication.no_such_announcement",
    );
    // Pinned on the first screen while it runs.
    assert!(
        board::pinned(&ada)
            .await?
            .iter()
            .any(|one| one.row.id == id)
    );
    assert!(
        !board::pinned(&cem)
            .await?
            .iter()
            .any(|one| one.row.id == id)
    );

    // invariant 912: opened twice, and twice at once, read once.
    assert!(board::open(&ada, &id).await?.read);
    board::open(&ada, &id).await?;
    let (one, two) = tokio::join!(board::open(&bob, &id), board::open(&bob, &id));
    one?;
    two?;
    let mut counted = handle
        .conn()
        .query("SELECT count() AS n FROM announcement_read WHERE announcement = type::record('announcement', $id) GROUP ALL")
        .bind(("id", id.clone()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = counted.take(0).map_err(AppError::from)?;
    assert_eq!(rows[0]["n"], 2);
    // Its writer sees two of two read; Cem may not look.
    let receipts = board::receipts(&mia, &id).await?;
    assert_eq!((receipts.read_count, receipts.audience_count), (2, 2));
    refused_with(board::receipts(&cem, &id).await, "communication.not_yours");

    // Begun, its words stay (923: who wrote it never changes either); it is
    // withdrawn instead, and its pin goes.
    refused_with(
        board::update(
            &mia,
            Change {
                id: id.clone(),
                version: made.row.version,
                title: Some("Renamed".into()),
                body: None,
                from_on: None,
                until_on: None,
                pinned: None,
            },
        )
        .await,
        "communication.begun",
    );
    let current = board::open(&mia, &id).await?;
    let withdrawn = board::withdraw(
        &mia,
        At {
            id: id.clone(),
            version: current.row.version,
        },
    )
    .await?;
    assert_eq!(withdrawn.standing, "withdrawn");
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/announcement.toml"))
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
    for (entry, allowed) in [
        (&current, true),
        (&withdrawn, false),
        (
            adas.iter().find(|a| a.row.id == id).expect("audience"),
            false,
        ),
    ] {
        let data = serde_json::json!({"announcement":entry});
        let editor = control("details");
        assert_eq!(editor["update"], "communication.update");
        assert_eq!(
            data.pointer(editor["when"].as_str().expect("pin visibility")),
            Some(&serde_json::json!(allowed))
        );
        assert!(control("read_only")["update"].is_null());
    }

    assert_eq!(withdrawn.row.written_by, mia.actor());
    assert!(
        !board::pinned(&ada)
            .await?
            .iter()
            .any(|one| one.row.id == id)
    );

    // After its last day it is off the first screen.
    let everybody_id = everybody.row.id.clone();
    assert!(
        board::pinned(&cem)
            .await?
            .iter()
            .any(|one| one.row.id == everybody_id)
    );
    let later = at(&db, &handle, "2026-10-21T09:00:00Z", "cem@example.com").await?;
    assert!(
        !board::pinned(&later)
            .await?
            .iter()
            .any(|one| one.row.id == everybody_id)
    );
    Ok(())
}

#[tokio::test]
async fn one_coming_is_changed_before_its_day_and_told_on_it() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let mut coming = an_announcement("Inspection", None);
    coming.from_on = Some("2026-10-16".into());
    let made = board::create(&mia, coming).await?;
    assert_eq!(made.standing, "coming");
    assert_eq!(told(&handle, ada.actor()).await?, 0, "not before its day");
    let changed = board::update(
        &mia,
        Change {
            id: made.row.id.clone(),
            version: made.row.version,
            title: Some("The inspection".into()),
            body: None,
            from_on: None,
            until_on: None,
            pinned: None,
        },
    )
    .await?;
    assert_eq!(changed.row.title, "The inspection");
    let on_the_day = at(&db, &handle, "2026-10-16T09:00:00Z", "mia@example.com").await?;
    board::tell(&on_the_day).await?;
    board::tell(&on_the_day).await?;
    assert_eq!(told(&handle, ada.actor()).await?, 1);
    Ok(())
}

#[tokio::test]
async fn a_bell_that_fails_still_returns_the_one_announcement() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    handle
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
    let made = board::create(&mia, an_announcement("Canteen", None)).await?;
    assert_eq!(made.row.title, "Canteen");
    let mut counted = handle
        .conn()
        .query("SELECT count() AS n FROM announcement GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = counted.take(0).map_err(AppError::from)?;
    assert_eq!(
        rows[0]["n"], 1,
        "a failed bell is not a second announcement"
    );
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_announcements_are_another_s_never() -> Result<()> {
    // invariant 994: another workspace reads, opens and lists none of them.
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let made = board::create(&mia, an_announcement("Canteen", None)).await?;
    let other = workspace(&db, "globex").await?;
    let sam = signed_in(&db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        board::open(&sam, &made.row.id).await,
        "communication.no_such_announcement",
    );
    assert!(
        board::list(
            &sam,
            Filter {
                show: Some("all".into()),
                ..Filter::default()
            }
        )
        .await?
        .rows
        .is_empty()
    );
    Ok(())
}

fn notice(title: &str, from_on: &str, pinned: bool) -> NewAnnouncement {
    NewAnnouncement {
        title: title.into(),
        body: "The canteen closes at 14:00 on Friday.".into(),
        audience: Some("all".into()),
        department: None,
        team: None,
        from_on: Some(from_on.into()),
        until_on: Some("2026-12-31".into()),
        pinned: Some(pinned),
    }
}

fn titles_of(rows: &[xlarge_module_communication::model::Announcement]) -> Vec<&str> {
    rows.iter().map(|one| one.row.title.as_str()).collect()
}

/// The page after the first stays put when a newer announcement is written
/// above it. An offset into a fresh read slides.
#[tokio::test]
async fn the_next_page_stays_put_when_a_newer_announcement_is_written() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    for (title, day) in [
        ("First", "2026-10-01"),
        ("Second", "2026-10-02"),
        ("Third", "2026-10-03"),
        ("Fourth", "2026-10-04"),
    ] {
        board::create(&mia, notice(title, day, false)).await?;
    }
    board::create(&mia, notice("Pinned", "2026-09-01", true)).await?;
    let first = board::list(
        &mia,
        Filter {
            limit: Some(2),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(titles_of(&first.rows), ["Pinned", "Fourth"]);
    let cursor = first.next_cursor.expect("a second page");
    let second = board::list(
        &mia,
        Filter {
            limit: Some(2),
            cursor: Some(cursor.clone()),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(titles_of(&second.rows), ["Third", "Second"]);
    board::create(&mia, notice("Newer", "2026-10-10", false)).await?;
    let again = board::list(
        &mia,
        Filter {
            limit: Some(2),
            cursor: Some(cursor),
            ..Filter::default()
        },
    )
    .await?;
    assert_eq!(
        titles_of(&again.rows),
        ["Third", "Second"],
        "a row written above the window does not slide this page"
    );
    let offset = board::list(
        &mia,
        Filter {
            cursor: Some("2".into()),
            ..Filter::default()
        },
    )
    .await;
    refused_with(offset, "page.bad_cursor");
    Ok(())
}

/// An announcement older than the first 500 is still on a later page.
#[tokio::test]
async fn an_announcement_past_the_first_five_hundred_is_still_listed() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let numbers: Vec<i64> = (0..501).collect();
    handle
        .conn()
        .query(
            "FOR $n IN $numbers {
                 CREATE announcement SET
                     title = 'Row ' + <string> $n,
                     body = 'A notice that stays on the board.',
                     audience = 'all',
                     from_on = '2026-06-01',
                     until_on = '2026-12-31',
                     pinned = false,
                     written_by = type::record('app_user', $me);
             }",
        )
        .bind(("numbers", numbers))
        .bind(("me", mia.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let mut titles = std::collections::BTreeSet::new();
    let mut cursor = None;
    for _ in 0..20 {
        let page = board::list(
            &mia,
            Filter {
                show: Some("all".into()),
                limit: Some(100),
                cursor,
                ..Filter::default()
            },
        )
        .await?;
        for row in &page.rows {
            titles.insert(row.row.title.clone());
        }
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert!(titles.contains("Row 0"), "the oldest row is past the cut");
    assert!(titles.contains("Row 500"));
    assert_eq!(titles.len(), 501);
    Ok(())
}
