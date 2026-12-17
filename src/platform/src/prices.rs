//! A price list, and what one workspace would pay (spec 146, spec 171).
//!
//! Amounts are minor units: cents, euro cents and lira hundredths. The
//! arithmetic is integer, and it lives here so a screen and the company door
//! cannot each invent a rounding. The console stores one monthly price per
//! line. A quarter is two and a half months, a year is nine, both rounded
//! up to a whole major unit except USD laboratory bundles billed in cents.
//! A list is a version. A workspace keeps the
//! version it bought until `paid_until`; after that day the published list
//! is the one that applies. No bought version means nothing is charged: a
//! trial and a grandfathered workspace stay that way until somebody names a
//! list.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::error::{AppError, Result};

mod billing;
mod lists;
mod quote;
mod renewal;
mod turned_on;

pub use billing::*;
pub use lists::*;
pub use quote::*;
pub use renewal::*;
pub use turned_on::*;

/// The European Union, by the ISO country code. Britain is not a member.
const EU: [&str; 27] = [
    "AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV",
    "LT", "LU", "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE",
];

/// A currency the list can name. The wire spells these `USD`, `TRY` and `EUR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Currency {
    Usd,
    Lira,
    Euro,
}

impl Currency {
    /// `USD`, `TRY` or `EUR`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Usd => "USD",
            Self::Lira => "TRY",
            Self::Euro => "EUR",
        }
    }

    /// `USD`, `TRY` or `EUR`, in any case. Anything else is none.
    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_uppercase().as_str() {
            "USD" => Some(Self::Usd),
            "TRY" => Some(Self::Lira),
            "EUR" => Some(Self::Euro),
            _ => None,
        }
    }

    /// Turkey pays in lira, a European Union country in euro, and everywhere
    /// else, including a blank, in dollars. `EU` itself is the euro.
    pub fn of_country(country: &str) -> Self {
        let trimmed = country.trim();
        if trimmed.is_empty() {
            return Self::Usd;
        }
        let upper = trimmed.to_ascii_uppercase();
        if upper == "EU" || EU.contains(&upper.as_str()) {
            return Self::Euro;
        }
        let lower = trimmed.to_lowercase();
        // turkish-on-purpose: the country's own spelling is what the billing country matches
        if matches!(
            lower.as_str(),
            "tr" | "tur" | "türkiye" | "turkey" | "turkiye"
        ) {
            return Self::Lira;
        }
        Self::Usd
    }
}

/// The app and bundle names a price line may use. The catalog owns the real
/// lists; this crate only checks against the set it is given.
#[derive(Debug, Clone)]
pub struct Known {
    pub apps: BTreeSet<String>,
    pub bundles: BTreeSet<String>,
}

/// A price names exactly one of an app or a bundle, and it has to be known.
pub fn accept_line(app: Option<&str>, bundle: Option<&str>, known: &Known) -> Result<()> {
    match (blank(app), blank(bundle)) {
        (Some(app), None) if known.apps.contains(app) => Ok(()),
        (Some(app), None) => Err(AppError::new("price.unknown_app").with("app", app)),
        (None, Some(bundle)) if known.bundles.contains(bundle) => Ok(()),
        (None, Some(bundle)) => Err(AppError::new("price.unknown_bundle").with("bundle", bundle)),
        _ => Err(AppError::new("price.line_names_one")),
    }
}

fn blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|text| !text.is_empty())
}

fn owned(value: Option<&str>) -> Option<String> {
    blank(value).map(str::to_string)
}

/// One line of a draft: an app or a bundle, and its price a month.
#[derive(Debug, Clone)]
pub struct LineDraft {
    pub app: Option<String>,
    pub bundle: Option<String>,
    pub usd: i64,
    pub lira: i64,
    pub eur: i64,
    pub outside_cap: bool,
}

/// Months as tenths of a month (spec 171). A quarter is 2.5 months, a year
/// is 9. The monthly figure is multiplied by these, then rounded up to a
/// whole lira (or dollar, or euro).
pub const QUARTER_TENTHS: i64 = 25;
pub const YEAR_TENTHS: i64 = 90;

/// `monthly` minor units for `tenths` tenths of a month, rounded up to a
/// whole major unit. The cap, if any, is applied to `monthly` before this.
pub fn prepaid(monthly: i64, tenths: i64) -> i64 {
    if monthly <= 0 || tenths <= 0 {
        return 0;
    }
    let kurus = prepaid_minor(monthly, tenths);
    ((kurus + 99) / 100).saturating_mul(100)
}

fn prepaid_minor(monthly: i64, tenths: i64) -> i64 {
    monthly.saturating_mul(tenths.max(0)).saturating_add(9) / 10
}

/// A new version, before it is stored. Publishing is a separate step.
#[derive(Debug, Clone)]
pub struct ListDraft {
    pub currency_source: String,
    pub cap_usd: i64,
    pub cap_lira: i64,
    pub cap_eur: i64,
    pub proposed_by: String,
    pub sources: Option<String>,
    pub note: Option<String>,
    pub lines: Vec<LineDraft>,
}

/// A line as it was stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct PriceLine {
    pub version: i64,
    pub app: Option<String>,
    pub bundle: Option<String>,
    pub usd: i64,
    pub lira: i64,
    pub eur: i64,
    pub outside_cap: bool,
}

impl PriceLine {
    /// This line's monthly price in `currency`.
    pub fn amount(&self, currency: Currency) -> i64 {
        match currency {
            Currency::Usd => self.usd,
            Currency::Lira => self.lira,
            Currency::Euro => self.eur,
        }
    }
}

/// A version and its lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriceList {
    pub version: i64,
    pub state: String,
    pub currency_source: String,
    pub cap_usd: i64,
    pub cap_lira: i64,
    pub cap_eur: i64,
    pub published_at: Option<DateTime<Utc>>,
    pub published_by: Option<String>,
    pub proposed_by: String,
    pub sources: Option<String>,
    pub note: Option<String>,
    pub lines: Vec<PriceLine>,
}

impl PriceList {
    /// The ordinary-app cap in `currency`.
    pub fn cap(&self, currency: Currency) -> i64 {
        match currency {
            Currency::Usd => self.cap_usd,
            Currency::Lira => self.cap_lira,
            Currency::Euro => self.cap_eur,
        }
    }
}
