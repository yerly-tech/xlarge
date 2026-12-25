use serde::Deserialize;

use crate::error::AppError;

use super::imap::fetch;
use super::landing::has_apps;
use super::settings::{AliasSetting, BoxSetting, aliases, remove, remove_alias};
use super::settings::{row, set, set_alias, shown};
use super::state::{Decision, decide_waiting, waiting};

/// The owner's: a mailbox for the whole workspace.
const OWNER: &str = "tenant.admin";
/// A manager may say which address lands where.
const MAIL: &str = "mail.admin";

/// What `mail.remove_alias` is given.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AliasName {
    local: String,
}

/// The mailbox's actions (spec 178).
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    vec![
        ActionDef {
            name: "mail.box",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's incoming mailbox, and whether its password is kept; never the password",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    serde_json::to_value(shown(ctx.handle()).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.set_box",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Enter the workspace's incoming mailbox, or change it: where it is, how it is encrypted, the account and its password",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if let Some(mailbox) = row(ctx.handle()).await? {
                        ctx.remember(&mailbox);
                    }
                    let asked: BoxSetting = crate::wire::read(input)?;
                    serde_json::to_value(set(ctx.handle(), asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.remove_box",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take the workspace's incoming mailbox away, with its password",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    if let Some(mailbox) = row(ctx.handle()).await? {
                        ctx.remember(&mailbox);
                    }
                    serde_json::to_value(remove(ctx.handle()).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.fetch",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Read the workspace's incoming mailbox and land mail that has not landed yet",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    serde_json::to_value(fetch(&ctx).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.waiting",
            permission: OWNER,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "List waiting letters oldest first, with the reason for each refusal. An approved letter waits for the next read that reaches it.",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(
                    async move { Ok(serde_json::json!({ "items": waiting(ctx.handle()).await? })) },
                )
            },
        },
        ActionDef {
            name: "mail.decide_waiting",
            permission: OWNER,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Approve a waiting letter for the next read or leave it, even after approval, while it is still waiting.",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: Decision = crate::wire::read(input)?;
                    serde_json::to_value(decide_waiting(ctx.handle(), asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.aliases",
            permission: MAIL,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The addresses incoming mail is filed by, and where each one lands",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(
                    async move { Ok(serde_json::json!({ "items": aliases(ctx.handle()).await? })) },
                )
            },
        },
        ActionDef {
            name: "mail.set_alias",
            permission: MAIL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say where mail to one address lands: a channel, a new lead, a new ticket, or a job opening",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AliasSetting = crate::wire::read(input)?;
                    has_apps(&ctx, asked.target.trim()).map_err(|err| err.on_field("target"))?;
                    serde_json::to_value(set_alias(ctx.handle(), asked).await?)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.remove_alias",
            permission: MAIL,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Stop filing mail to one address",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: AliasName = crate::wire::read(input)?;
                    remove_alias(ctx.handle(), &asked.local).await?;
                    Ok(serde_json::json!({ "gone": true }))
                })
            },
        },
    ]
}
