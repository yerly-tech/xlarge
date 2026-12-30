//! Statutory annual-leave grants: due runs, retry, concurrency and catch-up (spec 205).

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_attendance::model::{Granting, NewAllocation};
use xlarge_module_attendance::{leave, leave_types};
use xlarge_module_employees::model::{Linking, NewEmployee};
use xlarge_module_personnel::actions;
use xlarge_module_personnel::annual_leave::{
    self as accrual, CatchUpInput, CatchUpState, CorrectionInput, DueRun, DueState,
};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::page::Page;
use xlarge_platform::registry::Registry;
use xlarge_platform::tenant;

async fn workspace(db: &Db, key: &str) -> Result<Handle> {
    tenant::create(
        db,
        tenant::NewTenant {
            key: key.into(),
            name: key.into(),
            timezone: Some("Europe/Istanbul".into()),
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["attendance", "employees", "personnel"] {
        xlarge_platform::entitlement::grant(db, key, module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse(key)?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_attendance::migrate(&handle).await?;
    xlarge_module_personnel::migrate(&handle).await?;
    xlarge_module_attendance::seed(&handle).await?;
    xlarge_module_personnel::seed(&handle).await?;
    Ok(handle)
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

struct Ready {
    db: Db,
    handle: Handle,
    manager: Ctx,
    ada: Ctx,
}

async fn ready(hired_at: Option<&str>, birth_day: Option<&str>) -> Result<Ready> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-11-19T09:00:00Z").expect("an instant"));
    let handle = workspace(&db, "acme").await?;
    let manager = signed_in(&db, &handle, "acme", "mia@example.com", Role::Manager).await?;
    let ada = signed_in(&db, &handle, "acme", "ada@example.com", Role::Operator).await?;
    let card = xlarge_module_employees::actions::create(
        &handle,
        manager.actor(),
        NewEmployee {
            name: "Ada Lovelace".into(),
            phone: None,
            position: None,
            department: None,
            manager: None,
            hired_at: hired_at.map(str::to_string),
        },
    )
    .await?;
    xlarge_module_employees::actions::link_user(
        &handle,
        Linking {
            id: card.id.clone(),
            version: card.version,
            user: Some(Some(ada.actor().to_string())),
        },
    )
    .await?;
    if let Some(birth_day) = birth_day {
        xlarge_module_personnel::card::update(
            &manager,
            json!({ "id": card.id, "version": 0, "birthDay": birth_day }),
        )
        .await?;
    }
    Ok(Ready {
        db,
        handle,
        manager,
        ada,
    })
}

fn d(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("a decimal")
}

fn due(ready: &Ready) -> DueRun {
    DueRun {
        person: Some(ready.ada.actor().to_string()),
    }
}

fn catch_up_input(ready: &Ready, first_anniversary: &str) -> CatchUpInput {
    CatchUpInput {
        person: ready.ada.actor().to_string(),
        first_anniversary: first_anniversary.into(),
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredGrant {
    anniversary: String,
    completed_years: i64,
    age_band: String,
    base_days: i64,
    age_minimum_days: i64,
    days: i64,
    source: String,
    granted_by: Option<String>,
}

async fn stored_grants(handle: &Handle) -> Result<Vec<StoredGrant>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT anniversary, completed_years, age_band, base_days, age_minimum_days,
                    days, source, IF granted_by = NONE THEN NONE ELSE record::id(granted_by) END AS granted_by
             FROM leave_accrual ORDER BY anniversary",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn annual_allocation(
    ready: &Ready,
    year: i64,
) -> Result<xlarge_module_attendance::model::Allocation> {
    leave_types::allocations(&ready.manager, Some(ready.ada.actor()), Some(year))
        .await?
        .into_iter()
        .find(|row| row.leave_type == "annual")
        .ok_or_else(|| AppError::not_found("attendance.no_such_allocation"))
}

#[tokio::test]
async fn a_daily_grant_and_a_manual_retry_preserve_existing_leave() -> Result<()> {
    let ready = ready(Some("2025-11-19"), Some("1990-01-01")).await?;
    leave_types::allocate(
        &ready.manager,
        NewAllocation {
            person: ready.ada.actor().into(),
            leave_type: "annual".into(),
            year: 2026,
            days: Some(d("5")),
            hours: Some(d("3")),
            document: None,
            note: Some("Existing manual grant".into()),
        },
    )
    .await?;
    leave::set_balance(
        &ready.manager,
        Granting {
            person: ready.ada.actor().into(),
            year: 2026,
            days: d("3"),
        },
    )
    .await?;
    ready
        .handle
        .conn()
        .query(
            "CREATE leave_request:approved_before_accrual SET
                 person = type::record('app_user', $person), kind = 'annual', leave_type = 'annual',
                 from_day = '2026-11-20', to_day = '2026-11-21', days = 2dec,
                 steps = 2, state = 'approved';",
        )
        .bind(("person", ready.ada.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;

    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let system = Ctx::system(&ready.db, &Store::in_memory(), "acme").await?;
    let answer = registry
        .call(&system, "personnel.accrue_annual", json!({}))
        .await?;
    assert_eq!(answer["granted"], json!(1));
    assert_eq!(answer["already"], json!(0));

    let job = xlarge_platform::jobs::get(&ready.handle, "personnel.annual_leave")
        .await?
        .expect("the daily job");
    assert_eq!(job.action, "personnel.accrue_annual");
    assert_eq!(job.schedule, "daily");

    let balance = leave::balance(&ready.handle, ready.ada.actor(), 2026).await?;
    assert_eq!(balance.granted, d("17"));
    assert_eq!(balance.taken, d("2"));
    assert_eq!(balance.left, d("15"));
    let allocation = annual_allocation(&ready, 2026).await?;
    assert_eq!(allocation.days, d("19"));
    assert_eq!(allocation.hours, d("3"));
    assert_eq!(allocation.note.as_deref(), Some("Existing manual grant"));
    assert_eq!(allocation.version, 2);

    let grants = stored_grants(&ready.handle).await?;
    assert_eq!(grants.len(), 1);
    assert_eq!(grants[0].anniversary, "2026-11-19");
    assert_eq!(grants[0].completed_years, 1);
    assert_eq!(grants[0].age_band, "19_to_49");
    assert_eq!(grants[0].base_days, 14);
    assert_eq!(grants[0].age_minimum_days, 0);
    assert_eq!(grants[0].days, 14);
    assert_eq!(grants[0].source, "daily");
    assert_eq!(grants[0].granted_by, None);

    let retry = registry
        .call(
            &ready.manager,
            "personnel.accrue_annual",
            json!({ "person": ready.ada.actor() }),
        )
        .await?;
    assert_eq!(retry["granted"], json!(0));
    assert_eq!(retry["already"], json!(1));
    assert_eq!(stored_grants(&ready.handle).await?.len(), 1);
    assert_eq!(annual_allocation(&ready, 2026).await?.days, d("19"));
    assert_eq!(
        leave::balance(&ready.handle, ready.ada.actor(), 2026)
            .await?
            .granted,
        d("17")
    );
    Ok(())
}

#[tokio::test]
async fn overlapping_manual_runs_grant_an_anniversary_once() -> Result<()> {
    let ready = ready(Some("2025-11-19"), Some("1990-01-01")).await?;
    let (one, two) = tokio::join!(accrual::run_due(&ready.manager, due(&ready)), async {
        accrual::run_due(&ready.manager, due(&ready)).await
    });
    let one = one?;
    let two = two?;
    assert_eq!(one.granted + two.granted, 1);
    assert_eq!(one.already + two.already, 1);
    assert_eq!(stored_grants(&ready.handle).await?.len(), 1);
    assert_eq!(annual_allocation(&ready, 2026).await?.days, d("14"));
    assert_eq!(
        leave::balance(&ready.handle, ready.ada.actor(), 2026)
            .await?
            .granted,
        d("14")
    );
    let grants = stored_grants(&ready.handle).await?;
    assert_eq!(grants[0].source, "manual");
    assert_eq!(grants[0].granted_by.as_deref(), Some(ready.manager.actor()));
    Ok(())
}

#[tokio::test]
async fn previewed_catch_up_covers_missed_years_without_duplicating_them() -> Result<()> {
    let ready = ready(Some("2020-11-19"), Some("1990-01-01")).await?;
    let input = catch_up_input(&ready, "2024-11-19");
    let preview = accrual::preview_catch_up(&ready.manager, input.clone()).await?;
    assert_eq!(preview.items.len(), 3);
    assert!(
        preview
            .items
            .iter()
            .all(|row| row.state == CatchUpState::WouldGrant)
    );
    let days: Vec<u16> = preview
        .items
        .iter()
        .map(|row| row.grant.expect("a calculation").final_days)
        .collect();
    assert_eq!(days, [14, 14, 20]);
    assert!(stored_grants(&ready.handle).await?.is_empty());

    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let applied = registry
        .call(
            &ready.manager,
            "personnel.catch_up_annual",
            json!({
                "id": "personnel.annual_catch_up",
                "person": input.person.clone(),
                "firstAnniversary": input.first_anniversary.clone(),
            }),
        )
        .await?;
    assert_eq!(applied["granted"], json!(3));
    assert_eq!(applied["already"], json!(0));
    assert_eq!(applied["needsInformation"], json!([]));
    assert_eq!(annual_allocation(&ready, 2024).await?.days, d("14"));
    assert_eq!(annual_allocation(&ready, 2025).await?.days, d("14"));
    assert_eq!(annual_allocation(&ready, 2026).await?.days, d("20"));
    let grants = stored_grants(&ready.handle).await?;
    assert_eq!(grants.len(), 3);
    assert!(grants.iter().all(|row| row.source == "catch_up"));
    assert!(
        grants
            .iter()
            .all(|row| row.granted_by.as_deref() == Some(ready.manager.actor()))
    );

    let previewed_again = accrual::preview_catch_up(&ready.manager, input.clone()).await?;
    assert!(
        previewed_again
            .items
            .iter()
            .all(|row| row.state == CatchUpState::AlreadyGranted)
    );
    let repeated = accrual::catch_up(&ready.manager, input).await?;
    assert_eq!(repeated.granted, 0);
    assert_eq!(repeated.already, 3);
    assert_eq!(stored_grants(&ready.handle).await?.len(), 3);
    Ok(())
}

#[tokio::test]
async fn a_missing_birth_date_is_previewed_and_never_guessed() -> Result<()> {
    let ready = ready(Some("2025-11-19"), None).await?;
    let due = accrual::run_due(&ready.manager, due(&ready)).await?;
    assert_eq!(due.granted, 0);
    assert_eq!(due.needs_information.len(), 1);
    assert_eq!(due.needs_information[0].field, "birthDate");
    assert_eq!(
        due.needs_information[0].anniversary,
        Some(chrono::NaiveDate::from_ymd_opt(2026, 11, 19).expect("an anniversary"))
    );

    let input = catch_up_input(&ready, "2026-11-19");
    let preview = accrual::preview_catch_up(&ready.manager, input.clone()).await?;
    assert_eq!(preview.items.len(), 1);
    assert!(
        preview
            .items
            .iter()
            .all(|row| row.state == CatchUpState::NeedsBirthDate)
    );
    let applied = accrual::catch_up(&ready.manager, input).await?;
    assert_eq!(applied.granted, 0);
    assert_eq!(applied.needs_information.len(), 1);
    assert!(stored_grants(&ready.handle).await?.is_empty());
    assert_eq!(
        leave::balance(&ready.handle, ready.ada.actor(), 2026)
            .await?
            .granted,
        Decimal::ZERO
    );
    Ok(())
}

#[tokio::test]
async fn due_and_history_screens_explain_without_writing_a_preview() -> Result<()> {
    let ready = ready(Some("2020-11-19"), Some("1990-01-01")).await?;
    let people = accrual::annual_people(&ready.manager, &Page::default()).await?;
    assert_eq!(people.rows.len(), 1);
    assert_eq!(people.rows[0].id, ready.ada.actor());
    assert_eq!(people.rows[0].name, "Ada Lovelace");
    let nobody = accrual::annual_people(
        &ready.manager,
        &Page {
            query: Some("no row holds this".into()),
            ..Page::default()
        },
    )
    .await?;
    assert!(nobody.rows.is_empty());
    let due_page = accrual::annual_due(&ready.manager).await?;
    assert_eq!(due_page.rows.len(), 1);
    assert_eq!(due_page.rows[0].name, "Ada Lovelace");
    assert_eq!(due_page.rows[0].state, DueState::Due);
    assert_eq!(due_page.rows[0].base_days, Some(20));
    assert_eq!(due_page.rows[0].days, Some(20));
    assert!(stored_grants(&ready.handle).await?.is_empty());

    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let preview = registry
        .call(
            &ready.manager,
            "personnel.preview_annual_catch_up",
            json!({ "person": ready.ada.actor(), "firstAnniversary": "2024-11-19" }),
        )
        .await?;
    assert_eq!(
        preview["next"]["screen"],
        json!("screen:personnel.annual_catch_up")
    );
    let key = preview["next"]["about"]["id"]
        .as_str()
        .expect("the preview key");
    let reopened = registry
        .call(
            &ready.manager,
            "personnel.annual_catch_up",
            json!({ "id": key }),
        )
        .await?;
    assert_eq!(reopened["name"], json!("Ada Lovelace"));
    assert_eq!(reopened["firstAnniversary"], json!("2024-11-19"));
    assert_eq!(reopened["items"].as_array().map(Vec::len), Some(3));
    assert_eq!(reopened["items"][0]["days"], json!(14));
    assert!(stored_grants(&ready.handle).await?.is_empty());

    accrual::run_due(&ready.manager, due(&ready)).await?;
    assert!(accrual::annual_due(&ready.manager).await?.rows.is_empty());
    let history = accrual::annual_history(&ready.manager, &Page::default()).await?;
    assert_eq!(history.rows.len(), 1);
    assert_eq!(history.rows[0].grant.person_name, "Ada Lovelace");
    for (query, wanted) in [(" LOVE ", 1), ("MIA", 1), ("2026-11", 1), ("absent", 0)] {
        let answer = registry
            .call(
                &ready.manager,
                "personnel.annual_history",
                json!({"query": query}),
            )
            .await?;
        assert_eq!(
            answer["rows"].as_array().map(Vec::len),
            Some(wanted),
            "{query}"
        );
    }
    assert_eq!(history.rows[0].grant.base_days, 20);
    assert_eq!(history.rows[0].grant.age_band, "19_to_49");
    assert_eq!(history.rows[0].grant.age_minimum_days, 0);
    assert_eq!(history.rows[0].grant.days, 20);
    assert_eq!(history.rows[0].grant.source, "manual");
    assert_eq!(
        history.rows[0].grant.granted_by.as_deref(),
        Some(ready.manager.actor())
    );
    assert_eq!(history.rows[0].effective_days, 20);
    assert!(!history.rows[0].corrected);

    let detail = accrual::annual_detail(&ready.manager, &history.rows[0].grant.id).await?;
    assert_eq!(detail.grant.completed_years, 6);
    assert_eq!(detail.grant.person_name, "Ada Lovelace");
    assert_eq!(detail.effective_days, 20);
    assert!(detail.correction.is_none());
    Ok(())
}

#[tokio::test]
async fn a_correction_keeps_the_original_and_moves_allocation_and_balance_once() -> Result<()> {
    let ready = ready(Some("2025-11-19"), Some("1990-01-01")).await?;
    leave_types::allocate(
        &ready.manager,
        NewAllocation {
            person: ready.ada.actor().into(),
            leave_type: "annual".into(),
            year: 2026,
            days: Some(d("5")),
            hours: Some(d("3")),
            document: None,
            note: Some("Existing manual grant".into()),
        },
    )
    .await?;
    leave::set_balance(
        &ready.manager,
        Granting {
            person: ready.ada.actor().into(),
            year: 2026,
            days: d("3"),
        },
    )
    .await?;
    accrual::run_due(&ready.manager, due(&ready)).await?;
    let history = accrual::annual_history(&ready.manager, &Page::default()).await?;
    let id = history.rows[0].grant.id.clone();

    let mut registry = Registry::new();
    registry.add(actions::definitions())?;
    let corrected = registry
        .call(
            &ready.manager,
            "personnel.correct_annual",
            json!({
                "id": id.clone(),
                "days": "20",
                "reason": "The service date was corrected after review",
            }),
        )
        .await?;
    assert_eq!(corrected["fromDays"], json!(14));
    assert_eq!(corrected["days"], json!(20));
    assert_eq!(corrected["correctedBy"], json!(ready.manager.actor()));
    assert_eq!(annual_allocation(&ready, 2026).await?.days, d("25"));
    assert_eq!(
        leave::balance(&ready.handle, ready.ada.actor(), 2026)
            .await?
            .granted,
        d("23")
    );
    let detail = accrual::annual_detail(&ready.manager, &id).await?;
    assert_eq!(detail.grant.days, 14);
    assert_eq!(detail.grant.corrected_days, Some(20));
    assert_eq!(detail.effective_days, 20);
    assert_eq!(
        detail.correction.as_ref().map(|row| row.reason.as_str()),
        Some("The service date was corrected after review")
    );
    assert_eq!(stored_grants(&ready.handle).await?.len(), 1);

    let repeated = accrual::correct_annual(
        &ready.manager,
        CorrectionInput {
            id: id.clone(),
            days: 21,
            reason: "A second adjustment".into(),
        },
    )
    .await
    .expect_err("one correction per grant");
    assert_eq!(repeated.code, "attendance.accrual_corrected_already");
    let deleted = ready
        .handle
        .conn()
        .query(
            "DELETE leave_accrual_correction
             WHERE accrual = type::record('leave_accrual', [$person, '2026-11-19'])",
        )
        .bind(("person", ready.ada.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check();
    assert!(deleted.is_err());
    assert_eq!(annual_allocation(&ready, 2026).await?.days, d("25"));
    Ok(())
}

#[tokio::test]
async fn withdrawing_an_accrual_preserves_manual_leave_and_prevents_a_regrant() -> Result<()> {
    let ready = ready(Some("2025-11-19"), Some("1990-01-01")).await?;
    leave_types::allocate(
        &ready.manager,
        NewAllocation {
            person: ready.ada.actor().into(),
            leave_type: "annual".into(),
            year: 2026,
            days: Some(d("5")),
            hours: None,
            document: None,
            note: None,
        },
    )
    .await?;
    leave::set_balance(
        &ready.manager,
        Granting {
            person: ready.ada.actor().into(),
            year: 2026,
            days: d("3"),
        },
    )
    .await?;
    accrual::run_due(&ready.manager, due(&ready)).await?;
    let history = accrual::annual_history(&ready.manager, &Page::default()).await?;
    let id = history.rows[0].grant.id.clone();
    accrual::correct_annual(
        &ready.manager,
        CorrectionInput {
            id: id.clone(),
            days: 0,
            reason: "The anniversary was recorded for the wrong person".into(),
        },
    )
    .await?;
    assert_eq!(annual_allocation(&ready, 2026).await?.days, d("5"));
    assert_eq!(
        leave::balance(&ready.handle, ready.ada.actor(), 2026)
            .await?
            .granted,
        d("3")
    );
    let detail = accrual::annual_detail(&ready.manager, &id).await?;
    assert_eq!(detail.grant.days, 14);
    assert_eq!(detail.effective_days, 0);
    assert_eq!(detail.correction.map(|row| row.days), Some(0));

    let repeated = accrual::run_due(&ready.manager, due(&ready)).await?;
    assert_eq!(repeated.granted, 0);
    assert_eq!(repeated.already, 1);
    assert_eq!(stored_grants(&ready.handle).await?.len(), 1);
    assert_eq!(annual_allocation(&ready, 2026).await?.days, d("5"));
    Ok(())
}
