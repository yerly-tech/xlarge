use serde::Serialize;
use serde_json::Value;

use crate::error::{AppError, Result};
use crate::registry::{ActionDef, ActionKind};

use super::cancel;
use super::lifecycle::{done, reschedule, schedule};
use super::mine::{AddMine, add_mine, mine, one};
use super::plans::{AddLine, AddPlan, Launch, add_line, add_plan, launch, plan, plans};
use super::records::of;
use super::types::{Cancel, Done, Reschedule, Schedule};

fn definitions_inner() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "activities.schedule",
            permission: "activities.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Schedule an activity on a record, or a to-do with no record",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Schedule = crate::wire::read(input)?;
                    out(&schedule(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.done",
            permission: "activities.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark an activity done and keep what was said about it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Done = crate::wire::read(input)?;
                    out(&done(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.reschedule",
            permission: "activities.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move an open activity to another day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Reschedule = crate::wire::read(input)?;
                    out(&reschedule(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.cancel",
            permission: "activities.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Cancel an activity that is still open",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Cancel = crate::wire::read(input)?;
                    out(&cancel(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.mine",
            permission: "activities.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Open activities for the person asking, grouped by when they are due",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&mine(&ctx).await?) }),
        },
        ActionDef {
            name: "activities.one",
            permission: "activities.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One activity, when this person may see it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id = input.get("id").and_then(Value::as_str).unwrap_or("");
                    if id.is_empty() {
                        return Err(AppError::not_found("activities.no_such"));
                    }
                    out(&one(&ctx, id).await?)
                })
            },
        },
        ActionDef {
            name: "activities.add_mine",
            permission: "activities.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a to-do for the person asking, with no record",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AddMine = crate::wire::read(input)?;
                    out(&add_mine(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.plans",
            permission: "activities.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The activity plans this workspace has",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&plans(&ctx).await?) }),
        },
        ActionDef {
            name: "activities.plan",
            permission: "activities.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One activity plan and its steps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let id = input.get("id").and_then(Value::as_str).unwrap_or("");
                    if id.is_empty() {
                        return Err(AppError::not_found("activities.no_such_plan"));
                    }
                    out(&plan(&ctx, id).await?)
                })
            },
        },
        ActionDef {
            name: "activities.add_plan",
            permission: "activities.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name an activity plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AddPlan = crate::wire::read(input)?;
                    out(&add_plan(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.add_line",
            permission: "activities.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a step to an activity plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AddLine = crate::wire::read(input)?;
                    out(&add_line(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.launch",
            permission: "activities.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Launch an activity plan on one record",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Launch = crate::wire::read(input)?;
                    out(&launch(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "activities.of",
            permission: "activities.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Activities on one record",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { out(&of(&ctx, &input).await?) }),
        },
    ]
}

/// The actions a workspace can call.
pub fn definitions() -> Vec<ActionDef> {
    definitions_inner()
}

/// What a write of an activity is about, so a rule can see the record.
pub const SUBJECTS: &[crate::registry::SubjectDef] = &[
    crate::registry::SubjectDef {
        action: "activities.schedule",
        kind: "activity",
        id: "id",
    },
    crate::registry::SubjectDef {
        action: "activities.reschedule",
        kind: "activity",
        id: "id",
    },
    crate::registry::SubjectDef {
        action: "activities.done",
        kind: "activity",
        id: "id",
    },
];
fn out<T: Serialize>(value: &T) -> Result<Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}
