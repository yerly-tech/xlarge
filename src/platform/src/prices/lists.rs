use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;

use super::billing::AppFact;
use super::{Currency, Known, LineDraft, ListDraft, PriceLine, PriceList, accept_line, owned};
use crate::db::Handle;
use crate::error::{AppError, Result};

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

pub(super) fn find(lists: &[PriceList], version: i64) -> Option<&PriceList> {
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
