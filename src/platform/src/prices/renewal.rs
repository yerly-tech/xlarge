//! Who renews in the next few days, and by how much the published list moves
//! their month.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use super::PriceList;
use super::billing::{BILLING_FIELDS, Billing};
use super::lists::load_all;
use super::quote::quote;
use super::turned_on::TurnedOn;
use crate::db::Handle;
use crate::error::{AppError, Result};

/// A workspace whose paid period ends within the window, and what publishing
/// the current list would change its month by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Renewal {
    #[serde(rename = "workspace")]
    pub tenant: String,
    pub currency: String,
    pub from_version: Option<i64>,
    pub to_version: i64,
    pub monthly_now: i64,
    pub monthly_next: i64,
    pub difference: i64,
    pub paid_until: String,
}

/// Who renews between `today` and `today` plus `days`, inclusive. A workspace
/// with no `paid_until` is not in the window. The difference is the published
/// list's month minus the month of the version it still holds.
pub fn moving(
    lists: &[PriceList],
    rows: &[(String, Billing)],
    turned: &BTreeMap<String, Vec<TurnedOn>>,
    today: &str,
    days: i64,
    trial_days: i64,
    covered: &BTreeMap<String, BTreeSet<String>>,
) -> Result<Vec<Renewal>> {
    if days < 0 {
        return Err(AppError::new("price.bad_days"));
    }
    let end = crate::plan::add_days(today, days).ok_or_else(|| AppError::new("price.bad_days"))?;
    let mut due = Vec::new();
    for (tenant, billing) in rows {
        let Some(until) = billing.paid_until.as_deref().map(str::trim) else {
            continue;
        };
        if until.is_empty() || until < today || until > end.as_str() {
            continue;
        }
        due.push((tenant, billing, until.to_string()));
    }
    if due.is_empty() {
        return Ok(Vec::new());
    }
    let published = lists
        .iter()
        .find(|list| list.state == "published")
        .ok_or_else(|| AppError::new("price.none_published"))?;
    let mut renewals = Vec::with_capacity(due.len());
    for (tenant, billing, until) in due {
        let on = turned.get(tenant).map(Vec::as_slice).unwrap_or(&[]);
        let now = quote(lists, billing, on, today, trial_days, covered)?;
        let mut next_bill = billing.clone();
        next_bill.price_version = Some(published.version);
        next_bill.paid_until = Some(today.to_string());
        let next = quote(lists, &next_bill, on, today, trial_days, covered)?;
        renewals.push(Renewal {
            tenant: tenant.clone(),
            currency: now.currency,
            from_version: billing.price_version,
            to_version: published.version,
            monthly_now: now.monthly,
            monthly_next: next.monthly,
            difference: next.monthly.saturating_sub(now.monthly),
            paid_until: until,
        });
    }
    renewals.sort_by(|left, right| {
        (&left.paid_until, &left.tenant).cmp(&(&right.paid_until, &right.tenant))
    });
    Ok(renewals)
}

/// [`moving`] for every workspace that has billing.
pub async fn due(
    platform: &Handle,
    today: &str,
    days: i64,
    trial_days: i64,
    covered: &BTreeMap<String, BTreeSet<String>>,
) -> Result<Vec<Renewal>> {
    moving(
        &load_all(platform).await?,
        &every_billing(platform).await?,
        &every_turned_on(platform).await?,
        today,
        days,
        trial_days,
        covered,
    )
}

async fn every_billing(platform: &Handle) -> Result<Vec<(String, Billing)>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT record::id(id) AS tenant, {BILLING_FIELDS} FROM workspace_billing"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<BillingStored> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().map(BillingStored::into_pair).collect())
}

async fn every_turned_on(platform: &Handle) -> Result<BTreeMap<String, Vec<TurnedOn>>> {
    let mut response = platform
        .conn()
        .query("SELECT tenant, app, since FROM workspace_app")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<TurnedStored> = response.take(0).map_err(AppError::from)?;
    let mut by = BTreeMap::new();
    for row in rows {
        by.entry(row.tenant)
            .or_insert_with(Vec::new)
            .push(TurnedOn {
                app: row.app,
                since: row.since,
            });
    }
    Ok(by)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct BillingStored {
    tenant: String,
    apps: Vec<String>,
    bundles: Vec<String>,
    free_app: Option<String>,
    period: String,
    paid_until: Option<String>,
    price_version: Option<i64>,
    country: Option<String>,
    currency: Option<String>,
    grandfathered: bool,
}

impl BillingStored {
    fn into_pair(self) -> (String, Billing) {
        (
            self.tenant,
            Billing {
                apps: self.apps,
                bundles: self.bundles,
                free_app: self.free_app,
                period: self.period,
                paid_until: self.paid_until,
                price_version: self.price_version,
                country: self.country,
                currency: self.currency,
                grandfathered: self.grandfathered,
            },
        )
    }
}

#[derive(Debug, Deserialize, SurrealValue)]
struct TurnedStored {
    tenant: String,
    app: String,
    since: String,
}
