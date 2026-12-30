//! Cleaning (spec 129): areas, each with tasks on a schedule (once, daily,
//! weekly, monthly), assigned to an employee or to nobody; each time one is
//! done a row of its own, one a task and a day, never changed; when it is
//! due worked out from the schedule and the last time it was done, or the
//! day it was made.

use chrono::{Months, NaiveDate};
use xlarge_platform::company;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::wire::tidy;

use crate::model::{
    Area, Board, BoardFilter, Doing, Done, EVERY, NewArea, NewTask, Task, TaskChange, TaskRow,
};

const FIELDS: &str = "record::id(id) AS id, record::id(area) AS area, area.name AS area_name, \
     title, every, assignee, created_on, \
     { LET $task = $this.id; \
         array::max((SELECT VALUE day FROM cleaning_done WHERE task = $task)) } AS last_done, \
     archived, version";

const STALE: &str = "{\"code\":\"workplace.stale\",\"field\":\"version\"}";

/// The most tasks one board reads. One more is fetched so the answer can say
/// the cap was hit.
const MOST: usize = 2000;

fn day_text(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// When a task is due next: a task done once is done; otherwise its
/// schedule's step from the last time it was done, or from the day it was
/// made.
pub fn due(row: &TaskRow) -> Option<NaiveDate> {
    let made = NaiveDate::parse_from_str(&row.created_on, "%Y-%m-%d").ok()?;
    let last = row
        .last_done
        .as_deref()
        .and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok());
    match row.every.as_str() {
        "once" => match last {
            Some(_) => None,
            None => Some(made),
        },
        "daily" => Some(last.unwrap_or(made) + chrono::Duration::days(1)),
        "weekly" => Some(last.unwrap_or(made) + chrono::Duration::days(7)),
        _ => last.unwrap_or(made).checked_add_months(Months::new(1)),
    }
}

async fn shown(ctx: &Ctx, row: TaskRow, done: Vec<Done>) -> Result<Task> {
    let today = ctx.today().date;
    let due = due(&row);
    let standing = match due {
        None => "done",
        Some(day) if day < today => "overdue",
        Some(day) if day == today => "today",
        Some(_) => "later",
    };
    let assignee_name = match row.assignee.as_deref() {
        Some(card) if ctx.workspace_has("employees") => {
            xlarge_module_employees::published::card(ctx.handle(), card)
                .await?
                .map(|card| card.name)
        }
        _ => None,
    };
    let done_today = row.last_done.as_deref() == Some(day_text(today).as_str());
    Ok(Task {
        assignee_name,
        due: due.map(day_text),
        standing: standing.into(),
        done_today,
        can_finish: !done_today && may_finish(&row).is_ok(),
        done,
        row,
    })
}

async fn row(handle: &Handle, id: &str) -> Result<TaskRow> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('cleaning_task', $id) WHERE {}",
            company::READ_IN
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<TaskRow> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("workplace.no_such_task").with("id", id))
}

async fn done_of(handle: &Handle, id: &str) -> Result<Vec<Done>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .conn()
        .query(
            "SELECT day, done_by.email AS done_by, note, at FROM cleaning_done
                 WHERE task = type::record('cleaning_task', $id)
                     AND ($xl_open = true OR record::id(task.company ?? type::record('company', 'the')) IN $xl_companies)
                 ORDER BY day DESC LIMIT 200",
        )
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// One task, with each time it was done.
pub async fn task(ctx: &Ctx, id: &str) -> Result<Task> {
    let row = row(ctx.handle(), id).await?;
    let done = done_of(ctx.handle(), &row.id).await?;
    shown(ctx, row, done).await
}

/// The board: the tasks due (overdue and today, the default) or all of them
/// in use, the overdue first, then by when they are due. At most 2000, the
/// soonest due rather than the first titles, and `more` when that is not all.
pub async fn board(ctx: &Ctx, filter: BoardFilter) -> Result<Board> {
    let area = tidy(filter.area);
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM cleaning_task WHERE archived = false
                 AND ($area = NONE OR area = type::record('cleaning_area', $area)) {}",
            company::READ_AND
        ))
        .bind(("area", area))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let mut rows: Vec<TaskRow> = found.take(0).map_err(AppError::from)?;
    rows.sort_by(|a, b| {
        let a_due = due(a);
        let b_due = due(b);
        a_due
            .is_none()
            .cmp(&b_due.is_none())
            .then_with(|| a_due.cmp(&b_due))
            .then_with(|| a.id.cmp(&b.id))
    });
    let more = rows.len() > MOST;
    if more {
        rows.truncate(MOST);
    }
    let mut tasks = Vec::with_capacity(rows.len());
    for row in rows {
        tasks.push(shown(ctx, row, Vec::new()).await?);
    }
    let overdue = tasks
        .iter()
        .filter(|task| task.standing == "overdue")
        .count() as i64;
    let due_today = tasks.iter().filter(|task| task.standing == "today").count() as i64;
    if tidy(filter.show).as_deref() != Some("all") {
        tasks.retain(|task| matches!(task.standing.as_str(), "overdue" | "today"));
    }
    tasks.sort_by(|a, b| {
        let rank = |task: &Task| match task.standing.as_str() {
            "overdue" => 0,
            "today" => 1,
            "later" => 2,
            _ => 3,
        };
        rank(a).cmp(&rank(b)).then_with(|| a.due.cmp(&b.due))
    });
    Ok(Board {
        tasks,
        overdue,
        due_today,
        more,
    })
}

/// How many areas one page of the picker reads.
const AREA_PAGE: i64 = 500;

async fn area_page(handle: &Handle, start: i64) -> Result<Vec<Area>> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, name, archived, version FROM cleaning_area
                 WHERE archived = false {} ORDER BY name LIMIT $limit START $start",
            company::READ_AND
        ))
        .bind(("limit", AREA_PAGE))
        .bind(("start", start))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    found.take(0).map_err(AppError::from)
}

/// The areas in use, for a picker: those whose name holds what was typed,
/// without case or the spaces and dashes the fold drops. A search walks
/// every page, so a name past the first 500 is still found. With nothing
/// typed, the first page is the list.
pub async fn areas(handle: &Handle, query: Option<String>) -> Result<Vec<Area>> {
    let wanted = tidy(query).map(|typed| xlarge_platform::import::fold(&typed));
    let Some(wanted) = wanted else {
        return area_page(handle, 0).await;
    };
    let mut out = Vec::new();
    let mut start = 0;
    loop {
        let page = area_page(handle, start).await?;
        let len = page.len() as i64;
        for area in page {
            if xlarge_platform::import::fold(&area.name).contains(wanted.as_str()) {
                out.push(area);
                if out.len() as i64 == AREA_PAGE {
                    return Ok(out);
                }
            }
        }
        if len < AREA_PAGE {
            break;
        }
        start += AREA_PAGE;
    }
    Ok(out)
}

pub async fn create_area(ctx: &Ctx, input: NewArea) -> Result<Area> {
    let name = input.name.trim().to_string();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(AppError::new("workplace.say_name").on_field("name"));
    }
    let id = xlarge_platform::ids::new_id();
    let company = company::write_company(ctx.handle(), None)?;
    ctx.handle()
        .guarded(
            "CREATE type::record('cleaning_area', $id) SET
                 company = type::record('company', $company), name = $name;",
        )
        .bind("id", &id)
        .bind("company", company)
        .bind("name", &name)
        .run()
        .await?;
    Ok(Area {
        id,
        name,
        archived: false,
        version: 1,
    })
}

async fn an_area(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut found = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM type::record('cleaning_area', $id)
             WHERE archived = false {}",
            company::READ_AND
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let one: Option<String> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("workplace.no_such_area").on_field("area"))
}

/// An employee of this workspace who is still here (515), by their card.
async fn an_assignee(ctx: &Ctx, card: &str) -> Result<String> {
    let found = if ctx.workspace_has("employees") {
        xlarge_module_employees::published::card(ctx.handle(), card).await?
    } else {
        None
    };
    match found {
        Some(card) if !card.archived => Ok(card.id),
        _ => Err(AppError::not_found("workplace.no_such_employee").on_field("assignee")),
    }
}

fn an_every(every: Option<String>) -> Result<String> {
    let every = tidy(every).unwrap_or_else(|| "weekly".into());
    if !EVERY.contains(&every.as_str()) {
        return Err(AppError::new("workplace.no_such_schedule").on_field("every"));
    }
    Ok(every)
}

fn a_title(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 200 {
        return Err(AppError::new("workplace.say_title").on_field("title"));
    }
    Ok(text.to_string())
}

/// A task of an area, weekly unless said, due from today.
pub async fn create_task(ctx: &Ctx, input: NewTask) -> Result<Task> {
    let area = an_area(ctx.handle(), &input.area).await?;
    let title = a_title(&input.title)?;
    let every = an_every(input.every)?;
    let assignee = match tidy(input.assignee) {
        Some(card) => Some(an_assignee(ctx, &card).await?),
        None => None,
    };
    let id = xlarge_platform::ids::new_id();
    ctx.handle()
        .guarded(
            "CREATE type::record('cleaning_task', $id) SET
                 company = type::record('cleaning_area', $area).company ?? type::record('company', 'the'),
                 area = type::record('cleaning_area', $area),
                 title = $title, every = $every, assignee = $assignee ?? NONE, created_on = $today;",
        )
        .bind("id", &id)
        .bind("area", area)
        .bind("title", title)
        .bind("every", every)
        .bind("assignee", assignee)
        .bind("today", day_text(ctx.today().date))
        .run()
        .await?;
    task(ctx, &id).await
}

/// Its area, title, schedule or who does it, at the version read; what was
/// done stays as it was (501).
pub async fn update_task(ctx: &Ctx, change: TaskChange) -> Result<Task> {
    let was = row(ctx.handle(), &change.id).await?;
    let area = match change.area.as_deref() {
        Some(area) => Some(an_area(ctx.handle(), area).await?),
        None => None,
    };
    let title = change.title.as_deref().map(a_title).transpose()?;
    let every = match change.every {
        Some(every) => Some(an_every(Some(every))?),
        None => None,
    };
    // An empty one is nobody.
    let assignee = match change.assignee.as_deref().map(str::trim) {
        Some("") => Some(None),
        Some(card) => Some(Some(an_assignee(ctx, card).await?)),
        None => None,
    };
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('cleaning_task', $id) SET
                 area = IF $area != NONE THEN type::record('cleaning_area', $area) ELSE area END,
                 title = $title ?? title, every = $every ?? every,
                 assignee = IF $set_assignee THEN $assignee ?? NONE ELSE assignee END,
                 version = version + 1
             WHERE version = $version AND archived = false RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", change.version)
        .bind("area", area)
        .bind("title", title)
        .bind("every", every)
        .bind("set_assignee", assignee.is_some())
        .bind("assignee", assignee.flatten())
        .run()
        .await?;
    task(ctx, &was.id).await
}

/// Put away, at the version read: off the board, its done rows kept.
pub async fn archive_task(ctx: &Ctx, id: &str, version: i64) -> Result<Task> {
    let was = row(ctx.handle(), id).await?;
    ctx.handle()
        .guarded(format!(
            "LET $changed = (UPDATE type::record('cleaning_task', $id) SET archived = true,
                 version = version + 1
             WHERE version = $version AND archived = false RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{STALE}' }};"
        ))
        .bind("id", &was.id)
        .bind("version", version)
        .run()
        .await?;
    task(ctx, &was.id).await
}

fn may_finish(was: &TaskRow) -> Result<()> {
    if was.archived {
        return Err(AppError::new("workplace.archived").on_field("id"));
    }
    if was.every == "once" && was.last_done.is_some() {
        return Err(AppError::new("workplace.done_already").on_field("id"));
    }
    Ok(())
}

/// Done today, by whoever did it, with a note: one row a task and a day,
/// so a second tick today, or two at once, is told it is done already.
pub async fn done(ctx: &Ctx, input: Doing) -> Result<Task> {
    let handle = ctx.handle();
    let was = row(handle, &input.id).await?;
    may_finish(&was)?;
    let note = tidy(input.note);
    if note
        .as_ref()
        .is_some_and(|note| note.chars().count() > 1000)
    {
        return Err(AppError::new("workplace.too_long").on_field("note"));
    }
    let today = day_text(ctx.today().date);
    let written = handle
        .guarded(
            "IF record::exists(type::record('cleaning_done', [$task, $today])) {
                 THROW '{\"code\":\"workplace.done_today\",\"field\":\"id\"}'
             };
             CREATE type::record('cleaning_done', [$task, $today]) SET
                 task = type::record('cleaning_task', $task), day = $today,
                 done_by = type::record('app_user', $me), note = $note ?? NONE;",
        )
        .bind("task", &was.id)
        .bind("today", &today)
        .bind("me", ctx.actor())
        .bind("note", note)
        .run()
        .await;
    match written {
        Err(err) if err.code == "db.duplicate" => {
            return Err(AppError::new("workplace.done_today").on_field("id"));
        }
        other => {
            other?;
        }
    }
    task(ctx, &was.id).await
}
