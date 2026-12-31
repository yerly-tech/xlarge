//! Projects, their tasks and the hours logged on them (spec 089).
//!
//! Where a project stands is worked out from its tasks and hours whenever it
//! is read, never stored (docs/invariants.md 1070). A person's hours on one
//! day never pass 24: every line written, corrected or removed moves that
//! person's day row, and its attendance copy when that module is on, in the
//! same transaction. Two lines written at once for one person and day are
//! counted one after the other (the second retried when both wrote the row),
//! and the day's own assertion is the backstop.
//!
//! Billing claims hours with a pending draft id before it calls sales or
//! invoice. The draft keeps that id, so a retry after a crash resumes the same
//! draft and then confirms the claim instead of drafting the hours again.

mod billing;
mod hours;
mod projects;
mod tasks;

use rust_decimal::Decimal;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::permission::allows_for;
use xlarge_platform::wire::tidy;

use crate::model::HoursRow;

pub use billing::{arm, bill, open_armed, unbill};
pub use hours::{correct, hours_row, line, log, open_tasks, people, remove, timesheet};
pub use projects::{add_status, create, project, project_row, projects, step, update};
pub use tasks::{add_task, task, task_row, update_task};

const UPDATE_STATES: [&str; 5] = ["on_track", "at_risk", "off_track", "on_hold", "done"];

const PROJECT_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, name, \
     IF partner = NONE THEN NONE ELSE record::id(partner) END AS partner, \
     IF partner = NONE THEN NONE ELSE partner.name END AS partner_name, \
     IF manager = NONE THEN NONE ELSE manager.email END AS manager, \
     state, starts_on, deadline, note, rate, \
     IF service = NONE THEN NONE ELSE record::id(service) END AS service, \
     IF service = NONE THEN NONE ELSE service.name END AS service_name, sale_line, version";

const TASK_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(project) AS project, name, \
     IF assignee = NONE THEN NONE ELSE assignee.email END AS assignee, \
     IF stage = NONE THEN NONE ELSE record::id(stage) END AS stage, \
     IF parent = NONE THEN NONE ELSE record::id(parent) END AS parent, \
     state, priority, planned_hours, deadline, note, sale_line, version";

const HOURS_FIELDS: &str = "record::id(id) AS id, record::id(company ?? company:the) AS company, record::id(task) AS task, task.name AS task_name, \
     record::id(project) AS project, project.name AS project_name, person.email AS person, \
     record::id(person) AS person_id, \
     day, hours, text, written_by.email AS written_by, record::id(written_by) AS writer, \
     written_on, billed_by, version";

const STATES: [&str; 3] = ["todo", "doing", "done"];

fn admin(ctx: &Ctx) -> bool {
    allows_for(ctx.principal(), "project.admin")
}

/// Hour lines on a project, a task or a line. Other people's lines are a
/// manager's and the owner's; everyone else sees the lines they logged.
fn visible_hours(ctx: &Ctx, hours: &[HoursRow]) -> Vec<HoursRow> {
    if admin(ctx) {
        return hours.to_vec();
    }
    let me = ctx.principal().user.as_str();
    hours
        .iter()
        .filter(|line| line.person_id == me)
        .cloned()
        .collect()
}

fn today(ctx: &Ctx) -> String {
    ctx.today().date.format("%Y-%m-%d").to_string()
}

/// A calendar day as typed, or a refusal naming the field.
fn a_day(text: Option<String>, field: &str) -> Result<Option<String>> {
    match tidy(text) {
        None => Ok(None),
        Some(day) => chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d")
            .map(|date| Some(date.format("%Y-%m-%d").to_string()))
            .map_err(|_| AppError::new("project.bad_day").on_field(field)),
    }
}

/// Hours from a quarter to a day, in quarters.
fn quarters(hours: Decimal) -> Result<Decimal> {
    let four = Decimal::from(4);
    if hours < Decimal::new(25, 2)
        || hours > Decimal::from(24)
        || (hours * four).fract() != Decimal::ZERO
    {
        return Err(AppError::new("project.bad_hours").on_field("hours"));
    }
    Ok(hours)
}

/// Somebody who may be given work of this company: a project to manage or a
/// task to do.
pub(crate) async fn a_worker(
    handle: &Handle,
    named: &str,
    field: &str,
    company: &str,
) -> Result<String> {
    xlarge_platform::identity::person_for_work(handle, named, company)
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("project.no_such_person")
                .with("email", named)
                .on_field(field)
        })
}

async fn person(handle: &Handle, email: &str, field: &str) -> Result<String> {
    xlarge_platform::identity::get_user(handle, email.trim())
        .await
        .map(|user| user.id)
        .map_err(|_| {
            AppError::not_found("project.no_such_person")
                .with("email", email)
                .on_field(field)
        })
}

async fn a_customer(handle: &Handle, partner: &str) -> Result<()> {
    match xlarge_module_partners::published::kind_of(handle, partner).await? {
        Some(_) => Ok(()),
        None => Err(AppError::not_found("project.no_such_customer").on_field("partner")),
    }
}

async fn a_service(handle: &Handle, product: &str) -> Result<()> {
    match xlarge_module_products::published::kind_of(handle, product).await? {
        Some(kind) if kind == "service" => Ok(()),
        Some(_) => Err(AppError::new("project.not_a_service").on_field("service")),
        None => Err(AppError::not_found("project.no_such_service").on_field("service")),
    }
}

fn stale(id: &str) -> AppError {
    AppError::new("project.stale")
        .with("id", id)
        .on_field("version")
}
