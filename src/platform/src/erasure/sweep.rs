use std::collections::BTreeSet;

use super::catalog::{Catalog, Day};
use super::work::{
    DEFAULT_YEARS, MOST_PER_REQUEST, Reason, SUBJECT, Target, ask, catalog, read_table, taken,
};

/// Copy every log entry this workspace has to the server's own namespace,
/// where a restore of this workspace reads it, and remove the bytes of every
/// file an erasure marked.
///
/// Run after each erasure by the subscriber, and again by the monthly job,
/// so an entry whose first copy failed is copied at the latest a month on.
/// Both halves are safe to run twice.
pub async fn sweep(ctx: &crate::context::Ctx) -> crate::error::Result<Swept> {
    use crate::error::AppError;
    let handle = ctx.handle();
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS entry, number, at, kind, record, fields, reason,
                    request, record::id(requested_by) AS requested_by,
                    record::id(decided_by) AS decided_by, controller
                 FROM erasure_log ORDER BY number",
        )
        .await
        .map_err(AppError::from)?;
    let entries: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let platform = ctx.platform().await?;
    let mut copied = 0;
    for entry in &entries {
        let mut committed = platform
            .guarded(
                "LET $id = type::record('erasure_copy', [$tenant, $entry.entry]);
                 RETURN IF record::exists($id) { false } ELSE {
                     CREATE $id SET tenant = $tenant, entry = $entry.entry,
                         number = $entry.number, at = <datetime> $entry.at,
                         kind = $entry.kind, record = $entry.record,
                         fields = $entry.fields, reason = $entry.reason,
                         request = $entry.request ?? NONE,
                         requested_by = $entry.requested_by,
                         decided_by = $entry.decided_by, controller = $entry.controller;
                     true
                 };",
            )
            .bind("tenant", ctx.tenant().as_str())
            .bind("entry", entry)
            .run()
            .await?;
        let made: Option<bool> = committed.answer()?;
        if made == Some(true) {
            copied += 1;
        }
    }
    let files = remove_marked(handle, ctx.files()).await?;
    Ok(Swept { copied, files })
}

/// What a sweep did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Swept {
    pub copied: usize,
    pub files: usize,
}

/// The bytes of every file an erasure marked, and then their rows.
pub async fn remove_marked(
    handle: &crate::db::Handle,
    store: &crate::files::Store,
) -> crate::error::Result<usize> {
    use crate::error::AppError;
    let mut response = handle
        .conn()
        .query("SELECT record::id(id) AS id, key FROM attachment WHERE removed_at != NONE")
        .await
        .map_err(AppError::from)?;
    let marked: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    for file in &marked {
        let (Some(id), Some(key)) = (file["id"].as_str(), file["key"].as_str()) else {
            continue;
        };
        store.delete(key).await?;
        handle
            .conn()
            .query("DELETE type::record('attachment', $id)")
            .bind(("id", id.to_string()))
            .await
            .and_then(|response| response.check())
            .map_err(AppError::from)?;
    }
    Ok(marked.len())
}

/// Before a workspace is used: who decides an erasure, unless the workspace
/// has said, and the monthly job. Safe at every boot.
pub async fn prepare(handle: &crate::db::Handle) -> crate::error::Result<()> {
    crate::approval::ensure_default_policy(handle, SUBJECT, &["manager"]).await?;
    crate::jobs::ensure(
        handle,
        crate::jobs::NewJob {
            key: "erasure.due".into(),
            action: "erasure.due".into(),
            input: None,
            schedule: crate::jobs::Schedule::Every,
            // Thirty days: a run within every six months is the destruction
            // regulation's floor, and this is six runs inside it.
            every_seconds: Some(30 * 24 * 60 * 60),
            at_hour: None,
            at_minute: None,
        },
        "UTC",
    )
    .await?;
    Ok(())
}

/// The months a retention of `years` is, refusing a value the law cannot ask
/// for rather than letting it wrap into a different cutoff.
pub(super) fn months_kept(years: i64) -> crate::error::Result<u32> {
    use crate::error::AppError;
    let years = u32::try_from(years)
        .ok()
        .filter(|years| (1..=50).contains(years))
        .ok_or_else(|| AppError::new("erasure.bad_years").on_field("years"))?;
    years
        .checked_mul(12)
        .ok_or_else(|| AppError::new("erasure.bad_years").on_field("years"))
}

/// How many years this workspace keeps a table's people, or the default.
pub(super) async fn years_for(
    handle: &crate::db::Handle,
    table: &str,
) -> crate::error::Result<i64> {
    let default = catalog()
        .ok()
        .and_then(|catalog| catalog.table(table))
        .and_then(|personal| personal.legal_years)
        .unwrap_or(DEFAULT_YEARS);
    use crate::error::AppError;
    let mut response = handle
        .conn()
        .query("SELECT VALUE years FROM ONLY type::record('erasure_retention', $table)")
        .bind(("table", table.to_string()))
        .await
        .map_err(AppError::from)?;
    let years: Option<i64> = response.take(0).map_err(AppError::from)?;
    Ok(years.unwrap_or(default))
}

/// One table whose people are kept for a time, and how long.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Retention {
    /// The table, which the screen names with the dictionary's word for it.
    pub kind: String,
    pub years: i64,
    /// What the years count from, for the screen to say.
    pub from: String,
}

/// Every table this build keeps people in for a time, with this workspace's
/// years.
pub async fn retention(
    handle: &crate::db::Handle,
    catalog: &Catalog,
) -> crate::error::Result<Vec<Retention>> {
    let mut out = Vec::new();
    for personal in catalog.erasable() {
        if let Some(day) = &personal.kept_from {
            out.push(Retention {
                kind: personal.table.clone(),
                years: years_for(handle, &personal.table).await?,
                from: day.field.clone(),
            });
        }
    }
    Ok(out)
}

/// How long the law could ask a record to be kept is a lawyer's question
/// (questions 26 to 28); a workspace may say anything from one year to fifty.
pub async fn set_retention(
    handle: &crate::db::Handle,
    catalog: &Catalog,
    kind: &str,
    years: i64,
) -> crate::error::Result<Retention> {
    use crate::error::AppError;
    if !(1..=50).contains(&years) {
        return Err(AppError::new("erasure.bad_years").on_field("years"));
    }
    let Some(day) = catalog
        .erasable()
        .find(|personal| personal.table == kind)
        .and_then(|personal| personal.kept_from.as_ref())
    else {
        return Err(AppError::new("erasure.not_kept_for_a_time").on_field("kind"));
    };
    handle
        .conn()
        .query("UPSERT type::record('erasure_retention', $kind) SET years = $years")
        .bind(("kind", kind.to_string()))
        .bind(("years", years))
        .await
        .and_then(|response| response.check())
        .map_err(|err| AppError::from(err).on_field("years"))?;
    Ok(Retention {
        kind: kind.to_string(),
        years,
        from: day.field.clone(),
    })
}

/// What the monthly job found.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Due {
    /// The request it opened, if anything was past its time.
    pub request: Option<String>,
    pub records: usize,
    pub swept: Swept,
}

/// The day a retention period counts from, as a calendar day a query can
/// compare as text.
pub(super) fn day_of(day: &Day) -> String {
    if day.instant {
        format!("time::format({}, '%Y-%m-%d')", day.field)
    } else {
        day.field.clone()
    }
}

/// The monthly job: one request for every record past its time, and nothing
/// when nothing is. It never erases; a person decides what it asks.
///
/// A record is past its time when the day its table counts from, and the day
/// of every row another module keeps it for (`[[keeps]]`), are all older than
/// the workspace's years. Erased records and those a waiting request names are
/// left out, so a month with nothing new asks nothing.
pub async fn due(ctx: &crate::context::Ctx, catalog: &Catalog) -> crate::error::Result<Due> {
    use crate::error::AppError;
    let handle = ctx.handle();
    let swept = sweep(ctx).await?;
    let (erased, asked) = taken(handle).await?;
    let today = ctx.today().date;
    let mut targets = Vec::new();
    for personal in catalog.erasable() {
        let Some(day) = &personal.kept_from else {
            continue;
        };
        let years = years_for(handle, &personal.table).await?;
        let cutoff = today
            .checked_sub_months(chrono::Months::new(months_kept(years)?))
            .unwrap_or(today)
            .format("%Y-%m-%d")
            .to_string();
        // Every name below was checked against the schema when the catalog
        // was read, and is a plain word; the day itself travels as a value.
        let (table, field) = (&personal.table, &day.field);
        let day = day_of(day);
        let mut response = read_table(
            handle,
            table,
            &personal.module,
            personal.since_schema,
            format!(
                "SELECT VALUE record::id(id) FROM {table}
                     WHERE {field} != NONE AND {day} < $cutoff"
            ),
            vec![("cutoff", serde_json::json!(cutoff))],
        )
        .await?;
        let mut candidates: BTreeSet<String> = response
            .take::<Vec<String>>(0)
            .map_err(AppError::from)?
            .into_iter()
            .collect();
        for keeps in catalog
            .keeps
            .iter()
            .filter(|keeps| keeps.link.table == personal.table)
        {
            let (link, table, field) = (&keeps.link.field, &keeps.table, &keeps.day.field);
            let day = day_of(&keeps.day);
            let mut response = read_table(
                handle,
                table,
                &keeps.module,
                keeps.since_schema,
                format!(
                    "SELECT VALUE record::id({link}) FROM {table}
                         WHERE {link} != NONE AND {field} != NONE AND {day} >= $cutoff"
                ),
                vec![("cutoff", serde_json::json!(cutoff))],
            )
            .await?;
            for held in response.take::<Vec<String>>(0).map_err(AppError::from)? {
                candidates.remove(&held);
            }
        }
        for id in candidates {
            let key = format!("{}:{id}", personal.table);
            if erased.contains(&key) || asked.contains(&key) {
                continue;
            }
            targets.push(Target {
                table: personal.table.clone(),
                id,
                fields: catalog.fields_erased(personal),
            });
        }
    }
    targets.truncate(MOST_PER_REQUEST);
    let records = targets.len();
    let request = if targets.is_empty() {
        None
    } else {
        Some(ask(ctx, targets, Reason::Retention).await?)
    };
    Ok(Due {
        request,
        records,
        swept,
    })
}

/// Put back every erasure a restored workspace missed: those made in the
/// workspace it was taken from after the takeout was taken, read from the
/// copies in the server's own namespace (spec 030).
///
/// Called by the restore while the workspace is still suspended, after this
/// build's schema is on it and before anybody can sign in. Each one erases
/// the same fields, under the same number, and writes the same log entry; the
/// files it marks are removed before this returns. Answers how many it
/// re-applied.
pub async fn reapply(
    db: &crate::db::Db,
    handle: &crate::db::Handle,
    store: &crate::files::Store,
    catalog: &Catalog,
    from: &str,
    taken_at: chrono::DateTime<chrono::Utc>,
) -> crate::error::Result<usize> {
    use crate::error::AppError;
    let platform = db.platform().await?;
    let mut response = platform
        .conn()
        .query(
            "SELECT entry, number, at, kind, record, fields, reason, request,
                    requested_by, decided_by, controller
                 FROM erasure_copy WHERE tenant = $tenant AND at_ns > time::nano(<datetime> $taken_at)
                 ORDER BY number",
        )
        .bind(("tenant", from.to_string()))
        .bind(("taken_at", taken_at.to_rfc3339()))
        .await
        .map_err(AppError::from)?;
    let copies: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    let body = format!(
        "LET $entry = $copy.entry;
RETURN IF record::exists(type::record('erasure_log', $entry)) {{ false }} ELSE {{
    LET $t = {{ table: $copy.kind, id: $copy.record, fields: $copy.fields }};
    LET $n = $copy.number;
    LET $script_depth = 0;
{apply}    CREATE type::record('erasure_log', $entry) SET
        number = $copy.number, at = <datetime> $copy.at, kind = $copy.kind,
        record = $copy.record, fields = $copy.fields, reason = $copy.reason,
        request = $copy.request ?? NONE,
        requested_by = type::record('app_user', $copy.requested_by),
        decided_by = type::record('app_user', $copy.decided_by),
        controller = $copy.controller;
    UPSERT erasure_counter:only SET last = math::max([last ?? 0, $n]);
    true
}};",
        apply = catalog.apply_one(true)
    );
    let mut reapplied = 0;
    for copy in &copies {
        let mut committed = handle
            .guarded(body.clone())
            .bind("copy", copy)
            .run()
            .await?;
        if committed.answer::<Option<bool>>()? == Some(true) {
            reapplied += 1;
        }
    }
    remove_marked(handle, store).await?;
    if reapplied > 0 {
        tracing::info!(from, reapplied, "erasures re-applied to a restore");
    }
    Ok(reapplied)
}
