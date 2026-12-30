//! Every rule this module promises (spec 129), with a test that tries to break
//! it: who will eat marked by each person until the day's cut-off on the test
//! clock, the kitchen's count; a weekly cleaning task overdue on day eight
//! and not once done, one tick a day however many at once; editing a task
//! never touching what was done; a task given only to an employee of this
//! workspace; catering's heads and month; and one workspace's never
//! another's.

use xlarge_module_employees::model::{Leaving, NewEmployee};
use xlarge_module_workplace::model::{
    BoardFilter, CateringChange, Doing, MenuChange, MenuFilter, MonthFilter, NewArea, NewCatering,
    NewMenu, NewTask, SettingsChange, TaskChange,
};
use xlarge_module_workplace::{cafeteria, catering, cleaning};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    workspace_in(db, key, "TRY").await
}

/// A workspace without the currency module, as one may be: its amounts are in
/// a currency all the same.
async fn workspace_in(db: &Db, key: &str, currency: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: Some(currency.into()),
            state: None,
        },
    )
    .await?;
    for module in ["workplace", "employees", "partners"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_workplace::migrate(&handle).await?;
    Ok(handle)
}

async fn person(handle: &Handle, email: &str, role: Role) -> Result<()> {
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
    Ok(())
}

async fn at(db: &Db, handle: &Handle, key: &str, instant: &str, email: &str) -> Result<Ctx> {
    let then = db
        .clone()
        .with_clock(Clock::fixed(instant).expect("an instant"));
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(&then, &Store::in_memory(), key, &grant.token).await
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

struct World {
    db: Db,
    handle: Handle,
}

async fn world() -> Result<World> {
    world_in("TRY").await
}

async fn world_in(currency: &str) -> Result<World> {
    let db = Db::in_memory().await?;
    let handle = workspace_in(&db, "acme", currency).await?;
    person(&handle, "manager@acme.test", Role::Manager).await?;
    for n in 1..=3 {
        person(&handle, &format!("staff{n}@acme.test"), Role::Staff).await?;
    }
    Ok(World { db, handle })
}

impl World {
    async fn on(&self, instant: &str, email: &str) -> Result<Ctx> {
        at(&self.db, &self.handle, "acme", instant, email).await
    }
}

fn a_menu(day: &str) -> NewMenu {
    serde_json::from_value(serde_json::json!({
        "day": day, "meal": "lunch", "soup": "Lentil soup", "mainCourse": "Chicken with rice",
    }))
    .expect("a menu")
}

// Istanbul is three hours ahead of UTC: the 10:00 cut-off of 15 October is
// 07:00 UTC.
const WEDNESDAY: &str = "2026-10-14T12:00:00Z";
const BEFORE_CUTOFF: &str = "2026-10-15T06:59:00Z";
const AFTER_CUTOFF: &str = "2026-10-15T07:01:00Z";

#[tokio::test]
async fn who_will_eat_is_marked_until_the_morning_s_cut_off() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let menu = cafeteria::create(&manager, a_menu("2026-10-15")).await?;
    assert_eq!(menu.row.id, "2026-10-15_lunch");
    assert_eq!(menu.dishes, "Lentil soup \u{b7} Chicken with rice");
    // A second for the same day and meal is refused, not a replacement.
    refused_with(
        cafeteria::create(&manager, a_menu("2026-10-15")).await,
        "workplace.menu_there",
    );

    // Three say they will eat, the day before.
    for n in 1..=3 {
        let staff = world.on(WEDNESDAY, &format!("staff{n}@acme.test")).await?;
        let marked = cafeteria::mark(&staff, &menu.row.id, true).await?;
        assert!(
            marked.mine && marked.who.is_none(),
            "staff see how many, not who"
        );
    }
    // Marking twice is still one.
    let one = world.on(WEDNESDAY, "staff1@acme.test").await?;
    assert_eq!(
        cafeteria::mark(&one, &menu.row.id, true).await?.row.eaters,
        3
    );

    // One changes their mind just before the cut-off.
    let two = world.on(BEFORE_CUTOFF, "staff2@acme.test").await?;
    let changed = cafeteria::mark(&two, &menu.row.id, false).await?;
    assert_eq!(changed.row.eaters, 2);
    assert!(!changed.mine);
    // Another, just after, is refused: the kitchen has counted.
    let three = world.on(AFTER_CUTOFF, "staff3@acme.test").await?;
    refused_with(
        cafeteria::mark(&three, &menu.row.id, false).await,
        "workplace.marks_closed",
    );
    let late = world.on(AFTER_CUTOFF, "staff2@acme.test").await?;
    refused_with(
        cafeteria::mark(&late, &menu.row.id, true).await,
        "workplace.marks_closed",
    );

    // The kitchen's count, and who, for whoever may change menus.
    let kitchen = world.on(AFTER_CUTOFF, "manager@acme.test").await?;
    let read = cafeteria::menu(&kitchen, &menu.row.id).await?;
    assert_eq!(read.row.eaters, 2);
    assert!(!read.may_mark);
    let who = read.who.expect("who");
    let names: Vec<String> = who.iter().map(|one| one.name.clone()).collect();
    assert_eq!(names, ["staff1@acme.test", "staff3@acme.test"]);
    let shown = serde_json::to_value(&who).expect("the kitchen list as sent");
    assert!(
        shown
            .as_array()
            .expect("a list")
            .iter()
            .all(|one| one.get("email").is_none())
    );
    let listed = cafeteria::menus(
        &world.on(WEDNESDAY, "staff1@acme.test").await?,
        MenuFilter::default(),
    )
    .await?;
    assert_eq!(listed.len(), 1);
    assert!(listed[0].mine);
    Ok(())
}

#[tokio::test]
async fn a_later_cut_off_is_the_manager_s_and_moves_when_marks_close() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let menu = cafeteria::create(&manager, a_menu("2026-10-15")).await?;
    let change = |hour, version| SettingsChange {
        cutoff_hour: hour,
        version,
    };
    refused_with(
        cafeteria::set_settings(&manager, change(24, 0)).await,
        "workplace.bad_hour",
    );
    let set = cafeteria::set_settings(&manager, change(11, 0)).await?;
    assert_eq!((set.cutoff_hour, set.version), (11, 1));
    refused_with(
        cafeteria::set_settings(&manager, change(12, 0)).await,
        "workplace.stale",
    );
    // At 10:01 there, marks are open until 11:00 now.
    let at_ten = world.on(AFTER_CUTOFF, "staff1@acme.test").await?;
    assert!(cafeteria::mark(&at_ten, &menu.row.id, true).await?.mine);
    Ok(())
}

async fn an_area(ctx: &Ctx, name: &str) -> Result<String> {
    Ok(cleaning::create_area(ctx, NewArea { name: name.into() })
        .await?
        .id)
}

fn a_task(area: &str, title: &str, every: &str, assignee: Option<&str>) -> NewTask {
    NewTask {
        area: area.into(),
        title: title.into(),
        every: Some(every.into()),
        assignee: assignee.map(str::to_string),
    }
}

fn doing(id: &str, note: Option<&str>) -> Doing {
    Doing {
        id: id.into(),
        note: note.map(str::to_string),
    }
}

/// Two thousand tasks titled first must not hide an overdue task titled last.
#[tokio::test]
async fn an_overdue_task_is_not_dropped_when_the_board_hits_two_thousand() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let area = an_area(&manager, "Kitchen").await?;
    let inserted = world
        .handle
        .conn()
        .query(
            "FOR $n IN 1..=2000 {
                 CREATE cleaning_task SET
                     area = type::record('cleaning_area', $area),
                     title = 'A ' + type::string($n),
                     every = 'weekly',
                     created_on = '2026-10-14';
             };
             CREATE cleaning_task SET
                 area = type::record('cleaning_area', $area),
                 title = 'Z overdue',
                 every = 'once',
                 created_on = '2026-09-01';",
        )
        .bind(("area", area))
        .await
        .map_err(AppError::from)?;
    inserted.check().map_err(AppError::from)?;

    let board = cleaning::board(
        &manager,
        BoardFilter {
            show: Some("all".into()),
            area: None,
        },
    )
    .await?;
    assert!(
        board.tasks.iter().any(|task| task.row.title == "Z overdue"),
        "an overdue task past the title order was dropped"
    );
    assert_eq!(board.tasks.len(), 2000);
    assert!(board.overdue >= 1);
    assert!(board.more);

    let quiet = an_area(&manager, "Quiet").await?;
    cleaning::create_task(&manager, a_task(&quiet, "Wipe the sill", "once", None)).await?;
    let small = cleaning::board(
        &manager,
        BoardFilter {
            show: Some("all".into()),
            area: Some(quiet),
        },
    )
    .await?;
    assert_eq!(small.tasks.len(), 1);
    assert!(!small.more);
    Ok(())
}

/// A typed area is found past the first 500 names, still without case or
/// the spaces and dashes the fold drops.
#[tokio::test]
async fn an_area_search_reaches_past_the_first_five_hundred_names() -> Result<()> {
    let world = world().await?;
    let inserted = world
        .handle
        .conn()
        .query(
            "FOR $n IN 0..=499 {
                 CREATE cleaning_area SET name = 'Area ' + type::string($n);
             };
             CREATE cleaning_area SET name = 'Zebra Lab';",
        )
        .await
        .map_err(AppError::from)?;
    inserted.check().map_err(AppError::from)?;

    let found = cleaning::areas(&world.handle, Some("zebra lab".into())).await?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "Zebra Lab");

    let early = cleaning::areas(&world.handle, Some("area0".into())).await?;
    assert!(early.iter().any(|area| area.name == "Area 0"));

    let page = cleaning::areas(&world.handle, None).await?;
    assert_eq!(page.len(), 500);
    assert!(page.iter().all(|area| area.name != "Zebra Lab"));
    Ok(())
}

#[tokio::test]
async fn a_weekly_task_is_overdue_on_day_eight_and_not_once_done() -> Result<()> {
    let world = world().await?;
    let made_on = world
        .on("2026-10-01T09:00:00Z", "manager@acme.test")
        .await?;
    let kitchen = an_area(&made_on, "Kitchen").await?;
    let task = cleaning::create_task(
        &made_on,
        a_task(&kitchen, "Clean the fridge", "weekly", None),
    )
    .await?;
    assert_eq!(task.due.as_deref(), Some("2026-10-08"));
    assert_eq!(task.standing, "later");

    let day_seven = world.on("2026-10-08T09:00:00Z", "staff1@acme.test").await?;
    assert_eq!(
        cleaning::task(&day_seven, &task.row.id).await?.standing,
        "today"
    );
    let day_eight = world.on("2026-10-09T09:00:00Z", "staff1@acme.test").await?;
    let late = cleaning::task(&day_eight, &task.row.id).await?;
    assert_eq!(late.standing, "overdue");
    let board = cleaning::board(&day_eight, BoardFilter::default()).await?;
    assert_eq!((board.overdue, board.tasks.len()), (1, 1));

    // Done on day eight, with a note: due a week on, off the board's due list.
    let done = cleaning::done(&day_eight, doing(&task.row.id, Some("Shelves too"))).await?;
    assert_eq!(done.standing, "later");
    assert_eq!(done.due.as_deref(), Some("2026-10-16"));
    assert!(done.done_today);
    assert_eq!(done.done.len(), 1);
    assert_eq!(done.done[0].done_by.as_deref(), Some("staff1@acme.test"));
    assert_eq!(done.done[0].note.as_deref(), Some("Shelves too"));
    let board = cleaning::board(&day_eight, BoardFilter::default()).await?;
    assert_eq!((board.overdue, board.tasks.len()), (0, 0));
    // A second tick today is told it is done already.
    let other = world.on("2026-10-09T15:00:00Z", "staff2@acme.test").await?;
    refused_with(
        cleaning::done(&other, doing(&task.row.id, None)).await,
        "workplace.done_today",
    );
    Ok(())
}

#[tokio::test]
async fn eight_ticks_at_once_leave_one() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let hall = an_area(&manager, "Hall").await?;
    let task = cleaning::create_task(&manager, a_task(&hall, "Mop", "daily", None)).await?;
    let mut tries = Vec::new();
    for n in 0..8 {
        let ctx = world
            .on(
                "2026-10-15T09:00:00Z",
                &format!("staff{}@acme.test", n % 3 + 1),
            )
            .await?;
        let id = task.row.id.clone();
        tries.push(tokio::spawn(async move {
            cleaning::done(&ctx, doing(&id, None)).await
        }));
    }
    let mut through = 0;
    for tried in tries {
        match tried.await.expect("a task") {
            Ok(_) => through += 1,
            Err(err) => assert_eq!(err.code, "workplace.done_today", "{err:?}"),
        }
    }
    assert_eq!(through, 1);
    let mut found = world
        .handle
        .conn()
        .query("SELECT VALUE id FROM cleaning_done")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    assert_eq!(rows.len(), 1);
    Ok(())
}

#[tokio::test]
async fn a_task_done_once_is_done_and_a_month_is_a_calendar_month() -> Result<()> {
    let world = world().await?;
    let manager = world
        .on("2026-01-31T09:00:00Z", "manager@acme.test")
        .await?;
    let office = an_area(&manager, "Office").await?;
    let once =
        cleaning::create_task(&manager, a_task(&office, "Wash the windows", "once", None)).await?;
    assert_eq!(
        (once.standing.as_str(), once.due.as_deref()),
        ("today", Some("2026-01-31"))
    );
    let done = cleaning::done(&manager, doing(&once.row.id, None)).await?;
    assert_eq!(
        (done.standing.as_str(), done.due.as_deref()),
        ("done", None)
    );
    let next_day = world
        .on("2026-02-01T09:00:00Z", "manager@acme.test")
        .await?;
    refused_with(
        cleaning::done(&next_day, doing(&once.row.id, None)).await,
        "workplace.done_already",
    );
    let monthly =
        cleaning::create_task(&manager, a_task(&office, "Descale", "monthly", None)).await?;
    let screen = xlarge_catalog::SurfaceDef::parse(include_str!("../surfaces/task.toml"))
        .expect("valid screen");
    let form = screen
        .components
        .iter()
        .find(|c| c.id == "done")
        .expect("screen control");
    let tomorrow = cleaning::task(&next_day, &once.row.id).await?;
    assert!(!tomorrow.done_today);
    let archived = cleaning::archive_task(&manager, &monthly.row.id, monthly.row.version).await?;
    for (task, offered) in [
        (&once, true),
        (&done, false),
        (&tomorrow, false),
        (&archived, false),
    ] {
        let data = serde_json::json!({"task": task});
        assert_eq!(
            data.pointer(form.properties["when"].as_str().expect("visibility path")),
            Some(&serde_json::json!(offered))
        );
    }
    assert_eq!(monthly.due.as_deref(), Some("2026-02-28"));
    Ok(())
}

async fn an_employee(
    handle: &Handle,
    name: &str,
) -> Result<xlarge_module_employees::model::Employee> {
    xlarge_module_employees::actions::create(
        handle,
        "system",
        NewEmployee {
            name: name.into(),
            phone: None,
            position: None,
            department: None,
            manager: None,
            hired_at: Some("2020-01-01".into()),
        },
    )
    .await
}

// invariant 501
// invariant 515
#[tokio::test]
async fn a_task_is_given_to_an_employee_here_and_editing_it_keeps_what_was_done() -> Result<()> {
    let world = world().await?;
    let manager = world
        .on("2026-10-01T09:00:00Z", "manager@acme.test")
        .await?;
    let kitchen = an_area(&manager, "Kitchen").await?;
    let hall = an_area(&manager, "Hall").await?;
    let ayse = an_employee(&world.handle, "Ayse").await?;
    let gone = an_employee(&world.handle, "Gone").await?;
    xlarge_module_employees::actions::leave(
        &world.handle,
        Leaving {
            id: gone.id.clone(),
            version: gone.version,
            left_at: "2026-09-30".into(),
            leaving_reason: None,
        },
    )
    .await?;
    // Another workspace's card is nobody here.
    let other = workspace(&world.db, "other").await?;
    let theirs = an_employee(&other, "Theirs").await?;
    refused_with(
        cleaning::create_task(
            &manager,
            a_task(&kitchen, "Sweep", "daily", Some(&theirs.id)),
        )
        .await,
        "workplace.no_such_employee",
    );
    refused_with(
        cleaning::create_task(&manager, a_task(&kitchen, "Sweep", "daily", Some(&gone.id))).await,
        "workplace.no_such_employee",
    );
    let task =
        cleaning::create_task(&manager, a_task(&kitchen, "Sweep", "daily", Some(&ayse.id))).await?;
    assert_eq!(task.assignee_name.as_deref(), Some("Ayse"));
    let staff = world.on("2026-10-02T09:00:00Z", "staff1@acme.test").await?;
    cleaning::done(&staff, doing(&task.row.id, Some("Done early"))).await?;

    // Its area, title, schedule and assignee changed: what was done stays.
    let change = TaskChange {
        id: task.row.id.clone(),
        version: task.row.version,
        area: Some(hall),
        title: Some("Sweep and mop".into()),
        every: Some("weekly".into()),
        assignee: Some(String::new()),
    };
    let changed = cleaning::update_task(&manager, change).await?;
    assert_eq!(changed.row.area_name, "Hall");
    assert_eq!(changed.row.every, "weekly");
    assert!(changed.row.assignee.is_none());
    assert_eq!(changed.row.last_done.as_deref(), Some("2026-10-02"));
    assert_eq!(changed.done.len(), 1);
    assert_eq!(changed.done[0].note.as_deref(), Some("Done early"));
    // At the version it read only.
    let stale = TaskChange {
        id: task.row.id.clone(),
        version: task.row.version,
        area: None,
        title: Some("Again".into()),
        every: None,
        assignee: None,
    };
    refused_with(
        cleaning::update_task(&manager, stale).await,
        "workplace.stale",
    );
    // And a done row is as done.
    let tried = world
        .handle
        .guarded("UPDATE cleaning_done SET note = 'rewritten';")
        .run()
        .await;
    assert!(tried.is_err());
    Ok(())
}

#[tokio::test]
async fn catering_counts_its_heads_and_the_month_s_cost() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let supplier = xlarge_module_partners::actions::create(
        &world.handle,
        serde_json::from_value(serde_json::json!({
            "code": "SUP1", "name": "Good Food Ltd", "kind": "supplier",
            "taxNumber": null, "email": null,
        }))
        .expect("a partner"),
    )
    .await?;
    let served = |day: &str, heads: i64, each: &str| -> NewCatering {
        serde_json::from_value(serde_json::json!({
            "day": day, "what": "Lunch for the auditors", "supplier": supplier.id,
            "headcount": heads, "unitCost": each,
        }))
        .expect("a catering")
    };
    refused_with(
        catering::create(&manager, served("2026-10-14", -1, "10")).await,
        "workplace.bad_headcount",
    );
    refused_with(
        catering::create(&manager, served("2026-10-14", 3, "-1")).await,
        "workplace.bad_cost",
    );
    // The database keeps it too, past the code.
    let tried = world
        .handle
        .guarded("CREATE catering SET day = '2026-10-14', what = 'x', headcount = -2, created_by = type::record('app_user', $me);")
        .bind("me", manager.actor())
        .run()
        .await;
    assert!(tried.is_err());

    let first = catering::create(&manager, served("2026-10-14", 12, "125.50")).await?;
    assert_eq!(first.supplier_name.as_deref(), Some("Good Food Ltd"));
    assert_eq!(first.cost, rust_decimal::Decimal::from(1506));
    catering::create(&manager, served("2026-10-02", 3, "40")).await?;
    catering::create(&manager, served("2026-09-30", 50, "10")).await?;
    let october = catering::month(&manager, MonthFilter::default()).await?;
    assert_eq!(october.month, "2026-10");
    assert_eq!(october.served.len(), 2);
    assert_eq!(october.heads, 15);
    assert_eq!(october.cost, rust_decimal::Decimal::from(1626));
    let september = catering::month(
        &manager,
        MonthFilter {
            month: Some("2026-09".into()),
        },
    )
    .await?;
    assert_eq!((september.heads, september.served.len()), (50, 1));

    // Taken back at the version read.
    refused_with(
        catering::delete(&manager, &first.row.id, 9).await,
        "workplace.stale",
    );
    catering::delete(&manager, &first.row.id, 1).await?;
    refused_with(
        catering::get(&manager, &first.row.id).await,
        "workplace.no_such_catering",
    );
    Ok(())
}

/// A menu note and a catering note stop at 1000 characters, with the module's
/// own code, on the way in. The schema's assert is the backstop.
#[tokio::test]
async fn a_menu_note_and_a_catering_note_over_a_thousand_characters_are_too_long() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let too_long = "n".repeat(1001);
    let kept = "n".repeat(1000);

    let mut menu = a_menu("2026-10-15");
    menu.note = Some(too_long.clone());
    refused_with(
        cafeteria::create(&manager, menu).await,
        "workplace.too_long",
    );
    let made = cafeteria::create(&manager, a_menu("2026-10-15")).await?;
    refused_with(
        cafeteria::update(
            &manager,
            MenuChange {
                id: made.row.id.clone(),
                version: made.row.version,
                soup: None,
                main_course: None,
                side: None,
                dessert: None,
                note: Some(too_long.clone()),
            },
        )
        .await,
        "workplace.too_long",
    );
    let noted = cafeteria::update(
        &manager,
        MenuChange {
            id: made.row.id.clone(),
            version: made.row.version,
            soup: None,
            main_course: None,
            side: None,
            dessert: None,
            note: Some(kept.clone()),
        },
    )
    .await?;
    assert_eq!(noted.row.note.as_deref(), Some(kept.as_str()));
    assert_eq!(noted.row.version, made.row.version + 1);

    let catering_of = |note: String| -> NewCatering {
        serde_json::from_value(serde_json::json!({
            "day": "2026-10-16", "what": "Lunch", "headcount": 4, "note": note,
        }))
        .expect("a catering")
    };
    refused_with(
        catering::create(&manager, catering_of(too_long.clone())).await,
        "workplace.too_long",
    );
    let served = catering::create(&manager, catering_of(kept.clone())).await?;
    assert_eq!(served.row.note.as_deref(), Some(kept.as_str()));
    refused_with(
        catering::update(
            &manager,
            CateringChange {
                id: served.row.id.clone(),
                version: served.row.version,
                what: None,
                headcount: None,
                unit_cost: None,
                note: Some(too_long),
            },
        )
        .await,
        "workplace.too_long",
    );
    assert_eq!(
        catering::get(&manager, &served.row.id).await?.row.version,
        served.row.version
    );
    Ok(())
}

// invariant 41
// invariant 538
// invariant 999
// invariant 1000
// invariant 1001
#[tokio::test]
async fn one_workspace_s_menus_marks_catering_and_cleaning_are_another_s_never() -> Result<()> {
    let world = world().await?;
    let other = workspace(&world.db, "other").await?;
    person(&other, "manager@other.test", Role::Manager).await?;
    let theirs = at(&world.db, &other, "other", WEDNESDAY, "manager@other.test").await?;
    let menu = cafeteria::create(&theirs, a_menu("2026-10-15")).await?;
    cafeteria::mark(&theirs, &menu.row.id, true).await?;
    let catered = catering::create(
        &theirs,
        serde_json::from_value(serde_json::json!({
            "day": "2026-10-14", "what": "Theirs", "headcount": 4,
        }))
        .expect("a catering"),
    )
    .await?;
    let area = an_area(&theirs, "Theirs").await?;
    let task = cleaning::create_task(&theirs, a_task(&area, "Theirs", "daily", None)).await?;

    let ours = world.on(WEDNESDAY, "manager@acme.test").await?;
    assert!(
        cafeteria::menus(&ours, MenuFilter::default())
            .await?
            .is_empty()
    );
    refused_with(
        cafeteria::menu(&ours, &menu.row.id).await,
        "workplace.no_such_menu",
    );
    refused_with(
        cafeteria::mark(&ours, &menu.row.id, true).await,
        "workplace.no_such_menu",
    );
    assert!(
        catering::month(&ours, MonthFilter::default())
            .await?
            .served
            .is_empty()
    );
    refused_with(
        catering::delete(&ours, &catered.row.id, 1).await,
        "workplace.no_such_catering",
    );
    let board = cleaning::board(
        &ours,
        BoardFilter {
            show: Some("all".into()),
            area: None,
        },
    )
    .await?;
    assert!(board.tasks.is_empty());
    refused_with(
        cleaning::archive_task(&ours, &task.row.id, 1).await,
        "workplace.no_such_task",
    );
    refused_with(
        cleaning::done(&ours, doing(&task.row.id, None)).await,
        "workplace.no_such_task",
    );
    // Theirs is as they left it.
    let still = cleaning::task(&theirs, &task.row.id).await?;
    assert!(!still.row.archived && still.done.is_empty());
    assert_eq!(cafeteria::menu(&theirs, &menu.row.id).await?.row.eaters, 1);
    Ok(())
}

/// The cut-off hour moves only with its version, the same as a menu.
#[tokio::test]
async fn the_cut_off_hour_moves_only_with_its_version() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    cafeteria::set_settings(
        &manager,
        SettingsChange {
            cutoff_hour: 11,
            version: 0,
        },
    )
    .await?;
    let raw = world
        .handle
        .conn()
        .query("UPDATE workplace_settings SET cutoff_hour = 12")
        .await
        .map_err(AppError::from)?
        .check();
    assert!(raw.is_err(), "the hour moved without the version");
    let now = cafeteria::settings(&world.handle).await?;
    assert_eq!(now.cutoff_hour, 11);
    assert_eq!(now.version, 1);
    Ok(())
}

/// One done row a task and a day, even when the record id is not the action's.
#[tokio::test]
async fn a_second_done_row_for_the_same_task_and_day_is_refused() -> Result<()> {
    let world = world().await?;
    let manager = world
        .on("2026-10-01T09:00:00Z", "manager@acme.test")
        .await?;
    let kitchen = an_area(&manager, "Kitchen").await?;
    let task = cleaning::create_task(&manager, a_task(&kitchen, "Sweep", "daily", None)).await?;
    let staff = world.on("2026-10-02T09:00:00Z", "staff1@acme.test").await?;
    cleaning::done(&staff, doing(&task.row.id, None)).await?;
    let second = world
        .handle
        .conn()
        .query(
            "CREATE cleaning_done SET task = type::record('cleaning_task', $task),
                 day = '2026-10-02', done_by = type::record('app_user', $me)",
        )
        .bind(("task", task.row.id.clone()))
        .bind(("me", staff.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check();
    assert!(
        second.is_err(),
        "a second done row for the same day was stored"
    );
    let mut count = world
        .handle
        .conn()
        .query("RETURN array::len(SELECT VALUE id FROM cleaning_done)")
        .await
        .map_err(AppError::from)?;
    let rows: Option<i64> = count.take(0).map_err(AppError::from)?;
    assert_eq!(rows, Some(1));
    Ok(())
}

/// Heads above 100,000 are refused by the table, not only by the action.
#[tokio::test]
async fn the_table_refuses_more_than_a_hundred_thousand_heads() -> Result<()> {
    let world = world().await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let over = world
        .handle
        .conn()
        .query(
            "CREATE catering SET day = '2026-10-14', what = 'A crowd', headcount = 100001,
                 created_by = type::record('app_user', $me)",
        )
        .bind(("me", manager.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check();
    assert!(over.is_err(), "100001 heads were stored");
    let kept = world
        .handle
        .conn()
        .query(
            "CREATE catering SET day = '2026-10-14', what = 'The bound', headcount = 100000,
                 created_by = type::record('app_user', $me)",
        )
        .bind(("me", manager.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check();
    assert!(kept.is_ok(), "100000 heads were refused: {kept:?}");
    Ok(())
}

/// Menus, catering and cleaning stay behind the company wall. The first
/// company keeps its menu ids; another company can have the same day and meal.
#[tokio::test]
async fn workplace_rows_stay_behind_their_company() -> Result<()> {
    let world = world().await?;
    person(&world.handle, "manager2@acme.test", Role::Manager).await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let home = cafeteria::create(&manager, a_menu("2026-10-15")).await?;

    let grant =
        identity::sign_in(&world.handle, "manager@acme.test", "a long enough password").await?;
    let before = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let user = before.principal().user.clone();
    let session = before.principal().session.clone().expect("a session");
    identity::add_company(
        &world.handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&world.handle, &session, &user, "south").await?;
    let south = Ctx::open(&world.db, &Store::in_memory(), "acme", &grant.token).await?;
    let southern = cafeteria::create(&south, a_menu("2026-10-15")).await?;
    assert_eq!(home.row.id, "2026-10-15_lunch");
    assert_ne!(southern.row.id, home.row.id);
    let served = catering::create(
        &south,
        serde_json::from_value(serde_json::json!({
            "day": "2026-10-14", "what": "Southern lunch", "headcount": 4, "unitCost": "10"
        }))
        .expect("catering"),
    )
    .await?;
    let area = an_area(&south, "Southern kitchen").await?;
    let task =
        cleaning::create_task(&south, a_task(&area, "Southern sweep", "daily", None)).await?;

    let other_grant = identity::sign_in(
        &world.handle,
        "manager2@acme.test",
        "a long enough password",
    )
    .await?;
    identity::add_company_member(&world.handle, "the", &other_grant.user.id).await?;
    let only_the = Ctx::open(&world.db, &Store::in_memory(), "acme", &other_grant.token).await?;
    refused_with(
        cafeteria::menu(&only_the, &southern.row.id).await,
        "workplace.no_such_menu",
    );
    refused_with(
        catering::get(&only_the, &served.row.id).await,
        "workplace.no_such_catering",
    );
    refused_with(
        cleaning::task(&only_the, &task.row.id).await,
        "workplace.no_such_task",
    );
    Ok(())
}

/// Three heads at 1.5215 each come to 4.5645, kept at the places the
/// workspace's currency has, on the day and in the month.
async fn catering_places(currency: &str, cost: &str) -> Result<()> {
    let world = world_in(currency).await?;
    let manager = world.on(WEDNESDAY, "manager@acme.test").await?;
    let served: NewCatering = serde_json::from_value(serde_json::json!({
        "day": "2026-10-14", "what": "Tea", "headcount": 3, "unitCost": "1.5215",
    }))
    .expect("a catering");
    let cost: rust_decimal::Decimal = cost.parse().expect("an amount");
    let one = catering::create(&manager, served).await?;
    assert_eq!(one.cost, cost, "{currency}");
    let october = catering::month(&manager, MonthFilter::default()).await?;
    assert_eq!(october.cost, cost, "{currency}");
    assert_eq!(october.currency, currency);
    Ok(())
}

#[tokio::test]
async fn catering_places_jpy() -> Result<()> {
    catering_places("JPY", "5").await
}

#[tokio::test]
async fn catering_places_kwd() -> Result<()> {
    catering_places("KWD", "4.565").await
}

#[tokio::test]
async fn catering_places_try() -> Result<()> {
    catering_places("TRY", "4.56").await
}
