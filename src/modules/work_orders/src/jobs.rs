//! Jobs (spec 110): written, given to people, moved one step at a time, and
//! closed by somebody other than whoever asked for the close.
//!
//! Every move is its own action, refused out of turn and at a version other
//! than the one read (771). The people a job is given to, and those it is
//! taken from, are told on their bell; when it moves, its people are, each
//! once per move, never the person who moved it.

use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::notify::{Message, To};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::series;
use xlarge_platform::wire::tidy;

use crate::model::{
    At, Figures, Giving, Job, JobChange, JobFilter, JobRow, Listed, Named, NewJob, Saying,
};

/// The series a job is numbered from: IS-2026-0001.
pub const SERIES: &str = "work_orders.job";

pub const KINDS: [&str; 4] = ["general", "test", "calibration", "inspection"];
pub const PRIORITIES: [&str; 4] = ["low", "normal", "high", "urgent"];

const FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, code, title, kind, priority, due_on, description, \
     people.map(|$p| { id: record::id($p), email: $p.email, name: $p.name }) AS people, \
     instrument, state, \
     IF asked_by = NONE THEN NONE ELSE record::id(asked_by) END AS asked_by, asked_note, \
     IF closed_by = NONE THEN NONE ELSE record::id(closed_by) END AS closed_by, reason, \
     started_at, asked_at, closed_at, cancelled_at, \
     record::id(created_by) AS created_by, created_at, version";

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

fn stale(id: &str) -> AppError {
    AppError::new("work_orders.stale")
        .with("id", id)
        .on_field("version")
}

fn is_admin(ctx: &Ctx) -> bool {
    xlarge_platform::permission::allows_for(ctx.principal(), "work_orders.admin")
}

/// Whether a job is due before today and still to be done (290).
pub fn overdue(row: &JobRow, today: &str) -> bool {
    !matches!(row.state.as_str(), "closed" | "cancelled")
        && row.due_on.as_deref().is_some_and(|due| due < today)
}

fn listed(row: JobRow, today: &str) -> Listed {
    let overdue = overdue(&row, today);
    let standing = if overdue {
        "overdue".to_string()
    } else {
        row.state.clone()
    };
    let who = row
        .people
        .iter()
        .map(|person| person.name.clone().unwrap_or_else(|| person.email.clone()))
        .collect::<Vec<_>>()
        .join(", ");
    Listed {
        row,
        overdue,
        standing,
        who,
    }
}

pub async fn row(handle: &Handle, id: &str) -> Result<JobRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('work_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<JobRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("work_orders.no_such_job").with("id", id))
}

/// One job, with what names it and what may be done with it now.
pub async fn job(ctx: &Ctx, id: &str) -> Result<Job> {
    let handle = ctx.handle();
    let row = row(handle, id).await?;
    let instrument_code = match &row.instrument {
        Some(instrument) if ctx.workspace_has("equipment") => {
            xlarge_module_equipment::published::by_id(handle, instrument)
                .await?
                .map(|found| found.code)
        }
        _ => None,
    };
    let named = if ctx.workspace_has("quality") {
        xlarge_module_quality::published::of_work_order(handle, &row.id)
            .await?
            .into_iter()
            .map(|one| Named {
                kind: one.kind,
                id: one.id,
                code: one.number,
                title: one.title,
            })
            .collect()
    } else {
        Vec::new()
    };
    let state = row.state.clone();
    let waiting = state == "waiting";
    Ok(Job {
        can_approve: waiting && another_approver(ctx, &row),
        listed: listed(row, &today(ctx)),
        instrument_code,
        named,
        open: state == "open",
        in_progress: state == "in_progress",
        waiting,
        live: !matches!(state.as_str(), "closed" | "cancelled"),
    })
}

/// The jobs, newest first: by state, kind and person, and searched by number
/// and title.
pub async fn list(ctx: &Ctx, filter: JobFilter) -> Result<Listing<Listed>> {
    let page = Page {
        cursor: filter.cursor.clone(),
        limit: filter.limit.and_then(|limit| u32::try_from(limit).ok()),
        query: filter.query.clone(),
    };
    let mut conditions: Vec<&'static str> = vec![READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(ctx.handle(), &mut binds);
    if let Some(state) = tidy(filter.state).filter(|state| state != "all") {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if let Some(kind) = tidy(filter.kind).filter(|kind| kind != "all") {
        conditions.push("kind = $kind");
        binds.push(("kind", serde_json::json!(kind)));
    }
    if let Some(person) = tidy(filter.person) {
        let user = xlarge_platform::identity::get_user(ctx.handle(), &person).await?;
        conditions.push("type::record('app_user', $person) INSIDE people");
        binds.push(("person", serde_json::json!(user.id)));
    }
    if page.searched().is_some() {
        conditions.push(
            "(fn::fold_key(code) CONTAINS fn::fold_key($query) OR fn::fold_key(title) CONTAINS fn::fold_key($query))",
        );
    }
    let listing = xlarge_platform::page::read_editor(
        ctx.handle(),
        xlarge_platform::page::Source {
            table: "work_order",
            fields: FIELDS,
            order_by: "id",
            sort_key: xlarge_platform::page::SortKey::Id,
            newest_first: true,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &JobRow| Cursor::by_id(row.id.clone()),
    )
    .await?;
    let today = today(ctx);
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|row| listed(row, &today))
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

/// A person who may be given a job of this company, by the address they sign
/// in with or by their account's id, in this workspace and able to sign in
/// (768).
async fn person(handle: &Handle, named: &str, company: &str) -> Result<String> {
    xlarge_platform::identity::person_for_work(handle, named, company)
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("work_orders.no_such_person")
                .with("person", named.trim())
                .on_field("person")
        })
}

fn one_of(value: &str, allowed: &[&str], code: &str, field: &str) -> Result<()> {
    if allowed.contains(&value) {
        Ok(())
    } else {
        Err(AppError::new(code).with("given", value).on_field(field))
    }
}

fn a_day(day: Option<String>) -> Result<Option<String>> {
    match tidy(day) {
        Some(day) => chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map(|_| Some(day))
            .map_err(|_| AppError::new("work_orders.bad_day").on_field("dueOn")),
        None => Ok(None),
    }
}

async fn the_series(handle: &Handle, key: &str) -> Result<()> {
    series::ensure(
        handle,
        series::NewSeries {
            key: key.into(),
            prefix: "IS-".into(),
            padding: 4,
            reset: series::Reset::Yearly,
            show_period: true,
        },
    )
    .await
    .map(|_| ())
}

/// The instrument a job names, by its code or its id, in the job's own company,
/// where the workspace has equipment.
pub(crate) async fn an_instrument(
    ctx: &Ctx,
    named: Option<String>,
    company: &str,
) -> Result<Option<String>> {
    let Some(named) = tidy(named) else {
        return Ok(None);
    };
    if !ctx.workspace_has("equipment") {
        return Err(AppError::new("work_orders.no_instruments").on_field("instrument"));
    }
    let handle = &ctx.handle().only_in(company)?;
    let found = match xlarge_module_equipment::published::by_code(handle, &named).await? {
        Some(found) => Some(found),
        None => xlarge_module_equipment::published::by_id(handle, &named).await?,
    };
    found.map(|found| Some(found.id)).ok_or_else(|| {
        AppError::not_found("work_orders.no_such_instrument")
            .with("code", named)
            .on_field("instrument")
    })
}

/// A new job, open (789), numbered, given to its people, who are told.
pub async fn create(ctx: &Ctx, input: NewJob) -> Result<Job> {
    create_with(ctx, input, |write, _| write).await
}

pub(crate) async fn create_with<'a, F>(ctx: &'a Ctx, input: NewJob, with_job: F) -> Result<Job>
where
    F: FnOnce(Guarded<'a>, &str) -> Guarded<'a>,
{
    let handle = ctx.handle();
    one_of(&input.kind, &KINDS, "work_orders.bad_kind", "kind")?;
    let priority = tidy(input.priority).unwrap_or_else(|| "normal".into());
    one_of(
        &priority,
        &PRIORITIES,
        "work_orders.bad_priority",
        "priority",
    )?;
    let due_on = a_day(input.due_on)?;
    let company_id = company::write_company(handle, None)?;
    let mut people = Vec::new();
    for named in input.person.into_iter().chain(input.people) {
        if named.trim().is_empty() {
            continue;
        }
        let id = person(handle, &named, &company_id).await?;
        if !people.contains(&id) {
            people.push(id);
        }
    }
    if people.len() > 20 {
        return Err(AppError::new("work_orders.too_many_people").on_field("people"));
    }
    let instrument = an_instrument(ctx, input.instrument, &company_id).await?;
    let series_key = company::series_key(SERIES, &company_id);
    the_series(handle, &series_key).await?;
    let period = series::period_now(handle, &series_key, ctx.timezone()).await?;
    let take = series::taking(&series_key, &period, "code")?;
    let id = ids::new_id();
    let _one_at_a_time = series::hold(handle).await;
    let write = handle
        .guarded(format!(
            "{take}
             CREATE type::record('work_order', $id) SET company = type::record('company', $company),
                 code = $code, title = $title,
                 kind = $kind, priority = $priority, due_on = $due_on ?? NONE,
                 description = $description ?? NONE,
                 people = $people.map(|$p| type::record('app_user', $p)),
                 instrument = $instrument ?? NONE,
                 created_by = type::record('app_user', $by);"
        ))
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("title", input.title.trim())
        .bind("kind", &input.kind)
        .bind("priority", &priority)
        .bind("due_on", due_on)
        .bind("description", tidy(input.description))
        .bind("people", &people)
        .bind("instrument", instrument)
        .bind("by", ctx.actor());
    with_job(write, &id).run().await?;
    drop(_one_at_a_time);
    let made = row(handle, &id).await?;
    for to in &people {
        tell(ctx, &made, to, "given").await;
    }
    job(ctx, &id).await
}

/// A job's fields at the version read; never its state or its people (763).
pub async fn update(ctx: &Ctx, change: JobChange) -> Result<Job> {
    let handle = ctx.handle();
    let was = row(handle, &change.id).await?;
    company::write_company(handle, Some(&was.company))?;
    ctx.remember(&was);
    may_move(ctx, &was)?;
    if let Some(kind) = &change.kind {
        one_of(kind, &KINDS, "work_orders.bad_kind", "kind")?;
    }
    if let Some(priority) = &change.priority {
        one_of(
            priority,
            &PRIORITIES,
            "work_orders.bad_priority",
            "priority",
        )?;
    }
    let due_on = match change.due_on {
        Some(day) => Some(a_day(day)?),
        None => None,
    };
    let instrument = match change.instrument.clone() {
        Some(named) => Some(an_instrument(ctx, named, &was.company).await?),
        None => None,
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('work_order', $id) SET
                 title = $title ?? title, kind = $kind ?? kind, priority = $priority ?? priority,
                 due_on = IF $set_due THEN $due_on ?? NONE ELSE due_on END,
                 description = IF $set_description THEN $description ?? NONE ELSE description END,
                 instrument = IF $set_instrument THEN $instrument ?? NONE ELSE instrument END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"work_orders.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("title", tidy(change.title))
        .bind("kind", change.kind)
        .bind("priority", change.priority)
        .bind("set_due", due_on.is_some())
        .bind("due_on", due_on.flatten())
        .bind("set_description", change.description.is_some())
        .bind("description", tidy(change.description.flatten()))
        .bind("set_instrument", instrument.is_some())
        .bind("instrument", instrument.flatten())
        .run()
        .await?;
    job(ctx, &change.id).await
}

/// Whether this person may move this job: a manager or the owner any job, an
/// operator their own.
fn may_move(ctx: &Ctx, job: &JobRow) -> Result<()> {
    if is_admin(ctx) || job.people.iter().any(|person| person.id == ctx.actor()) {
        Ok(())
    } else {
        Err(AppError::forbidden("work_orders.not_yours"))
    }
}

fn final_or_now(job: &JobRow) -> Result<()> {
    if matches!(job.state.as_str(), "closed" | "cancelled") {
        Err(AppError::new("work_orders.final").on_field("state"))
    } else {
        Ok(())
    }
}

/// One more person given the job, who is told.
pub async fn give(ctx: &Ctx, input: Giving) -> Result<Job> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    company::write_company(handle, Some(&was.company))?;
    if !is_admin(ctx) {
        return Err(AppError::forbidden("work_orders.not_yours"));
    }
    final_or_now(&was)?;
    let to = person(handle, &input.person, &was.company).await?;
    if was.people.iter().any(|person| person.id == to) {
        return Err(AppError::new("work_orders.already_given").on_field("person"));
    }
    if was.people.len() >= 20 {
        return Err(AppError::new("work_orders.too_many_people").on_field("person"));
    }
    people_at(
        ctx,
        &input.id,
        input.version,
        &was.company,
        "array::union(people, [$person])",
        &to,
    )
    .await?;
    let now = row(handle, &input.id).await?;
    tell(ctx, &now, &to, "given").await;
    job(ctx, &input.id).await
}

/// A person taken off the job, who is told; the job's state is left (788).
pub async fn take_off(ctx: &Ctx, input: Giving) -> Result<Job> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    company::write_company(handle, Some(&was.company))?;
    if !is_admin(ctx) {
        return Err(AppError::forbidden("work_orders.not_yours"));
    }
    final_or_now(&was)?;
    // Found among those who have it: one who has left the company still comes
    // off its job.
    let named = input.person.trim().trim_start_matches("app_user:");
    let off = was
        .people
        .iter()
        .find(|person| person.id == named || person.email.eq_ignore_ascii_case(named))
        .map(|person| person.id.clone())
        .ok_or_else(|| AppError::new("work_orders.not_given").on_field("person"))?;
    people_at(
        ctx,
        &input.id,
        input.version,
        &was.company,
        "array::complement(people, [$person])",
        &off,
    )
    .await?;
    let now = row(handle, &input.id).await?;
    tell(ctx, &now, &off, "taken_off").await;
    job(ctx, &input.id).await
}

async fn people_at(
    ctx: &Ctx,
    id: &str,
    version: i64,
    company_id: &str,
    people: &'static str,
    person: &str,
) -> Result<()> {
    company::write_company(ctx.handle(), Some(company_id))?;
    ctx.handle()
        .guarded(format!(
            "LET $person = type::record('app_user', $who);
             LET $changed = (UPDATE type::record('work_order', $id) SET
                 people = {people}, version = version + 1
                 WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"work_orders.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("id", id)
        .bind("version", version)
        .bind("who", person)
        .run()
        .await?;
    Ok(())
}

/// One step from the state it is in, at the version read (771), with what it
/// stamps, and the job's people told.
async fn step(
    ctx: &Ctx,
    at: At,
    from: &[&str],
    to: &str,
    set: &'static str,
    said: Option<String>,
    told: &str,
) -> Result<Job> {
    let handle = ctx.handle();
    let was = row(handle, &at.id).await?;
    company::write_company(handle, Some(&was.company))?;
    if was.version != at.version {
        return Err(stale(&at.id));
    }
    final_or_now(&was)?;
    if !from.contains(&was.state.as_str()) {
        return Err(AppError::new("work_orders.not_now").on_field("state"));
    }
    handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('work_order', $id) SET state = $to, {set},
                 version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 {{ THROW '{{\"code\":\"work_orders.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("from", &was.state)
        .bind("to", to)
        .bind("said", said)
        .bind("me", ctx.actor())
        .bind("now", ctx.now())
        .run()
        .await?;
    let now = row(handle, &at.id).await?;
    for person in &now.people {
        tell(ctx, &now, &person.id, told).await;
    }
    job(ctx, &at.id).await
}

/// Work on it begun.
pub async fn start(ctx: &Ctx, at: At) -> Result<Job> {
    may_move(ctx, &row(ctx.handle(), &at.id).await?)?;
    step(
        ctx,
        at,
        &["open"],
        "in_progress",
        "started_at = <datetime>$now",
        None,
        "started",
    )
    .await
}

/// The close asked for, with what was done.
pub async fn ask_close(ctx: &Ctx, asked: Saying) -> Result<Job> {
    may_move(ctx, &row(ctx.handle(), &asked.id).await?)?;
    let note = tidy(Some(asked.reason))
        .ok_or_else(|| AppError::new("work_orders.note_needed").on_field("note"))?;
    step(
        ctx,
        At {
            id: asked.id,
            version: asked.version,
        },
        &["in_progress"],
        "waiting",
        "asked_by = type::record('app_user', $me), asked_note = $said, asked_at = <datetime>$now, reason = NONE",
        Some(note),
        "asked",
    )
    .await
}

fn another_approver(ctx: &Ctx, job: &JobRow) -> bool {
    job.asked_by.as_deref() != Some(ctx.actor())
}

/// The close approved, by somebody other than whoever asked for it (four
/// eyes, spec 037): a manager closing their own job still asks another.
pub async fn approve(ctx: &Ctx, at: At) -> Result<Job> {
    let was = row(ctx.handle(), &at.id).await?;
    if !another_approver(ctx, &was) {
        return Err(AppError::forbidden("work_orders.needs_another"));
    }
    step(
        ctx,
        at,
        &["waiting"],
        "closed",
        "closed_by = type::record('app_user', $me), closed_at = <datetime>$now",
        None,
        "closed",
    )
    .await
}

/// Sent back to work, with the reason the people are told.
pub async fn send_back(ctx: &Ctx, asked: Saying) -> Result<Job> {
    let reason = tidy(Some(asked.reason))
        .ok_or_else(|| AppError::new("work_orders.reason_needed").on_field("reason"))?;
    step(
        ctx,
        At {
            id: asked.id,
            version: asked.version,
        },
        &["waiting"],
        "in_progress",
        "reason = $said",
        Some(reason),
        "sent_back",
    )
    .await
}

/// Cancelled from any state but closed, with the reason.
pub async fn cancel(ctx: &Ctx, asked: Saying) -> Result<Job> {
    let reason = tidy(Some(asked.reason))
        .ok_or_else(|| AppError::new("work_orders.reason_needed").on_field("reason"))?;
    step(
        ctx,
        At {
            id: asked.id,
            version: asked.version,
        },
        &["open", "in_progress", "waiting"],
        "cancelled",
        "reason = $said, cancelled_at = <datetime>$now",
        Some(reason),
        "cancelled",
    )
    .await
}

/// One person told of one move of one job, once, never the person who made
/// it. The note is about the job, so opening it opens the job; the move and
/// the person are in its rule (`work_orders.given@3@<person>`), which with
/// the job is what the bell holds once.
async fn tell(ctx: &Ctx, job: &JobRow, to: &str, what: &str) {
    if to == ctx.actor() {
        return;
    }
    let code = format!("work_orders.alert.{what}");
    let rule = format!("work_orders.{what}@{}@{to}", job.version);
    if let Err(err) = xlarge_platform::notify::raise(
        ctx.handle(),
        Message::to(To::Person(to.to_string()), &code)
            .with(serde_json::json!({
                "code": job.code,
                "title": job.title,
                "reason": job.reason.clone().unwrap_or_default(),
            }))
            .pointing_at("screen:work_orders.order")
            .once_about(rule, job.id.clone())
            .sent_by(ctx.actor().to_string()),
    )
    .await
    {
        // The row has already moved. Saying the bell failed would tell the
        // caller the move did not happen, and a retry is then stale.
        tracing::warn!(code = %err.code, "a person was not told about a job");
    }
}

/// A person's jobs still to be done, for their employee card: the card's
/// account's, where it has one.
pub async fn of_card(ctx: &Ctx, card: &str) -> Result<serde_json::Value> {
    let user = if ctx.workspace_keeps_records("employees").await? {
        xlarge_module_employees::published::user_of(ctx.handle(), card).await?
    } else {
        None
    };
    let Some(user) = user else {
        return Ok(serde_json::json!({ "items": [], "any": false, "more": false }));
    };
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM work_order
                 WHERE type::record('app_user', $user) INSIDE people
                   AND state IN ['open', 'in_progress', 'waiting'] {READ_AND}
                 ORDER BY due_on, code LIMIT 51"
        ))
        .bind(("user", user))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<JobRow> = found.take(0).map_err(AppError::from)?;
    let more = rows.len() > 50;
    let today = today(ctx);
    let rows: Vec<Listed> = rows
        .into_iter()
        .take(50)
        .map(|row| listed(row, &today))
        .collect();
    Ok(serde_json::json!({ "any": !rows.is_empty(), "more": more, "items": rows }))
}

/// The first screen's count: jobs still to be done, and the overdue among
/// them (290: due before today, not closed or cancelled).
pub async fn figures(ctx: &Ctx) -> Result<Figures> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Count {
        live: i64,
        overdue: i64,
    }
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT count() AS live,
                    count(due_on IS NOT NONE AND due_on < $today) AS overdue
             FROM work_order WHERE state IN ['open', 'in_progress', 'waiting'] {READ_AND}
             GROUP ALL"
        ))
        .bind(("today", today(ctx)))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Count> = found.take(0).map_err(AppError::from)?;
    let row = rows.first();
    Ok(Figures {
        live: row.map(|row| row.live).unwrap_or(0).max(0) as usize,
        overdue: row.map(|row| row.overdue).unwrap_or(0).max(0) as usize,
    })
}

/// Who may be given a job, for a picker: the people of the job's company, or
/// of the one being worked in while a job is written.
pub async fn people(
    handle: &Handle,
    page: &Page,
    work: xlarge_platform::identity::WorkOf,
) -> Result<Listing<crate::model::Pickable>> {
    let company = match work.id {
        Some(id) if company::several(handle) => Some(row(handle, &id).await?.company),
        _ => None,
    };
    let listing =
        xlarge_platform::identity::people_for_work_in(handle, page, company.as_deref()).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| crate::model::Pickable {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

/// A nonconformity, an incident or a complaint named as answered by this job,
/// chosen on the job's screen and written by quality on its own record
/// (spec 110), where the workspace has quality: one of the job's own company.
pub async fn link(ctx: &Ctx, linking: crate::model::Linking) -> Result<Job> {
    let job_row = row(ctx.handle(), &linking.id).await?;
    final_or_now(&job_row)?;
    if !ctx.workspace_has("quality") {
        return Err(AppError::new("work_orders.no_quality"));
    }
    let named = [linking.nonconformity, linking.incident, linking.complaint]
        .into_iter()
        .flatten()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>();
    let [record] = named.as_slice() else {
        return Err(AppError::new("work_orders.name_one_record"));
    };
    // A record of the job's own company: another's is as not there.
    let handle = ctx.handle().only_in(&job_row.company)?;
    xlarge_module_quality::published::name_work_order(&handle, record, Some(&job_row.id))
        .await?
        .ok_or_else(|| AppError::not_found("work_orders.no_such_record"))?;
    job(ctx, &linking.id).await
}

/// The jobs due between two days, for the month (spec 111): not cancelled,
/// each opening its own screen, red when overdue and green when closed.
pub async fn calendar(
    ctx: &Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, due_on AS day, string::concat(code, ' ', title) AS title,
                    state FROM work_order
                 WHERE due_on != NONE AND due_on >= $from AND due_on <= $to AND state != 'cancelled' {READ_AND}
                 ORDER BY due_on, code"
        ))
        .bind(("from", range.from))
        .bind(("to", range.to))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    let today = today(ctx);
    let rows: Vec<serde_json::Value> = rows
        .into_iter()
        .map(|mut row| {
            let state = row["state"].as_str().unwrap_or_default().to_string();
            let day = row["day"].as_str().unwrap_or_default().to_string();
            row["tone"] = serde_json::json!(match state.as_str() {
                "closed" => "success",
                _ if day.as_str() < today.as_str() => "danger",
                _ => "info",
            });
            row["screen"] = serde_json::json!("screen:work_orders.order");
            row
        })
        .collect();
    Ok(serde_json::json!({ "rows": rows }))
}
