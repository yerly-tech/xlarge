//! What this module can be asked to do (spec 124): objectives written,
//! moved and read with their progress; key results added, measured and
//! removed.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::goals;
use crate::model::{
    ById, Moving, NewKeyResult, NewObjective, ObjectiveChange, ObjectiveFilter, Recording,
};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": "screen:okr.objective", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "okr.create",
        kind: "objective",
        id: "id",
    },
    SubjectDef {
        action: "okr.update",
        kind: "objective",
        id: "id",
    },
    SubjectDef {
        action: "okr.achieve",
        kind: "objective",
        id: "id",
    },
    SubjectDef {
        action: "okr.reactivate",
        kind: "objective",
        id: "id",
    },
    SubjectDef {
        action: "okr.archive",
        kind: "objective",
        id: "id",
    },
    SubjectDef {
        action: "okr.add_key_result",
        kind: "objective",
        id: "id",
    },
    SubjectDef {
        action: "okr.record_value",
        kind: "key_result",
        id: "id",
    },
    SubjectDef {
        action: "okr.remove_key_result",
        kind: "key_result",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "okr.list",
            permission: "okr.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The objectives, the latest first, by state and period, searched by title, with their progress",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: ObjectiveFilter = read(input)?;
                    out(&goals::list(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "okr.get",
            permission: "okr.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One objective: its owner, its key results and its progress",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&goals::objective(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "okr.create",
            permission: "okr.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new objective for a year or a quarter, active, with its owner",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewObjective = read(input)?;
                    let made = goals::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "okr.update",
            permission: "okr.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "An objective's title, description, period or owner; never its state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: ObjectiveChange = read(input)?;
                    out(&goals::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "okr.achieve",
            permission: "okr.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Mark an active objective achieved",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Moving = read(input)?;
                    out(&goals::move_to(&ctx, input, "achieved").await?)
                })
            },
        },
        ActionDef {
            name: "okr.reactivate",
            permission: "okr.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Make an achieved objective active again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Moving = read(input)?;
                    out(&goals::move_to(&ctx, input, "active").await?)
                })
            },
        },
        ActionDef {
            name: "okr.archive",
            permission: "okr.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Archive an active objective",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Moving = read(input)?;
                    out(&goals::move_to(&ctx, input, "archived").await?)
                })
            },
        },
        ActionDef {
            name: "okr.add_key_result",
            permission: "okr.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A key result of an objective: a start, a target and the value now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewKeyResult = read(input)?;
                    out(&goals::add_key_result(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "okr.key_result",
            permission: "okr.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One key result, with every value written",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&goals::key_result(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "okr.record_value",
            permission: "okr.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A key result's value measured on a day: whoever writes objectives, or its objective's owner",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Recording = read(input)?;
                    out(&goals::record_value(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "okr.remove_key_result",
            permission: "okr.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a key result away, with its history",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    goals::remove_key_result(&ctx, &at.id).await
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
        current: &["okr.create"],
    };
