//! What this module can be asked to do (spec 126): plans written and put
//! away, drills logged, the contact book, and the crisis centre with its
//! thresholds and the minute's job that keeps it live.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    ById, ContactChange, ContactFilter, NewContact, NewDrill, NewPlan, PlanChange, PlanFilter,
    Thresholds,
};
use crate::{board, plans};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:emergency.plan", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "emergency.create",
        kind: "emergency_plan",
        id: "id",
    },
    SubjectDef {
        action: "emergency.update",
        kind: "emergency_plan",
        id: "id",
    },
    SubjectDef {
        action: "emergency.add_drill",
        kind: "emergency_plan",
        id: "id",
    },
    SubjectDef {
        action: "emergency.update_contact",
        kind: "emergency_contact",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "emergency.plans",
            permission: "emergency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The emergency plans in use, the overdue among them, or all, with where each stands",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: PlanFilter = read(input)?;
                    out(&plans::plans(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "emergency.plan",
            permission: "emergency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One emergency plan: its steps, assembly point, leader, drills and contacts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&plans::plan(&ctx, &at.id, at.cursor).await?)
                })
            },
        },
        ActionDef {
            name: "emergency.create",
            permission: "emergency.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new emergency plan for a hazard, with its steps, assembly point, leader and drill interval",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPlan = read(input)?;
                    let made = plans::create(&ctx, input).await?;
                    let id = made.line.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "emergency.update",
            permission: "emergency.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A plan's words, leader or drill interval, or it put away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: PlanChange = read(input)?;
                    out(&plans::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "emergency.add_drill",
            permission: "emergency.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Log a drill of a plan: the day, how many took part, what was learnt",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewDrill = read(input)?;
                    out(&plans::add_drill(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "emergency.contacts",
            permission: "emergency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The emergency contact book, by kind and name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: ContactFilter = read(input)?;
                    out(&plans::contacts(ctx.handle(), filter).await?)
                })
            },
        },
        ActionDef {
            name: "emergency.add_contact",
            permission: "emergency.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A number to call in an emergency, of a kind, a plan's where it is one plan's",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewContact = read(input)?;
                    out(&serde_json::json!({ "rows": plans::add_contact(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "emergency.update_contact",
            permission: "emergency.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A contact's name, phone or note, or it put away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: ContactChange = read(input)?;
                    out(&serde_json::json!({ "rows": plans::update_contact(&ctx, change).await? }))
                })
            },
        },
        ActionDef {
            name: "emergency.people",
            permission: "emergency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to lead a plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input)?;
                    out(&plans::people(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "emergency.calendar",
            permission: "emergency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The drills due between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    plans::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "emergency.board",
            permission: "emergency.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The crisis centre: what is wrong now, each figure coloured by the owner's thresholds",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&board::board(&ctx).await?) }),
        },
        ActionDef {
            name: "emergency.set_thresholds",
            permission: "emergency.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The counts at which a figure of the crisis centre turns amber and red: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Thresholds = read(input)?;
                    out(&board::set_thresholds(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "emergency.watch",
            permission: "emergency.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Read the crisis centre again and tell whoever follows it when it changed",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "changed": board::watch(&ctx).await? }))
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
            "emergency.add_contact",
            "emergency.create",
            "emergency.set_thresholds",
            "emergency.watch",
        ],
    };
