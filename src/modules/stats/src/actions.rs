//! What this module can be asked to do (spec 109, decisions 1 and 2).

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::caps;
use crate::experiments;
use crate::model::{ById, Filter, NewCapability, NewExperiment, NewStudy};
use crate::studies;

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
        action: "stats.open",
        kind: "msa_study",
        id: "id",
    },
    SubjectDef {
        action: "stats.open_capability",
        kind: "capability_study",
        id: "id",
    },
    SubjectDef {
        action: "stats.open_experiment",
        kind: "experiment",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "stats.studies",
            permission: "stats.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Gauge studies, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&studies::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stats.study",
            permission: "stats.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One gauge study, with the figures read from its readings",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&studies::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "stats.open",
            permission: "stats.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a gauge study from its readings",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewStudy = read(input)?;
                    let opened = studies::open(&ctx, input).await?;
                    onto(&opened, "screen:stats.msa", &opened.row.id)
                })
            },
        },
        ActionDef {
            name: "stats.capabilities",
            permission: "stats.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Capability studies, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&caps::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stats.capability",
            permission: "stats.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One capability study, with the indices read from its readings",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&caps::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "stats.open_capability",
            permission: "stats.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a capability study from its readings and its limits",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCapability = read(input)?;
                    let opened = caps::open(&ctx, input).await?;
                    onto(&opened, "screen:stats.capability", &opened.row.id)
                })
            },
        },
        ActionDef {
            name: "stats.experiments",
            permission: "stats.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Experiments, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&experiments::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "stats.experiment",
            permission: "stats.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One experiment, with the effects read from its runs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&experiments::get(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "stats.open_experiment",
            permission: "stats.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a full factorial from its factors and its runs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewExperiment = read(input)?;
                    let opened = experiments::open(&ctx, input).await?;
                    onto(&opened, "screen:stats.experiment", &opened.row.id)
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
        current: &[
            "stats.open",
            "stats.open_capability",
            "stats.open_experiment",
        ],
    };
