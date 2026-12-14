//! The day a workspace first turned each app on, which the trial counts from.

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::Handle;
use crate::error::{AppError, Result};

/// The day an app was first turned on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
pub struct TurnedOn {
    pub app: String,
    pub since: String,
}

/// Remember the first day `app` was turned on. Turning it on again does not
/// move that day. Returns the day that is kept.
pub async fn note_app(platform: &Handle, tenant: &str, app: &str, since: &str) -> Result<String> {
    if let Some(kept) = first_day(platform, tenant, app).await? {
        return Ok(kept);
    }
    let written = platform
        .conn()
        .query("CREATE workspace_app SET tenant = $tenant, app = $app, since = $since")
        .bind(("tenant", tenant.to_string()))
        .bind(("app", app.to_string()))
        .bind(("since", since.to_string()))
        .await
        .and_then(|response| response.check());
    if written.is_err()
        && let Some(kept) = first_day(platform, tenant, app).await?
    {
        return Ok(kept);
    }
    written.map_err(AppError::from)?;
    Ok(since.to_string())
}

async fn first_day(platform: &Handle, tenant: &str, app: &str) -> Result<Option<String>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT since FROM workspace_app
             WHERE tenant = $tenant AND app = $app LIMIT 1",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("app", app.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TurnedOnSince> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().map(|row| row.since))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct TurnedOnSince {
    since: String,
}

/// Every app this workspace has turned on, and the day it first did.
pub async fn turned_on(platform: &Handle, tenant: &str) -> Result<Vec<TurnedOn>> {
    let mut response = platform
        .conn()
        .query("SELECT app, since FROM workspace_app WHERE tenant = $tenant ORDER BY app ASC")
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}
