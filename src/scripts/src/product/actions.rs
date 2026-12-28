use xlarge_platform::identity::Role;
use xlarge_platform::notify::{self, Message, To};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire;

use super::drafts::{Approving, ById, Edit, NewScript, approve, create, edit, get, list, shown};
use super::events::{Subscribing, subscribe};
use super::run::{Running, run_now};
use super::{ADMIN, Build, CONFIGURE, WRITE, here, know, out};

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "scripts.create",
        kind: "script",
        id: "id",
    },
    SubjectDef {
        action: "scripts.edit",
        kind: "script",
        id: "id",
    },
    SubjectDef {
        action: "scripts.approve",
        kind: "script",
        id: "id",
    },
    SubjectDef {
        action: "scripts.run",
        kind: "script",
        id: "id",
    },
    SubjectDef {
        action: "scripts.propose",
        kind: "script",
        id: "id",
    },
    SubjectDef {
        action: "scripts.subscribe",
        kind: "script",
        id: "id",
    },
];

pub fn definitions(build: Build) -> Vec<ActionDef> {
    let _ = know(build);
    vec![
        ActionDef {
            name: "scripts.defined",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's own scripts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    here()?;
                    let page: Page = wire::read(input)?;
                    out(list(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "scripts.script",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One script, its versions side by side, and its runs",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    here()?;
                    let asked: ById = wire::read(input)?;
                    shown(ctx.handle(), &asked.id).await
                })
            },
        },
        ActionDef {
            name: "scripts.create",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a script as a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewScript = wire::read(input)?;
                    create(&ctx, new).await
                })
            },
        },
        ActionDef {
            name: "scripts.propose",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Propose a script draft through MCP or the assistant; the owner approves it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let new: NewScript = wire::read(input)?;
                    let made = create(&ctx, new).await?;
                    if let Err(err) = notify::raise(
                        ctx.handle(),
                        Message::to(To::Role(Role::Owner), "scripts.proposed")
                            .pointing_at("scripts.list"),
                    )
                    .await
                    {
                        tracing::warn!(kind = %err.code, "the owner was not told of a proposed script");
                    }
                    Ok(made)
                })
            },
        },
        ActionDef {
            name: "scripts.edit",
            permission: WRITE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a draft, or start a new draft of an approved script",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Edit = wire::read(input)?;
                    ctx.remember(&get(ctx.handle(), &asked.id).await?);
                    edit(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "scripts.approve",
            permission: CONFIGURE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Approve this version of a script; only the owner, and only this digest",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Approving = wire::read(input)?;
                    approve(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "scripts.run",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Run the approved version by hand with an input",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Running = wire::read(input)?;
                    run_now(&ctx, asked).await
                })
            },
        },
        ActionDef {
            name: "scripts.subscribe",
            permission: CONFIGURE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Run the approved script once for each event of this name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Subscribing = wire::read(input)?;
                    subscribe(&ctx, asked).await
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
        current: &["scripts.create", "scripts.propose"],
    };
