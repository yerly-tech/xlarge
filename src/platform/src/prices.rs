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

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use crate::db::{Db, Handle};
use crate::error::{AppError, Result};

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

#[derive(Debug, Clone, SurrealValue)]
struct ListRow {
    version: i64,
    state: String,
    currency_source: String,
    cap_usd: i64,
    cap_lira: i64,
    cap_eur: i64,
    published_at: Option<DateTime<Utc>>,
    published_by: Option<String>,
    proposed_by: String,
    sources: Option<String>,
    note: Option<String>,
}

const LIST_FIELDS: &str = "version, state, currency_source, cap_usd, cap_lira, cap_eur, \
     published_at, published_by, proposed_by, sources, note";

const LINE_FIELDS: &str = "version, app, bundle, usd, lira, eur, \
     outside_cap ?? false AS outside_cap";

/// Store a draft as the next version. It does not publish, and it does not
/// change a version that is already there.
pub async fn save_draft(
    platform: &Handle,
    draft: ListDraft,
    known: &Known,
    who: &str,
) -> Result<PriceList> {
    let lines = checked(&draft, known)?;
    let version = next_version(platform).await?;
    let id = version.to_string();
    platform
        .conn()
        .query(
            "UPSERT type::record('price_list', $id) SET
                 version = $version, state = 'draft',
                 currency_source = $currency_source,
                 cap_usd = $cap_usd, cap_lira = $cap_lira, cap_eur = $cap_eur,
                 published_at = NONE, published_by = NONE,
                 proposed_by = $proposed_by, sources = $sources, note = $note",
        )
        .bind(("id", id))
        .bind(("version", version))
        .bind(("currency_source", draft.currency_source))
        .bind(("cap_usd", draft.cap_usd))
        .bind(("cap_lira", draft.cap_lira))
        .bind(("cap_eur", draft.cap_eur))
        .bind(("proposed_by", draft.proposed_by))
        .bind(("sources", owned(draft.sources.as_deref())))
        .bind(("note", owned(draft.note.as_deref())))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    for line in &lines {
        let line_id = match (&line.app, &line.bundle) {
            (Some(app), None) => format!("{version}-app-{app}"),
            (None, Some(bundle)) => format!("{version}-bundle-{bundle}"),
            _ => return Err(AppError::new("price.line_names_one")),
        };
        platform
            .conn()
            .query(
                "CREATE type::record('price_line', $id) SET
                     version = $version, app = $app, bundle = $bundle,
                     usd = $usd, lira = $lira, eur = $eur, outside_cap = $outside",
            )
            .bind(("id", line_id))
            .bind(("version", version))
            .bind(("app", line.app.clone()))
            .bind(("bundle", line.bundle.clone()))
            .bind(("usd", line.usd))
            .bind(("lira", line.lira))
            .bind(("eur", line.eur))
            .bind(("outside", line.outside_cap))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    }
    let stored = find(&load_all(platform).await?, version)
        .cloned()
        .ok_or_else(|| AppError::internal("price.not_written"))?;
    remember_list(platform, version, who, None, &stored).await?;
    tracing::info!(version, who, "price list drafted");
    Ok(stored)
}

fn checked(draft: &ListDraft, known: &Known) -> Result<Vec<LineDraft>> {
    if Currency::from_code(&draft.currency_source).is_none() {
        return Err(
            AppError::new("price.bad_currency").with("currency", draft.currency_source.trim())
        );
    }
    if draft.proposed_by.trim().is_empty() {
        return Err(AppError::internal("price.not_written"));
    }
    if draft.cap_usd < 0 || draft.cap_lira < 0 || draft.cap_eur < 0 {
        return Err(AppError::new("price.bad_amount"));
    }
    let mut apps = BTreeSet::new();
    let mut bundles = BTreeSet::new();
    let mut lines = Vec::with_capacity(draft.lines.len());
    for line in &draft.lines {
        accept_line(line.app.as_deref(), line.bundle.as_deref(), known)?;
        if line.usd < 0 || line.lira < 0 || line.eur < 0 {
            return Err(AppError::new("price.bad_amount"));
        }
        let app = owned(line.app.as_deref());
        let bundle = owned(line.bundle.as_deref());
        if let Some(app) = &app
            && !apps.insert(app.clone())
        {
            return Err(AppError::new("price.repeated").with("app", app));
        }
        if let Some(bundle) = &bundle
            && !bundles.insert(bundle.clone())
        {
            return Err(AppError::new("price.repeated").with("bundle", bundle));
        }
        lines.push(LineDraft {
            app,
            bundle,
            usd: line.usd,
            lira: line.lira,
            eur: line.eur,
            outside_cap: line.outside_cap,
        });
    }
    Ok(lines)
}

async fn next_version(platform: &Handle) -> Result<i64> {
    let mut response = platform
        .conn()
        .query("SELECT version FROM price_list ORDER BY version DESC LIMIT 1")
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ListVersion> = response.take(0).map_err(AppError::from)?;
    Ok(rows.first().map(|row| row.version + 1).unwrap_or(1))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct ListVersion {
    version: i64,
}

/// Publish a draft. The published list before it, if there is one, retires.
pub async fn publish(platform: &Handle, version: i64, who: &str) -> Result<PriceList> {
    let before = find(&load_all(platform).await?, version)
        .cloned()
        .ok_or_else(|| AppError::new("price.no_such_version").with("version", version))?;
    if before.state != "draft" {
        return Err(AppError::new("price.not_draft").with("version", version));
    }
    platform
        .conn()
        .query(
            "UPDATE price_list SET state = 'retired' WHERE state = 'published';
             UPDATE type::record('price_list', $id) SET
                 state = 'published', published_at = time::now(), published_by = $who",
        )
        .bind(("id", version.to_string()))
        .bind(("who", who.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    let after = find(&load_all(platform).await?, version)
        .cloned()
        .ok_or_else(|| AppError::internal("price.not_written"))?;
    remember_list(platform, version, who, Some(&before), &after).await?;
    tracing::info!(version, who, "price list published");
    Ok(after)
}

pub const LABORATORY_STANDARD: &str = "laboratory_standard";
pub const LABORATORY_PRO: &str = "laboratory_pro";

fn laboratory_standard() -> LineDraft {
    LineDraft {
        app: None,
        bundle: Some(LABORATORY_STANDARD.into()),
        usd: 19_900,
        lira: 994_668,
        eur: 18_209,
        outside_cap: true,
    }
}

/// The first price list (spec 146, spec 171). One ordinary price, one
/// enterprise price, the cap and the laboratory bundles. Minor units. The
/// quarter and the year follow from the month. The numbers live here and
/// nowhere else.
pub fn opening_list(apps: &[AppFact]) -> ListDraft {
    const ORDINARY_USD: i64 = 700;
    const ORDINARY_LIRA: i64 = 34_900;
    const ORDINARY_EUR: i64 = 650;
    const CAP_USD: i64 = 4_900;
    const CAP_LIRA: i64 = 249_000;
    const CAP_EUR: i64 = 4_500;
    const ENTERPRISE_USD: i64 = 5_900;
    const ENTERPRISE_LIRA: i64 = 299_000;
    const ENTERPRISE_EUR: i64 = 5_500;
    const LABORATORY_USD: i64 = 60_000;
    const LABORATORY_LIRA: i64 = 2_999_000;
    const LABORATORY_EUR: i64 = 54_900;
    let mut ordered: Vec<&AppFact> = apps.iter().collect();
    ordered.sort_by(|left, right| left.key.cmp(&right.key));
    let mut lines: Vec<LineDraft> = ordered
        .into_iter()
        .map(|app| {
            let enterprise = app.edition == "enterprise";
            LineDraft {
                app: Some(app.key.clone()),
                bundle: None,
                usd: if enterprise {
                    ENTERPRISE_USD
                } else {
                    ORDINARY_USD
                },
                lira: if enterprise {
                    ENTERPRISE_LIRA
                } else {
                    ORDINARY_LIRA
                },
                eur: if enterprise {
                    ENTERPRISE_EUR
                } else {
                    ORDINARY_EUR
                },
                outside_cap: enterprise,
            }
        })
        .collect();
    lines.push(laboratory_standard());
    lines.push(LineDraft {
        app: None,
        bundle: Some(LABORATORY_PRO.into()),
        usd: LABORATORY_USD,
        lira: LABORATORY_LIRA,
        eur: LABORATORY_EUR,
        outside_cap: true,
    });
    ListDraft {
        currency_source: "USD".into(),
        cap_usd: CAP_USD,
        cap_lira: CAP_LIRA,
        cap_eur: CAP_EUR,
        proposed_by: "agent".into(),
        sources: Some(
            "the opening price list: one app free, each other app per month, under a monthly cap"
                .into(),
        ),
        note: None,
        lines,
    }
}

/// Upgrade legacy laboratory lines, then publish only on an empty database.
pub async fn seed_opening(platform: &Handle, apps: &[AppFact], known: &Known) -> Result<bool> {
    migrate_laboratory(platform).await?;
    if !load_all(platform).await?.is_empty() {
        return Ok(false);
    }
    let saved = save_draft(platform, opening_list(apps), known, "seed").await?;
    publish(platform, saved.version, "seed").await?;
    Ok(true)
}

/// Move an app's lines from the key an earlier build gave it to the key it
/// has now, in every version, including retired versions still pinned by
/// paid workspaces, with the record id that names the key. A version that
/// already prices the key now keeps that line, and the earlier one goes. One
/// transaction; a second run finds nothing under the earlier key and does
/// nothing.
pub async fn move_app_lines(platform: &Handle, earlier: &str, now: &str) -> Result<()> {
    if earlier == now {
        return Err(AppError::internal("price.not_written"));
    }
    platform
        .conn()
        .query(
            "BEGIN TRANSACTION;
             FOR $line IN (SELECT * FROM price_line WHERE app = $earlier) {
                 LET $kept = (SELECT VALUE id FROM price_line
                     WHERE version = $line.version AND app = $now);
                 IF array::len($kept) = 0 {
                     CREATE type::record('price_line',
                         string::concat(<string> $line.version, '-app-', $now))
                     SET version = $line.version, app = $now, bundle = NONE,
                         usd = $line.usd, lira = $line.lira, eur = $line.eur,
                         outside_cap = $line.outside_cap;
                 };
                 DELETE $line.id;
             };
             COMMIT TRANSACTION;",
        )
        .bind(("earlier", earlier.to_string()))
        .bind(("now", now.to_string()))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

/// Rename the purchased line in every version, including retired versions
/// still pinned by paid workspaces. Keep negotiated rates and entitlements.
async fn migrate_laboratory(platform: &Handle) -> Result<()> {
    let standard = laboratory_standard();
    platform
        .conn()
        .query(
            "BEGIN TRANSACTION;
             FOR $old IN (SELECT version FROM price_line WHERE bundle = 'laboratory_all') {
                 CREATE price_line SET version = $old.version, bundle = $standard,
                     usd = $usd, lira = $lira, eur = $eur, outside_cap = true;
             };
             UPDATE price_line SET bundle = $pro WHERE bundle = 'laboratory_all';
             UPDATE workspace_billing SET bundles = array::union(
                 array::complement(bundles, ['laboratory_all']), [$pro]
             ) WHERE bundles CONTAINS 'laboratory_all';
             COMMIT TRANSACTION;",
        )
        .bind(("standard", LABORATORY_STANDARD))
        .bind(("pro", LABORATORY_PRO))
        .bind(("usd", standard.usd))
        .bind(("lira", standard.lira))
        .bind(("eur", standard.eur))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

async fn remember_list(
    platform: &Handle,
    version: i64,
    who: &str,
    before: Option<&PriceList>,
    after: &PriceList,
) -> Result<()> {
    let before = match before {
        Some(list) => {
            Some(serde_json::to_string(list).map_err(|_| AppError::internal("price.not_written"))?)
        }
        None => None,
    };
    let after =
        serde_json::to_string(after).map_err(|_| AppError::internal("price.not_written"))?;
    platform
        .conn()
        .query(
            "CREATE price_history SET
                 version = $version, who = $who, before = $before, after = $after",
        )
        .bind(("version", version))
        .bind(("who", who.to_string()))
        .bind(("before", before))
        .bind(("after", after))
        .await
        .and_then(|response| response.check())
        .map_err(AppError::from)?;
    Ok(())
}

fn find(lists: &[PriceList], version: i64) -> Option<&PriceList> {
    lists.iter().find(|list| list.version == version)
}

/// The one published list, if a list is published.
pub async fn published(platform: &Handle) -> Result<Option<PriceList>> {
    Ok(load_all(platform)
        .await?
        .into_iter()
        .find(|list| list.state == "published"))
}

/// Published and draft lists. A retired list stays in [`load_all`], for a
/// workspace that bought it.
pub async fn current(platform: &Handle) -> Result<Vec<PriceList>> {
    Ok(load_all(platform)
        .await?
        .into_iter()
        .filter(|list| list.state == "published" || list.state == "draft")
        .collect())
}

/// Every version, retired included.
pub async fn load_all(platform: &Handle) -> Result<Vec<PriceList>> {
    let mut response = platform
        .conn()
        .query(format!(
            "SELECT {LIST_FIELDS} FROM price_list ORDER BY version ASC;
             SELECT {LINE_FIELDS} FROM price_line ORDER BY version ASC"
        ))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<ListRow> = response.take(0).map_err(AppError::from)?;
    let lines: Vec<PriceLine> = response.take(1).map_err(AppError::from)?;
    Ok(assemble(rows, lines))
}

fn assemble(rows: Vec<ListRow>, lines: Vec<PriceLine>) -> Vec<PriceList> {
    let mut by: BTreeMap<i64, Vec<PriceLine>> = BTreeMap::new();
    for line in lines {
        by.entry(line.version).or_default().push(line);
    }
    rows.into_iter()
        .map(|row| {
            let mut lines = by.remove(&row.version).unwrap_or_default();
            lines
                .sort_by(|left, right| (&left.app, &left.bundle).cmp(&(&right.app, &right.bundle)));
            PriceList {
                version: row.version,
                state: row.state,
                currency_source: row.currency_source,
                cap_usd: row.cap_usd,
                cap_lira: row.cap_lira,
                cap_eur: row.cap_eur,
                published_at: row.published_at,
                published_by: row.published_by,
                proposed_by: row.proposed_by,
                sources: row.sources,
                note: row.note,
                lines,
            }
        })
        .collect()
}

/// One row of a list's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct ListHistory {
    pub version: i64,
    pub who: String,
    pub at: DateTime<Utc>,
    pub before: Option<String>,
    pub after: String,
}

/// The history of one version, oldest first.
pub async fn history(platform: &Handle, version: i64) -> Result<Vec<ListHistory>> {
    let mut response = platform
        .conn()
        .query(
            "SELECT version, who, at, before, after FROM price_history
             WHERE version = $version ORDER BY at ASC",
        )
        .bind(("version", version))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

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

const BILLING_FIELDS: &str = "apps, bundles, free_app, period, paid_until, price_version, \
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
