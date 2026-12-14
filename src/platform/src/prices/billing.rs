//! A workspace's billing: what it holds, and the plans it came from.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use super::{Currency, owned};
use crate::db::{Db, Handle};
use crate::error::{AppError, Result};

/// One row of a workspace's billing history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BillingHistory {
    pub tenant: String,
    pub who: String,
    pub at: DateTime<Utc>,
    pub before: Option<String>,
    pub after: String,
}

/// The workspace's billing history, oldest first.
pub async fn billing_history(platform: &Handle, tenant: &str) -> Result<Vec<BillingHistory>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT tenant, who, at, before, after FROM billing_history
             WHERE tenant = $tenant ORDER BY at ASC",
        )
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// An app the catalog knows, and which edition it belongs to.
#[derive(Debug, Clone)]
pub struct AppFact {
    pub key: String,
    pub edition: String,
}

/// What a workspace pays. The record's id is the workspace's key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Billing {
    pub apps: Vec<String>,
    pub bundles: Vec<String>,
    pub free_app: Option<String>,
    pub period: String,
    pub paid_until: Option<String>,
    pub price_version: Option<i64>,
    pub country: Option<String>,
    pub currency: Option<String>,
    pub grandfathered: bool,
}

pub(super) const BILLING_FIELDS: &str = "apps, bundles, free_app, period, paid_until, price_version, \
     country, currency, grandfathered ?? false AS grandfathered";

/// The workspace's billing, or none when it has never been written.
pub async fn billing_of(platform: &Handle, tenant: &str) -> Result<Option<Billing>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {BILLING_FIELDS} FROM type::record('workspace_billing', $tenant)"
        ))
        .bind(("tenant", tenant.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// Write the billing, and a history row. `who` is the account, and later
/// the role, that asked.
pub async fn keep_billing(
    platform: &Handle,
    tenant: &str,
    billing: Billing,
    who: &str,
) -> Result<Billing> {
    let billing = checked_billing(billing)?;
    let before = billing_of(platform, tenant).await?;
    platform
        .conn()
        .query(
            "UPSERT type::record('workspace_billing', $tenant) SET
                 apps = $apps, bundles = $bundles, free_app = $free_app,
                 period = $period, paid_until = $paid_until, price_version = $price_version,
                 country = $country, currency = $currency, grandfathered = $grandfathered",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("apps", billing.apps.clone()))
        .bind(("bundles", billing.bundles.clone()))
        .bind(("free_app", billing.free_app.clone()))
        .bind(("period", billing.period.clone()))
        .bind(("paid_until", billing.paid_until.clone()))
        .bind(("price_version", billing.price_version))
        .bind(("country", billing.country.clone()))
        .bind(("currency", billing.currency.clone()))
        .bind(("grandfathered", billing.grandfathered))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let after =
        serde_json::to_string(&billing).map_err(|_| AppError::internal("price.not_written"))?;
    let before = match before {
        Some(row) => {
            Some(serde_json::to_string(&row).map_err(|_| AppError::internal("price.not_written"))?)
        }
        None => None,
    };
    platform
        .conn()
        .query(
            "CREATE billing_history SET
                 tenant = $tenant, who = $who, before = $before, after = $after",
        )
        .bind(("tenant", tenant.to_string()))
        .bind(("who", who.to_string()))
        .bind(("before", before))
        .bind(("after", after))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(billing)
}

fn checked_billing(mut billing: Billing) -> Result<Billing> {
    let period = match billing.period.trim() {
        "month" => "month",
        "quarter" => "quarter",
        "year" => "year",
        _ => return Err(AppError::new("price.bad_period")),
    };
    billing.period = period.into();
    billing.apps = tidy(&billing.apps);
    billing.bundles = tidy(&billing.bundles);
    billing.free_app = owned(billing.free_app.as_deref());
    billing.paid_until = owned(billing.paid_until.as_deref());
    billing.country = owned(billing.country.as_deref());
    billing.currency = match owned(billing.currency.as_deref()) {
        None => None,
        Some(code) => {
            let currency = Currency::from_code(&code)
                .ok_or_else(|| AppError::new("price.bad_currency").with("currency", &code))?;
            Some(currency.code().to_string())
        }
    };
    Ok(billing)
}

fn tidy(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim();
        if value.is_empty() || out.iter().any(|kept: &String| kept == value) {
            continue;
        }
        out.push(value.to_string());
    }
    out
}

/// Copy each plan that has no billing yet. Entitlements are not touched, and
/// a billing row that is already there is left as it is. Returns how many
/// rows were written. A second call writes none.
///
/// `standart` pays for every community app, `kurumsal` for every app it was
/// given, and `ucretsiz` keeps its one free app. The bought list stays unset,
/// so nothing is charged until a list is named. Seats are not copied: users
/// are unlimited.
pub async fn migrate_plans(db: &Db, apps: &[AppFact]) -> Result<usize> {
    let platform = db.platform().await?;
    let plans = plan_rows(&platform).await?;
    let already = billed_tenants(&platform).await?;
    let mut written = 0;
    for plan in plans {
        if already.contains(&plan.tenant) {
            continue;
        }
        let Some(billing) = billing_from(&plan, apps) else {
            continue;
        };
        keep_billing(&platform, &plan.tenant, billing, "migration").await?;
        written += 1;
    }
    Ok(written)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PlanBill {
    tenant: String,
    plan: String,
    paid_until: Option<String>,
    kept_app: Option<String>,
    grandfathered: bool,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct TenantOnly {
    tenant: String,
}

async fn plan_rows(platform: &Handle) -> Result<Vec<PlanBill>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT record::id(id) AS tenant, plan, paid_until, kept_app,
                    grandfathered ?? false AS grandfathered
             FROM workspace_plan",
        )
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn billed_tenants(platform: &Handle) -> Result<BTreeSet<String>> {
    let mut response = platform
        .conn()
        .query("SELECT record::id(id) AS tenant FROM workspace_billing")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TenantOnly> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(|row| row.tenant).collect())
}

fn billing_from(plan: &PlanBill, apps: &[AppFact]) -> Option<Billing> {
    let (named, free_app) = match plan.plan.as_str() {
        "standart" => (
            apps.iter()
                .filter(|app| app.edition == "community")
                .map(|app| app.key.clone())
                .collect::<Vec<_>>(),
            None,
        ),
        "kurumsal" => (apps.iter().map(|app| app.key.clone()).collect(), None),
        "ucretsiz" => (Vec::new(), owned(plan.kept_app.as_deref())),
        _ => return None,
    };
    let mut named = named;
    named.sort();
    Some(Billing {
        apps: named,
        bundles: Vec::new(),
        free_app,
        period: "month".into(),
        paid_until: owned(plan.paid_until.as_deref()),
        price_version: None,
        country: None,
        currency: None,
        grandfathered: plan.grandfathered,
    })
}
