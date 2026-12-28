//! What this module can be asked to do (spec 111), as the registry dispatches
//! it.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{ById, Membership, NewTeam, TeamChange};
use crate::teams;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "teams.create",
        kind: "team",
        id: "id",
    },
    SubjectDef {
        action: "teams.update",
        kind: "team",
        id: "id",
    },
    SubjectDef {
        action: "teams.add_member",
        kind: "team",
        id: "id",
    },
    SubjectDef {
        action: "teams.remove_member",
        kind: "team",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "teams.list",
            permission: "teams.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The teams, by name, with their lead and how many are on each",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&teams::list(ctx.handle(), page).await?)
                })
            },
        },
        ActionDef {
            name: "teams.get",
            permission: "teams.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One team: its lead and its members",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&teams::team(ctx.handle(), &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "teams.create",
            permission: "teams.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new team, with its lead and its members",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = teams::create(&ctx, read::<NewTeam>(input)?).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({ "screen": "screen:teams.team", "about": { "id": made.id } });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "teams.update",
            permission: "teams.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a team's name or lead, or whether it is in use",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&teams::update(&ctx, read::<TeamChange>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "teams.add_member",
            permission: "teams.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put one more person on a team",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&teams::add_member(&ctx, read::<Membership>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "teams.remove_member",
            permission: "teams.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take one person off a team, saying whether they were on it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&teams::remove_member(&ctx, read::<Membership>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "teams.people",
            permission: "teams.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to put on a team",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&teams::people(ctx.handle(), &page).await?)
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
        current: &["teams.create"],
    };
