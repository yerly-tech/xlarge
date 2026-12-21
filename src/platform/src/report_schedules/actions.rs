use super::*;

/// The schedules' actions (spec 133).
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    use crate::wire::read;
    vec![
        ActionDef {
            name: "reports.deliver",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send the reports whose time has come, each as its person would see it",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let done = deliver(&ctx).await?;
                    serde_json::to_value(done).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.forget",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Remove the files of scheduled reports older than seven days",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let removed = forget(&ctx).await?;
                    Ok(serde_json::json!({ "removed": removed }))
                })
            },
        },
        ActionDef {
            name: "reports.schedules",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Every report sent on a schedule: what, to whom, how often and when next",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: crate::page::Page = read(input)?;
                    let typed = page.searched().map(crate::import::fold);
                    let rows: Vec<Schedule> = list(ctx.handle())
                        .await?
                        .into_iter()
                        .filter(|row| {
                            typed.as_ref().is_none_or(|typed| {
                                crate::import::fold(&row.title).contains(typed.as_str())
                            })
                        })
                        .collect();
                    serde_json::to_value(crate::page::Listing::of_all(rows, &page))
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.schedule",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One report sent on a schedule, and the times it ran",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(Deserialize)]
                    struct ById {
                        id: String,
                    }
                    let args: ById = read(input)?;
                    let schedule = get(ctx.handle(), &args.id).await?;
                    let runs = runs(ctx.handle(), &args.id).await?;
                    let mut out = serde_json::to_value(schedule)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    out["runs"] = serde_json::to_value(runs)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    Ok(out)
                })
            },
        },
        ActionDef {
            name: "reports.write_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a screen as a report on a schedule — its PDF and, with rows, its CSV — or change one",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: Writing = read(input)?;
                    let written = write(&ctx, args).await?;
                    serde_json::to_value(written)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.pause_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Stop a scheduled report for now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: At = read(input)?;
                    let paused = set_active(&ctx, args, false).await?;
                    serde_json::to_value(paused)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.resume_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a paused scheduled report again, from its next time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: At = read(input)?;
                    let resumed = set_active(&ctx, args, true).await?;
                    serde_json::to_value(resumed)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "reports.remove_schedule",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Remove a scheduled report",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let args: At = read(input)?;
                    remove(&ctx, args).await
                })
            },
        },
    ]
}

/// The addresses a schedule goes to: masked, and kept out of the chain, as
/// the outbox's are (spec 076).
const ADDRESSED: &[&str] = &["recipients"];
