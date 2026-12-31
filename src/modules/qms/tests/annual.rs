//! The annual report is made, signed and frozen (spec 102, decision 3).

use std::sync::{Arc, Once, OnceLock};

use xlarge_module_esign::matrix;
use xlarge_module_esign::model::Grant;
use xlarge_module_esign::signing;
use xlarge_module_qms::annual::{self, NewReport};
use xlarge_module_qms::objectives::{self, NewObjective};
use xlarge_platform::agents::{self, Settings};
use xlarge_platform::clock::Clock;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::ids;
use xlarge_platform::second_step::{self, Key};
use xlarge_platform::tenant;

const PASSWORD: &str = "a long enough password";

fn totp_key() -> &'static Key {
    static KEY: OnceLock<Key> = OnceLock::new();
    KEY.get_or_init(Key::generate)
}

fn arm() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        agents::configure(Settings {
            sealing: Some(Arc::new(Key::generate())),
            cloud_closed: true,
            local: vec![],
            company: None,
        });
        second_step::serve(second_step::Served {
            key: || Some(totp_key()),
            everybody: || false,
            issuer: || "Yerly".into(),
        });
    });
}

struct World {
    handle: Handle,
    owner: Ctx,
}

async fn ready() -> Result<World> {
    arm();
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
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_trainings::migrate(&handle).await?;
    xlarge_module_esign::migrate(&handle).await?;
    xlarge_module_qms::migrate(&handle).await?;
    identity::create_user(
        &handle,
        NewUser {
            email: "owner@example.com".into(),
            name: "Owner".into(),
            role: Role::Owner,
            password: Some(PASSWORD.into()),
        },
    )
    .await?;
    xlarge_platform::entitlement::grant(&db, "acme", "trainings", None, None).await?;
    let grant = identity::sign_in(&handle, "owner@example.com", PASSWORD).await?;
    let owner = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;
    signing::generate(&owner).await?;
    matrix::grant(
        &owner,
        Grant {
            document_kind: "review".into(),
            meaning: "approved".into(),
            role: Some("owner".into()),
            user: None,
        },
    )
    .await?;
    let person = ids::new_id();
    handle
        .conn()
        .query(
            "CREATE type::record('employees', $id) SET name = 'Ada',
                 created_by = type::record('app_user', $by);
             CREATE training_record SET employee = type::record('employees', $id),
                 title = 'GMP', completed_on = '2026-06-01',
                 created_by = type::record('app_user', $by);",
        )
        .bind(("id", person))
        .bind(("by", owner.actor().to_string()))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    Ok(World { handle, owner })
}

fn code(err: AppError) -> String {
    err.code
}

#[tokio::test]
async fn the_annual_report_is_made_signed_and_frozen() -> Result<()> {
    let world = ready().await?;
    let made = annual::make(
        &world.owner,
        NewReport {
            year: 2026,
            password: Some(PASSWORD.into()),
            app_code: None,
        },
    )
    .await?;
    assert_eq!(made.year, 2026);
    assert_eq!(made.frozen.year, 2026);
    assert!(made.frozen.objectives.is_empty());
    assert_eq!(made.frozen.trainings_completed, 1);
    assert_eq!(made.frozen.trainings_hours, "0");
    assert_eq!(made.frozen.satisfaction.len(), 12);
    assert_eq!(made.frozen.satisfaction[0].period, "2026-01");
    assert_eq!(made.frozen.audits, 0);
    assert_eq!(made.frozen.complaints, 0);
    assert!(!made.pdf.is_empty());
    assert!(!made.signature.is_empty());

    let mut response = world
        .handle
        .conn()
        .query(
            "SELECT retention FROM type::record('attachment', $pdf);
             SELECT document_kind, meaning, digest FROM type::record('signature', $signature);",
        )
        .bind(("pdf", made.pdf.clone()))
        .bind(("signature", made.signature.clone()))
        .await
        .map_err(AppError::from)?;
    let files: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let signs: Vec<serde_json::Value> = response.take(1).map_err(AppError::from)?;
    assert_eq!(files[0]["retention"].as_str(), Some("regulated"));
    assert_eq!(signs[0]["document_kind"].as_str(), Some("review"));
    assert_eq!(signs[0]["meaning"].as_str(), Some("approved"));
    assert_eq!(signs[0]["digest"].as_str().unwrap_or("").len(), 64);

    objectives::add(
        &world.owner,
        NewObjective {
            title: "After the report".into(),
            target: "Still on time".into(),
            measure: "The same measure".into(),
        },
    )
    .await?;
    let again = annual::get(&world.owner, &made.id).await?;
    assert!(again.frozen.objectives.is_empty());
    assert_eq!(again.frozen.trainings_completed, 1);

    assert_eq!(
        code(
            annual::make(
                &world.owner,
                NewReport {
                    year: 2026,
                    password: Some(PASSWORD.into()),
                    app_code: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.report_made"
    );
    assert_eq!(
        code(
            annual::make(
                &world.owner,
                NewReport {
                    year: 1999,
                    password: Some(PASSWORD.into()),
                    app_code: None,
                },
            )
            .await
            .unwrap_err()
        ),
        "qms.bad_year"
    );
    let listed = annual::list(&world.handle).await?;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, made.id);
    Ok(())
}

#[tokio::test]
async fn late_documents_count_capas_in_the_workspace_year() -> Result<()> {
    let world = ready().await?;
    world
        .handle
        .guarded(
            "CREATE capa SET number = 'CAPA-2027-0001', title = 'Review',
                 source_kind = 'incident', source_id = 'one',
                 opened_by = type::record('app_user', $by),
                 opened_at = d'2026-12-31T21:30:00Z';",
        )
        .bind("by", world.owner.actor())
        .run()
        .await?;
    let report = annual::make(
        &world.owner,
        NewReport {
            year: 2027,
            password: Some(PASSWORD.into()),
            app_code: None,
        },
    )
    .await?;
    assert_eq!(report.frozen.capas, 1);
    Ok(())
}
