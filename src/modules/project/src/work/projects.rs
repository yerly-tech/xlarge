// ───────────────────────────── projects ──────────────────────────────

use rust_decimal::Decimal;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::wire::tidy;

use crate::model::{
    At, ByPerson, HoursRow, NewProject, NewStatus, Project, ProjectChange, ProjectFilter,
    ProjectRow, ProjectSummary, StatusUpdate, Task, TaskRow,
};

use super::{
    HOURS_FIELDS, PROJECT_FIELDS, TASK_FIELDS, UPDATE_STATES, a_customer, a_day, a_service,
    a_worker, stale, today, visible_hours,
};

pub async fn project_row(handle: &Handle, id: &str) -> Result<ProjectRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {PROJECT_FIELDS} FROM type::record('project', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<ProjectRow> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::not_found("project.no_such_project"))
}

/// How many tasks each project has, and how many are done.
async fn counts(handle: &Handle, ids: &[String]) -> Result<Vec<(String, i64, i64)>> {
    #[derive(serde::Deserialize, SurrealValue)]
    struct Count {
        project: String,
        tasks: i64,
        done: i64,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "LET $projects = array::map($ids, |$id| type::record('project', $id));
             SELECT record::id(project) AS project, count() AS tasks, count(state = 'done') AS done
             FROM project_task
             WHERE project IN $projects {READ_AND}
             GROUP BY project"
        ))
        .bind(("ids", ids.to_vec()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?
        .check()
        .map_err(AppError::from)?;
    let rows: Vec<Count> = response.take(1).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|c| (c.project, c.tasks, c.done))
        .collect())
}

/// The projects, open ones first by name; each with how far it has come.
pub async fn projects(
    handle: &Handle,
    page: Page,
    filter: ProjectFilter,
) -> Result<Listing<ProjectSummary>> {
    let mut conditions: Vec<&'static str> = vec![READ_IN];
    let mut binds = page.query_binds();
    company::extend_binds(handle, &mut binds);
    if let Some(state) = tidy(filter.state) {
        conditions.push("state = $state");
        binds.push(("state", serde_json::json!(state)));
    }
    if page.searched().is_some() {
        conditions.push("fn::fold_key(name) CONTAINS fn::fold_key($query)");
    }
    let listing = xlarge_platform::page::read_editor(
        handle,
        xlarge_platform::page::Source {
            table: "project",
            fields: PROJECT_FIELDS,
            order_by: "name",
            sort_key: xlarge_platform::page::SortKey::Text,
            newest_first: false,
            filter: &conditions,
        },
        &page,
        binds,
        |row: &ProjectRow| Cursor::at(row.name.clone(), row.id.clone()),
    )
    .await?;
    let ids: Vec<String> = listing.rows.iter().map(|row| row.id.clone()).collect();
    let counted = counts(handle, &ids).await?;
    Ok(Listing {
        rows: listing
            .rows
            .into_iter()
            .map(|row| {
                let (tasks, done) = counted
                    .iter()
                    .find(|(id, _, _)| *id == row.id)
                    .map_or((0, 0), |(_, tasks, done)| (*tasks, *done));
                ProjectSummary {
                    row,
                    tasks,
                    done,
                    progress: format!("{done} / {tasks}"),
                }
            })
            .collect(),
        next_cursor: listing.next_cursor,
    })
}

async fn tasks_of(handle: &Handle, project: &str) -> Result<Vec<TaskRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {TASK_FIELDS}, created_at FROM project_task
             WHERE project = type::record('project', $id) {READ_AND}
             ORDER BY priority DESC, created_at"
        ))
        .bind(("id", project.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

pub(super) async fn hours_of(handle: &Handle, project: &str) -> Result<Vec<HoursRow>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {HOURS_FIELDS} FROM project_hours
             WHERE project = type::record('project', $id) {READ_AND}
             ORDER BY day DESC, created_at DESC"
        ))
        .bind(("id", project.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// What logged hours cost at an hourly rate in minor currency units, rounded
/// half up to a whole unit (spec 178, C53). A product that does not fit in
/// `i64` is `formula.overflow`, the same refusal `kurus_of` gives, never zero.
fn line_cost(hours: Decimal, kurus: i64) -> Result<i64> {
    use rust_decimal::prelude::ToPrimitive;
    xlarge_platform::money::Rounding::HalfUp
        .apply(hours * Decimal::from(kurus), 0)
        .to_i64()
        .ok_or_else(|| AppError::new("formula.overflow"))
}

/// Each line's cost, by its id. Nothing is stored (1070): the rate is read
/// from the person's card for the day, and a line with no rate costs nought.
pub(super) async fn costs_of(
    ctx: &Ctx,
    hours: &[HoursRow],
) -> Result<std::collections::HashMap<String, i64>> {
    let mut rates: std::collections::HashMap<(String, String), Option<i64>> =
        std::collections::HashMap::new();
    if ctx.workspace_has("employees") {
        let mut keys: Vec<(String, String)> = hours
            .iter()
            .map(|line| (line.person_id.clone(), line.day.clone()))
            .collect();
        keys.sort();
        keys.dedup();
        for (person_id, day) in keys {
            let rate = xlarge_module_employees::published::hour_cost_of_user(
                ctx.handle(),
                &person_id,
                &day,
            )
            .await?;
            rates.insert((person_id, day), rate);
        }
    }
    let mut costs = std::collections::HashMap::new();
    for line in hours {
        let rate = rates
            .get(&(line.person_id.clone(), line.day.clone()))
            .copied()
            .flatten();
        let cost = match rate {
            Some(kurus) => line_cost(line.hours, kurus)?,
            None => 0,
        };
        costs.insert(line.id.clone(), cost);
    }
    Ok(costs)
}

pub(super) fn a_task(
    row: TaskRow,
    hours: &[HoursRow],
    today: &str,
    costs: &std::collections::HashMap<String, i64>,
) -> Task {
    let logged = hours
        .iter()
        .filter(|line| line.task == row.id)
        .map(|line| line.hours)
        .sum();
    let cost_kurus = hours
        .iter()
        .filter(|line| line.task == row.id)
        .map(|line| costs.get(&line.id).copied().unwrap_or(0))
        .sum();
    let late = row.state != "done" && row.deadline.as_deref().is_some_and(|due| due < today);
    // Read each time (1070). The hours' cost is read from the people's rates
    // when the screen is, never stored.
    let remaining = row.planned_hours - logged;
    let over = if logged > row.planned_hours {
        logged - row.planned_hours
    } else {
        Decimal::ZERO
    };
    Task {
        row,
        logged_hours: logged,
        remaining_hours: remaining,
        over_hours: over,
        cost_kurus,
        late,
    }
}

/// A project, its tasks by state, its hours, and where it stands: tasks done
/// of all, hours planned against logged, by person, and the tasks past their
/// deadline (1070, 1124).
pub async fn project(ctx: &Ctx, id: &str) -> Result<Project> {
    let handle = ctx.handle();
    let row = project_row(handle, id).await?;
    let today = today(ctx);
    let hours = hours_of(handle, &row.id).await?;
    let costs = costs_of(ctx, &hours).await?;
    let all: Vec<Task> = tasks_of(handle, &row.id)
        .await?
        .into_iter()
        .map(|task| a_task(task, &hours, &today, &costs))
        .collect();
    let of = |state: &str| -> Vec<Task> {
        all.iter()
            .filter(|task| task.row.state == state)
            .cloned()
            .collect()
    };
    let tasks = i64::try_from(all.len()).unwrap_or(i64::MAX);
    let done = i64::try_from(of("done").len()).unwrap_or(i64::MAX);
    let planned = all.iter().map(|task| task.row.planned_hours).sum();
    let logged = hours.iter().map(|line| line.hours).sum();
    let unbilled = hours
        .iter()
        .filter(|line| line.billed_by.is_none())
        .map(|line| line.hours)
        .sum();
    let mut people: Vec<String> = all
        .iter()
        .filter_map(|task| task.row.assignee.clone())
        .chain(hours.iter().map(|line| line.person.clone()))
        .collect();
    people.sort();
    people.dedup();
    let by_person = people
        .into_iter()
        .map(|person| ByPerson {
            planned: all
                .iter()
                .filter(|task| task.row.assignee.as_deref() == Some(person.as_str()))
                .map(|task| task.row.planned_hours)
                .sum(),
            logged: hours
                .iter()
                .filter(|line| line.person == person)
                .map(|line| line.hours)
                .sum(),
            cost_kurus: hours
                .iter()
                .filter(|line| line.person == person)
                .map(|line| costs.get(&line.id).copied().unwrap_or(0))
                .sum(),
            person,
        })
        .collect();
    let cost_kurus = hours
        .iter()
        .map(|line| costs.get(&line.id).copied().unwrap_or(0))
        .sum();
    let (invoiced_kurus, profit_kurus) = invoiced_of(ctx, &row, &hours, cost_kurus).await?;
    let latest = latest_of(handle, &row.id).await?;
    Ok(Project {
        can_bill: super::billing::can_bill(ctx, &row),
        active: row.state == "active",
        todo: of("todo"),
        doing: of("doing"),
        done_tasks: of("done"),
        late: all.iter().filter(|task| task.late).cloned().collect(),
        all,
        hours: visible_hours(ctx, &hours),
        tasks,
        done,
        progress: format!("{done} / {tasks}"),
        planned,
        logged,
        unbilled,
        cost_kurus,
        invoiced_kurus,
        profit_kurus,
        by_person,
        latest_status: latest.as_ref().map(|update| update.status.clone()),
        latest_title: latest.as_ref().map(|update| update.title.clone()),
        latest_day: latest.as_ref().map(|update| update.day.clone()),
        latest_note: latest.and_then(|update| update.note),
        row,
    })
}

/// The status update written last, or none. Identifiers sort by when they
/// were made, so two written in the same instant still have an order.
async fn latest_of(handle: &Handle, project: &str) -> Result<Option<StatusUpdate>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, status, title, day, note
             FROM project_update
             WHERE project = type::record('project', $id) {READ_AND}
             ORDER BY id DESC
             LIMIT 1"
        ))
        .bind(("id", project.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StatusUpdate> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// Keep a status update on a project. A later one does not change the earlier.
pub async fn add_status(ctx: &Ctx, input: NewStatus) -> Result<StatusUpdate> {
    let handle = ctx.handle();
    let project = project_row(handle, &input.id).await?;
    company::write_company(handle, Some(&project.company))?;
    if !UPDATE_STATES.contains(&input.status.as_str()) {
        return Err(AppError::new("project.bad_status").on_field("status"));
    }
    let title = input.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(AppError::new("project.bad_title").on_field("title"));
    }
    let day = a_day(Some(input.day), "day")?
        .ok_or_else(|| AppError::new("project.bad_day").on_field("day"))?;
    let note = tidy(input.note);
    if note
        .as_ref()
        .is_some_and(|text| text.chars().count() > 2000)
    {
        return Err(AppError::new("project.bad_note").on_field("note"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project_update', $id) SET
                 company = type::record('company', $company),
                 project = type::record('project', $project),
                 status = $status,
                 title = $title,
                 day = $day,
                 note = $note,
                 by = $by;",
        )
        .bind("id", &id)
        .bind("company", &project.company)
        .bind("project", &project.id)
        .bind("status", input.status)
        .bind("title", title)
        .bind("day", day)
        .bind("note", note)
        .bind("by", ctx.principal().user.clone())
        .run()
        .await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, status, title, day, note
             FROM type::record('project_update', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<StatusUpdate> = response.take(0).map_err(AppError::from)?;
    rows.into_iter()
        .next()
        .ok_or_else(|| AppError::internal("project.status_not_written"))
}

/// What the billed hours were invoiced at, and that amount minus their cost,
/// both in whole minor currency units (spec 178, A38). Read each time (1070):
/// a service line's price times the hours already billed. A project no service
/// line opened has neither, so a rate-billed project is left as it was.
async fn invoiced_of(
    ctx: &Ctx,
    row: &ProjectRow,
    hours: &[HoursRow],
    cost_kurus: i64,
) -> Result<(i64, i64)> {
    let Some(line) = row.sale_line.as_deref() else {
        return Ok((0, 0));
    };
    let Some(price) = xlarge_module_sales::published::line_price(ctx.handle(), line).await? else {
        let profit = 0_i64
            .checked_sub(cost_kurus)
            .ok_or_else(|| AppError::new("formula.overflow"))?;
        return Ok((0, profit));
    };
    let places =
        xlarge_platform::money::base_places(ctx, xlarge_module_sales::published::places_of).await?;
    let mut invoiced = 0_i64;
    for entry in hours.iter().filter(|entry| entry.billed_by.is_some()) {
        let kurus =
            xlarge_module_sales::published::kurus_of(entry.hours * price.unit_price, places)?;
        invoiced = invoiced
            .checked_add(kurus)
            .ok_or_else(|| AppError::new("formula.overflow"))?;
    }
    let profit = invoiced
        .checked_sub(cost_kurus)
        .ok_or_else(|| AppError::new("formula.overflow"))?;
    Ok((invoiced, profit))
}

/// A new project, active (1118), managed by the person writing it unless
/// another is named.
pub async fn create(ctx: &Ctx, input: NewProject) -> Result<ProjectRow> {
    let handle = ctx.handle();
    let partner = tidy(input.partner);
    if let Some(partner) = &partner {
        a_customer(handle, partner).await?;
    }
    let service = tidy(input.service);
    if let Some(service) = &service {
        a_service(handle, service).await?;
    }
    let company_id = company::write_company(handle, None)?;
    let manager = match tidy(input.manager) {
        Some(email) => a_worker(handle, &email, "manager", &company_id).await?,
        None => ctx.principal().user.clone(),
    };
    if input.rate.is_some_and(|rate| rate < Decimal::ZERO) {
        return Err(AppError::new("project.bad_rate").on_field("rate"));
    }
    let id = ids::new_id();
    handle
        .guarded(
            "CREATE type::record('project', $id) SET
                 company = type::record('company', $company),
                 name = $name,
                 partner = IF $partner THEN type::record('partner', $partner) ELSE NONE END,
                 manager = type::record('app_user', $manager),
                 starts_on = $starts_on ?? NONE, deadline = $deadline ?? NONE,
                 note = $note ?? NONE,
                 rate = IF $rate THEN <decimal>$rate ELSE NONE END,
                 service = IF $service THEN type::record('product', $service) ELSE NONE END;",
        )
        .bind("id", &id)
        .bind("company", &company_id)
        .bind("name", input.name.trim())
        .bind("partner", partner)
        .bind("manager", manager)
        .bind("starts_on", a_day(input.starts_on, "startsOn")?)
        .bind("deadline", a_day(input.deadline, "deadline")?)
        .bind("note", tidy(input.note))
        .bind("rate", input.rate.map(|rate| rate.to_string()))
        .bind("service", service)
        .run()
        .await?;
    crate::plan::seed_stages(handle, &id).await?;
    project_row(handle, &id).await
}

/// A project's card, changed where it is read: only the fields named.
pub async fn update(ctx: &Ctx, change: ProjectChange) -> Result<ProjectRow> {
    let handle = ctx.handle();
    let found = project_row(handle, &change.id).await?;
    company::write_company(handle, Some(&found.company))?;
    let partner = change.partner.map(tidy);
    if let Some(Some(partner)) = &partner {
        a_customer(handle, partner).await?;
    }
    let service = change.service.map(tidy);
    if let Some(Some(service)) = &service {
        a_service(handle, service).await?;
    }
    let manager = match change.manager.map(tidy) {
        Some(Some(email)) => Some(Some(
            a_worker(handle, &email, "manager", &found.company).await?,
        )),
        Some(None) => Some(None),
        None => None,
    };
    if let Some(Some(rate)) = change.rate
        && rate < Decimal::ZERO
    {
        return Err(AppError::new("project.bad_rate").on_field("rate"));
    }
    let starts_on = match change.starts_on {
        Some(day) => Some(a_day(day, "startsOn")?),
        None => None,
    };
    let deadline = match change.deadline {
        Some(day) => Some(a_day(day, "deadline")?),
        None => None,
    };
    handle
        .guarded(
            "LET $changed = (UPDATE type::record('project', $id) SET
                 name = $name ?? name,
                 partner = IF $set_partner = false THEN partner
                           ELSE IF $partner THEN type::record('partner', $partner) ELSE NONE END,
                 manager = IF $set_manager = false THEN manager
                           ELSE IF $manager THEN type::record('app_user', $manager) ELSE NONE END,
                 starts_on = IF $set_starts_on THEN $starts_on ?? NONE ELSE starts_on END,
                 deadline = IF $set_deadline THEN $deadline ?? NONE ELSE deadline END,
                 note = IF $set_note THEN $note ?? NONE ELSE note END,
                 rate = IF $set_rate = false THEN rate
                        ELSE IF $rate THEN <decimal>$rate ELSE NONE END,
                 service = IF $set_service = false THEN service
                           ELSE IF $service THEN type::record('product', $service) ELSE NONE END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &change.id)
        .bind("version", change.version)
        .bind("name", tidy(change.name))
        .bind("set_partner", partner.is_some())
        .bind("partner", partner.flatten())
        .bind("set_manager", manager.is_some())
        .bind("manager", manager.flatten())
        .bind("set_starts_on", starts_on.is_some())
        .bind("starts_on", starts_on.flatten())
        .bind("set_deadline", deadline.is_some())
        .bind("deadline", deadline.flatten())
        .bind("set_note", change.note.is_some())
        .bind("note", tidy(change.note.flatten()))
        .bind("set_rate", change.rate.is_some())
        .bind("rate", change.rate.flatten().map(|rate| rate.to_string()))
        .bind("set_service", service.is_some())
        .bind("service", service.flatten())
        .run()
        .await?;
    project_row(handle, &change.id).await
}

/// Close an active project, or reopen a closed one, from the state read
/// (1123). Closing is refused while a task is being worked on.
pub async fn step(ctx: &Ctx, at: At, from: &str, to: &str) -> Result<ProjectRow> {
    let handle = ctx.handle();
    let found = project_row(handle, &at.id).await?;
    company::write_company(handle, Some(&found.company))?;
    if found.version != at.version {
        return Err(stale(&at.id));
    }
    if found.state != from {
        return Err(AppError::new("project.cannot_move")
            .with("from", format!("project.state.{}", found.state))
            .with("to", format!("project.state.{to}"))
            .on_field("state"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('project', $id) SET state = $to, version = version + 1
                 WHERE version = $version AND state = $from RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"project.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("from", from)
        .bind("to", to)
        .run()
        .await?;
    project_row(handle, &at.id).await
}
