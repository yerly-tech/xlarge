//! Surveys, a trend that is read, and one rating per report (spec 102).
//!
//! Whose report it is, is answered here by a stand-in for a vertical that
//! answers `qms.owner_of_report` (spec 207 step 3.C). Before the stand-in is
//! wired, as in the community server, no report can be rated. A real
//! vertical's answer is that vertical's own test.

use std::collections::BTreeMap;
use std::sync::Mutex;

use xlarge_module_partners::model::{Kind, NewPartner};
use xlarge_module_qms::satisfaction::{self, NewAnswer, NewRating, NewSurvey, OWNER_OF_REPORT};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::readings_sink::Answer;
use xlarge_platform::{ids, lookup, tenant};

/// The reports the stand-in knows, and whose each is.
static OWNERS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// `{ id }` → the customer the report is for, or null.
fn owner_of_report(_: &Handle, question: serde_json::Value) -> Answer<'_, serde_json::Value> {
    Box::pin(async move {
        let id = lookup::field(&question, "id")?;
        let owner = OWNERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .cloned();
        lookup::reply(owner)
    })
}

struct World {
    db: Db,
    handle: Handle,
    owner: Ctx,
}

async fn ready() -> Result<World> {
    let db = Db::in_memory()
        .await?
        .with_clock(Clock::fixed("2026-09-30T09:00:00Z").expect("an instant"));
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
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_quality::migrate(&handle).await?;
    xlarge_module_qms::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    Ok(World { db, handle, owner })
}

fn code(err: AppError) -> String {
    err.code
}

async fn customer(handle: &Handle, code: &str, name: &str) -> Result<String> {
    let made = xlarge_module_partners::actions::create(
        handle,
        NewPartner {
            code: Some(code.into()),
            name: name.into(),
            kind: Kind::Customer,
            tax_number: None,
            email: None,
            phone: None,
            address: None,
            city: None,
            district: None,
            first_name: None,
            family_name: None,
            street: None,
            street_number: None,
            unit: None,
            zip: None,
            country: None,
            province: None,
            gln: None,
            leitweg_id: None,
            endpoint_scheme: None,
            endpoint_id: None,
            latitude: None,
            longitude: None,
            parent: None,
            relation: None,
        },
    )
    .await?;
    Ok(made.id)
}

/// A report the stand-in says is this customer's, which is what a rating
/// checks.
fn report(partner: &str) -> String {
    let id = ids::new_id();
    OWNERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.clone(), partner.to_string());
    id
}

async fn portal(world: &World, partner: &str) -> Result<Ctx> {
    let (token, _) = identity::open_portal_session(&world.handle, partner).await?;
    Ctx::open(&world.db, &Store::in_memory(), "acme", &token).await
}

#[tokio::test]
async fn the_trend_is_read_by_month_and_a_customer_rates_only_their_own_report() -> Result<()> {
    let world = ready().await?;
    let september = satisfaction::add(
        &world.owner,
        NewSurvey {
            title: "September".into(),
            asked_on: "2026-09-15".into(),
        },
    )
    .await?;
    satisfaction::answer(
        &world.owner,
        NewAnswer {
            id: september.row.id.clone(),
            score: 4,
            note: None,
        },
    )
    .await?;
    let august = satisfaction::add(
        &world.owner,
        NewSurvey {
            title: "August".into(),
            asked_on: "2026-08-02".into(),
        },
    )
    .await?;
    satisfaction::answer(
        &world.owner,
        NewAnswer {
            id: august.row.id.clone(),
            score: 2,
            note: None,
        },
    )
    .await?;
    satisfaction::answer(
        &world.owner,
        NewAnswer {
            id: august.row.id,
            score: 4,
            note: Some("Better".into()),
        },
    )
    .await?;
    let old = satisfaction::add(
        &world.owner,
        NewSurvey {
            title: "Last January".into(),
            asked_on: "2025-01-10".into(),
        },
    )
    .await?;
    satisfaction::answer(
        &world.owner,
        NewAnswer {
            id: old.row.id,
            score: 1,
            note: None,
        },
    )
    .await?;
    assert_eq!(
        code(
            satisfaction::answer(
                &world.owner,
                NewAnswer {
                    id: september.row.id.clone(),
                    score: 6,
                    note: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.bad_mark"
    );

    let trend = satisfaction::trend(&world.owner).await?;
    assert_eq!(trend.months.len(), 12);
    assert_eq!(trend.months[0].period, "2025-10");
    assert_eq!(trend.months[11].period, "2026-09");
    assert_eq!(trend.months[0].count, 0);
    assert!(trend.months[0].average.is_none());
    let august_month = trend
        .months
        .iter()
        .find(|month| month.period == "2026-08")
        .expect("August");
    assert_eq!(august_month.count, 2);
    assert_eq!(august_month.average.as_deref(), Some("3.0"));
    let september_month = trend
        .months
        .iter()
        .find(|month| month.period == "2026-09")
        .expect("September");
    assert_eq!(september_month.count, 1);
    assert_eq!(september_month.average.as_deref(), Some("4.0"));
    assert!(trend.months.iter().all(|month| month.period != "2025-01"));

    let acme = customer(&world.handle, "ACME", "Acme Mills").await?;
    let other = customer(&world.handle, "OTHER", "Other Mills").await?;
    let theirs = report(&acme);
    let not_theirs = report(&other);

    // A build that answers no `qms.owner_of_report`, as the community server
    // does, has no report to rate, even one a vertical would say is theirs.
    assert!(!lookup::answered(OWNER_OF_REPORT));
    let without = portal(&world, &acme).await?;
    assert_eq!(
        code(
            satisfaction::rate(
                &without,
                NewRating {
                    id: theirs.clone(),
                    score: 5,
                    note: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.not_your_report"
    );

    lookup::answer(OWNER_OF_REPORT, owner_of_report);
    let visitor = portal(&world, &acme).await?;
    let stranger = portal(&world, &other).await?;
    assert_eq!(
        code(
            satisfaction::rate(
                &visitor,
                NewRating {
                    id: ids::new_id(),
                    score: 5,
                    note: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.not_your_report",
        "a report the vertical does not know"
    );

    assert_eq!(
        code(
            satisfaction::rate(
                &world.owner,
                NewRating {
                    id: theirs.clone(),
                    score: 5,
                    note: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.not_your_report"
    );
    assert_eq!(
        code(
            satisfaction::rate(
                &stranger,
                NewRating {
                    id: theirs.clone(),
                    score: 5,
                    note: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.not_your_report"
    );
    let rated = satisfaction::rate(
        &visitor,
        NewRating {
            id: theirs.clone(),
            score: 5,
            note: Some("Clear".into()),
        },
    )
    .await?;
    assert_eq!(rated.customer, acme);
    assert_eq!(rated.report, theirs);
    assert_eq!(rated.score, 5);
    assert_eq!(rated.rated_on, "2026-09-30");
    assert_eq!(
        code(
            satisfaction::rate(
                &visitor,
                NewRating {
                    id: theirs,
                    score: 4,
                    note: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.already_rated"
    );
    let own = satisfaction::rate(
        &stranger,
        NewRating {
            id: not_theirs,
            score: 3,
            note: None,
        },
    )
    .await?;
    assert_eq!(own.score, 3);
    Ok(())
}
