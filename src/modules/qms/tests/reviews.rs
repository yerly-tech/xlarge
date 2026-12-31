//! A management review copies its inputs when it is drafted, and a finalised
//! one is not edited (spec 101, decision 1). Customer feedback and quality
//! objectives are spec 102, so they are absent. Complaints are counted by
//! quality through its published door.

use xlarge_module_qms::audits::{self, NewAudit};
use xlarge_module_qms::capa;
use xlarge_module_qms::model::At;
use xlarge_module_qms::reviews::{self, Decisions, NewReview, NewReviewAction};
use xlarge_module_quality::complaints;
use xlarge_module_quality::issues as quality_issues;
use xlarge_module_quality::model::{NewComplaint, NewNonconformity};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant;

struct World {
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
    let store = Store::in_memory();
    let grant = identity::sign_in(&handle, "owner@example.com", "a long enough password").await?;
    let owner = Ctx::open(&db, &store, "acme", &grant.token).await?;
    Ok(World { owner })
}

fn code(err: AppError) -> String {
    err.code
}

async fn complaint(world: &World, title: &str) -> Result<()> {
    complaints::receive(
        &world.owner,
        NewComplaint {
            partner: None,
            customer_name: Some("A walk-in customer".into()),
            title: title.into(),
            description: None,
            about: None,
            received_on: None,
        },
    )
    .await?;
    Ok(())
}

async fn capa(world: &World, title: &str) -> Result<()> {
    let source = quality_issues::open_nonconformity(
        &world.owner,
        NewNonconformity {
            title: title.into(),
            description: None,
            severity: None,
        },
    )
    .await?
    .row
    .id;
    capa::open_for(&world.owner, "nonconformity", &source).await?;
    Ok(())
}

/// The inputs stay what they were at the draft, including the two absent
/// ones, and a finalised review refuses a later decision or action.
#[tokio::test]
async fn a_finalised_review_keeps_the_inputs_it_was_drafted_with() -> Result<()> {
    let world = ready().await?;
    audits::plan(
        &world.owner,
        NewAudit {
            title: "The first audit".into(),
            planned_on: "2026-10-01".into(),
        },
    )
    .await?;
    complaint(&world, "The first complaint").await?;
    capa(&world, "The first nonconformity").await?;

    let drafted = reviews::draft(
        &world.owner,
        NewReview {
            title: "Third quarter".into(),
            held_on: "2026-10-20".into(),
        },
    )
    .await?;
    assert_eq!(drafted.row.number, "MR-2026-0001");
    assert!(drafted.draft);
    assert_eq!(drafted.inputs.audits_open, 1);
    assert_eq!(drafted.inputs.audits_closed, 0);
    assert_eq!(drafted.inputs.findings_open, 0);
    assert_eq!(drafted.inputs.capas_open, 1);
    assert_eq!(drafted.inputs.capas_closed, 0);
    assert_eq!(drafted.inputs.complaints_open, 1);
    assert_eq!(drafted.inputs.complaints_closed, 0);
    assert!(drafted.inputs.customer_feedback.is_none());
    assert!(drafted.inputs.objectives.is_none());

    audits::plan(
        &world.owner,
        NewAudit {
            title: "A later audit".into(),
            planned_on: "2026-11-01".into(),
        },
    )
    .await?;
    complaint(&world, "A later complaint").await?;
    capa(&world, "A later nonconformity").await?;
    let same = reviews::get(&world.owner, &drafted.row.id).await?;
    assert_eq!(same.inputs.audits_open, 1);
    assert_eq!(same.inputs.capas_open, 1);
    assert_eq!(same.inputs.complaints_open, 1);
    assert!(same.inputs.customer_feedback.is_none());
    assert!(same.inputs.objectives.is_none());

    let decided = reviews::write_decisions(
        &world.owner,
        Decisions {
            id: drafted.row.id.clone(),
            version: same.row.version,
            decisions: "Train the auditors before the next quarter.".into(),
        },
    )
    .await?;
    assert_eq!(
        decided.row.decisions.as_deref(),
        Some("Train the auditors before the next quarter.")
    );
    let with_action = reviews::add_action(
        &world.owner,
        NewReviewAction {
            id: drafted.row.id.clone(),
            version: decided.row.version,
            what: "Publish the minutes.".into(),
        },
    )
    .await?;
    assert_eq!(with_action.actions.len(), 1);
    assert_eq!(with_action.inputs.complaints_open, 1);

    let finalised = reviews::finalise(
        &world.owner,
        At {
            id: with_action.row.id.clone(),
            version: with_action.row.version,
        },
    )
    .await?;
    assert_eq!(finalised.row.state, "final");
    assert!(!finalised.draft);
    assert!(finalised.row.finalised_at.is_some());
    assert_eq!(finalised.inputs.audits_open, 1);
    assert_eq!(finalised.inputs.capas_open, 1);
    assert_eq!(finalised.inputs.complaints_open, 1);
    assert!(finalised.inputs.customer_feedback.is_none());
    assert!(finalised.inputs.objectives.is_none());
    assert_eq!(
        code(
            reviews::write_decisions(
                &world.owner,
                Decisions {
                    id: finalised.row.id.clone(),
                    version: finalised.row.version,
                    decisions: "A decision after the close.".into(),
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.review_final"
    );
    assert_eq!(
        code(
            reviews::add_action(
                &world.owner,
                NewReviewAction {
                    id: finalised.row.id.clone(),
                    version: finalised.row.version,
                    what: "An action after the close.".into(),
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.review_final"
    );
    let kept = reviews::get(&world.owner, &finalised.row.id).await?;
    assert_eq!(
        kept.row.decisions.as_deref(),
        Some("Train the auditors before the next quarter.")
    );
    assert_eq!(kept.actions.len(), 1);
    assert_eq!(kept.actions[0].what, "Publish the minutes.");
    assert_eq!(kept.inputs.complaints_open, 1);
    Ok(())
}

#[tokio::test]
async fn late_documents_date_reviews() -> Result<()> {
    let world = ready().await?;
    let item = reviews::draft(
        &world.owner,
        NewReview {
            title: "December".into(),
            held_on: "2025-12-31".into(),
        },
    )
    .await?;
    assert_eq!(item.row.number, "MR-2025-0001");
    Ok(())
}

#[tokio::test]
async fn late_documents_date_audits() -> Result<()> {
    let world = ready().await?;
    let item = audits::plan(
        &world.owner,
        NewAudit {
            title: "December".into(),
            planned_on: "2025-12-31".into(),
        },
    )
    .await?;
    assert_eq!(item.row.number, "AUD-2025-0001");
    Ok(())
}
