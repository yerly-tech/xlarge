//! A workspace at identity schema 115 taking 116, which added the row every
//! owner who stops being one writes, and who else could have lent an approval
//! authority. The file is the one that shipped.

use xlarge_platform::db::{Db, Handle, TenantId};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::{self, NewUser, Role};
use xlarge_platform::tenant::{self, NewTenant};
use xlarge_platform::{delegation, schema};

const TENANT_SCHEMA_V115: &str = include_str!("fixtures/tenant-schema-v115.surql");
const OWNERS: [&str; 2] = ["one@example.com", "two@example.com"];

async fn at_115() -> Result<(Db, Handle)> {
    let db = Db::in_memory().await?;
    tenant::create(
        &db,
        NewTenant {
            key: "acme".into(),
            name: "Acme".into(),
            timezone: None,
            base_currency: None,
            state: None,
        },
    )
    .await?;
    let handle = db.tenant(&TenantId::parse("acme")?).await?;
    assert!(schema::apply(&handle, "identity", 115, TENANT_SCHEMA_V115).await?);
    for (email, role) in [
        (OWNERS[0], Role::Owner),
        (OWNERS[1], Role::Owner),
        ("lender@example.com", Role::Operator),
    ] {
        identity::create_user(
            &handle,
            NewUser {
                email: email.into(),
                name: email.into(),
                role,
                password: Some("a long enough password".into()),
            },
        )
        .await?;
    }
    handle
        .guarded(
            "CREATE approval_delegation:old SET
                 lender = (SELECT VALUE id FROM ONLY app_user
                     WHERE email = 'lender@example.com' LIMIT 1),
                 delegate = (SELECT VALUE id FROM ONLY app_user
                     WHERE email = 'one@example.com' LIMIT 1),
                 starts_on = '2026-12-01', ends_on = '2099-01-01',
                 starts_at = d'2026-12-01T00:00:00Z', ends_at = d'2099-01-01T00:00:00Z',
                 reason = 'On leave';",
        )
        .run()
        .await?;
    Ok((db, handle))
}

async fn owners(handle: &Handle) -> Result<i64> {
    let mut found = handle
        .conn()
        .query("RETURN count(SELECT id FROM app_user WHERE role = 'owner' AND state = 'active')")
        .await
        .map_err(AppError::from)?;
    let count: Option<i64> = found.take(0).map_err(AppError::from)?;
    Ok(count.unwrap_or_default())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn a_workspace_at_115_keeps_an_owner_and_what_was_lent_before() -> Result<()> {
    let (_db, handle) = at_115().await?;
    assert!(identity::migrate(&handle).await?);
    // Definitions are live before the background index build publishes the version.
    crate::index_build::recorded(&handle, "identity", identity::SCHEMA_VERSION).await?;
    assert_eq!(
        schema::current_version(&handle, "identity").await?,
        Some(identity::SCHEMA_VERSION)
    );
    assert!(!identity::migrate(&handle).await?, "it is finished");

    // A row from before says nothing of who else lent it: it is its lender's.
    identity::set_role(&handle, "lender@example.com", Role::Manager).await?;
    assert!(delegation::get(&handle, "old").await?.running);

    for _ in 0..6 {
        let (one, two) = tokio::join!(
            identity::set_role(&handle, OWNERS[0], Role::Manager),
            identity::set_role(&handle, OWNERS[1], Role::Manager)
        );
        let refused = match (one, two) {
            (Ok(_), Err(err)) | (Err(err), Ok(_)) => err,
            pair => panic!("exactly one leaves: {pair:?}"),
        };
        assert_eq!(refused.code, "identity.last_owner");
        assert_eq!(owners(&handle).await?, 1);
        for email in OWNERS {
            identity::set_role(&handle, email, Role::Owner).await?;
        }
    }
    Ok(())
}
