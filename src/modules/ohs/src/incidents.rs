//! Incidents and near misses (spec 115): reported by anybody who signs in,
//! investigated by whom a manager names, their causes written and their
//! actions opened as jobs, closed when every job is done, reopened with a
//! reason.
//!
//! Who was hurt and how is health data, a special category under KVKK. It is
//! read only by the workspace's health readers, whom the owner names person by
//! person — not a permission, since an owner holds every permission — and is
//! never sent to anybody else, even in part. The actions that carry it mark it
//! personal, so the chain keeps the incident's code and never the details.

use chrono::{Datelike, Utc};
use surrealdb::types::SurrealValue;
use xlarge_platform::clock::instant;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    Action, At, Causing, Figures, HealthChange, Incident, IncidentFilter, IncidentRow,
    Investigating, Listed, MonthCount, NewAction, Reader, Reopening, Reporting,
};

/// The series an incident is numbered from: ISG-2026-0001.
pub const SERIES: &str = "ohs.incident";

pub const KINDS: [&str; 3] = ["injury", "near_miss", "damage"];

const FIELDS: &str = "record::id(id) AS id, code, kind, occurred_at, department, place, what, \
     IF hurt_employee = NONE THEN NONE ELSE record::id(hurt_employee) END AS hurt_employee, \
     hurt_other, injury, photo, state, \
     IF investigator = NONE THEN NONE ELSE investigator.email END AS investigator, \
     causes, jobs, reason, record::id(reported_by) AS reported_by, \
     reported_by.email AS reporter, created_at, closed_at, version";

const STALE: &str = "{\"code\":\"ohs.stale\",\"field\":\"version\"}";

fn stale(id: &str) -> AppError {
    AppError::new("ohs.stale")
        .with("id", id)
        .on_field("version")
}

pub fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "ohs.admin")
}

fn reads_the_register(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "ohs.read")
}

// ───────────────────────────── health readers ─────────────────────────────

/// The accounts named to read the health details.
pub async fn reader_ids(handle: &Handle) -> Result<Vec<String>> {
    let mut found = handle
        .conn()
        .query(
            "SELECT VALUE health_readers.map(|$r| record::id($r))
                 FROM type::record('ohs_settings', 'the')",
        )
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Vec<String>> = found.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next().unwrap_or_default())
}

/// Whether this person reads the health details.
pub async fn is_health_reader(ctx: &Ctx) -> Result<bool> {
    Ok(ctx.principal().kind == "person"
        && reader_ids(ctx.handle())
            .await?
            .iter()
            .any(|id| id == ctx.actor()))
}

/// The health readers, as a screen lists them: names and addresses, nothing
/// of anybody's health.
pub async fn readers(handle: &Handle) -> Result<Vec<Reader>> {
    let mut out = Vec::new();
    for id in reader_ids(handle).await? {
        if let Ok(user) = xlarge_platform::identity::get_by_id(handle, &id).await {
            out.push(Reader {
                id: user.id,
                email: user.email,
                name: user.name,
            });
        }
    }
    Ok(out)
}

/// A person named a health reader, or taken off the list, by the owner alone:
/// the chain keeps who did it, whom and when, as it keeps every write.
pub async fn name_reader(ctx: &Ctx, person: &str, reads: bool) -> Result<Vec<Reader>> {
    if !ctx.administers_workspace() {
        return Err(AppError::forbidden("ohs.owner_names_readers"));
    }
    let handle = ctx.handle();
    let user = xlarge_platform::identity::get_user(handle, person.trim())
        .await
        .map_err(|_| {
            AppError::not_found("ohs.no_such_person")
                .with("person", person.trim())
                .on_field("person")
        })?;
    let listed = reader_ids(handle).await?.contains(&user.id);
    if reads && listed {
        return Err(AppError::new("ohs.reads_already").on_field("person"));
    }
    if !reads && !listed {
        return Err(AppError::new("ohs.reads_not").on_field("person"));
    }
    handle
        .guarded(
            "UPSERT type::record('ohs_settings', 'the') SET
                 health_readers = IF $reads
                     THEN array::union(health_readers ?? [], [type::record('app_user', $user)])
                     ELSE array::complement(health_readers ?? [], [type::record('app_user', $user)]) END,
                 version = (version ?? 0) + 1;",
        )
        .bind("user", &user.id)
        .bind("reads", reads)
        .run()
        .await?;
    readers(handle).await
}

// ─────────────────────────────── incidents ───────────────────────────────

pub async fn row(handle: &Handle, id: &str) -> Result<IncidentRow> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('ohs_incident', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<IncidentRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("ohs.no_such_incident").with("id", id))
}

/// An incident as this person is shown it: the health details only to a
/// health reader.
async fn shown(ctx: &Ctx, row: IncidentRow, reader: bool) -> Result<Listed> {
    let handle = ctx.handle();
    let department_name = match &row.department {
        Some(department) => xlarge_module_departments::published::by_id(handle, department)
            .await?
            .map(|found| found.name),
        None => None,
    };
    let (hurt_employee, hurt_other, injury) = if reader {
        let hurt_name = match &row.hurt_employee {
            Some(card) => xlarge_module_employees::published::card(handle, card)
                .await?
                .map(|found| found.name),
            None => row.hurt_other.clone(),
        };
        (row.hurt_employee.clone(), hurt_name, row.injury.clone())
    } else {
        (None, None, None)
    };
    let when = xlarge_platform::clock::stamp(row.occurred_at, ctx.timezone());
    Ok(Listed {
        has_photo: row.photo.is_some(),
        id: row.id,
        code: row.code,
        kind: row.kind,
        occurred_at: row.occurred_at,
        when,
        department: row.department,
        department_name,
        place: row.place,
        what: row.what,
        state: row.state,
        investigator: row.investigator,
        causes: row.causes,
        reason: row.reason,
        reporter: row.reporter,
        created_at: row.created_at,
        closed_at: row.closed_at,
        version: row.version,
        hurt_employee,
        hurt_other,
        injury,
    })
}

/// One incident: its reporter's, or anybody's to whoever reads the register.
pub async fn incident(ctx: &Ctx, id: &str) -> Result<Incident> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    if row.reported_by != ctx.actor() && !reads_the_register(ctx) {
        return Err(AppError::forbidden("ohs.not_yours"));
    }
    let reader = is_health_reader(ctx).await?;
    let no_health_readers = reader_ids(handle).await?.is_empty();
    let actions = if ctx.workspace_has("work_orders") {
        xlarge_module_work_orders::published::jobs(handle, &row.jobs)
            .await?
            .into_iter()
            .map(|job| Action {
                done: xlarge_module_work_orders::published::is_done(&job),
                id: job.id,
                code: job.code,
                title: job.title,
                state: job.state,
            })
            .collect()
    } else {
        Vec::new()
    };
    let admin = is_admin(ctx);
    let worker = may_work(ctx, &row).await.is_ok();
    let investigating = in_state(&row, INVESTIGATING).is_ok();
    let in_actions = in_state(&row, ACTIONS).is_ok();
    let state = row.state.clone();
    Ok(Incident {
        reported: state == "reported",
        investigating,
        in_actions,
        closed: state == "closed",
        may_investigate: admin && state == "reported",
        may_work: worker && (investigating || in_actions),
        may_write_causes: worker && investigating,
        may_add_action: worker && action_ready(ctx, &row).is_ok(),
        may_close: admin && in_actions,
        may_reopen: admin && state == "closed",
        health_reader: reader,
        no_health_readers,
        actions,
        listed: shown(ctx, row, reader).await?,
    })
}

/// The register, newest first: by state and kind, searched by number and
/// words; without the health details unless this person reads them.
pub async fn list(ctx: &Ctx, filter: IncidentFilter, mine: bool) -> Result<Listing<Listed>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = Vec::new();
    let mut binds = page.query_binds();
    if mine {
        conditions.push("reported_by = type::record('app_user', $me)");
        binds.push(("me", serde_json::json!(ctx.actor())));
    }
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(kind) = tidy(filter.kind).filter(|kind| kind != "all") {
        conditions.push("kind = $kind");
        binds.push(("kind", serde_json::json!(kind)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(what) CONTAINS fn::fold_key($query))",
        );
    }
    let listing = xlarge_platform::page::read(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "ohs_incident",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &IncidentRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let reader = is_health_reader(ctx).await?;
    let mut rows = Vec::new();
    for row in listing.rows {
        rows.push(shown(ctx, row, reader).await?);
    }
    Ok(Listing {
        rows,
        next_cursor: listing.next_cursor,
    })
}

async fn the_series(handle: &Handle) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: SERIES.into(),
            prefix: "ISG-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

async fn a_department(handle: &Handle, named: Option<String>) -> Result<Option<String>> {
    let Some(named) = tidy(named) else {
        return Ok(None);
    };
    let found = match xlarge_module_departments::published::by_code(handle, &named).await? {
        Some(found) => Some(found),
        None => xlarge_module_departments::published::by_id(handle, &named).await?,
    };
    found.map(|found| Some(found.id)).ok_or_else(|| {
        AppError::not_found("ohs.no_such_department")
            .with("department", named)
            .on_field("department")
    })
}

async fn a_card(handle: &Handle, named: Option<String>) -> Result<Option<String>> {
    let Some(named) = tidy(named) else {
        return Ok(None);
    };
    let card = named.trim_start_matches("employees:").to_string();
    match xlarge_module_employees::published::card(handle, &card).await? {
        Some(found) => Ok(Some(found.id)),
        None => Err(AppError::not_found("ohs.no_such_employee").on_field("hurtEmployee")),
    }
}

async fn a_photo(handle: &Handle, file: Option<String>) -> Result<Option<String>> {
    let Some(file) = tidy(file) else {
        return Ok(None);
    };
    let found = xlarge_platform::files::get(handle, &file)
        .await
        .map_err(|_| AppError::not_found("ohs.no_such_file").on_field("photo"))?;
    if found.retention == "scratch" || found.removed_at.is_some() {
        return Err(AppError::new("ohs.no_such_file").on_field("photo"));
    }
    Ok(Some(found.id))
}

/// A new incident, reported, numbered, by anybody who signs in; the managers
/// told, without a word of anybody's health.
pub async fn report(ctx: &Ctx, input: Reporting) -> Result<Incident> {
    let handle = ctx.handle();
    if !KINDS.contains(&input.kind.as_str()) {
        return Err(AppError::new("ohs.bad_kind").on_field("kind"));
    }
    let occurred_at = instant(input.occurred_at.trim(), ctx.timezone())
        .ok_or_else(|| AppError::new("ohs.bad_moment").on_field("occurredAt"))?;
    if occurred_at > ctx.now() {
        return Err(AppError::new("ohs.in_the_future").on_field("occurredAt"));
    }
    let what =
        tidy(Some(input.what)).ok_or_else(|| AppError::new("ohs.what_needed").on_field("what"))?;
    let department = a_department(handle, input.department).await?;
    let hurt_employee = a_card(handle, input.hurt_employee).await?;
    let photo = a_photo(handle, input.photo).await?;
    the_series(handle).await?;
    let period = series::period_at(series::Reset::Yearly, occurred_at, ctx.timezone());
    let take = series::taking(SERIES, &period, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, SERIES, &period, async {
        handle
            .conn()
            .query("SELECT VALUE code FROM ohs_incident")
            .await?
            .check()
    })
    .await?;
    handle
        .guarded(format!(
            "{take}
             CREATE type::record('ohs_incident', $id) SET code = $code, kind = $kind,
                 occurred_at = <datetime> $occurred_at, department = $department ?? NONE,
                 place = $place ?? NONE, what = $what,
                 hurt_employee = IF ($hurt_employee ?? NONE) = NONE THEN NONE
                     ELSE type::record('employees', $hurt_employee) END,
                 hurt_other = $hurt_other ?? NONE, injury = $injury ?? NONE,
                 photo = $photo ?? NONE, reported_by = type::record('app_user', $me);"
        ))
        .bind("id", &id)
        .bind("kind", &input.kind)
        .bind("occurred_at", occurred_at)
        .bind("department", department)
        .bind("place", tidy(input.place))
        .bind("what", what)
        .bind("hurt_employee", hurt_employee)
        .bind("hurt_other", tidy(input.hurt_other))
        .bind("injury", tidy(input.injury))
        .bind("photo", photo.clone())
        .bind("me", ctx.actor())
        .run()
        .await?;
    drop(_one_at_a_time);
    if let Some(photo) = &photo {
        xlarge_platform::files::set_about(handle, photo, Some(&format!("ohs_incident:{id}")))
            .await?;
    }
    let made = row(handle, &id).await?;
    // The number is already taken. A failed bell is the job's to retry;
    // handing that error back makes the caller report again and take another.
    let _ = tell(
        ctx,
        &made,
        To::Role(xlarge_platform::identity::Role::Manager),
        "reported",
    )
    .await;
    incident(ctx, &id).await
}

/// The health details written or put right, by a health reader alone.
pub async fn set_health(ctx: &Ctx, change: HealthChange) -> Result<Incident> {
    if !is_health_reader(ctx).await? {
        return Err(AppError::forbidden("ohs.not_a_health_reader"));
    }
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    let hurt_employee = match change.hurt_employee {
        Some(card) => a_card(handle, Some(card)).await?,
        None => was.hurt_employee.clone(),
    };
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('ohs_incident', $id) SET
                 hurt_employee = IF ($hurt_employee ?? NONE) = NONE THEN NONE
                     ELSE type::record('employees', $hurt_employee) END,
                 hurt_other = IF $set_other THEN $hurt_other ?? NONE ELSE hurt_other END,
                 injury = IF $set_injury THEN $injury ?? NONE ELSE injury END,
                 version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("hurt_employee", hurt_employee)
        .bind("set_other", change.hurt_other.is_some())
        .bind("hurt_other", tidy(change.hurt_other))
        .bind("set_injury", change.injury.is_some())
        .bind("injury", tidy(change.injury))
        .run()
        .await?;
    incident(ctx, &was.id).await
}

/// One step from the state it is in, at the version read.
async fn step(
    ctx: &Ctx,
    at: At,
    from: &str,
    to: &str,
    set: &'static str,
    said: Option<String>,
    who: Option<String>,
) -> Result<IncidentRow> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    in_state(&was, from)?;
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('ohs_incident', $id) SET state = $to, {set},
                 version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", at.version)
        .bind("from", from)
        .bind("to", to)
        .bind("said", said)
        .bind("who", who)
        .bind("now", ctx.now())
        .run()
        .await?;
    row(handle, &was.id).await
}

/// The investigation begun by a manager, who names its investigator, told.
pub async fn investigate(ctx: &Ctx, input: Investigating) -> Result<Incident> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("ohs.not_yours"));
    }
    let user = xlarge_platform::identity::get_user(ctx.handle(), input.investigator.trim())
        .await
        .map_err(|_| {
            AppError::not_found("ohs.no_such_person")
                .with("person", input.investigator.trim())
                .on_field("investigator")
        })?;
    let now = step(
        ctx,
        At {
            id: input.id,
            version: input.version,
        },
        "reported",
        "investigating",
        "investigator = type::record('app_user', $who)",
        None,
        Some(user.id.clone()),
    )
    .await?;
    tell(ctx, &now, To::Person(user.id), "investigate").await?;
    incident(ctx, &now.id).await
}

const INVESTIGATING: &str = "investigating";
const ACTIONS: &str = "actions";

fn in_state(was: &IncidentRow, from: &str) -> Result<()> {
    if was.state != from {
        return Err(AppError::new("ohs.not_now").on_field("state"));
    }
    Ok(())
}

fn action_ready(ctx: &Ctx, was: &IncidentRow) -> Result<()> {
    in_state(was, ACTIONS)?;
    if !ctx.workspace_has("work_orders") {
        return Err(AppError::new("ohs.no_work_orders"));
    }
    Ok(())
}

async fn may_work(ctx: &Ctx, row: &IncidentRow) -> Result<()> {
    let me = my_email(ctx).await?;
    if is_admin(ctx) || row.investigator.as_deref() == Some(&me) {
        Ok(())
    } else {
        Err(AppError::forbidden("ohs.not_yours"))
    }
}

async fn my_email(ctx: &Ctx) -> Result<String> {
    Ok(
        xlarge_platform::identity::get_by_id(ctx.handle(), ctx.actor())
            .await?
            .email,
    )
}

/// Its causes written, by its investigator or a manager: on to its actions.
pub async fn to_actions(ctx: &Ctx, input: Causing) -> Result<Incident> {
    let was = row(ctx.handle(), &input.id).await?;
    may_work(ctx, &was).await?;
    let causes = tidy(Some(input.causes))
        .ok_or_else(|| AppError::new("ohs.causes_needed").on_field("causes"))?;
    let now = step(
        ctx,
        At {
            id: input.id,
            version: input.version,
        },
        INVESTIGATING,
        ACTIONS,
        "causes = $said",
        Some(causes),
        None,
    )
    .await?;
    incident(ctx, &now.id).await
}

/// An action and its work_orders job, linked on the incident in one
/// transaction, which a close at the same moment meets.
pub async fn add_action(ctx: &Ctx, input: NewAction) -> Result<Incident> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_work(ctx, &was).await?;
    action_ready(ctx, &was)?;
    let title = tidy(Some(input.title))
        .ok_or_else(|| AppError::new("ohs.title_needed").on_field("title"))?;
    let kind = tidy(input.kind).unwrap_or_else(|| "general".into());
    if !matches!(kind.as_str(), "general" | "inspection") {
        return Err(AppError::new("ohs.bad_action_kind").on_field("kind"));
    }
    let incident_id = was.id.clone();
    xlarge_module_work_orders::published::open_with(
        ctx,
        xlarge_module_work_orders::published::Opening {
            title: format!("{} {title}", was.code),
            kind,
            due_on: tidy(input.due_on),
            description: None,
            person: tidy(input.person),
        },
        move |write, job| {
            write
                .and(
                    "LET $linked = (UPDATE type::record('ohs_incident', $ohs_incident) SET
                         jobs = array::union(jobs, [$ohs_job]), version = version + 1
                         WHERE state = 'actions' RETURN VALUE id);
                     IF array::len($linked) = 0 {
                         THROW '{\"code\":\"ohs.not_now\",\"field\":\"state\"}'
                     };",
                )
                .bind("ohs_incident", incident_id)
                .bind("ohs_job", job)
        },
    )
    .await?;
    incident(ctx, &was.id).await
}

/// Closed by a manager when every action's job is closed or cancelled, at
/// the version read: an action added at the same moment moves the version,
/// and the close is refused.
pub async fn close(ctx: &Ctx, at: At) -> Result<Incident> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("ohs.not_yours"));
    }
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    if ctx.workspace_has("work_orders") {
        let jobs = xlarge_module_work_orders::published::jobs(handle, &was.jobs).await?;
        if let Some(open) = jobs
            .iter()
            .find(|job| !xlarge_module_work_orders::published::is_done(job))
        {
            return Err(AppError::new("ohs.actions_open")
                .with("job", &open.code)
                .on_field("state"));
        }
    }
    let now = step(
        ctx,
        at,
        "actions",
        "closed",
        "closed_at = <datetime> $now, reason = NONE",
        None,
        None,
    )
    .await?;
    incident(ctx, &now.id).await
}

/// Reopened by a manager, with the reason: back to investigating.
pub async fn reopen(ctx: &Ctx, input: Reopening) -> Result<Incident> {
    if !is_admin(ctx) {
        return Err(AppError::forbidden("ohs.not_yours"));
    }
    let reason = tidy(Some(input.reason))
        .ok_or_else(|| AppError::new("ohs.reason_needed").on_field("reason"))?;
    let now = step(
        ctx,
        At {
            id: input.id,
            version: input.version,
        },
        "closed",
        "investigating",
        "reason = $said, closed_at = NONE",
        Some(reason),
        None,
    )
    .await?;
    incident(ctx, &now.id).await
}

/// How many incidents a year, by kind and month, and how many are open:
/// counts, never a name or a word of anybody's health.
pub async fn figures(ctx: &Ctx, year: Option<i32>) -> Result<Figures> {
    let year = year.unwrap_or_else(|| ctx.today().date.year());
    let mut found = ctx
        .handle()
        .conn()
        .query("SELECT kind, occurred_at, state FROM ohs_incident")
        .await
        .map_err(AppError::from)?;
    #[derive(serde::Deserialize, SurrealValue)]
    struct Counted {
        kind: String,
        occurred_at: chrono::DateTime<Utc>,
        state: String,
    }
    let rows: Vec<Counted> = found.take(0).map_err(AppError::from)?;
    let mut months: Vec<MonthCount> = (1..=12)
        .map(|month| MonthCount {
            month: format!("{year:04}-{month:02}"),
            injury: 0,
            near_miss: 0,
            damage: 0,
        })
        .collect();
    let mut out = Figures {
        year,
        injury: 0,
        near_miss: 0,
        damage: 0,
        open: rows.iter().filter(|row| row.state != "closed").count(),
        months: Vec::new(),
    };
    for row in &rows {
        let local = xlarge_platform::clock::LocalDay::of(row.occurred_at, ctx.timezone()).date;
        if local.year() != year {
            continue;
        }
        let Some(month) = months.get_mut(local.month0() as usize) else {
            continue;
        };
        match row.kind.as_str() {
            "injury" => {
                out.injury += 1;
                month.injury += 1;
            }
            "near_miss" => {
                out.near_miss += 1;
                month.near_miss += 1;
            }
            _ => {
                out.damage += 1;
                month.damage += 1;
            }
        }
    }
    out.months = months;
    Ok(out)
}

/// Somebody told of an incident's move: its code and kind only.
async fn tell(ctx: &Ctx, row: &IncidentRow, to: To, what: &str) -> Result<()> {
    if let To::Person(person) = &to
        && person == ctx.actor()
    {
        return Ok(());
    }
    let whom = match &to {
        To::Person(person) => person.clone(),
        To::Role(role) => format!("{role:?}"),
    };
    let code = format!("ohs.alert.{what}");
    let rule = format!("ohs.{what}@{}@{whom}", row.version);
    xlarge_platform::notify::raise(
        ctx.handle(),
        Message::to(to, &code)
            .with(serde_json::json!({ "code": row.code, "kind": row.kind }))
            .pointing_at("screen:ohs.incident")
            .once_about(rule, row.id.clone())
            .sent_by(ctx.actor().to_string()),
    )
    .await
    .map(|_| ())
}
