//! Every rule this module promises (spec 124), with a test that tries to break
//! it: progress read from the key results, exact, between 0 and 1, the
//! objective's their mean; a new objective active whatever is asked; a change
//! of words that never moves the state; moves from the state read; an owner
//! of this workspace; the value now the latest day's; a removal twice no
//! fault; and one workspace's never another's.

use rust_decimal::Decimal;
use xlarge_module_employees::model::{Linking, NewEmployee};
use xlarge_module_okr::goals;
use xlarge_module_okr::model::{
    Moving, NewKeyResult, NewObjective, ObjectiveChange, ObjectiveFilter, Recording,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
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
    for module in ["okr", "employees", "departments"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_okr::migrate(&handle).await?;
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

/// A staff card, linked to an account where given.
async fn a_card(handle: &Handle, name: &str, of: Option<&Ctx>) -> Result<String> {
    let made = xlarge_module_employees::actions::create(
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
    .await?;
    if let Some(person) = of {
        xlarge_module_employees::actions::link_user(
            handle,
            Linking {
                id: made.id.clone(),
                version: made.version,
                user: Some(Some(person.actor().to_string())),
            },
        )
        .await?;
    }
    Ok(made.id)
}

fn refused_with(found: Result<impl std::fmt::Debug>, code: &str) {
    match found {
        Err(err) => assert_eq!(err.code, code, "{err:?}"),
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    }
}

fn dec(text: &str) -> Decimal {
    text.parse().expect("a decimal")
}

fn objective(title: &str, owner: Option<&str>) -> NewObjective {
    NewObjective {
        title: title.into(),
        period: "2026-q4".into(),
        owner: owner.map(str::to_string),
        description: None,
        state: None,
    }
}

fn result(id: &str, title: &str, start: &str, target: &str, current: &str) -> NewKeyResult {
    NewKeyResult {
        id: id.into(),
        title: title.into(),
        unit: None,
        start: Some(dec(start)),
        target: dec(target),
        current: Some(dec(current)),
    }
}

#[tokio::test]
async fn two_key_results_at_half_and_whole_show_three_quarters() -> Result<()> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-10-14T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Staff).await?;
    let bob = signed_in(&db, &handle, "acme", "bob@example.com", Role::Staff).await?;
    let adas_card = a_card(&handle, "Ada Lovelace", Some(&ada)).await?;
    // invariant 1119: active, whatever is asked.
    let mut asked = objective("Turn samples round faster", Some(&adas_card));
    asked.state = Some("achieved".into());
    let made = goals::create(&mia, asked).await?;
    assert_eq!(
        (made.row.state.as_str(), made.row.period.as_str()),
        ("active", "2026-Q4")
    );
    assert_eq!(made.owner_name.as_deref(), Some("Ada Lovelace"));
    assert_eq!((made.progress, made.row.key_results), (None, 0));
    let id = made.row.id.clone();

    // invariant 1067, 1068: at 50 % and 100 %, 75 %, read and exact; counted.
    goals::add_key_result(
        &mia,
        result(&id, "Reports within three days", "40", "80", "60"),
    )
    .await?;
    let both =
        goals::add_key_result(&mia, result(&id, "Complaints answered", "0", "10", "10")).await?;
    assert_eq!(both.row.key_results, 2);
    let shares: Vec<Decimal> = both.results.iter().map(|one| one.progress).collect();
    assert_eq!(shares, [dec("0.5"), dec("1")]);
    assert_eq!(
        (both.progress, both.percent),
        (Some(dec("0.75")), Some(dec("75")))
    );
    let listed = goals::list(&mia, ObjectiveFilter::default()).await?;
    assert_eq!(listed.rows[0].percent, Some(dec("75")));

    // A count down: an error rate from 8 to 2 is halfway at 5; never past
    // its target, never below its start.
    let down = goals::add_key_result(&mia, result(&id, "Error rate", "8", "2", "5")).await?;
    let error_rate = down
        .results
        .iter()
        .find(|one| one.row.title == "Error rate")
        .expect("the error rate")
        .clone();
    assert_eq!(error_rate.progress, dec("0.5"));
    assert_eq!(down.row.key_results, 3, "counted again");
    refused_with(
        goals::add_key_result(&mia, result(&id, "Nowhere", "3", "3", "3")).await,
        "okr.target_is_the_start",
    );

    // Ada owns it and writes its values; Bob does not.
    let past = goals::record_value(
        &ada,
        Recording {
            id: error_rate.row.id.clone(),
            version: error_rate.row.version,
            value: dec("1"),
            on: None,
        },
    )
    .await?;
    assert_eq!(past.result.progress, dec("1"), "past its target, whole");
    refused_with(
        goals::record_value(
            &bob,
            Recording {
                id: error_rate.row.id.clone(),
                version: past.result.row.version,
                value: dec("9"),
                on: None,
            },
        )
        .await,
        "okr.not_yours",
    );
    // An earlier day's value is kept, and the value now stays the latest's.
    let earlier = goals::record_value(
        &mia,
        Recording {
            id: error_rate.row.id.clone(),
            version: past.result.row.version,
            value: dec("9"),
            on: Some("2026-10-01".into()),
        },
    )
    .await?;
    assert_eq!(earlier.result.row.current, dec("1"));
    assert_eq!(earlier.values.len(), 3);
    refused_with(
        goals::record_value(
            &mia,
            Recording {
                id: error_rate.row.id.clone(),
                version: earlier.result.row.version,
                value: dec("0"),
                on: Some("2026-10-20".into()),
            },
        )
        .await,
        "okr.not_yet",
    );
    refused_with(
        goals::record_value(
            &mia,
            Recording {
                id: error_rate.row.id.clone(),
                version: past.result.row.version,
                value: dec("0"),
                on: None,
            },
        )
        .await,
        "okr.stale",
    );

    // invariant 1075: removed once with its history; a second time no fault.
    let gone = goals::remove_key_result(&mia, &error_rate.row.id).await?;
    assert_eq!(gone["removed"], 1);
    let again = goals::remove_key_result(&mia, &error_rate.row.id).await?;
    assert_eq!(again["removed"], 0);
    assert_eq!(goals::objective(&mia, &id).await?.row.key_results, 2);
    Ok(())
}

#[tokio::test]
async fn an_objective_moves_by_its_ways_and_a_change_of_words_never_moves_it() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let made = goals::create(&mia, objective("Open a second laboratory", None)).await?;
    let id = made.row.id.clone();
    // invariant 1078: words, period and owner change; the state stays.
    let changed = goals::update(
        &mia,
        ObjectiveChange {
            id: id.clone(),
            version: made.row.version,
            title: Some("Open a second laboratory in Izmir".into()),
            description: Some(Some("Before the summer".into())),
            period: Some("2027".into()),
            owner: None,
        },
    )
    .await?;
    assert_eq!(
        (
            changed.row.title.as_str(),
            changed.row.period.as_str(),
            changed.row.state.as_str()
        ),
        ("Open a second laboratory in Izmir", "2027", "active")
    );
    refused_with(
        goals::update(
            &mia,
            ObjectiveChange {
                id: id.clone(),
                version: changed.row.version,
                title: None,
                description: None,
                period: Some("next year".into()),
                owner: None,
            },
        )
        .await,
        "okr.bad_period",
    );
    // invariant 1093: from the state read, at the version read.
    let at = |version| Moving {
        id: id.clone(),
        version,
    };
    refused_with(
        goals::move_to(&mia, at(changed.row.version), "active").await,
        "okr.stale",
    );
    let achieved = goals::move_to(&mia, at(changed.row.version), "achieved").await?;
    assert_eq!(achieved.row.state, "achieved");
    refused_with(
        goals::move_to(&mia, at(achieved.row.version), "archived").await,
        "okr.stale",
    );
    let back = goals::move_to(&mia, at(achieved.row.version), "active").await?;
    let archived = goals::move_to(&mia, at(back.row.version), "archived").await?;
    assert_eq!(archived.row.state, "archived");
    refused_with(
        goals::add_key_result(&mia, result(&id, "Too late", "0", "1", "0")).await,
        "okr.archived",
    );
    Ok(())
}

#[tokio::test]
async fn one_workspace_s_objectives_are_another_s_never() -> Result<()> {
    // invariant 37, 1105, 1106: another workspace lists, counts and opens
    // none of this one's, and adds no key result under one.
    // invariant 1086, 1087: an owner of another workspace, and an objective
    // there is not, are refused as not found.
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let adas_card = a_card(&handle, "Ada Lovelace", None).await?;
    let made = goals::create(&mia, objective("Grow", Some(&adas_card))).await?;
    let other = workspace(&db, "globex").await?;
    let sam = signed_in(&db, &other, "globex", "sam@example.com", Role::Owner).await?;
    refused_with(
        goals::objective(&sam, &made.row.id).await,
        "okr.no_such_objective",
    );
    refused_with(
        goals::add_key_result(&sam, result(&made.row.id, "Mine", "0", "1", "0")).await,
        "okr.no_such_objective",
    );
    refused_with(
        goals::add_key_result(&mia, result("nothing", "Nowhere", "0", "1", "0")).await,
        "okr.no_such_objective",
    );
    refused_with(
        goals::create(&sam, objective("Theirs", Some(&adas_card))).await,
        "okr.no_such_owner",
    );
    assert!(
        goals::list(&sam, ObjectiveFilter::default())
            .await?
            .rows
            .is_empty()
    );
    assert_eq!(
        goals::objective(&mia, &made.row.id).await?.row.key_results,
        0
    );
    Ok(())
}

/// A description over 2000 characters and a unit over 40 are the module's
/// own refusal, not a database error. The limits themselves are kept.
#[tokio::test]
async fn a_long_description_and_a_long_unit_are_okr_too_long() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let too_long = "d".repeat(2001);
    let kept = "d".repeat(2000);
    let mut asked = objective("Ship the quarter", None);
    asked.description = Some(too_long.clone());
    let refused = goals::create(&mia, asked)
        .await
        .expect_err("a long description");
    assert_eq!(refused.code, "okr.too_long");
    assert_eq!(refused.field.as_deref(), Some("description"));

    let mut asked = objective("Ship the quarter", None);
    asked.description = Some(kept.clone());
    let made = goals::create(&mia, asked).await?;
    assert_eq!(made.row.description.as_deref(), Some(kept.as_str()));

    let refused = goals::update(
        &mia,
        ObjectiveChange {
            id: made.row.id.clone(),
            version: made.row.version,
            title: None,
            description: Some(Some(too_long)),
            period: None,
            owner: None,
        },
    )
    .await
    .expect_err("a long description on update");
    assert_eq!(refused.code, "okr.too_long");
    assert_eq!(
        goals::objective(&mia, &made.row.id).await?.row.version,
        made.row.version
    );

    let mut wide = result(&made.row.id, "Calls answered", "0", "10", "0");
    wide.unit = Some("u".repeat(41));
    let refused = goals::add_key_result(&mia, wide)
        .await
        .expect_err("a long unit");
    assert_eq!(refused.code, "okr.too_long");
    assert_eq!(refused.field.as_deref(), Some("unit"));

    let mut unit = result(&made.row.id, "Calls answered", "0", "10", "0");
    unit.unit = Some("u".repeat(40));
    let with = goals::add_key_result(&mia, unit).await?;
    assert_eq!(
        with.results[0].row.unit.as_deref(),
        Some("u".repeat(40).as_str())
    );
    Ok(())
}

/// Five hundred values is not the whole history: the key result says so.
#[tokio::test]
async fn a_key_result_says_when_its_history_passes_five_hundred() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let made = goals::create(&mia, objective("Ship the quarter", None)).await?;
    let with =
        goals::add_key_result(&mia, result(&made.row.id, "Calls answered", "0", "10", "1")).await?;
    let id = with.results[0].row.id.clone();
    let open = goals::key_result(&mia, &id).await?;
    assert_eq!(open.values.len(), 1);
    assert!(!open.more);

    let inserted = handle
        .conn()
        .query(
            "FOR $n IN 1..=500 {
                 CREATE key_result_value SET
                     key_result = type::record('key_result', $id),
                     value = <decimal> $n, measured_on = '2026-01-01',
                     written_by = type::record('app_user', $me);
             };",
        )
        .bind(("id", id.clone()))
        .bind(("me", mia.actor().to_string()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    inserted
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;

    let open = goals::key_result(&mia, &id).await?;
    assert_eq!(open.values.len(), 500);
    assert!(open.more);
    Ok(())
}

/// A direct delete of a key result takes its history. The action does; the
/// table has to as well, or a write that skips the action leaves the values.
#[tokio::test]
async fn deleting_a_key_result_takes_its_history() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let made = goals::create(&mia, objective("Ship the quarter", None)).await?;
    let with =
        goals::add_key_result(&mia, result(&made.row.id, "Calls answered", "0", "10", "1")).await?;
    let id = with.results[0].row.id.clone();
    let removed = handle
        .conn()
        .query("DELETE type::record('key_result', $id)")
        .bind(("id", id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check()
        .map_err(xlarge_platform::error::AppError::from)?;
    let _ = removed;
    let mut left = handle
        .conn()
        .query(
            "RETURN array::len(SELECT VALUE id FROM key_result_value
                 WHERE key_result = type::record('key_result', $id))",
        )
        .bind(("id", id))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let count: Option<i64> = left
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)?;
    assert_eq!(
        count,
        Some(0),
        "the history stays after the key result is gone"
    );
    Ok(())
}

/// `current_on` is a day, the same shape as `measured_on`. A string that
/// sorts after every real day would freeze the value now.
#[tokio::test]
async fn current_on_is_a_day() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let made = goals::create(&mia, objective("Ship the quarter", None)).await?;
    let with =
        goals::add_key_result(&mia, result(&made.row.id, "Calls answered", "0", "10", "1")).await?;
    let id = with.results[0].row.id.clone();
    let raw = handle
        .conn()
        .query("UPDATE type::record('key_result', $id) SET current_on = '9', version = version + 1")
        .bind(("id", id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check();
    assert!(raw.is_err(), "a current_on of '9' was stored");
    let mut on = handle
        .conn()
        .query("SELECT VALUE current_on FROM type::record('key_result', $id)")
        .bind(("id", id.clone()))
        .await
        .map_err(xlarge_platform::error::AppError::from)?;
    let current: Option<String> = on.take(0).map_err(xlarge_platform::error::AppError::from)?;
    assert_ne!(current.as_deref(), Some("9"));

    let dated = handle
        .conn()
        .query(
            "UPDATE type::record('key_result', $id)
             SET current_on = '2026-11-01', version = version + 1",
        )
        .bind(("id", id))
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .check();
    assert!(dated.is_ok(), "a real day was refused: {dated:?}");
    Ok(())
}

/// Objectives and their key results stay behind the company wall (spec 189).
#[tokio::test]
async fn an_objective_stays_behind_its_company() -> Result<()> {
    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    let mia = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let _bob = signed_in(&db, &handle, "acme", "bob@example.com", Role::Manager).await?;
    let home = goals::create(&mia, objective("Home objective", None)).await?;

    let grant = identity::sign_in(&handle, "mia@example.com", "a long enough password").await?;
    let before = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let user = before.principal().user.clone();
    let session = before.principal().session.clone().expect("a session");
    identity::add_company(
        &handle,
        Some(&session),
        &user,
        &["the".to_string()],
        Some("the"),
        "south",
        "South",
    )
    .await?;
    identity::set_current_company(&handle, &session, &user, "south").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    let southern = goals::create(&south, objective("Southern objective", None)).await?;
    let with = goals::add_key_result(
        &south,
        result(&southern.row.id, "Southern calls", "0", "10", "1"),
    )
    .await?;
    let southern_result = with.results[0].row.id.clone();

    identity::add_company_member(&handle, "the", &_bob.principal().user).await?;
    let bob_grant = identity::sign_in(&handle, "bob@example.com", "a long enough password").await?;
    let only_the = Ctx::open(&db, &Store::in_memory(), "acme", &bob_grant.token).await?;
    refused_with(
        goals::row(only_the.handle(), &southern.row.id).await,
        "okr.no_such_objective",
    );
    refused_with(
        goals::result_row(only_the.handle(), &southern_result).await,
        "okr.no_such_key_result",
    );
    let listed = goals::list(&only_the, ObjectiveFilter::default()).await?;
    assert!(listed.rows.iter().any(|one| one.row.id == home.row.id));
    assert!(listed.rows.iter().all(|one| one.row.id != southern.row.id));
    Ok(())
}

/// Each delete fires the real history event. Seeding and counting stay
/// outside the clock, so a scan per result dominates the old path.
#[tokio::test]
async fn deleting_results_does_not_scan_unrelated_history_per_result() -> Result<()> {
    use std::time::{Duration, Instant};
    use xlarge_platform::error::AppError;

    let db = Db::in_memory().await?;
    let handle = workspace(&db, "acme").await?;
    handle.conn().query(
        "CREATE objective:quarter SET title = 'Calls', period = '2026', created_by = app_user:mia;
         INSERT INTO key_result (<array>0..65).map(|$n| {
             id: $n, objective: objective:quarter, title: 'Calls',
             target_value: 10dec, current_value: 1dec
         }) RETURN NONE;
         INSERT INTO key_result_value (<array>0..20000).map(|$n| {
             key_result: type::record('key_result', math::min([$n, 64])),
             value: 1dec, measured_on: '2026-01-01', written_by: app_user:mia
         }) RETURN NONE;"
    ).await.map_err(AppError::from)?.check().map_err(AppError::from)?;

    let start = Instant::now();
    handle
        .conn()
        .query("LET $ids = (<array>0..64).map(|$n| type::record('key_result', $n)); DELETE $ids;")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let elapsed = start.elapsed();
    let mut response = handle
        .conn()
        .query("SELECT VALUE count() FROM key_result_value GROUP ALL")
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let left: Vec<i64> = response.take(0).map_err(AppError::from)?;
    assert_eq!(left, [19_936]);
    assert!(
        elapsed < Duration::from_secs(5),
        "64 deletes took {elapsed:?}"
    );
    Ok(())
}
