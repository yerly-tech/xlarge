//! Every rule this module promises (spec 126), with a test that tries to break
//! it: a plan's next drill its interval after the last, never moved back by
//! an earlier one; overdue banded and on the bell once; the crisis centre's
//! figures through each module's door, coloured by the owner's thresholds set
//! in place, a figure that fails shown as one; the minute's job telling only
//! a change; and one workspace's never another's.

use xlarge_module_emergency::model::{
    ContactFilter, NewContact, NewDrill, NewPlan, PlanFilter, Thresholds,
};
use xlarge_module_emergency::{board, plans};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str, modules: &[&str]) -> Result<Handle> {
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
    for module in std::iter::once(&"emergency").chain(modules) {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    if modules.contains(&"stock") {
        xlarge_module_uom::migrate(&handle).await?;
        xlarge_module_uom::seed(&handle).await?;
        xlarge_module_products::migrate(&handle).await?;
        xlarge_module_stock::migrate(&handle).await?;
    }
    if modules.contains(&"ohs") {
        xlarge_module_ohs::migrate(&handle).await?;
    }
    xlarge_module_emergency::migrate(&handle).await?;
    xlarge_module_emergency::seed(&handle).await?;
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

/// What a role was told: one row the role's people read.
async fn told(handle: &Handle, role: &str) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query("SELECT VALUE code FROM notification WHERE role = $role ORDER BY code")
        .bind(("role", role.to_string()))
        .await
        .map_err(AppError::from)?;
    let codes: Vec<String> = found.take(0).map_err(AppError::from)?;
    Ok(codes)
}

fn a_plan(hazard: &str, title: &str) -> NewPlan {
    NewPlan {
        hazard: hazard.into(),
        title: title.into(),
        steps: Some("Raise the alarm; leave by the nearest exit.".into()),
        assembly_point: Some("The car park".into()),
        leader: None,
        interval_months: None,
    }
}

fn drill(plan: &str, held_on: &str) -> NewDrill {
    NewDrill {
        id: plan.into(),
        held_on: held_on.into(),
        participants: Some(24),
        learnt: Some("The east door was locked.".into()),
    }
}

#[tokio::test]
async fn a_drill_moves_the_next_one_and_an_overdue_plan_rings_once() -> Result<()> {
    // The earthquake plan is written in January 2025; the fire plan now.
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2025-01-10T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", &[]).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let quake = plans::create(&mia, a_plan("earthquake", "Earthquake")).await?;
    assert_eq!(
        (quake.line.row.active, quake.line.row.due_on.as_str()),
        (true, "2026-01-10"),
        "in use, due a year after it was written"
    );
    let now = at(&db, &handle, "2026-10-14T09:00:00Z", "mia@example.com").await?;
    let fire = plans::create(&now, a_plan("fire", "Fire in the laboratory")).await?;
    let id = fire.line.row.id.clone();

    // invariant 1049: the next drill a year after the last; an earlier one
    // logged late never moves it back; the last day read from the drills.
    let first = plans::add_drill(&now, drill(&id, "2026-06-01")).await?;
    assert_eq!(
        (
            first.line.row.last_drill_on.as_deref(),
            first.line.row.due_on.as_str()
        ),
        (Some("2026-06-01"), "2027-06-01")
    );
    let late = plans::add_drill(&now, drill(&id, "2026-03-01")).await?;
    assert_eq!(
        (
            late.line.row.last_drill_on.as_deref(),
            late.line.row.due_on.as_str()
        ),
        (Some("2026-06-01"), "2027-06-01")
    );
    assert_eq!(late.drills.len(), 2);
    assert_eq!(late.drills[0].participants, 24);
    refused_with(
        plans::add_drill(&now, drill(&id, "2026-10-20")).await,
        "emergency.not_yet",
    );
    // invariant 934: a drill of a plan there is not creates nothing.
    refused_with(
        plans::add_drill(&now, drill("nothing", "2026-06-01")).await,
        "emergency.no_such_plan",
    );

    // The earthquake plan is overdue: banded, listed, and rung once.
    let overdue = plans::plans(
        &now,
        PlanFilter {
            standing: Some("overdue".into()),
            ..PlanFilter::default()
        },
    )
    .await?;
    assert_eq!(overdue.rows.len(), 1);
    assert_eq!(
        (
            overdue.rows[0].row.title.as_str(),
            overdue.rows[0].standing.as_str()
        ),
        ("Earthquake", "overdue")
    );
    xlarge_platform::notify::evaluate(&now).await?;
    xlarge_platform::notify::evaluate(&now).await?;
    assert_eq!(
        told(&handle, "manager").await?,
        ["emergency.alert.drill_overdue"]
    );

    // A contact for the fire plan, and one of another plan there is not.
    let book = plans::add_contact(
        &now,
        NewContact {
            kind: "fire_brigade".into(),
            name: "Fire brigade".into(),
            phone: "112".into(),
            note: None,
            plan: Some(id.clone()),
        },
    )
    .await?;
    assert_eq!(book.len(), 1);
    refused_with(
        plans::add_contact(
            &now,
            NewContact {
                kind: "police".into(),
                name: "Police".into(),
                phone: "155".into(),
                note: None,
                plan: Some("nothing".into()),
            },
        )
        .await,
        "emergency.no_such_plan",
    );
    assert_eq!(plans::plan(&now, &id, None).await?.contacts.len(), 1);
    Ok(())
}

/// The 31st of a short month is that month's last day: a plan written on
/// 31 March is due on 30 April, a leap-day January lands on 29 February,
/// and a year later the 31st is still the 31st.
#[tokio::test]
async fn a_thirty_first_is_due_on_the_last_day_of_a_short_month() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-03-31T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", &[]).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let mut fire = a_plan("fire", "Fire");
    fire.interval_months = Some(1);
    let made = plans::create(&mia, fire).await?;
    assert_eq!(made.line.row.due_on, "2026-04-30");
    let drilled = plans::add_drill(&mia, drill(&made.line.row.id, "2026-03-31")).await?;
    assert_eq!(drilled.line.row.due_on, "2026-04-30");

    let leap = at(&db, &handle, "2024-01-31T09:00:00Z", "mia@example.com").await?;
    let mut quake = a_plan("earthquake", "Quake");
    quake.interval_months = Some(1);
    let made = plans::create(&leap, quake).await?;
    assert_eq!(made.line.row.due_on, "2024-02-29");

    let plain = at(&db, &handle, "2025-01-31T09:00:00Z", "mia@example.com").await?;
    let mut flood = a_plan("flood", "Flood");
    flood.interval_months = Some(1);
    let made = plans::create(&plain, flood).await?;
    assert_eq!(made.line.row.due_on, "2025-02-28");

    let year = at(&db, &handle, "2026-01-31T09:00:00Z", "mia@example.com").await?;
    let mut gas = a_plan("gas_leak", "Gas");
    gas.interval_months = Some(12);
    let made = plans::create(&year, gas).await?;
    assert_eq!(made.line.row.due_on, "2027-01-31");
    Ok(())
}

#[tokio::test]
async fn the_crisis_centre_counts_through_each_door_and_colours_by_the_owner() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", &["ohs", "stock", "products", "uom"]).await?;
    let olga = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;

    // invariant 1080, 1102: nothing set and nothing wrong: all zero, clear.
    let quiet = board::board(&mia).await?;
    assert!(
        quiet
            .figures
            .iter()
            .all(|one| one.count == Some(0) && one.tone == "clear" && one.amber == 0),
        "{quiet:?}"
    );
    assert_eq!(
        quiet.figures.len(),
        3,
        "no calibration here, so no figure of it"
    );
    assert!(board::watch(&mia).await?, "the first reading is a change");
    assert!(!board::watch(&mia).await?, "the same again is none");

    // A plan overdue, an incident reported, a product with nothing left.
    let old = at(&db, &handle, "2024-01-01T09:00:00Z", "mia@example.com").await?;
    plans::create(&old, a_plan("fire", "Fire")).await?;
    xlarge_module_ohs::incidents::report(
        &mia,
        serde_json::from_value(serde_json::json!({
            "kind": "near_miss", "occurredAt": "2026-10-14T08:30", "what": "A shelf fell"
        }))
        .expect("an incident"),
    )
    .await?;
    let product = xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(
            serde_json::json!({ "sku": "GLOVES", "name": "Gloves", "unit": "PCS" }),
        )
        .expect("a product"),
    )
    .await?;
    xlarge_module_stock::levels::set_item(
        &handle,
        serde_json::from_value(serde_json::json!({ "id": product.id, "reorderPoint": "5" }))
            .expect("a level"),
        "2026-10-02",
    )
    .await?;
    // invariant 227: only a product at or below its reorder point is
    // counted; one with none is not.
    xlarge_module_products::actions::create(
        &handle,
        serde_json::from_value(
            serde_json::json!({ "sku": "BOXES", "name": "Boxes", "unit": "PCS" }),
        )
        .expect("a product"),
    )
    .await?;
    assert!(board::watch(&mia).await?, "a change is told");

    // invariant 1074: the owner's alone, one row a figure, set again in place.
    refused_with(
        board::set_thresholds(
            &mia,
            Thresholds {
                id: None,
                figure: "open_incidents".into(),
                amber: 1,
                red: 2,
            },
        )
        .await,
        "emergency.owner_sets_this",
    );
    for (figure, amber, red) in [
        ("open_incidents", 1, 3),
        ("open_incidents", 1, 2),
        ("overdue_drills", 1, 1),
    ] {
        board::set_thresholds(
            &olga,
            Thresholds {
                id: None,
                figure: figure.into(),
                amber,
                red,
            },
        )
        .await?;
    }
    let mut kept = handle
        .conn()
        .query("SELECT count() AS n FROM crisis_threshold GROUP ALL")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = kept.take(0).map_err(AppError::from)?;
    assert_eq!(rows[0]["n"], 2);
    refused_with(
        board::set_thresholds(
            &olga,
            Thresholds {
                id: None,
                figure: "open_incidents".into(),
                amber: 3,
                red: 2,
            },
        )
        .await,
        "emergency.bad_thresholds",
    );
    let shown = board::board(&mia).await?;
    let tone_of = |id: &str| {
        shown
            .figures
            .iter()
            .find(|one| one.id == id)
            .map(|one| (one.count, one.tone.clone()))
            .expect("the figure")
    };
    assert_eq!(tone_of("overdue_drills"), (Some(1), "red".to_string()));
    assert_eq!(tone_of("open_incidents"), (Some(1), "amber".to_string()));
    assert_eq!(
        tone_of("below_reorder_point"),
        (Some(1), "clear".to_string())
    );
    assert_eq!((shown.reds, shown.ambers, shown.failed), (1, 1, 0));

    // A figure that fails is shown as one; the rest are whole.
    let mixed = board::board_of(
        vec![
            ("overdue_drills", Ok(1)),
            ("open_incidents", Err(AppError::internal("ohs.down"))),
        ],
        &[("overdue_drills".to_string(), 1, 1)],
    );
    assert_eq!(
        mixed
            .figures
            .iter()
            .map(|one| (one.id.as_str(), one.count, one.tone.as_str()))
            .collect::<Vec<_>>(),
        [
            ("overdue_drills", Some(1), "red"),
            ("open_incidents", None, "failed")
        ]
    );
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_plans_and_figures_are_another_s_never() -> Result<()> {
    // invariant 37, 985, 1102: another workspace sees none of the plans, the
    // contacts or the thresholds, and its board counts nothing of this one's.
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", &[]).await?;
    let olga = signed_in(&db, &handle, "acme", "olga@example.com", Role::Owner).await?;
    let old = at(&db, &handle, "2024-01-01T09:00:00Z", "olga@example.com").await?;
    let made = plans::create(&old, a_plan("flood", "Flood")).await?;
    board::set_thresholds(
        &olga,
        Thresholds {
            id: None,
            figure: "overdue_drills".into(),
            amber: 1,
            red: 1,
        },
    )
    .await?;
    assert_eq!(board::board(&olga).await?.reds, 1);
    let other = workspace(&db, "globex", &[]).await?;
    let sam = signed_in(&db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        plans::plan(&sam, &made.line.row.id, None).await,
        "emergency.no_such_plan",
    );
    assert!(
        plans::plans(
            &sam,
            PlanFilter {
                standing: Some("all".into()),
                ..PlanFilter::default()
            }
        )
        .await?
        .rows
        .is_empty()
    );
    let theirs = board::board(&sam).await?;
    assert!(
        theirs
            .figures
            .iter()
            .all(|one| one.count == Some(0) && one.amber == 0 && one.tone == "clear"),
        "{theirs:?}"
    );
    Ok(())
}

/// A name past the first five hundred is still found: the search is the
/// query's, and the book turns the page.
#[tokio::test]
async fn a_contact_past_the_cap_is_found_and_the_book_turns_the_page() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", &[]).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let one = |name: &str, phone: &str| NewContact {
        kind: "other".into(),
        name: name.into(),
        phone: phone.into(),
        note: None,
        plan: None,
    };
    for n in 0..500 {
        plans::add_contact(&mia, one(&format!("N{n:03}"), "110")).await?;
    }
    plans::add_contact(&mia, one("Zedunique", "999")).await?;
    let found = plans::contacts(
        &handle,
        ContactFilter {
            query: Some("zedunique".into()),
            ..ContactFilter::default()
        },
    )
    .await?;
    assert_eq!(
        found.rows.len(),
        1,
        "the search has to see past the first page"
    );
    assert_eq!(found.rows[0].name, "Zedunique");
    assert!(found.next_cursor.is_none());
    let first = plans::contacts(
        &handle,
        ContactFilter {
            limit: Some(1),
            ..ContactFilter::default()
        },
    )
    .await?;
    assert_eq!(first.rows.len(), 1);
    assert_eq!(first.rows[0].name, "N000");
    let second = plans::contacts(
        &handle,
        ContactFilter {
            limit: Some(1),
            cursor: first.next_cursor,
            ..ContactFilter::default()
        },
    )
    .await?;
    assert_eq!(second.rows.len(), 1);
    assert_eq!(second.rows[0].name, "N001");
    Ok(())
}

/// A plan shows the latest 200 drills and a cursor for the ones before them.
#[tokio::test]
async fn a_plan_pages_drills_past_the_latest_two_hundred() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme", &[]).await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let made = plans::create(&mia, a_plan("fire", "Fire")).await?;
    let id = made.line.row.id.clone();
    for n in 0..201 {
        handle
            .conn()
            .query(
                "CREATE emergency_drill SET
                     plan = type::record('emergency_plan', $plan),
                     held_on = $held, participants = 1,
                     created_by = type::record('app_user', $me)",
            )
            .bind(("plan", id.clone()))
            .bind(("held", held_in_2020(n)))
            .bind(("me", mia.actor().to_string()))
            .await
            .map_err(AppError::from)?
            .check()
            .map_err(AppError::from)?;
    }
    let opened = plans::plan(&mia, &id, None).await?;
    assert_eq!(opened.drills.len(), 200);
    let older = plans::plan(&mia, &id, opened.drills_cursor).await?;
    assert_eq!(older.drills.len(), 1);
    assert_eq!(older.drills[0].held_on, "2020-01-01");
    assert!(older.drills_cursor.is_none());
    Ok(())
}

/// Day `n` of 2020, which is a leap year. `n` is 0 on 1 January.
fn held_in_2020(n: u32) -> String {
    const DAYS: [u32; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut left = n;
    for (index, days) in DAYS.iter().enumerate() {
        if left < *days {
            return format!("2020-{:02}-{:02}", index + 1, left + 1);
        }
        left -= days;
    }
    String::from("2020-12-31")
}
