use crate::error::AppError;
use crate::registry::{ActionDef, ActionKind};

use super::job::{Asking, ById, Continuing, Starting, job, start};
use super::load::{cancel, list, prepared_step, problems};
use super::{BUILD, Build, Target, build, registry};

// ─────────────────────────────── the doors ───────────────────────────────

/// The five actions, with what the build hands them.
pub fn definitions(given: Build) -> Vec<ActionDef> {
    let _ = BUILD.set(given);
    vec![
        ActionDef {
            name: "imports.targets",
            permission: "imports.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The forms a file can be loaded through, and their columns",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let registry = registry()?;
                    let rows: Vec<Target> = (build()?.targets)()?
                        .into_iter()
                        .filter(|t| registry.authorize(&ctx, &t.action).is_ok())
                        .collect();
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "imports.start",
            permission: "imports.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Check a file against a form and write its job; nothing is loaded yet",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let starting: Starting = crate::wire::read(input)?;
                    start(&ctx, starting).await
                })
            },
        },
        ActionDef {
            name: "imports.commit",
            permission: "imports.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Load the next rows of a job, each through its form's own action",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let continuing: Continuing = crate::wire::read(input)?;
                    // Run to the end of its batch even if the caller goes
                    // away: a request dropped half way through would leave a
                    // row made and not settled, which is what `unknown` is for
                    // — once per crash, not once per closed tab.
                    // The row's action runs on another task, which does not
                    // inherit this run's depth. Carry it, or an event the row
                    // raises looks like a person's.
                    let depth = crate::event::script_depth();
                    let running = tokio::spawn(async move {
                        crate::event::as_script_depth(depth, prepared_step(&ctx, continuing)).await
                    });
                    let job = running
                        .await
                        .map_err(|_| AppError::internal("imports.step_failed"))??;
                    serde_json::to_value(job).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "imports.cancel",
            permission: "imports.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Give a job up: its waiting rows are dropped and its file removed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let by: ById = crate::wire::read(input)?;
                    let job = cancel(&ctx, by).await?;
                    serde_json::to_value(job).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "imports.list",
            permission: "imports.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A page of import jobs, newest first, with their counts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asking: Asking = crate::wire::read(input)?;
                    list(ctx.handle(), &asking).await
                })
            },
        },
        ActionDef {
            name: "imports.problems",
            permission: "imports.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The rows that did not go in, with their row number and why",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asking: Asking = crate::wire::read(input)?;
                    let mut answer = serde_json::to_value(problems(ctx.handle(), &asking).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    // The file of the rows that did not go in, when the job
                    // handed one back (spec 133).
                    if let Some(id) = asking.job.as_deref() {
                        let current = job(ctx.handle(), id).await?;
                        answer["awaitingApproval"] = (current.awaiting_approval > 0).into();
                        answer["rejectedFile"] = serde_json::json!(current.rejected_file);
                    }
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "imports.rejected",
            permission: "imports.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The file of the rows of a load that did not go in, with their reasons",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asking: Asking = crate::wire::read(input)?;
                    let id = asking
                        .job
                        .ok_or_else(|| AppError::new("field.required").on_field("job"))?;
                    let file = job(ctx.handle(), &id)
                        .await?
                        .rejected_file
                        .ok_or_else(|| AppError::not_found("imports.nothing_handed_back"))?;
                    Ok(serde_json::json!({ "printed": { "file": file } }))
                })
            },
        },
    ]
}
