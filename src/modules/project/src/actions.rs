//! What this module publishes (spec 089): projects and their tasks, the hours
//! logged on them, where a project stands, and its hours billed.

use serde::Serialize;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    ArmLine, At, Billing, ById, HoursChange, NewHours, NewProject, NewStatus, NewTask,
    ProjectChange, ProjectFilter, TaskChange, Week,
};
use crate::work;

pub(crate) fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "project.create",
        kind: "project",
        id: "id",
    },
    SubjectDef {
        action: "project.update",
        kind: "project",
        id: "id",
    },
    SubjectDef {
        action: "project.close",
        kind: "project",
        id: "id",
    },
    SubjectDef {
        action: "project.reopen",
        kind: "project",
        id: "id",
    },
    SubjectDef {
        action: "project.bill",
        kind: "project",
        id: "id",
    },
    SubjectDef {
        action: "project.add_task",
        kind: "project_task",
        id: "id",
    },
    SubjectDef {
        action: "project.arm_sale_line",
        kind: "project_sale_line",
        id: "id",
    },
    SubjectDef {
        action: "project.update_task",
        kind: "project_task",
        id: "id",
    },
    SubjectDef {
        action: "project.log_hours",
        kind: "project_hours",
        id: "id",
    },
    SubjectDef {
        action: "project.correct_hours",
        kind: "project_hours",
        id: "id",
    },
    SubjectDef {
        action: "project.add_stage",
        kind: "project_stage",
        id: "id",
    },
    SubjectDef {
        action: "project.move_task",
        kind: "project_task",
        id: "id",
    },
    SubjectDef {
        action: "project.add_tag",
        kind: "project_tag",
        id: "id",
    },
    SubjectDef {
        action: "project.tag_task",
        kind: "project_task_tag",
        id: "id",
    },
    SubjectDef {
        action: "project.untag_task",
        kind: "project_task_tag",
        id: "id",
    },
    SubjectDef {
        action: "project.set_assignees",
        kind: "project_task",
        id: "id",
    },
    SubjectDef {
        action: "project.add_link",
        kind: "project_link",
        id: "id",
    },
    SubjectDef {
        action: "project.add_dependency",
        kind: "project_task_dependency",
        id: "id",
    },
    SubjectDef {
        action: "project.remove_dependency",
        kind: "project_task",
        id: "id",
    },
    SubjectDef {
        action: "project.add_milestone",
        kind: "project_milestone",
        id: "id",
    },
    SubjectDef {
        action: "project.reach_milestone",
        kind: "project_milestone",
        id: "id",
    },
    SubjectDef {
        action: "project.place_milestone",
        kind: "project_task",
        id: "id",
    },
    SubjectDef {
        action: "project.set_recurrence",
        kind: "project_recurrence",
        id: "id",
    },
    SubjectDef {
        action: "project.clear_recurrence",
        kind: "project_task",
        id: "id",
    },
    SubjectDef {
        action: "project.add_template",
        kind: "project_template",
        id: "id",
    },
    SubjectDef {
        action: "project.add_template_line",
        kind: "project_template_line",
        id: "id",
    },
    SubjectDef {
        action: "project.apply_template",
        kind: "project",
        id: "id",
    },
    SubjectDef {
        action: "project.share",
        kind: "project_share",
        id: "id",
    },
    SubjectDef {
        action: "project.unshare",
        kind: "project",
        id: "id",
    },
];

/// The projects whose deadline falls between two days, for the month (spec
/// 111).
async fn deadlines_on_the_month(
    ctx: &xlarge_platform::context::Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, deadline AS day, name AS title,
                    'screen:project.project' AS screen,
                    IF state = 'active' THEN 'warning' ELSE 'neutral' END AS tone
                 FROM project
                 WHERE deadline != NONE AND deadline >= $from AND deadline <= $to {READ_AND}
                 ORDER BY deadline"
        ))
        .bind(("from", range.from))
        .bind(("to", range.to))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

/// The tasks due between two days, for the month (spec 111), done ones green.
async fn tasks_on_the_month(
    ctx: &xlarge_platform::context::Ctx,
    range: xlarge_platform::calendar::Range,
) -> Result<serde_json::Value> {
    let (open, companies) = company::bound(ctx.handle());
    let mut found = ctx
        .handle()
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, deadline AS day,
                    string::concat(project.name, ': ', name) AS title,
                    'screen:project.task' AS screen,
                    IF state = 'done' THEN 'success' ELSE 'info' END AS tone
                 FROM project_task
                 WHERE deadline != NONE AND deadline >= $from AND deadline <= $to {READ_AND}
                 ORDER BY deadline"
        ))
        .bind(("from", range.from))
        .bind(("to", range.to))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<serde_json::Value> = found.take(0).map_err(AppError::from)?;
    Ok(serde_json::json!({ "rows": rows }))
}

pub fn definitions() -> Vec<ActionDef> {
    let mut defs = vec![
        ActionDef {
            name: "project.deadlines",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The projects whose deadline falls between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    deadlines_on_the_month(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "project.tasks_due",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tasks due between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    tasks_on_the_month(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "project.projects",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The projects by name, each with how many of its tasks are done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: ProjectFilter = read(input)?;
                    out(&work::projects(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "project.project",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One project, its tasks by state, its hours and where it stands",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&work::project(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "project.create",
            permission: "project.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A project for a customer, active, with its manager",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let project: NewProject = read(input)?;
                    let made = work::create(&ctx, project).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:project.project",
                        "about": { "id": made.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "project.update",
            permission: "project.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what a project's card says, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: ProjectChange = read(input)?;
                    ctx.remember(&work::project_row(ctx.handle(), &change.id).await?);
                    out(&work::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "project.close",
            permission: "project.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close an active project; refused while a task is being worked on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&work::project_row(ctx.handle(), &at.id).await?);
                    out(&work::step(&ctx, at, "active", "closed").await?)
                })
            },
        },
        ActionDef {
            name: "project.reopen",
            permission: "project.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a closed project again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&work::project_row(ctx.handle(), &at.id).await?);
                    out(&work::step(&ctx, at, "closed", "active").await?)
                })
            },
        },
        ActionDef {
            name: "project.task",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One task, its project and the hours logged on it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    work::task(&ctx, &at.id).await
                })
            },
        },
        ActionDef {
            name: "project.add_status",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A dated note of where the project stands, kept, the latest on its card",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let update: NewStatus = read(input)?;
                    ctx.remember(&work::project_row(ctx.handle(), &update.id).await?);
                    out(&work::add_status(&ctx, update).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_task",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task under an active project, to do, given to somebody or nobody",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let task: NewTask = read(input)?;
                    out(&work::add_task(&ctx, task).await?)
                })
            },
        },
        ActionDef {
            name: "project.arm_sale_line",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A service line of a draft order opens a project and a task when the order is confirmed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let arm: ArmLine = read(input)?;
                    out(&work::arm(&ctx, &arm.line).await?)
                })
            },
        },
        ActionDef {
            name: "project.update_task",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename, give, move or re-plan a task where it is read, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: TaskChange = read(input)?;
                    ctx.remember(&work::task_row(ctx.handle(), &change.id).await?);
                    out(&work::update_task(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "project.log_hours",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hours on a task on a day, one's own or, for a manager, anybody's",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let hours: NewHours = read(input)?;
                    out(&work::log(&ctx, hours).await?)
                })
            },
        },
        ActionDef {
            name: "project.correct_hours",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Correct a line of hours not yet billed, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: HoursChange = read(input)?;
                    ctx.remember(&work::hours_row(ctx.handle(), &change.id).await?);
                    out(&work::correct(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "project.remove_hours",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take away a line of hours not yet billed; a second time takes nothing",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    if let Ok(line) = work::hours_row(ctx.handle(), &at.id).await {
                        ctx.remember(&line);
                    }
                    out(&work::remove(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "project.line",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One line of hours, and whether it is billed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    work::line(&ctx, &at.id).await
                })
            },
        },
        ActionDef {
            name: "project.open_tasks",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tasks of the active projects by name, to log hours on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&work::open_tasks(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "project.timesheet",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A week of one's own hours, Monday to Sunday, with each day's total",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let week: Week = read(input)?;
                    out(&work::timesheet(&ctx, week).await?)
                })
            },
        },
        ActionDef {
            name: "project.people",
            permission: "project.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The people who may manage a project or be given a task: those of its company",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    out(&work::people(ctx.handle(), &page, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "project.bill",
            permission: "project.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "The unbilled hours up to a day: a draft sales order at the project's rate, or one invoice line per entry at the service line's price",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let billing: Billing = read(input)?;
                    ctx.remember(&work::project_row(ctx.handle(), &billing.id).await?);
                    let billed = work::bill(&ctx, billing).await?;
                    let mut answer = out(&billed)?;
                    if let Some(order) = &billed.order {
                        answer["next"] = serde_json::json!({
                            "screen": "screen:sales.order",
                            "about": { "id": order },
                        });
                    } else if let Some(invoice) = &billed.invoice {
                        answer["next"] = serde_json::json!({
                            "screen": "screen:invoice.invoice",
                            "about": { "id": invoice },
                        });
                    }
                    Ok(answer)
                })
            },
        },
    ];
    defs.extend(crate::plan::definitions());
    defs.extend(crate::links::definitions());
    defs.extend(crate::slice::definitions());
    defs.extend(crate::share::definitions());
    defs
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[
            ("project.add_dependency", "task", "project_task"),
            ("project.add_link", "project", "project"),
            ("project.add_milestone", "project", "project"),
            ("project.add_stage", "project", "project"),
            ("project.add_status", "id", "project"),
            ("project.add_template_line", "template", "project_template"),
            ("project.apply_template", "project", "project"),
            ("project.arm_sale_line", "line", "sales_order_line"),
            ("project.clear_recurrence", "task", "project_task"),
            ("project.log_hours", "task|id", "project_task"),
            ("project.remove_dependency", "task", "project_task"),
            ("project.remove_hours", "id", "project_hours"),
            ("project.set_recurrence", "task", "project_task"),
            ("project.share", "project|id", "project"),
            ("project.tag_task", "task", "project_task"),
            ("project.unshare", "project|id", "project"),
            ("project.untag_task", "task", "project_task"),
        ],
        current: &["project.add_tag", "project.add_template", "project.create"],
    };
