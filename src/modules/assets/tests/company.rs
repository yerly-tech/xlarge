//! An asset belongs to one company (spec 189). A person in one company does
//! not read or change another's, and a row written before the field still
//! reads as `company:the`.

use rust_decimal::Decimal;
use xlarge_module_assets::model::{AssetFilter, NewAsset};
use xlarge_module_assets::{published, register};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Db, TenantId};
use xlarge_platform::error::Result;
use xlarge_platform::files::Store;
use xlarge_platform::identity::{self, NewUser, Role};

async fn workspace() -> Result<(Db, xlarge_platform::db::Handle)> {
    let db = xlarge_platform::db::Db::in_memory().await?;
    xlarge_platform::tenant::create(
        &db,
        xlarge_platform::tenant::NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    for module in ["assets", "employees", "departments", "partners"] {
        xlarge_platform::entitlement::grant(&db, "acme", module, None, None).await?;
    }
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    identity::migrate(&handle).await?;
    xlarge_module_partners::migrate(&handle).await?;
    xlarge_module_departments::migrate(&handle).await?;
    xlarge_module_employees::migrate(&handle).await?;
    xlarge_module_assets::migrate(&handle).await?;
    xlarge_module_assets::seed(&handle).await?;
    Ok((db, handle))
}

async fn person(db: &Db, handle: &xlarge_platform::db::Handle, email: &str) -> Result<Ctx> {
    identity::create_user(
        handle,
        NewUser {
            email: email.into(),
            name: email.split('@').next().unwrap_or(email).into(),
            role: Role::Manager,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    let grant = identity::sign_in(handle, email, "a long enough password").await?;
    Ctx::open(db, &Store::in_memory(), "acme", &grant.token).await
}

fn laptop(code: &str) -> NewAsset {
    NewAsset {
        code: code.into(),
        name: "Laptop".into(),
        category: "computers".into(),
        acquired_on: "2026-08-20".into(),
        first_month: None,
        cost: Decimal::from_str_exact("12000.00").expect("a decimal"),
        salvage: None,
        life_months: 36,
        note: None,
    }
}

#[tokio::test]
async fn a_person_in_one_company_does_not_see_anothers_asset() -> Result<()> {
    let (db, handle) = workspace().await?;
    let north = person(&db, &handle, "mia@north.example").await?;
    let kept = register::create(&north, laptop("DB-001")).await?;
    handle
        .conn()
        .query(
            "CREATE type::record('company', 'south') SET
                 name = 'South', tax_number = '1234567890'",
        )
        .await?
        .check()?;
    let south_user = identity::create_user(
        &handle,
        NewUser {
            email: "ada@south.example".into(),
            name: "Ada".into(),
            role: Role::Staff,
            password: Some("a long enough password".into()),
        },
    )
    .await?;
    identity::add_company_member(&handle, "south", &south_user.id).await?;
    let grant = identity::sign_in(&handle, "ada@south.example", "a long enough password").await?;
    let south = Ctx::open(&db, &Store::in_memory(), "acme", &grant.token).await?;

    let hidden = register::asset(&south, &kept.listed.row.id).await;
    assert!(hidden.is_err(), "south does not open north's asset");
    let listed = register::list(&south, AssetFilter::default()).await?;
    assert!(
        listed.rows.iter().all(|row| row.row.code != "DB-001"),
        "south's register has none of north's assets"
    );
    let same_code = register::create(&south, laptop("DB-001")).await?;
    assert_ne!(same_code.listed.row.id, kept.listed.row.id);
    let north_again = register::list(&north, AssetFilter::default()).await?;
    let north_codes: Vec<&str> = north_again
        .rows
        .iter()
        .map(|row| row.row.code.as_str())
        .collect();
    assert_eq!(north_codes, vec!["DB-001"]);
    assert_eq!(north_again.rows[0].row.id, kept.listed.row.id);
    assert!(
        published::by_code(south.handle(), "DB-001")
            .await?
            .is_some_and(|found| found.id == same_code.listed.row.id)
    );
    assert!(
        published::by_id(south.handle(), &kept.listed.row.id)
            .await?
            .is_none()
    );
    Ok(())
}

#[tokio::test]
async fn an_asset_from_before_the_field_still_reads() -> Result<()> {
    let (db, handle) = workspace().await?;
    let north = person(&db, &handle, "mia@north.example").await?;
    handle
        .conn()
        .query("REMOVE FIELD IF EXISTS company ON fixed_asset")
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "LET $owner = (SELECT VALUE id FROM app_user ORDER BY id LIMIT 1)[0];
             CREATE fixed_asset:old SET code = 'OLD-1', name = 'Before companies',
                 category = asset_category:computers, acquired_on = '2026-08-20',
                 cost = 1000dec, life_months = 12, created_by = $owner;",
        )
        .await?
        .check()?;
    handle
        .conn()
        .query(
            "DEFINE FIELD OVERWRITE company ON fixed_asset TYPE record<company>
                 DEFAULT type::record('company', 'the')
                 VALUE $before.company ?? $value ?? type::record('company', 'the');",
        )
        .await?
        .check()?;
    let found = register::asset(&north, "old").await?;
    assert_eq!(found.listed.row.code, "OLD-1");
    assert_eq!(found.listed.row.name, "Before companies");
    xlarge_module_assets::migrate(&handle).await?;
    let again = register::asset(&north, "old").await?;
    assert_eq!(again.listed.row.name, "Before companies");
    Ok(())
}
