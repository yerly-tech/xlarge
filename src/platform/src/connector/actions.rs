//! The actions.

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
use crate::registry::{ActionDef, ActionKind};

use super::consent::{Agreeing, agree, consenting, offered, refuse};
use super::setting::{Switching, shown, switch};
use super::tokens::{connected, connectors, disconnect};

#[derive(Debug, Deserialize)]
pub(super) struct ById {
    pub(super) id: String,
}

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The owner's switch, a person's consent and their connectors.
pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "agents.connector",
            permission: "platform.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Whether agents outside may reach this workspace as its people, how much they are shown, and the address to give them",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&shown(&ctx).await?) }),
        },
        ActionDef {
            name: "agents.set_connector",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open or close this workspace to agents outside, or say how much they are shown",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Switching = crate::wire::read(input)?;
                    switch(&ctx, asked).await?;
                    out(&shown(&ctx).await?)
                })
            },
        },
        ActionDef {
            name: "agents.connect_request",
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "A program asking to act for this person, as they are shown it before they agree",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = crate::wire::read(input)?;
                    out(&consenting(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "agents.connect_scopes",
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The modules a program asking to act for this person asked to write in, for them to tick",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = crate::wire::read(input)?;
                    out(&offered(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "agents.connect",
            permission: "agents.own",
            kind: ActionKind::Write,
            // The consent screen is the question; a second one would be
            // asked twice. No agent takes it: a person's own act alone
            // (`lending::the_person_s_own`), and no set lends it.
            confirm: false,
            script_safe: false,
            summary: "Agree that a program acts for this person under the sets of their rights they ticked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Agreeing = crate::wire::read(input)?;
                    out(&agree(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "agents.refuse_connect",
            permission: "agents.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Refuse a program that asked to act for this person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = crate::wire::read(input)?;
                    refuse(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "agents.connectors",
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The programs this person let act for them, newest first; an owner sees everybody's",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&connectors(&ctx).await?) }),
        },
        ActionDef {
            name: "agents.connected",
            permission: "agents.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One program this person let act for them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = crate::wire::read(input)?;
                    out(&connected(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "agents.disconnect",
            permission: "agents.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "End a program's access: it stops at its next call",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = crate::wire::read(input)?;
                    out(&disconnect(&ctx, &asked.id).await?)
                })
            },
        },
    ]
}
