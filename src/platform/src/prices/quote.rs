use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::billing::Billing;
use super::lists::{LABORATORY_PRO, LABORATORY_STANDARD, find};
use super::turned_on::TurnedOn;
use super::{Currency, PriceList, QUARTER_TENTHS, YEAR_TENTHS, blank, prepaid, prepaid_minor};
use crate::error::{AppError, Result};

/// One line of a quote. `amount` is that line's own month, before the cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuoteLine {
    pub kind: String,
    pub app: Option<String>,
    pub bundle: Option<String>,
    pub amount: i64,
    pub outside_cap: bool,
}

/// What the workspace would pay. `ordinary` is the ordinary apps after the
/// cap. `monthly` is that plus what sits outside the cap. `period_total` is
/// the prepaid period: a month as-is, a quarter at 2.5 months, a year at 9.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub version: Option<i64>,
    pub currency: String,
    pub ordinary_before_cap: i64,
    pub ordinary: i64,
    pub outside: i64,
    pub cap: i64,
    pub monthly: i64,
    pub period_total: i64,
    pub lines: Vec<QuoteLine>,
}

/// The month, and the period, for this billing.
///
/// `covered_by` says which apps a bundle already includes, so those apps are
/// not priced again. An app is free for `trial_days` from the day it was
/// turned on (`today` is still free while it is before that day plus the
/// days). The free app is free after that too. An app with no turned-on day
/// is priced. The cap binds the ordinary sum, then the outside lines are
/// added, then the period is derived from that month. Nothing else changes
/// a price.
pub fn quote(
    lists: &[PriceList],
    billing: &Billing,
    turned: &[TurnedOn],
    today: &str,
    trial_days: i64,
    covered_by: &BTreeMap<String, BTreeSet<String>>,
) -> Result<Quote> {
    let currency = currency_of(billing);
    let Some(version) = version_for(lists, billing, today)? else {
        return Ok(zero(currency));
    };
    let list = find(lists, version).ok_or_else(|| AppError::internal("price.not_written"))?;
    let mut covered = BTreeSet::new();
    for bundle in &billing.bundles {
        if list
            .lines
            .iter()
            .any(|line| line.bundle.as_deref() == Some(bundle))
            && let Some(apps) = covered_by.get(bundle)
        {
            covered.extend(apps.iter().cloned());
        }
    }
    let mut lines = Vec::new();
    let mut ordinary_before = 0;
    let mut outside = 0;
    for app in &billing.apps {
        if billing.free_app.as_deref() == Some(app) {
            lines.push(QuoteLine {
                kind: "free".into(),
                app: Some(app.clone()),
                bundle: None,
                amount: 0,
                outside_cap: false,
            });
            continue;
        }
        if covered.contains(app) {
            continue;
        }
        let on = turned.iter().find(|row| row.app == *app);
        if on.is_some_and(|row| in_trial(&row.since, today, trial_days)) {
            lines.push(QuoteLine {
                kind: "trial".into(),
                app: Some(app.clone()),
                bundle: None,
                amount: 0,
                outside_cap: false,
            });
            continue;
        }
        let priced = list
            .lines
            .iter()
            .find(|line| line.app.as_deref() == Some(app));
        let amount = priced.map(|line| line.amount(currency)).unwrap_or(0);
        let outside_cap = priced.is_some_and(|line| line.outside_cap);
        if outside_cap {
            outside += amount;
        } else {
            ordinary_before += amount;
        }
        lines.push(QuoteLine {
            kind: "priced".into(),
            app: Some(app.clone()),
            bundle: None,
            amount,
            outside_cap,
        });
    }
    for bundle in &billing.bundles {
        let Some(priced) = list
            .lines
            .iter()
            .find(|line| line.bundle.as_deref() == Some(bundle))
        else {
            continue;
        };
        let amount = priced.amount(currency);
        if priced.outside_cap {
            outside += amount;
        } else {
            ordinary_before += amount;
        }
        lines.push(QuoteLine {
            kind: "bundle".into(),
            app: None,
            bundle: Some(bundle.clone()),
            amount,
            outside_cap: priced.outside_cap,
        });
    }
    let cap = list.cap(currency);
    let ordinary = ordinary_before.min(cap);
    let monthly = ordinary + outside;
    let mut quoted = Quote {
        version: Some(list.version),
        currency: currency.code().into(),
        ordinary_before_cap: ordinary_before,
        ordinary,
        outside,
        cap,
        monthly,
        period_total: monthly,
        lines,
    };
    quoted.period_total = match billing.period.as_str() {
        "quarter" => quoted.prepaid(QUARTER_TENTHS),
        "year" => quoted.prepaid(YEAR_TENTHS),
        _ => monthly,
    };
    Ok(quoted)
}

fn zero(currency: Currency) -> Quote {
    Quote {
        version: None,
        currency: currency.code().into(),
        ordinary_before_cap: 0,
        ordinary: 0,
        outside: 0,
        cap: 0,
        monthly: 0,
        period_total: 0,
        lines: Vec::new(),
    }
}

/// The published month of these apps, and of the set after the cap.
///
/// Nothing is in its trial days and nothing is the free app: this is the
/// list price the try form shows before a workspace exists (spec 173). The
/// cap is [`quote`]'s, so the form and the subscription screen cannot each
/// invent one. An app named twice counts once. A price is not an input.
pub fn shown_month(list: &PriceList, currency: Currency, apps: &[String]) -> Result<Quote> {
    let mut unique = Vec::new();
    for app in apps {
        let trimmed = app.trim();
        if trimmed.is_empty() || unique.iter().any(|known: &String| known == trimmed) {
            continue;
        }
        unique.push(trimmed.to_string());
    }
    let billing = Billing {
        apps: unique,
        bundles: Vec::new(),
        free_app: None,
        period: "month".into(),
        // Far enough that this list's version is the one that applies.
        paid_until: Some("9999-12-31".into()),
        price_version: Some(list.version),
        country: None,
        currency: Some(currency.code().into()),
        grandfathered: false,
    };
    quote(
        std::slice::from_ref(list),
        &billing,
        &[],
        "2000-01-01",
        0,
        &BTreeMap::new(),
    )
}

fn version_for(lists: &[PriceList], billing: &Billing, today: &str) -> Result<Option<i64>> {
    let Some(version) = billing.price_version else {
        return Ok(None);
    };
    let still = billing
        .paid_until
        .as_deref()
        .is_none_or(|until| today <= until);
    if still {
        if lists.iter().any(|list| list.version == version) {
            Ok(Some(version))
        } else {
            Err(AppError::new("price.no_such_version").with("version", version))
        }
    } else {
        match lists.iter().find(|list| list.state == "published") {
            Some(list) => Ok(Some(list.version)),
            None => Err(AppError::new("price.none_published")),
        }
    }
}

fn currency_of(billing: &Billing) -> Currency {
    if let Some(code) = blank(billing.currency.as_deref())
        && let Some(currency) = Currency::from_code(code)
    {
        return currency;
    }
    Currency::of_country(billing.country.as_deref().unwrap_or(""))
}

fn in_trial(since: &str, today: &str, trial_days: i64) -> bool {
    crate::plan::add_days(since, trial_days).is_some_and(|end| today < end.as_str())
}

impl Quote {
    /// USD laboratory bundles keep their cents. Round the remaining month
    /// as before, after the ordinary cap has been applied.
    pub fn prepaid(&self, tenths: i64) -> i64 {
        let exact: i64 = self
            .lines
            .iter()
            .filter(|line| {
                self.currency == "USD"
                    && line.outside_cap
                    && matches!(
                        line.bundle.as_deref(),
                        Some(LABORATORY_STANDARD | LABORATORY_PRO)
                    )
            })
            .map(|line| line.amount)
            .sum();
        prepaid(self.monthly - exact, tenths) + prepaid_minor(exact, tenths)
    }
}
