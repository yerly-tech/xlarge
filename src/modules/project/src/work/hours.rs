// ─────────────────────────────── hours ───────────────────────────────

use serde::Deserialize;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    DayTotal, HoursChange, HoursRow, NewHours, OpenTask, Person, Removed, Timesheet, Week,
};

use super::projects::project_row;
use super::tasks::task_row;
use super::{HOURS_FIELDS, a_day, admin, person, quarters, stale, today};

pub async fn hours_row(handle: &Handle, id: &str) -> Result<HoursRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {HOURS_FIELDS} FROM type::record('project_hours', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<HoursRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_hours"))
}

/// A line as its own screen shows it: whether it is billed, which keeps it
/// as it is.
pub async fn line(ctx: &Ctx, id: &str) -> Result<serde_json::Value> {
    let handle = ctx.handle();
    let row = hours_row(handle, id).await?;
    if !admin(ctx) && row.person_id != ctx.principal().user {
        return Err(AppError::not_found("project.no_such_hours"));
    }
    let mut shown =
        serde_json::to_value(&row).map_err(|_| AppError::internal("action.bad_output"))?;
    shown["billed"] = serde_json::json!(row.billed_by.is_some());
    Ok(shown)
}

/// The tasks of the active projects, by name, for a picker.
pub async fn open_tasks(handle: &Handle, page: Page) -> Result<Listing<OpenTask>> {
    let mut conditions: Vec<&'static str> = vec!["project.state = 'active'", READ_IN];
    if page.searched().is_some() {
        // A stored function over this joined label fails 4.1 frame verification
        // under a company session. Match fn::fold_key on both sides.
        // turkish-on-purpose: the two forms of I fold to the same letter.
        conditions.push(
            "string::lowercase(string::replace(string::replace(\
                 string::concat(project.name, ': ', name), 'İ', 'I'), 'ı', 'i')) \
             CONTAINS string::lowercase(string::replace(string::replace($query, 'İ', 'I'), 'ı', 'i'))",
        );
    }
    xlarge_platform::page::read(
        handle,
        xlarge_platform::page::Source {
            table: "project_task",
            fields: "record::id(id) AS id, name, string::concat(project.name, ': ', name) AS label",
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        {
            let mut binds = page.query_binds();
            company::extend_binds(handle, &mut binds);
            binds
        },
        |row: &OpenTask| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await
}

/// The key of a person's day row.
fn day_key(person: &str, day: &str, company_id: &str) -> String {
    if company_id == xlarge_platform::identity::DEFAULT_COMPANY {
        format!("{person}_{day}")
    } else {
        format!("{company_id}_{person}_{day}")
    }
}

/// What moves a person's day by `$delta` hours, refused past 24: the guard
/// every write of hours runs in its own transaction.
const THE_DAY: &str = "LET $had = type::record('project_day', $day_key).hours ?? 0dec;
     IF $had + <decimal>$delta > 24dec {
         THROW '{\"code\":\"project.day_full\",\"field\":\"hours\"}'
     };
     UPSERT type::record('project_day', $day_key) SET
         company = type::record('company', $company), hours = $had + <decimal>$delta;";

/// Hours on a task of an open project (1091), by the person writing them,
/// or by anybody when a manager or the owner writes them.
pub async fn log(ctx: &Ctx, input: NewHours) -> Result<HoursRow> {
    let handle = ctx.handle();
    let task = task_row(handle, &input.task)
        .await
        .map_err(|err| err.on_field("task"))?;
    let project = project_row(handle, &task.project).await?;
    company::write_company(handle, Some(&project.company))?;
    if project.state != "active" {
        return Err(AppError::new("project.closed").on_field("task"));
    }
    let me = ctx.principal().user.clone();
    let whose = match tidy(input.person) {
        Some(email) => person(handle, &email, "person").await?,
        None => me.clone(),
    };
    if whose != me && !admin(ctx) {
        return Err(AppError::forbidden("project.not_your_hours").on_field("person"));
    }
    let hours = quarters(input.hours)?;
    let day = a_day(input.day, "day")?.unwrap_or_else(|| today(ctx));
    let id = ids::new_id();
    let write = handle
        .guarded(format!(
            "{THE_DAY}
             CREATE type::record('project_hours', $id) SET
                 company = type::record('company', $company),
                 task = type::record('project_task', $task),
                 project = type::record('project', $project),
                 person = type::record('app_user', $person),
                 day = $day, hours = <decimal>$delta, text = $text ?? NONE,
                 written_by = type::record('app_user', $me), written_on = $today;"
        ))
        .bind("id", &id)
        .bind("company", &project.company)
        .bind("task", &task.id)
        .bind("project", &project.id)
        .bind("person", &whose)
        .bind("day", &day)
        .bind("day_key", day_key(&whose, &day, &project.company))
        .bind("delta", hours.to_string())
        .bind("text", tidy(input.text))
        .bind("me", &me)
        .bind("today", today(ctx));
    let write = if ctx.workspace_has("attendance") {
        xlarge_module_attendance::published::note_work_hours_in(
            write,
            &id,
            &whose,
            &day,
            &hours.normalize().to_string(),
        )
    } else {
        write
    };
    write.run().await?;
    hours_row(handle, &id).await
}

/// Whether this person may change a line: its writer on the day it was
/// written, a manager or the owner after; nobody once it is billed.
async fn may_change(ctx: &Ctx, line: &HoursRow) -> Result<()> {
    if line.billed_by.is_some() {
        return Err(AppError::new("project.billed").on_field("hours"));
    }
    if admin(ctx) {
        return Ok(());
    }
    let mine = line.writer == ctx.principal().user && line.written_on == today(ctx);
    if mine {
        Ok(())
    } else {
        Err(AppError::forbidden("project.not_yours_to_correct"))
    }
}

/// A line corrected at the version read: its hours, its words, or both.
pub async fn correct(ctx: &Ctx, change: HoursChange) -> Result<HoursRow> {
    let handle = ctx.handle();
    let line = hours_row(handle, &change.id).await?;
    company::write_company(handle, Some(&line.company))?;
    if line.version != change.version {
        return Err(stale(&change.id));
    }
    may_change(ctx, &line).await?;
    let hours = match change.hours {
        Some(hours) => quarters(hours)?,
        None => line.hours,
    };
    let person = person(handle, &line.person, "person").await?;
    let write = handle
        .guarded(format!(
            "{THE_DAY}
             LET $changed = (UPDATE type::record('project_hours', $id) SET
                 hours = <decimal>$hours,
                 text = IF $set_text THEN $text ?? NONE ELSE text END,
                 version = version + 1
             WHERE version = $version AND billed_by = NONE RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"project.stale\",\"field\":\"version\"}}' }};"
        ))
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("company", &line.company)
        .bind("day_key", day_key(&person, &line.day, &line.company))
        .bind("delta", (hours - line.hours).to_string())
        .bind("hours", hours.to_string())
        .bind("set_text", change.text.is_some())
        .bind("text", tidy(change.text.flatten()));
    let write = if ctx.workspace_has("attendance") {
        xlarge_module_attendance::published::note_work_hours_in(
            write,
            &change.id,
            &line.person_id,
            &line.day,
            &hours.normalize().to_string(),
        )
    } else {
        write
    };
    write.run().await?;
    hours_row(handle, &change.id).await
}

/// A line taken away: once, then nothing to take (1077).
pub async fn remove(ctx: &Ctx, id: &str) -> Result<Removed> {
    let handle = ctx.handle();
    let line = match hours_row(handle, id).await {
        Ok(line) => line,
        Err(err) if err.code == "project.no_such_hours" => return Ok(Removed { removed: false }),
        Err(err) => return Err(err),
    };
    company::write_company(handle, Some(&line.company))?;
    may_change(ctx, &line).await?;
    let person = person(handle, &line.person, "person").await?;
    let write = handle
        .guarded(format!(
            "LET $gone = (DELETE type::record('project_hours', $id) WHERE billed_by = NONE RETURN BEFORE);
             IF array::len($gone) = 0 {{ THROW '{{\"code\":\"project.gone\"}}' }};
             {THE_DAY}"
        ))
        .bind("id", id)
        .bind("company", &line.company)
        .bind("day_key", day_key(&person, &line.day, &line.company))
        .bind("delta", (-line.hours).to_string());
    let write = if ctx.workspace_has("attendance") {
        xlarge_module_attendance::published::forget_work_hours_in(write, id)
    } else {
        write
    };
    let gone = write.run().await;
    match gone {
        Ok(_) => Ok(Removed { removed: true }),
        Err(err) if err.code == "project.gone" => Ok(Removed { removed: false }),
        Err(err) => Err(err),
    }
}

/// The hand-entered cost of one hour of the signed-in person's time, on
/// each day. None for every day when the workspace keeps no staff cards,
/// the account has no card, or no rate is in force yet. Not a billing rate.
async fn hour_costs(ctx: &Ctx, days: &[String]) -> Result<Vec<Option<i64>>> {
    if !ctx.workspace_has("employees") {
        return Ok(vec![None; days.len()]);
    }
    let Some(card) =
        xlarge_module_employees::published::of_user(ctx.handle(), &ctx.principal().user).await?
    else {
        return Ok(vec![None; days.len()]);
    };
    let mut costs = Vec::with_capacity(days.len());
    for day in days {
        costs.push(
            xlarge_module_employees::published::hour_cost(ctx.handle(), &card.id, day).await?,
        );
    }
    Ok(costs)
}

/// A week of one's own hours, Monday to Sunday, with each day's total.
pub async fn timesheet(ctx: &Ctx, week: Week) -> Result<Timesheet> {
    use chrono::Datelike;
    let handle = ctx.handle();
    let day = a_day(week.day, "day")?.unwrap_or_else(|| today(ctx));
    let date = chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
        .map_err(|_| AppError::new("project.bad_day").on_field("day"))?;
    let monday = date - chrono::Duration::days(i64::from(date.weekday().num_days_from_monday()));
    let sunday = monday + chrono::Duration::days(6);
    let (from, to) = (
        monday.format("%Y-%m-%d").to_string(),
        sunday.format("%Y-%m-%d").to_string(),
    );
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {HOURS_FIELDS}, created_at FROM project_hours
             WHERE person = type::record('app_user', $me) AND day >= $from AND day <= $to {READ_AND}
             ORDER BY day, created_at"
        ))
        .bind(("me", ctx.principal().user.clone()))
        .bind(("from", from.clone()))
        .bind(("to", to.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<HoursRow> = response.take(0).map_err(AppError::from)?;
    let day_names: Vec<String> = (0..7)
        .map(|n| {
            (monday + chrono::Duration::days(n))
                .format("%Y-%m-%d")
                .to_string()
        })
        .collect();
    let costs = hour_costs(ctx, &day_names).await?;
    let days = day_names
        .into_iter()
        .zip(costs)
        .map(|(day, hour_cost_kurus)| DayTotal {
            hours: lines
                .iter()
                .filter(|line| line.day == day)
                .map(|line| line.hours)
                .sum(),
            day,
            hour_cost_kurus,
        })
        .collect();
    Ok(Timesheet {
        total: lines.iter().map(|line| line.hours).sum(),
        lines,
        days,
        from,
        to,
    })
}

/// Whose work the picker is for: a project's, or a task's.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WorkOf {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
}

/// Who may manage a project or be given a task, for a picker: the people of
/// its company, or of the one being worked in while a project is written.
pub async fn people(handle: &Handle, page: &Page, work: WorkOf) -> Result<Listing<Person>> {
    let company = match (work.task, work.id) {
        _ if !company::several(handle) => None,
        (Some(task), _) => Some(task_row(handle, &task).await?.company),
        (None, Some(id)) => Some(project_row(handle, &id).await?.company),
        (None, None) => None,
    };
    let listing =
        xlarge_platform::identity::people_for_work_in(handle, page, company.as_deref()).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|user| Person {
                email: user.email,
                name: user.name,
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}
