//! Contract history, the workplace and the leaving reason (spec 178, C38).
//!
//! Each test does the forbidden thing and expects the refusal: two contracts
//! of one person on the same day, an end before the start, a wage of nothing,
//! a deleted contract, a calendar the workspace does not have, a reason that
//! is not there, and an archived workplace.

use xlarge_module_employees::actions;
use xlarge_module_employees::contracts::{
    self, EndContract, NewContract, NewReason, NewWorkplace, SetWorkplace,
};
use xlarge_module_employees::model::{At, Leaving, NewEmployee};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::tenant;

async fn ready(modules: &[&str]) -> Result<(Db, Handle, Ctx)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in modules {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    if modules.contains(&"attendance") {
        xlarge_module_attendance::migrate(&handle).await?;
    }
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@acme.test".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@acme.test", "a long enough password").await?;
    let ctx = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok((db, handle, ctx))
}

async fn person(handle: &Handle, name: &str) -> Result<String> {
    Ok(actions::create(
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
    .await?
    .id)
}

fn open(employee: &str, starts: &str, wage: i64) -> NewContract {
    NewContract {
        employee: employee.into(),
        starts_on: starts.into(),
        ends_on: None,
        kind: "open".into(),
        wage_kurus: wage,
        calendar: None,
    }
}

fn refused(found: Result<impl std::fmt::Debug>, code: &str) {
    let err = match found {
        Err(err) => err,
        Ok(answer) => panic!("expected {code}, got {answer:?}"),
    };
    assert_eq!(err.code, code, "{err:?}");
}

#[tokio::test]
async fn two_contracts_cannot_cover_the_same_day() -> Result<()> {
    let (_db, handle, ctx) = ready(&["employees", "departments"]).await?;
    let ada = person(&handle, "Ada").await?;
    contracts::add_contract(&ctx, open(&ada, "2026-01-01", 3_000_000)).await?;
    refused(
        contracts::add_contract(&ctx, open(&ada, "2026-06-01", 4_000_000)).await,
        "employees.contract_overlaps",
    );
    let first = contracts::contracts(&handle, &Page::default()).await?.rows;
    assert_eq!(first.len(), 1);
    let ended = contracts::end_contract(
        &handle,
        EndContract {
            id: first[0].id.clone(),
            version: first[0].version,
            ends_on: "2026-05-31".into(),
        },
    )
    .await?;
    assert_eq!(ended.ends_on.as_deref(), Some("2026-05-31"));
    // The next day is free. The end day itself is not.
    refused(
        contracts::add_contract(&ctx, open(&ada, "2026-05-31", 4_000_000)).await,
        "employees.contract_overlaps",
    );
    let next = contracts::add_contract(&ctx, open(&ada, "2026-06-01", 4_000_000)).await?;
    assert_eq!(next.wage_kurus, 4_000_000);
    Ok(())
}

#[tokio::test]
async fn a_contract_cannot_end_before_it_starts_or_pay_nothing() -> Result<()> {
    let (_db, handle, ctx) = ready(&["employees", "departments"]).await?;
    let ada = person(&handle, "Ada").await?;
    let mut early = open(&ada, "2026-06-01", 3_000_000);
    early.ends_on = Some("2026-01-01".into());
    refused(
        contracts::add_contract(&ctx, early).await,
        "employees.contract_ends_first",
    );
    let mut nothing = open(&ada, "2026-01-01", 0);
    nothing.wage_kurus = 0;
    refused(
        contracts::add_contract(&ctx, nothing).await,
        "employees.bad_wage",
    );
    let mut kind = open(&ada, "2026-01-01", 100);
    kind.kind = "casual".into();
    refused(
        contracts::add_contract(&ctx, kind).await,
        "employees.bad_contract_kind",
    );
    assert!(
        contracts::contracts(&handle, &Page::default())
            .await?
            .rows
            .is_empty()
    );
    Ok(())
}

#[tokio::test]
async fn a_contract_is_kept() -> Result<()> {
    let (_db, handle, ctx) = ready(&["employees", "departments"]).await?;
    let ada = person(&handle, "Ada").await?;
    let made = contracts::add_contract(&ctx, open(&ada, "2026-01-01", 100)).await?;
    let outcome = handle
        .guarded("DELETE type::record('employment_contract', $id)")
        .bind("id", made.id)
        .run()
        .await;
    let err = match outcome {
        Err(err) => err,
        Ok(_) => panic!("a contract was deleted"),
    };
    assert_eq!(err.code, "employees.contract_kept");
    Ok(())
}

#[tokio::test]
async fn a_calendar_is_checked_only_where_attendance_is_on() -> Result<()> {
    let (_db, handle, ctx) = ready(&["employees", "departments"]).await?;
    let ada = person(&handle, "Ada").await?;
    let mut unchecked = open(&ada, "2026-01-01", 100);
    unchecked.calendar = Some("notreal".into());
    let kept = contracts::add_contract(&ctx, unchecked).await?;
    assert_eq!(kept.calendar.as_deref(), Some("notreal"));

    let (_db, handle, ctx) = ready(&["employees", "departments", "attendance"]).await?;
    handle
        .guarded("CREATE resource_calendar:week SET name = 'Week', tz = 'Europe/Istanbul'")
        .run()
        .await?;
    let ada = person(&handle, "Ada").await?;
    let mut missing = open(&ada, "2026-01-01", 100);
    missing.calendar = Some("missing".into());
    refused(
        contracts::add_contract(&ctx, missing).await,
        "employees.no_such_calendar",
    );
    let mut week = open(&ada, "2026-01-01", 100);
    week.calendar = Some("week".into());
    let made = contracts::add_contract(&ctx, week).await?;
    assert_eq!(made.calendar.as_deref(), Some("week"));
    Ok(())
}

#[tokio::test]
async fn a_workplace_and_a_leaving_reason_are_named_on_the_card() -> Result<()> {
    let (_db, handle, _ctx) = ready(&["employees", "departments"]).await?;
    let ada = person(&handle, "Ada").await?;
    let office = contracts::add_workplace(
        &handle,
        NewWorkplace {
            name: " Head office ".into(),
            kind: "office".into(),
        },
    )
    .await?;
    assert_eq!(office.name, "Head office");
    let found = contracts::workplaces(
        &handle,
        &Page {
            query: Some("HEAD".into()),
            ..Page::default()
        },
    )
    .await?;
    assert_eq!(found.rows.len(), 1);
    let none = contracts::leaving_reasons(
        &handle,
        &Page {
            query: Some("no row holds this".into()),
            ..Page::default()
        },
    )
    .await?;
    assert!(none.rows.is_empty());
    refused(
        contracts::add_workplace(
            &handle,
            NewWorkplace {
                name: "Head office".into(),
                kind: "branch".into(),
            },
        )
        .await,
        "employees.place_name_taken",
    );
    refused(
        contracts::add_workplace(
            &handle,
            NewWorkplace {
                name: "Shed".into(),
                kind: "shed".into(),
            },
        )
        .await,
        "employees.bad_place_kind",
    );
    let card = actions::get(&handle, &ada).await?;
    let set = contracts::set_workplace(
        &handle,
        SetWorkplace {
            id: ada.clone(),
            version: card.version,
            workplace: Some(Some(office.id.clone())),
        },
    )
    .await?;
    assert_eq!(set.workplace.as_deref(), Some(office.id.as_str()));
    assert_eq!(set.workplace_name.as_deref(), Some("Head office"));
    let away = contracts::archive_workplace(
        &handle,
        At {
            id: office.id.clone(),
            version: office.version,
        },
    )
    .await?;
    assert!(away.archived);
    refused(
        contracts::set_workplace(
            &handle,
            SetWorkplace {
                id: ada.clone(),
                version: set.version,
                workplace: Some(Some(office.id)),
            },
        )
        .await,
        "employees.workplace_archived",
    );

    let reason = contracts::add_leaving_reason(
        &handle,
        NewReason {
            name: "Resigned".into(),
        },
    )
    .await?;
    refused(
        actions::leave(
            &handle,
            Leaving {
                id: ada.clone(),
                version: set.version,
                left_at: "2026-10-01".into(),
                leaving_reason: Some("nobody".into()),
            },
        )
        .await,
        "employees.no_such_reason",
    );
    let left = actions::leave(
        &handle,
        Leaving {
            id: ada.clone(),
            version: set.version,
            left_at: "2026-10-01".into(),
            leaving_reason: Some(reason.id.clone()),
        },
    )
    .await?;
    assert!(left.archived);
    assert_eq!(left.leaving_reason.as_deref(), Some(reason.id.as_str()));
    assert_eq!(left.leaving_reason_name.as_deref(), Some("Resigned"));
    let back = actions::rehire(
        &handle,
        xlarge_module_employees::model::Rehiring {
            id: ada,
            version: left.version,
            hired_at: "2026-11-01".into(),
        },
    )
    .await?;
    assert!(back.leaving_reason.is_none());
    Ok(())
}

/// A page is what was asked for. The rest come back with the cursor, by name
/// and then by the later start day, and the list says when it has ended.
#[tokio::test]
async fn the_contract_list_pages_by_name_and_does_not_stop_silently() -> Result<()> {
    let (_db, handle, ctx) = ready(&["employees", "departments"]).await?;
    let ada = person(&handle, "Ada").await?;
    let opened = contracts::add_contract(&ctx, open(&ada, "2026-01-01", 100)).await?;
    contracts::end_contract(
        &handle,
        EndContract {
            id: opened.id,
            version: opened.version,
            ends_on: "2026-01-31".into(),
        },
    )
    .await?;
    contracts::add_contract(&ctx, open(&ada, "2026-02-01", 200)).await?;
    for (name, day) in [("Cy", "2026-04-01"), ("Bea", "2026-03-01")] {
        let id = person(&handle, name).await?;
        contracts::add_contract(&ctx, open(&id, day, 100)).await?;
    }
    let first = contracts::contracts(
        &handle,
        &Page {
            limit: Some(2),
            ..Page::default()
        },
    )
    .await?;
    assert_eq!(
        first.rows.len(),
        2,
        "the page is two rows, not the whole table"
    );
    let cursor = first
        .next_cursor
        .clone()
        .expect("the later contracts are on the next page");
    let second = contracts::contracts(
        &handle,
        &Page {
            cursor: Some(cursor),
            limit: Some(2),
            ..Page::default()
        },
    )
    .await?;
    assert_eq!(second.rows.len(), 2);
    assert!(second.next_cursor.is_none(), "the last page has no cursor");
    let seen: Vec<(String, String)> = first
        .rows
        .iter()
        .chain(second.rows.iter())
        .map(|row| {
            (
                row.employee_name.clone().unwrap_or_default(),
                row.starts_on.clone(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("Ada".into(), "2026-02-01".into()),
            ("Ada".into(), "2026-01-01".into()),
            ("Bea".into(), "2026-03-01".into()),
            ("Cy".into(), "2026-04-01".into()),
        ]
    );
    let found = contracts::contracts(
        &handle,
        &Page {
            query: Some("bea".into()),
            limit: Some(50),
            ..Page::default()
        },
    )
    .await?;
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].employee_name.as_deref(), Some("Bea"));
    Ok(())
}

/// The lists another module reads by id: a card asked for twice comes back
/// once, the rows keep the order of their own ids whatever order was asked
/// for, and an id that cannot be one is an error, not a short answer.
#[tokio::test]
async fn cards_and_contracts_read_by_id_come_once_and_in_their_own_order() -> Result<()> {
    let (_db, handle, _ctx) = ready(&["employees", "departments"]).await?;
    handle
        .guarded(
            "FOR $key IN ['a', 'b', 'c', 'd'] {
                 CREATE type::record('employees', $key) SET name = $key, created_by = app_user:system;
             };
             FOR $one IN [['1', 'c'], ['2', 'a'], ['3', 'd'], ['4', 'b']] {
                 CREATE type::record('employment_contract', $one[0]) SET
                     employee = type::record('employees', $one[1]), starts_on = '2026-01-01',
                     kind = 'open', wage_kurus = 1, created_by = app_user:system;
             };",
        )
        .run()
        .await?;
    let asked: Vec<String> = ["d", "b", "a", "d", "c", "gone"].map(String::from).to_vec();

    let cards = xlarge_module_employees::published::cards(&handle, &asked).await?;
    let cards: Vec<&str> = cards.iter().map(|card| card.id.as_str()).collect();
    assert_eq!(cards, ["a", "b", "c", "d"]);

    let spans = xlarge_module_employees::published::contracts_of(&handle, &asked).await?;
    let spans: Vec<&str> = spans.iter().map(|span| span.employee.as_str()).collect();
    assert_eq!(spans, ["c", "a", "d", "b"]);

    let blank = ["a".to_string(), String::new()];
    assert!(
        xlarge_module_employees::published::cards(&handle, &blank)
            .await
            .is_err()
    );
    Ok(())
}
