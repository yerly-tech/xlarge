//! The daily pass over a trial (spec 145).
//!
//! Day 23 and day 28 queue one mail each to the owner, in the workspace's
//! language, through the outbox and its limits. Day 30 sets the free plan:
//! the most-used app stays writable, and every other app becomes read-only
//! for ninety days. Day 120 switches those off. The rows stay. Running the
//! pass twice does the second time nothing.

use xlarge_platform::context::Ctx;
use xlarge_platform::db::Db;
use xlarge_platform::entitlement;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::Store;
use xlarge_platform::outgoing::{self, Outgoing};
use xlarge_platform::plan;
use xlarge_platform::tenant::{self, State, Tenant};

use crate::modules;
use crate::workspace;

/// The day, counted from the start, of the first reminder.
const WARN_FIRST: i64 = 23;
/// And of the second.
const WARN_SECOND: i64 = 28;
/// How long a left-behind app stays readable after the trial ends.
const READ_ONLY_FOR: i64 = 90;

/// One pass over every workspace that may be served. An error in one is
/// logged and the next workspace is still visited. Safe to run twice.
pub async fn pass(db: &Db, store: &Store) -> Result<()> {
    for record in tenant::list(db).await? {
        if !record.state().is_ok_and(|state| state.serves_requests()) {
            continue;
        }
        if let Err(err) = one(db, store, &record).await {
            tracing::error!(
                tenant = %record.key,
                code = %err.code,
                "the trial pass could not finish this workspace"
            );
        }
    }
    Ok(())
}

async fn one(db: &Db, store: &Store, record: &Tenant) -> Result<()> {
    let platform = db.platform().await?;
    let Some(plan) = plan::of(&platform, &record.key).await? else {
        return Ok(());
    };
    let (Some(started), Some(ends)) = (plan.trial_started.clone(), plan.trial_ends.clone()) else {
        return Ok(());
    };
    let today = db.clock().today(&record.timezone).to_string();
    let from_start = plan::days_between(&started, &today).unwrap_or(0);
    if today.as_str() < ends.as_str() {
        let left = plan::days_between(&today, &ends).unwrap_or(0).max(0);
        if from_start >= WARN_FIRST && !plan.warned_23 {
            remind(db, store, record, &plan, WARN_FIRST, left).await?;
        }
        if from_start >= WARN_SECOND && !plan.warned_28 {
            remind(db, store, record, &plan, WARN_SECOND, left).await?;
        }
    }
    if today.as_str() >= ends.as_str() && matches!(plan.plan.as_str(), "standart" | "kurumsal") {
        fall(db, record, &plan).await?;
    }
    let Some(plan) = plan::of(&platform, &record.key).await? else {
        return Ok(());
    };
    let state = tenant::get(db, &record.key).await?;
    if plan.plan == "ucretsiz" && state.state()? == State::Trial && today.as_str() >= ends.as_str()
    {
        tenant::set_state(db, &record.key, State::Active).await?;
    }
    if let Some(until) = plan.readonly_until.as_deref()
        && today.as_str() >= until
    {
        switch_off_readonly(&platform, &record.key).await?;
    }
    Ok(())
}

async fn remind(
    db: &Db,
    store: &Store,
    record: &Tenant,
    plan: &plan::WorkspacePlan,
    day: i64,
    left: i64,
) -> Result<()> {
    let ctx = Ctx::system(db, store, &record.key).await?;
    let mut response = ctx
        .handle()
        .conn()
        .query(
            "SELECT VALUE email FROM app_user
             WHERE role = 'owner' AND state = 'active'",
        )
        .await
        .map_err(AppError::from)?;
    let owners: Vec<String> = response.take(0).map_err(AppError::from)?;
    let language = plan.language.as_deref().unwrap_or("tr");
    let days = left.to_string();
    let (subject_code, body_code) = if day == WARN_FIRST {
        ("trial.mail.day23.subject", "trial.mail.day23.body")
    } else {
        ("trial.mail.day28.subject", "trial.mail.day28.body")
    };
    let subject = xlarge_platform::i18n::say(language, subject_code, &[("days", days.as_str())]);
    let body = xlarge_platform::i18n::say(language, body_code, &[("days", days.as_str())]);
    let about = format!("day-{day}");
    let mut queued = true;
    for address in owners {
        match outgoing::queue(
            &ctx,
            Outgoing {
                kind: "trial.reminder".into(),
                about: about.clone(),
                address,
                subject: subject.clone(),
                body: body.clone(),
                files: Vec::new(),
                draft: false,
                for_whom: None,
            },
        )
        .await
        {
            Ok(_) => {}
            Err(err) => {
                queued = false;
                tracing::error!(
                    tenant = %record.key,
                    code = %err.code,
                    "a trial reminder could not be queued"
                );
            }
        }
    }
    if queued {
        let platform = db.platform().await?;
        plan::mark_warned(&platform, &record.key, day).await?;
    }
    Ok(())
}

/// The trial is over. The most-used app (or the one already chosen) stays
/// writable with what it needs. Every other app becomes read-only. The plan
/// is written after the modules, so a pass that stops in between tries again.
async fn fall(db: &Db, record: &Tenant, plan: &plan::WorkspacePlan) -> Result<()> {
    let kept = match plan.kept_app.as_deref().filter(|key| !key.is_empty()) {
        Some(kept) => Some(kept.to_string()),
        None => most_used(db, &record.key).await?,
    };
    let manifests = modules::manifests()?;
    let writable = xlarge_catalog::apps::modules_for(
        "ucretsiz",
        kept.as_deref(),
        &workspace::facts(&manifests),
    )
    .map_err(|_| AppError::internal("plan.not_written"))?;
    let platform = db.platform().await?;
    let rows = entitlement::list_in(&platform, &record.key).await?;
    let readonly: Vec<String> = rows
        .iter()
        .filter(|row| {
            row.is_live()
                && !writable.contains(&row.module)
                && xlarge_catalog::apps::app_of(&row.module).is_some()
        })
        .map(|row| row.module.clone())
        .collect();
    entitlement::mark_read_only(&platform, &record.key, &readonly).await?;
    let writable: Vec<String> = writable
        .into_iter()
        .filter(|key| !entitlement::is_held_back(key))
        .collect();
    entitlement::clear_read_only_in(&platform, &record.key, &writable).await?;
    let ends = plan
        .trial_ends
        .as_deref()
        .ok_or_else(|| AppError::internal("plan.not_written"))?;
    let until = plan::add_days(ends, READ_ONLY_FOR)
        .ok_or_else(|| AppError::internal("plan.not_written"))?;
    plan::fall_to_free(&platform, &record.key, kept.as_deref(), &until).await?;
    Ok(())
}

/// The app whose records were written most during the trial. A tie is the
/// first of them in the catalog. Core writes are not an app's. A renamed
/// module's writes under its earlier key count for its app now.
async fn most_used(db: &Db, tenant: &str) -> Result<Option<String>> {
    let id = xlarge_platform::db::TenantId::parse(tenant.to_string())?;
    let handle = db.tenant(&id).await?;
    let mut response = handle
        .conn()
        .query("SELECT action FROM audit WHERE subject_kind != NONE AND before = NONE")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let mut counts: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for row in rows {
        let Some(action) = row.get("action").and_then(|value| value.as_str()) else {
            continue;
        };
        let module = entitlement::module_of(action);
        if entitlement::is_platform(module) {
            continue;
        }
        // The chain keeps an action under the key its module had then.
        let module = modules::key_now(module)?;
        let Some(app) = xlarge_catalog::apps::app_of(&module) else {
            continue;
        };
        *counts.entry(app.to_string()).or_default() += 1;
    }
    let best = counts.values().copied().max().unwrap_or(0);
    if best == 0 {
        return Ok(None);
    }
    Ok(xlarge_catalog::apps::catalog()
        .apps
        .iter()
        .find(|app| counts.get(&app.key).copied().unwrap_or(0) == best)
        .map(|app| app.key.clone()))
}

async fn switch_off_readonly(platform: &xlarge_platform::db::Handle, tenant: &str) -> Result<()> {
    let rows = entitlement::list_in(platform, tenant).await?;
    for row in rows {
        if row.is_live() && row.read_only {
            entitlement::revoke_in(platform, tenant, &row.module).await?;
        }
    }
    Ok(())
}
