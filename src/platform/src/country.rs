//! The country package a workspace chose (spec 186).
//!
//! The row lives in the workspace database, so a seed can see it. The
//! platform record carries the same id, so a takeout of the registry does
//! too. No row means the country was never chosen, and the old seeds still
//! run. `tr` is the only package this build stores. `de` is refused: Germany
//! is not data until somebody asks.

use crate::context::Ctx;
use crate::db::Handle;
use crate::error::{AppError, Result};
use crate::identity::COUNTRY_VERSION;

/// The only package this build loads.
pub const PACKAGE: &str = "tr";

/// `tr`, after trimming and lowercasing. Anything else is `country.unknown`,
/// including an empty id and `de`.
pub fn accept(id: &str) -> Result<String> {
    let id = id.trim().to_ascii_lowercase();
    if id == PACKAGE {
        Ok(id)
    } else {
        Err(AppError::new("country.unknown")
            .with("country", id)
            .on_field("country"))
    }
}

/// The package this workspace chose, if it chose one.
///
/// A database whose identity schema is older than [`COUNTRY_VERSION`], or
/// that has no schema yet, is treated as having chosen nothing, so a test
/// that never migrates identity keeps the old seeds.
pub async fn chosen(handle: &Handle) -> Result<Option<String>> {
    let version = crate::schema::definitions_version(handle, "identity").await?;
    if version.is_none_or(|version| version < COUNTRY_VERSION) {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query("SELECT VALUE package FROM workspace_country ORDER BY id LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Remember the package on the workspace and on the platform record.
///
/// Both writes live here. A module may not open the platform database
/// itself, and the country on the registry is the platform's record.
/// An id this build does not load is refused before either write.
/// The registry write is a version check, tried again when the version
/// moved. The two databases cannot share one transaction, so a refusal
/// that sticks removes a choice this call has just written.
pub async fn choose(ctx: &Ctx, id: &str) -> Result<String> {
    commit_choice(ctx.db(), ctx.handle(), ctx.tenant().as_str(), id).await
}

/// Mark a workspace that already exists and has no country as `tr`.
///
/// The package follows the country, so a book kept in another currency is
/// marked the same way. The mark writes the choice and nothing else: it
/// does not load the chart, the rates or a fiscal position, and it does
/// not rename or remove an account. A workspace that already chose, or
/// whose identity schema is older than the choice, is left alone.
pub async fn mark_existing(db: &crate::db::Db, handle: &Handle, key: &str) -> Result<bool> {
    let record = crate::tenant::get(db, key).await?;
    if record.country.is_some() {
        return Ok(false);
    }
    let version = crate::schema::definitions_version(handle, "identity").await?;
    if version.is_none_or(|version| version < COUNTRY_VERSION) {
        return Ok(false);
    }
    commit_choice(db, handle, key, PACKAGE).await?;
    Ok(true)
}

/// Write the package on the workspace, then on the registry.
///
/// When the registry write still refuses, a choice this call has just
/// written is removed, so the screen does not show a package the registry
/// does not hold. A choice that was already stored is left.
pub async fn commit_choice(
    db: &crate::db::Db,
    handle: &Handle,
    key: &str,
    id: &str,
) -> Result<String> {
    let fresh = chosen(handle).await?.is_none();
    let package = remember(handle, id).await?;
    let platform = db.platform().await?;
    match crate::tenant::set_country(&platform, key, &package).await {
        Ok(_) => Ok(package),
        Err(err) => {
            if registry_holds(db, key, &package).await? {
                return Ok(package);
            }
            if fresh {
                clear_choice(handle).await?;
            }
            Err(err)
        }
    }
}

async fn registry_holds(db: &crate::db::Db, key: &str, package: &str) -> Result<bool> {
    match crate::tenant::get(db, key).await {
        Ok(tenant) => Ok(tenant.country.as_deref() == Some(package)),
        Err(err) if err.code == "tenant.not_found" => Ok(false),
        Err(err) => Err(err),
    }
}

async fn clear_choice(handle: &Handle) -> Result<()> {
    handle
        .guarded("DELETE type::record('workspace_country', 'chosen')")
        .run()
        .await?;
    Ok(())
}

/// Remember the package on the workspace. An id this build does not load
/// is refused before the write.
pub async fn remember(handle: &Handle, id: &str) -> Result<String> {
    let package = accept(id)?;
    handle
        .guarded("UPSERT type::record('workspace_country', 'chosen') SET package = $package")
        .bind("package", package.clone())
        .run()
        .await?;
    Ok(package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tr_is_a_package() {
        assert_eq!(accept("tr").expect("tr"), "tr");
        assert_eq!(accept("TR").expect("TR"), "tr");
        assert_eq!(accept(" tr ").expect("padded"), "tr");
        for id in ["", "de", "DE", "us", "tr-extra"] {
            let err = accept(id).expect_err(id);
            assert_eq!(err.code, "country.unknown", "{id}");
            assert_eq!(err.field.as_deref(), Some("country"));
        }
    }

    async fn workspace(key: &str) -> Result<(crate::db::Db, crate::context::Ctx)> {
        let db = crate::db::Db::in_memory().await?;
        crate::tenant::create(
            &db,
            crate::tenant::NewTenant {
                key: key.into(),
                name: key.into(),
                timezone: None,
                base_currency: None,
                state: None,
            },
        )
        .await?;
        let handle = db.tenant(&crate::db::TenantId::parse(key)?).await?;
        crate::identity::migrate(&handle).await?;
        let ctx = crate::context::Ctx::system(&db, &crate::files::Store::in_memory(), key).await?;
        Ok((db, ctx))
    }

    /// One attempt misses the version. The next read stores `tr` on both
    /// sides. The screen and the registry do not end apart.
    #[tokio::test]
    async fn a_stale_registry_write_is_tried_again() -> Result<()> {
        let (db, ctx) = workspace("acme").await?;
        assert_eq!(
            crate::tenant::with_forced_stale_country_writes(1, choose(&ctx, "tr")).await?,
            "tr"
        );
        assert_eq!(chosen(ctx.handle()).await?.as_deref(), Some("tr"));
        assert_eq!(
            crate::tenant::get(&db, "acme").await?.country.as_deref(),
            Some("tr")
        );
        Ok(())
    }

    /// Every attempt misses. The workspace choice this call wrote is
    /// removed, and the registry stays empty.
    #[tokio::test]
    async fn a_registry_write_that_keeps_missing_leaves_both_sides_empty() -> Result<()> {
        let (db, ctx) = workspace("late").await?;
        let err = crate::tenant::with_forced_stale_country_writes(8, choose(&ctx, "tr"))
            .await
            .expect_err("still stale");
        assert_eq!(err.code, "tenant.stale");
        assert_eq!(chosen(ctx.handle()).await?, None);
        assert_eq!(crate::tenant::get(&db, "late").await?.country, None);
        Ok(())
    }
}
