use serde::Deserialize;
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire;

use crate::work;

use super::{
    ApplyTemplate, NewDependency, NewMilestone, NewTemplate, NewTemplateLine, OfTask, OfTemplate,
    PlaceMilestone, ReachMilestone, SetRecurrence, add_dependency, add_milestone, add_template,
    add_template_line, apply_template, clear_recurrence, dependencies, milestones, place_milestone,
    reach_milestone, remove_dependency, set_recurrence, template_lines, templates,
};

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MilestoneQuery {
    #[serde(flatten)]
    page: Page,
    #[serde(default)]
    project: Option<String>,
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "project.dependencies",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tasks one task waits on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OfTask = wire::read(input)?;
                    crate::actions::out(&dependencies(ctx.handle(), &asked.task).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_dependency",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task waits on another task of the same project",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewDependency = wire::read(input)?;
                    crate::actions::out(&add_dependency(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.remove_dependency",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task no longer waits on another",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewDependency = wire::read(input)?;
                    crate::actions::out(&remove_dependency(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.milestones",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A project's milestones, or every milestone, searched by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: MilestoneQuery = wire::read(input)?;
                    crate::actions::out(
                        &milestones(ctx.handle(), &asked.page, asked.project.as_deref()).await?,
                    )
                })
            },
        },
        ActionDef {
            name: "project.add_milestone",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A named day on a project, with no amount and no bill",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewMilestone = wire::read(input)?;
                    crate::actions::out(&add_milestone(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.reach_milestone",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The day a milestone was reached, or clearing that day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ReachMilestone = wire::read(input)?;
                    crate::actions::out(&reach_milestone(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.place_milestone",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a task on a milestone of its own project, or take it off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PlaceMilestone = wire::read(input)?;
                    ctx.remember(&work::task_row(ctx.handle(), &input.id).await?);
                    crate::actions::out(&place_milestone(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "project.set_recurrence",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task repeats by the day, the week or the month until a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SetRecurrence = wire::read(input)?;
                    crate::actions::out(&set_recurrence(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "project.clear_recurrence",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A task no longer repeats",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OfTask = wire::read(input)?;
                    crate::actions::out(&clear_recurrence(ctx.handle(), &asked.task).await?)
                })
            },
        },
        ActionDef {
            name: "project.templates",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Task templates, searched by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = wire::read(input)?;
                    crate::actions::out(&templates(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_template",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A named list of tasks that fills a project",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTemplate = wire::read(input)?;
                    crate::actions::out(&add_template(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.template_lines",
            permission: "project.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tasks a template will open, in order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: OfTemplate = wire::read(input)?;
                    crate::actions::out(&template_lines(ctx.handle(), &asked.template).await?)
                })
            },
        },
        ActionDef {
            name: "project.add_template_line",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "One task on a template, optionally under an earlier line",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTemplateLine = wire::read(input)?;
                    crate::actions::out(&add_template_line(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "project.apply_template",
            permission: "project.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Fill an active project with a template's tasks",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplyTemplate = wire::read(input)?;
                    crate::actions::out(&apply_template(&ctx, input).await?)
                })
            },
        },
    ]
}
