//! Objectives and key results (spec 124): an objective for a year or a
//! quarter with an owner, active, achieved and back, or archived; its key
//! results each with a start, a target and the value now, every value written
//! kept with its day; how far each has come, and the objective, read from
//! them and never kept.

use rust_decimal::Decimal;
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    KeyResult, KeyResultOpen, KeyResultRow, Moving, NewKeyResult, NewObjective, Objective,
    ObjectiveChange, ObjectiveFilter, ObjectiveLine, ObjectiveRow, Recording, Value,
};

/// The most values one key result's history reads. One more is fetched so the
/// answer can say the cap was hit.
const HISTORY: usize = 500;

const FIELDS: &str = "record::id(id) AS id, title, description, period, owner, state, \
     { LET $objective = $this.id; \
         count(SELECT VALUE id FROM key_result WHERE objective = $objective) } AS key_results, version";

const RESULT_FIELDS: &str = "record::id(id) AS id, record::id(objective) AS objective, \
     objective.title AS objective_title, title, unit, start_value AS start, \
     target_value AS target, current_value AS current, current_on, version";

const STALE: &str = "{\"code\":\"okr.stale\",\"field\":\"version\"}";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

/// How far a key result has come: (current − start) ÷ (target − start),
/// between 0 and 1, exact (1068); a target below its start counts down.
pub fn progress(row: &KeyResultRow) -> Decimal {
    let span = row.target - row.start;
    if span.is_zero() {
        return Decimal::ZERO;
    }
    ((row.current - row.start) / span).clamp(Decimal::ZERO, Decimal::ONE)
}

/// To one place, half up: a figure a person reads.
fn as_percent(share: Decimal) -> Decimal {
    xlarge_platform::money::Rounding::HalfUp
        .apply(share * Decimal::ONE_HUNDRED, 1)
        .normalize()
}

fn result(row: KeyResultRow) -> KeyResult {
    let progress = progress(&row);
    KeyResult {
        percent: as_percent(progress),
        progress,
        row,
    }
}

/// The mean of its key results' progress; none while it has none.
fn mean(results: &[KeyResult]) -> Option<Decimal> {
    if results.is_empty() {
        return None;
    }
    let sum: Decimal = results.iter().map(|one| one.progress).sum();
    Some(sum / Decimal::from(results.len()))
}

pub async fn row(handle: &Handle, id: &str) -> Result<ObjectiveRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('objective', $id) WHERE {}",
            company::READ_IN
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<ObjectiveRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("okr.no_such_objective").with("id", id))
}

async fn results_of(handle: &Handle, ids: Vec<String>) -> Result<Vec<KeyResult>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $objectives = $ids.map(|$id| type::record('objective', $id));
             SELECT {RESULT_FIELDS} FROM key_result
                 WHERE objective IN $objectives {}
                 ORDER BY created_at, id",
            company::READ_AND
        ))
        .bind(("ids", ids))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<KeyResultRow> = found.take(1).map_err(AppError::from)?;
    Ok(rows.into_iter().map(result).collect())
}

async fn owner_name(ctx: &Ctx, owner: Option<&str>) -> Result<Option<String>> {
    match owner {
        Some(card) if ctx.workspace_has("employees") => {
            Ok(xlarge_module_employees::published::card(ctx.handle(), card)
                .await?
                .map(|card| card.name))
        }
        _ => Ok(None),
    }
}

/// One objective, with its owner's name, its key results and its progress.
pub async fn objective(ctx: &Ctx, id: &str) -> Result<Objective> {
    let row = row(ctx.handle(), id).await?;
    let results = results_of(ctx.handle(), vec![row.id.clone()]).await?;
    let progress = mean(&results);
    Ok(Objective {
        owner_name: owner_name(ctx, row.owner.as_deref()).await?,
        percent: progress.map(as_percent),
        progress,
        results,
        active: row.state == "active",
        achieved: row.state == "achieved",
        row,
    })
}

/// The objectives, the latest first, by state and period, searched by title.
pub async fn list(ctx: &Ctx, filter: ObjectiveFilter) -> Result<Listing<ObjectiveLine>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = vec![company::READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(period) = tidy(filter.period) {
        // A year shows its quarters too.
        conditions.push("string::starts_with(period, $period)");
        binds.push(("period", serde_json::json!(period)));
    }
    if page.searched().is_some() {
        conditions.push("fn::fold_key(title) CONTAINS fn::fold_key($query)");
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "objective",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ObjectiveRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let ids = listing.rows.iter().map(|row| row.id.clone()).collect();
    let results = results_of(ctx.handle(), ids).await?;
    let mut rows = Vec::with_capacity(listing.rows.len());
    for row in listing.rows {
        let its: Vec<KeyResult> = results
            .iter()
            .filter(|one| one.row.objective == row.id)
            .cloned()
            .collect();
        rows.push(ObjectiveLine {
            owner_name: owner_name(ctx, row.owner.as_deref()).await?,
            percent: mean(&its).map(as_percent),
            row,
        });
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

fn a_period(text: &str) -> Result<String> {
    let period = text.trim().to_ascii_uppercase();
    let year_ok = period.len() >= 4 && period[..4].chars().all(|c| c.is_ascii_digit());
    let rest_ok = matches!(
        &period[4.min(period.len())..],
        "" | "-Q1" | "-Q2" | "-Q3" | "-Q4"
    );
    if year_ok && rest_ok {
        Ok(period)
    } else {
        Err(AppError::new("okr.bad_period").on_field("period"))
    }
}

/// A staff card of this workspace that has not left, by its id (1086).
async fn an_owner(ctx: &Ctx, card: &str) -> Result<String> {
    if !ctx.workspace_has("employees") {
        return Err(AppError::not_found("okr.no_such_owner").on_field("owner"));
    }
    match xlarge_module_employees::published::card(ctx.handle(), card).await? {
        Some(found) if !found.archived => Ok(found.id),
        _ => Err(AppError::not_found("okr.no_such_owner").on_field("owner")),
    }
}

fn checked_title(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 {
        return Err(AppError::new("okr.say_it").on_field("title"));
    }
    Ok(text.to_string())
}

/// A description stops at 2000 characters and a unit at 40. Past that the
/// schema would answer `db.invalid_value`.
fn checked_text(text: Option<String>, limit: usize, field: &str) -> Result<Option<String>> {
    match tidy(text) {
        Some(text) if text.chars().count() > limit => {
            Err(AppError::new("okr.too_long").on_field(field))
        }
        other => Ok(other),
    }
}

/// A new objective, active whatever was asked (1119).
pub async fn create(ctx: &Ctx, input: NewObjective) -> Result<Objective> {
    let title = checked_title(&input.title)?;
    let period = a_period(&input.period)?;
    let owner = match tidy(input.owner) {
        Some(card) => Some(an_owner(ctx, &card).await?),
        None => None,
    };
    let id = xlarge_platform::ids::new_id();
    let company = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(
            "CREATE type::record('objective', $id) SET
                 company = type::record('company', $company), title = $title, period = $period,
                 owner = $owner ?? NONE, description = $description ?? NONE,
                 created_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("company", company)
        .bind("title", title)
        .bind("period", period)
        .bind("owner", owner)
        .bind(
            "description",
            checked_text(input.description, 2000, "description")?,
        )
        .bind("me", ctx.actor())
        .run()
        .await?;
    objective(ctx, &id).await
}

/// An objective's title, description, period or owner at the version read;
/// its state is never touched here (1078).
pub async fn update(ctx: &Ctx, change: ObjectiveChange) -> Result<Objective> {
    let was = row(ctx.handle(), &change.id).await?;
    let title = change.title.as_deref().map(checked_title).transpose()?;
    let period = change.period.as_deref().map(a_period).transpose()?;
    let owner = match change.owner.clone().map(tidy) {
        Some(Some(card)) => Some(Some(an_owner(ctx, &card).await?)),
        Some(None) => Some(None),
        None => None,
    };
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('objective', $id) SET
                 title = $title ?? title,
                 description = IF $set_description THEN $description ?? NONE ELSE description END,
                 period = $period ?? period,
                 owner = IF $set_owner THEN $owner ?? NONE ELSE owner END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("title", title)
        .bind("set_description", change.description.is_some())
        .bind(
            "description",
            checked_text(change.description.flatten(), 2000, "description")?,
        )
        .bind("period", period)
        .bind("set_owner", owner.is_some())
        .bind("owner", owner.flatten())
        .run()
        .await?;
    objective(ctx, &was.id).await
}

/// Achieved, active again, or archived, from the state read at the version
/// read (1093).
pub async fn move_to(ctx: &Ctx, input: Moving, to: &str) -> Result<Objective> {
    let was = row(ctx.handle(), &input.id).await?;
    let from = match to {
        "achieved" | "archived" => "active",
        "active" => "achieved",
        _ => return Err(AppError::new("okr.not_now").on_field("state")),
    };
    ctx.handle()
        .guarded(format!(
            "LET $moved = (UPDATE type::record('objective', $id) SET state = $to,
                 version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("from", from)
        .bind("to", to)
        .run()
        .await?;
    objective(ctx, &was.id).await
}

/// A key result under an objective of this workspace that is not archived
/// (1087, 1106); its value now the start unless given, written as the first
/// of its history.
pub async fn add_key_result(ctx: &Ctx, input: NewKeyResult) -> Result<Objective> {
    let was = row(ctx.handle(), &input.id).await?;
    if was.state == "archived" {
        return Err(AppError::new("okr.archived").on_field("state"));
    }
    let title = checked_title(&input.title)?;
    let start = input.start.unwrap_or_default();
    if input.target == start {
        return Err(AppError::new("okr.target_is_the_start").on_field("target"));
    }
    let current = input.current.unwrap_or(start);
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "IF type::record('objective', $objective).state = 'archived' {
                 THROW '{\"code\":\"okr.archived\",\"field\":\"state\"}'
             };
             CREATE type::record('key_result', $id) SET
                 company = type::record('objective', $objective).company ?? type::record('company', 'the'),
                 objective = type::record('objective', $objective), title = $title,
                 unit = $unit ?? NONE, start_value = <decimal> $start,
                 target_value = <decimal> $target, current_value = <decimal> $current,
                 current_on = $today;
             CREATE key_result_value SET key_result = type::record('key_result', $id),
                 value = <decimal> $current, measured_on = $today,
                 written_by = type::record('app_user', $me);",
        )
        .bind("id", &id)
        .bind("objective", &was.id)
        .bind("title", title)
        .bind("unit", checked_text(input.unit, 40, "unit")?)
        .bind("start", start.to_string())
        .bind("target", input.target.to_string())
        .bind("current", current.to_string())
        .bind("today", today(ctx))
        .bind("me", ctx.actor())
        .run()
        .await?;
    objective(ctx, &was.id).await
}

pub async fn result_row(handle: &Handle, id: &str) -> Result<KeyResultRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {RESULT_FIELDS} FROM type::record('key_result', $id) WHERE {}",
            company::READ_IN
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<KeyResultRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("okr.no_such_key_result").with("id", id))
}

/// One key result, with the values written, the newest day first. At most
/// 500, and `more` when that is not all of them.
pub async fn key_result(ctx: &Ctx, id: &str) -> Result<KeyResultOpen> {
    let row = result_row(ctx.handle(), id).await?;
    let mut found = ctx
        .handle()
        .conn()
        .query(
            "SELECT record::id(id) AS id, value, measured_on, fn::named(written_by) AS written_by
                 FROM key_result_value WHERE key_result = type::record('key_result', $id)
                 ORDER BY measured_on DESC, at DESC LIMIT $limit",
        )
        .bind(("id", row.id.clone()))
        .bind(("limit", (HISTORY + 1) as i64))
        .await
        .map_err(AppError::from)?;
    let mut values: Vec<Value> = found.take(0).map_err(AppError::from)?;
    let more = values.len() > HISTORY;
    if more {
        values.truncate(HISTORY);
    }
    Ok(KeyResultOpen {
        result: result(row),
        values,
        more,
    })
}

/// Whether this person may write values of an objective's key results:
/// whoever writes objectives, or the account of the card that owns it.
async fn may_record(ctx: &Ctx, objective: &str) -> Result<()> {
    if xlarge_platform::permission::allows_for(ctx.principal(), "okr.write") {
        return Ok(());
    }
    let owner = row(ctx.handle(), objective).await?.owner;
    let theirs = match owner {
        Some(card) if ctx.workspace_has("employees") => {
            xlarge_module_employees::published::user_of(ctx.handle(), &card).await?
        }
        _ => None,
    };
    if theirs.as_deref() == Some(ctx.actor()) {
        Ok(())
    } else {
        Err(AppError::forbidden("okr.not_yours"))
    }
}

/// A value of a key result, measured on a day not yet to come, at the
/// version read; kept in its history, and the value now where it is the
/// latest day.
pub async fn record_value(ctx: &Ctx, input: Recording) -> Result<KeyResultOpen> {
    let was = result_row(ctx.handle(), &input.id).await?;
    may_record(ctx, &was.objective).await?;
    let on = match tidy(input.on) {
        Some(typed) => chrono::NaiveDate::parse_from_str(typed.trim(), "%Y-%m-%d")
            .map_err(|_| AppError::new("okr.bad_day").on_field("on"))?,
        None => ctx.today().date,
    };
    if on > ctx.today().date {
        return Err(AppError::new("okr.not_yet").on_field("on"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $kept = (UPDATE type::record('key_result', $id) SET
                 current_value = IF current_on = NONE OR $on >= current_on THEN <decimal> $value ELSE current_value END,
                 current_on = IF current_on = NONE OR $on >= current_on THEN $on ELSE current_on END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($kept) = 0 {{ THROW '{STALE}' }};
             CREATE key_result_value SET key_result = type::record('key_result', $id),
                 value = <decimal> $value, measured_on = $on,
                 written_by = type::record('app_user', $me);"
        ))
        .bind("id", &was.id)
        .bind("version", input.version)
        .bind("value", input.value.to_string())
        .bind("on", on.format("%Y-%m-%d").to_string())
        .bind("me", ctx.actor())
        .run()
        .await?;
    key_result(ctx, &was.id).await
}

/// A key result removed with its history; one already gone removes nothing
/// and is no fault (1075). Answers how many went and the objective it was of.
pub async fn remove_key_result(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let Ok(was) = result_row(ctx.handle(), id).await else {
        return Ok(serde_json::json!({ "removed": 0 }));
    };
    let gone = ctx
        .handle()
        .guarded(
            "LET $gone = (DELETE type::record('key_result', $id) RETURN BEFORE);
             IF array::len($gone) = 0 { THROW '{\"code\":\"okr.gone\"}' };
             DELETE key_result_value WHERE key_result = type::record('key_result', $id);",
        )
        .bind("id", &was.id)
        .run()
        .await;
    let removed = match gone {
        Ok(_) => 1,
        Err(err) if err.code == "okr.gone" => 0,
        Err(err) => return Err(err),
    };
    Ok(serde_json::json!({
        "removed": removed,
        "next": { "screen": "screen:okr.objective", "about": { "id": was.objective } },
    }))
}
