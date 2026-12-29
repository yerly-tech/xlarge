//! What this module can be asked to do (spec 107, decision 3).

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::executions;
use crate::model::{ById, Filter, NewProcedure, NewStep, Recording};
use crate::procedures;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn onto<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "procedures.open",
        kind: "procedure",
        id: "id",
    },
    SubjectDef {
        action: "procedures.add_step",
        kind: "procedure",
        id: "id",
    },
    SubjectDef {
        action: "procedures.activate",
        kind: "procedure",
        id: "id",
    },
    SubjectDef {
        action: "procedures.revise",
        kind: "procedure",
        id: "id",
    },
    SubjectDef {
        action: "procedures.start",
        kind: "procedure_execution",
        id: "id",
    },
    SubjectDef {
        action: "procedures.record",
        kind: "procedure_execution",
        id: "id",
    },
    SubjectDef {
        action: "procedures.complete",
        kind: "procedure_execution",
        id: "id",
    },
    SubjectDef {
        action: "procedures.review",
        kind: "procedure_execution",
        id: "id",
    },
    SubjectDef {
        action: "procedures.approve",
        kind: "procedure_execution",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "procedures.procedures",
            permission: "procedures.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Procedures, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&procedures::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "procedures.procedure",
            permission: "procedures.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One procedure and its steps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&procedures::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "procedures.open",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a draft procedure with its steps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewProcedure = read(input)?;
                    let opened = procedures::open(&ctx, input).await?;
                    onto(&opened, "screen:procedures.procedure", &opened.row.id)
                })
            },
        },
        ActionDef {
            name: "procedures.add_step",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add the next step to a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewStep = read(input)?;
                    let id = input.id.clone();
                    let updated = procedures::add_step(&ctx, input).await?;
                    onto(&updated, "screen:procedures.procedure", &id)
                })
            },
        },
        ActionDef {
            name: "procedures.activate",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Activate a draft. It takes no more steps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let activated = procedures::activate(&ctx, &input.id).await?;
                    onto(&activated, "screen:procedures.procedure", &input.id)
                })
            },
        },
        ActionDef {
            name: "procedures.revise",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open the next version as a draft, with the steps copied",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let revised = procedures::revise(&ctx, &input.id).await?;
                    onto(&revised, "screen:procedures.procedure", &revised.row.id)
                })
            },
        },
        ActionDef {
            name: "procedures.executions",
            permission: "procedures.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Executions, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&executions::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "procedures.execution",
            permission: "procedures.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One execution and the checks recorded on it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&executions::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "procedures.start",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start an execution from an active procedure",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let started = executions::start(&ctx, &input.id).await?;
                    onto(&started, "screen:procedures.execution", &started.row.id)
                })
            },
        },
        ActionDef {
            name: "procedures.record",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record a step's check. It is kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Recording = read(input)?;
                    let id = input.id.clone();
                    let recorded = executions::record(&ctx, input).await?;
                    onto(&recorded, "screen:procedures.execution", &id)
                })
            },
        },
        ActionDef {
            name: "procedures.complete",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The operator completes an execution whose steps are all checked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let completed = executions::complete(&ctx, &input.id).await?;
                    onto(&completed, "screen:procedures.execution", &input.id)
                })
            },
        },
        ActionDef {
            name: "procedures.review",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Somebody other than the operator reviews the execution",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let reviewed = executions::review(&ctx, &input.id).await?;
                    onto(&reviewed, "screen:procedures.execution", &input.id)
                })
            },
        },
        ActionDef {
            name: "procedures.approve",
            permission: "procedures.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Somebody other than the operator approves the execution",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let approved = executions::approve(&ctx, &input.id).await?;
                    onto(&approved, "screen:procedures.execution", &input.id)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["procedures.open"],
    };
