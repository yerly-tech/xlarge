//! What an operator may do with live chat (spec 178, B42): read the
//! conversations, answer, close one, mail a transcript, and turn the widget on.

use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::chat;
use crate::model::{At, Closing, Filter, Said, SettingsChange, TagChat};
use crate::parity::{self, Grant, NewExpertise, NewRule, RuleDrop};
use xlarge_platform::page::Page;

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "livechat.reply",
        kind: "livechat",
        id: "id",
    },
    SubjectDef {
        action: "livechat.close",
        kind: "livechat",
        id: "id",
    },
    SubjectDef {
        action: "livechat.transcript",
        kind: "livechat",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "livechat.settings",
            permission: "livechat.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Whether the chat widget is on, and the words it shows",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&chat::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "livechat.set_settings",
            permission: "livechat.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Turn the site chat on or off, and set its welcome and offline words",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: SettingsChange = read(input)?;
                    out(&chat::set_settings(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.conversations",
            permission: "livechat.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The site conversations, newest first, by state or a name or address",
            personal: &["email", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: Filter = read(input)?;
                    out(&serde_json::json!({
                        "rows": chat::conversations(ctx.handle(), filter.state, filter.query).await?,
                        "nextCursor": null,
                    }))
                })
            },
        },
        ActionDef {
            name: "livechat.get",
            permission: "livechat.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One conversation and its words",
            personal: &["email", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&chat::get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.reply",
            permission: "livechat.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Answer a site visitor in the conversation's channel",
            personal: &["email", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let said: Said = read(input)?;
                    out(&chat::reply(&ctx, said).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.close",
            permission: "livechat.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a conversation at the version you read",
            personal: &["email", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let closing: Closing = read(input)?;
                    out(&chat::close(&ctx, &closing.id, closing.version).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.transcript",
            permission: "livechat.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mail the conversation to the address the visitor gave, once a minute",
            personal: &["email", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    let sent = chat::transcript(&ctx, &at.id, ctx.now(), ctx.language()).await?;
                    out(&serde_json::json!({ "sent": sent }))
                })
            },
        },
        ActionDef {
            name: "livechat.report",
            permission: "livechat.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Chats and good, fine and bad ratings per operator",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({
                        "rows": chat::operator_report(ctx.handle()).await?,
                        "nextCursor": null,
                    }))
                })
            },
        },
        ActionDef {
            name: "livechat.rules",
            permission: "livechat.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The rules that show, notify, open or hide the chat button",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input).unwrap_or_default();
                    out(&parity::rules(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.add_rule",
            permission: "livechat.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save a chat button rule for a page and a country",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let rule: NewRule = read(input)?;
                    out(&parity::add_rule(ctx.handle(), rule).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.remove_rule",
            permission: "livechat.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Drop the chat button rule for a page and a country",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let drop: RuleDrop = read(input)?;
                    parity::remove_rule(ctx.handle(), drop).await?;
                    out(&serde_json::json!({ "removed": true }))
                })
            },
        },
        ActionDef {
            name: "livechat.tag_chat",
            permission: "livechat.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a tag on a conversation",
            personal: &["email", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let tag: TagChat = read(input)?;
                    out(&chat::tag(ctx.handle(), &tag.id, &tag.name).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.expertises",
            permission: "livechat.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The expertises an operator can hold",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input).unwrap_or_default();
                    out(&parity::expertises(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.add_expertise",
            permission: "livechat.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name an expertise operators can hold",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let named: NewExpertise = read(input)?;
                    out(&parity::add_expertise(ctx.handle(), named).await?)
                })
            },
        },
        ActionDef {
            name: "livechat.grant_expertise",
            permission: "livechat.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give an operator an expertise, so chats can be routed to them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let grant: Grant = read(input)?;
                    out(&parity::grant(ctx.handle(), grant).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[("livechat.tag_chat", "id", "livechat_conversation")],
        current: &[
            "livechat.add_expertise",
            "livechat.add_rule",
            "livechat.grant_expertise",
            "livechat.remove_rule",
            "livechat.set_settings",
        ],
    };
