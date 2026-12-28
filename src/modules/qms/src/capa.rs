//! A CAPA: one per source, closed only when its actions are done and its
//! effectiveness is recorded (spec 100, decisions 1 and 3).
//!
//! The source's title is copied at open. The second open is not a fault: it
//! returns the first. A number is taken only when a new row is written, and
//! a refused write gives it back. A nonconformity, an incident or a complaint
//! is quality's record: its title is asked through quality's published door,
//! and quality writes its own `capa_opened` mark (contract rule 10).

use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::model::{
    ACTION_KINDS, ActionRow, At, Bridge, CATEGORIES, Capa, CapaRow, CauseRow, EffectivenessRow,
    Filter, NewAction, NewCause, NewEffectiveness, Opened, SOURCE_KINDS,
};

const SERIES: &str = "qms.capa";
/// The sources whose own row in quality keeps the mark of an open CAPA.
const QUALITY_MARKS: [&str; 2] = ["nonconformity", "complaint"];

const FIELDS: &str = "record::id(id) AS id, number, title, source_kind, source_id, state, \
     fn::named(opened_by) AS opened_by, <string> opened_at AS opened_at, \
     IF closed_at = NONE THEN NONE ELSE <string> closed_at END AS closed_at, version";

const ACTION_FIELDS: &str = "record::id(id) AS id, record::id(capa) AS capa, kind, what, \
     assignee.email AS assignee, due_on, done, \
     IF done_at = NONE THEN NONE ELSE <string> done_at END AS done_at, version";

const CAUSE_FIELDS: &str = "record::id(id) AS id, record::id(capa) AS capa, category, note";

const EFFECT_FIELDS: &str = "record::id(id) AS id, record::id(capa) AS capa, effective, note, \
     checked_by.email AS checked_by, checked_on";

const STALE: &str = "{\"code\":\"qms.stale\",\"field\":\"version\"}";
const NOT_READY: &str = "{\"code\":\"qms.not_ready\"}";
const ACTION_DONE: &str = "{\"code\":\"qms.action_done\",\"field\":\"done\"}";

#[derive(Debug, Deserialize, SurrealValue)]
struct Title {
    title: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Found {
    id: String,
    number: String,
    state: String,
}

fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn limited(text: &str, max: usize, code: &'static str, field: &'static str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > max {
        return Err(AppError::new(code).on_field(field));
    }
    Ok(text.to_string())
}

fn day(text: &str, field: &'static str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("qms.bad_day").on_field(field))
}

fn duplicate(err: &AppError, index: &str) -> bool {
    err.code == "db.duplicate" && err.params.get("index").map(String::as_str) == Some(index)
}

fn stale(version: i64, read: i64) -> Result<()> {
    if version != read {
        return Err(AppError::conflict("qms.stale").on_field("version"));
    }
    Ok(())
}

/// The SurrealQL that takes the next number of the yearly series into `$number`.
async fn numbered(ctx: &Ctx) -> Result<String> {
    let handle = ctx.handle();
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "CAPA-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await?;
    let period = series::period_at(series::Reset::Yearly, ctx.now(), ctx.timezone());
    series::taking(SERIES, &period, "number")
}

/// The title of the source, copied onto the CAPA. An audit finding is this
/// module's own table (spec 101); the other three are quality's, asked
/// through its published door.
async fn source_title(handle: &Handle, kind: &str, id: &str) -> Result<String> {
    let found = match kind {
        "audit_finding" => {
            let mut response = handle
                .conn()
                .query("SELECT title FROM type::record('audit_finding', $id)")
                .bind(("id", id.to_string()))
                .await
                .map_err(AppError::from)?;
            let found: Option<Title> = response.take(0).map_err(AppError::from)?;
            found.map(|row| row.title)
        }
        _ => xlarge_module_quality::published::title_of(handle, kind, id).await?,
    };
    found
        .map(|title| title.trim().to_string())
        .filter(|title| !title.is_empty())
        .ok_or_else(|| AppError::not_found("qms.no_such_source").on_field("id"))
}

async fn find(handle: &Handle, kind: &str, id: &str) -> Result<Option<Found>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, number, state FROM capa \
             WHERE source_kind = $kind AND source_id = $id LIMIT 1",
        )
        .bind(("kind", kind.to_string()))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn opened(capa: Capa, already: bool) -> Opened {
    Opened {
        id: capa.row.id.clone(),
        number: capa.row.number.clone(),
        already,
        capa,
    }
}

/// Quality left `capa_opened` as the place, and writes it itself: once, and
/// only while the record is still being worked. An audit finding and an
/// incident keep no such mark.
async fn mark_opened(ctx: &Ctx, kind: &str, source: &str) -> Result<()> {
    xlarge_module_quality::published::mark_capa_opened(ctx.handle(), kind, source).await
}

pub async fn row(handle: &Handle, id: &str) -> Result<CapaRow> {
    let mut response = handle
        .conn()
        .query(format!("SELECT {FIELDS} FROM type::record('capa', $id)"))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<CapaRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("qms.no_such_capa").on_field("id"))
}

async fn actions_of(handle: &Handle, capa: &str) -> Result<Vec<ActionRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ACTION_FIELDS} FROM capa_action \
             WHERE capa = type::record('capa', $capa) ORDER BY due_on ASC, id ASC"
        ))
        .bind(("capa", capa.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn causes_of(handle: &Handle, capa: &str) -> Result<Vec<CauseRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {CAUSE_FIELDS} FROM capa_cause \
             WHERE capa = type::record('capa', $capa) ORDER BY category ASC"
        ))
        .bind(("capa", capa.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn effect_of(handle: &Handle, capa: &str) -> Result<Option<EffectivenessRow>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {EFFECT_FIELDS} FROM capa_effectiveness \
             WHERE capa = type::record('capa', $capa) LIMIT 1"
        ))
        .bind(("capa", capa.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

fn assemble(
    row: CapaRow,
    actions: Vec<ActionRow>,
    causes: Vec<CauseRow>,
    effectiveness: Option<EffectivenessRow>,
) -> Capa {
    let open = row.state != "closed";
    let can_start = row.state == "open";
    let ready = row.state == "in_progress"
        && !actions.is_empty()
        && actions.iter().all(|action| action.done)
        && effectiveness.is_some();
    Capa {
        row,
        actions,
        causes,
        effectiveness,
        open,
        ready,
        can_start,
    }
}

pub async fn get(ctx: &Ctx, id: &str) -> Result<Capa> {
    let row = row(ctx.handle(), id).await?;
    let actions = actions_of(ctx.handle(), &row.id).await?;
    let causes = causes_of(ctx.handle(), &row.id).await?;
    let effectiveness = effect_of(ctx.handle(), &row.id).await?;
    Ok(assemble(row, actions, causes, effectiveness))
}

/// Not closed, unless a state is asked for. `all` is every one.
pub async fn list(ctx: &Ctx, filter: Filter) -> Result<Listing<CapaRow>> {
    let page = Page {
        cursor: filter.cursor,
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query,
    };
    let mut conditions: Vec<&str> = Vec::new();
    match tidy(filter.state).as_deref() {
        None => conditions.push("state != 'closed'"),
        Some("all") => {}
        Some("open") => conditions.push("state = 'open'"),
        Some("in_progress") => conditions.push("state = 'in_progress'"),
        Some("closed") => conditions.push("state = 'closed'"),
        Some(_) => return Err(AppError::new("qms.no_such_state").on_field("state")),
    }
    let binds = page.query_binds();
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(number) CONTAINS fn::fold_key($query) \
              OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "capa",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &CapaRow| Cursor::by_id(row.id.clone()),
    )
    .await
}

/// Open one CAPA for a source, or return the one it already has.
pub async fn open_for(ctx: &Ctx, kind: &str, source: &str) -> Result<Opened> {
    let kind = kind.trim();
    let source = source.trim();
    if !SOURCE_KINDS.contains(&kind) {
        return Err(AppError::not_found("qms.no_such_source").on_field("kind"));
    }
    if source.is_empty() {
        return Err(AppError::not_found("qms.no_such_source").on_field("id"));
    }
    if let Some(existing) = find(ctx.handle(), kind, source).await? {
        mark_opened(ctx, kind, source).await?;
        return Ok(opened(get(ctx, &existing.id).await?, true));
    }
    let title = source_title(ctx.handle(), kind, source).await?;
    if QUALITY_MARKS.contains(&kind) {
        ctx.refuse_read_only("quality", "qms.open")?;
    }
    let id = ids::new_id();
    let take = numbered(ctx).await?;
    let wrote = {
        let _one_at_a_time = series::hold(ctx.handle()).await;
        ctx.handle()
            .guarded(format!(
                "{take}
                 CREATE type::record('capa', $id) SET number = $number, title = $title,
                     source_kind = $kind, source_id = $source,
                     opened_by = type::record('app_user', $by);"
            ))
            .bind("id", &id)
            .bind("title", &title)
            .bind("kind", kind.to_string())
            .bind("source", source.to_string())
            .bind("by", ctx.actor())
            .run()
            .await
    };
    if let Err(err) = wrote {
        if duplicate(&err, "capa_source")
            && let Some(existing) = find(ctx.handle(), kind, source).await?
        {
            mark_opened(ctx, kind, source).await?;
            return Ok(opened(get(ctx, &existing.id).await?, true));
        }
        return Err(err);
    }
    mark_opened(ctx, kind, source).await?;
    Ok(opened(get(ctx, &id).await?, false))
}

/// Read the bridge. It does not open one.
pub async fn for_source(ctx: &Ctx, kind: &str, source: &str) -> Result<Bridge> {
    let kind = kind.trim();
    let source = source.trim();
    if !SOURCE_KINDS.contains(&kind) || source.is_empty() {
        return Ok(Bridge::absent());
    }
    Ok(match find(ctx.handle(), kind, source).await? {
        None => Bridge::absent(),
        Some(found) => Bridge {
            absent: false,
            present: true,
            id: Some(found.id),
            number: Some(found.number),
            state: Some(found.state),
        },
    })
}

async fn live(ctx: &Ctx, id: &str, version: i64) -> Result<Capa> {
    let found = get(ctx, id).await?;
    if !found.open {
        return Err(AppError::new("qms.closed").on_field("state"));
    }
    stale(found.row.version, version)?;
    Ok(found)
}

/// The only step out of open.
pub async fn start(ctx: &Ctx, at: At) -> Result<Capa> {
    let found = live(ctx, &at.id, at.version).await?;
    if found.row.state != "open" {
        return Err(AppError::new("qms.cannot_move").on_field("state"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('capa', $id) SET state = 'in_progress',
                 version = version + 1
             WHERE version = $version AND state = 'open' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &found.row.id)
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

/// Closed only from in progress, with every action done and effectiveness written.
pub async fn close(ctx: &Ctx, at: At) -> Result<Capa> {
    let found = get(ctx, &at.id).await?;
    if !found.open {
        return Err(AppError::new("qms.closed").on_field("state"));
    }
    stale(found.row.version, at.version)?;
    if found.row.state != "in_progress" {
        return Err(AppError::new("qms.cannot_move").on_field("state"));
    }
    if !found.ready {
        return Err(AppError::new("qms.not_ready"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $actions = array::len(SELECT VALUE id FROM capa_action WHERE capa = type::record('capa', $id));
             LET $open = array::len(SELECT VALUE id FROM capa_action WHERE capa = type::record('capa', $id) AND done = false);
             LET $effect = array::len(SELECT VALUE id FROM capa_effectiveness WHERE capa = type::record('capa', $id));
             IF $actions = 0 OR $open > 0 OR $effect = 0 {{ THROW '{NOT_READY}' }};
             LET $changed = (UPDATE type::record('capa', $id) SET state = 'closed',
                 closed_at = time::now(), version = version + 1
             WHERE version = $version AND state = 'in_progress' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &found.row.id)
        .bind("version", at.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

pub async fn add_action(ctx: &Ctx, input: NewAction) -> Result<Capa> {
    let found = live(ctx, &input.id, input.version).await?;
    if !ACTION_KINDS.contains(&input.kind.trim()) {
        return Err(AppError::new("qms.no_such_kind").on_field("kind"));
    }
    let what = limited(&input.what, 2000, "qms.say_what", "what")?;
    let due_on = day(&input.due_on, "dueOn")?;
    let assignee = tidy(Some(input.assignee))
        .ok_or_else(|| AppError::not_found("qms.no_such_person").on_field("assignee"))?;
    let person = xlarge_platform::identity::get_user(ctx.handle(), &assignee)
        .await
        .map_err(|_| {
            AppError::not_found("qms.no_such_person")
                .with("email", &assignee)
                .on_field("assignee")
        })?;
    let action = ids::new_id();
    ctx.handle()
        .guarded(format!(
            "CREATE type::record('capa_action', $action) SET
                 capa = type::record('capa', $id), kind = $kind, what = $what,
                 assignee = type::record('app_user', $assignee), due_on = $due_on;
             LET $changed = (UPDATE type::record('capa', $id) SET version = version + 1
                 WHERE version = $version AND state != 'closed' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("action", &action)
        .bind("id", &found.row.id)
        .bind("kind", input.kind.trim().to_string())
        .bind("what", what)
        .bind("assignee", person.id)
        .bind("due_on", due_on)
        .bind("version", input.version)
        .run()
        .await?;
    get(ctx, &found.row.id).await
}

async fn action_row(handle: &Handle, id: &str) -> Result<ActionRow> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {ACTION_FIELDS} FROM type::record('capa_action', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<ActionRow> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("qms.no_such_action").on_field("id"))
}

/// Finish one action. The row a person clicks sends only the action's id.
pub async fn finish_action(ctx: &Ctx, id: &str) -> Result<Capa> {
    let action = action_row(ctx.handle(), id).await?;
    if action.done {
        return Err(AppError::new("qms.action_done").on_field("done"));
    }
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('capa_action', $id) SET done = true,
                 done_at = time::now(), version = version + 1
             WHERE done = false RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{ACTION_DONE}' }};
             UPDATE type::record('capa', $capa) SET version = version + 1
             WHERE state != 'closed';"
        ))
        .bind("id", &action.id)
        .bind("capa", &action.capa)
        .run()
        .await?;
    get(ctx, &action.capa).await
}

pub async fn add_cause(ctx: &Ctx, input: NewCause) -> Result<Capa> {
    let found = live(ctx, &input.id, input.version).await?;
    let category = input.category.trim();
    if !CATEGORIES.contains(&category) {
        return Err(AppError::new("qms.no_such_category").on_field("category"));
    }
    let note = match tidy(input.note) {
        Some(note) if note.chars().count() > 2000 => {
            return Err(AppError::new("qms.say_what").on_field("note"));
        }
        other => other,
    };
    if causes_of(ctx.handle(), &found.row.id)
        .await?
        .iter()
        .any(|cause| cause.category == category)
    {
        return Err(AppError::conflict("qms.cause_kept").on_field("category"));
    }
    let cause = ids::new_id();
    let wrote = ctx
        .handle()
        .guarded(format!(
            "CREATE type::record('capa_cause', $cause) SET
                 capa = type::record('capa', $id), category = $category, note = $note ?? NONE;
             LET $changed = (UPDATE type::record('capa', $id) SET version = version + 1
                 WHERE version = $version AND state != 'closed' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("cause", &cause)
        .bind("id", &found.row.id)
        .bind("category", category.to_string())
        .bind("note", note)
        .bind("version", input.version)
        .run()
        .await;
    if let Err(err) = wrote {
        if duplicate(&err, "capa_cause_once") {
            return Err(AppError::conflict("qms.cause_kept").on_field("category"));
        }
        return Err(err);
    }
    get(ctx, &found.row.id).await
}

pub async fn record_effectiveness(ctx: &Ctx, input: NewEffectiveness) -> Result<Capa> {
    let found = live(ctx, &input.id, input.version).await?;
    if found.effectiveness.is_some() {
        return Err(AppError::conflict("qms.effectiveness_kept"));
    }
    let note = match tidy(input.note) {
        Some(note) if note.chars().count() > 2000 => {
            return Err(AppError::new("qms.say_what").on_field("note"));
        }
        other => other,
    };
    let checked_on = match tidy(input.checked_on) {
        Some(day_text) => day(&day_text, "checkedOn")?,
        None => ctx.today().to_string(),
    };
    let effect = ids::new_id();
    let wrote = ctx
        .handle()
        .guarded(format!(
            "CREATE type::record('capa_effectiveness', $effect) SET
                 capa = type::record('capa', $id), effective = $effective, note = $note ?? NONE,
                 checked_by = type::record('app_user', $by), checked_on = $checked_on;
             LET $changed = (UPDATE type::record('capa', $id) SET version = version + 1
                 WHERE version = $version AND state != 'closed' RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("effect", &effect)
        .bind("id", &found.row.id)
        .bind("effective", input.effective)
        .bind("note", note)
        .bind("by", ctx.actor())
        .bind("checked_on", checked_on)
        .bind("version", input.version)
        .run()
        .await;
    if let Err(err) = wrote {
        if duplicate(&err, "capa_effectiveness_once") {
            return Err(AppError::conflict("qms.effectiveness_kept"));
        }
        return Err(err);
    }
    get(ctx, &found.row.id).await
}
