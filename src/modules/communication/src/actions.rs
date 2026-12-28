//! What this module can be asked to do (spec 128): the announcement board,
//! pinned announcements, receipts and the bell.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::addin;
use crate::board;
use crate::model::{At, ById, Change, Filter, NewAnnouncement};
use crate::sms::{self, OptingIn, OptingOut, Setting, SmsById, SmsSend, SmsSendMany};
use crate::social;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:communication.announcement", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "communication.create",
        kind: "announcement",
        id: "id",
    },
    SubjectDef {
        action: "communication.update",
        kind: "announcement",
        id: "id",
    },
    SubjectDef {
        action: "communication.withdraw",
        kind: "announcement",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "communication.list",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The announcement board as this person sees it: running, coming, ended, their own or all",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&board::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "communication.get",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One announcement, opened: its first opening by its audience is kept as read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&board::open(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "communication.pinned",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The pinned announcements running today for this person, for the first screen",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(
                    async move { out(&serde_json::json!({ "rows": board::pinned(&ctx).await? })) },
                )
            },
        },
        ActionDef {
            name: "communication.create",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new announcement for everybody, a department or a team, from a day until a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAnnouncement = read(input)?;
                    {
                        let made = board::create(&ctx, input).await?;
                        let id = made.row.id.clone();
                        leading_to(&made, &id)
                    }
                })
            },
        },
        ActionDef {
            name: "communication.update",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "An announcement's words or days before its first day, or its pin",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Change = read(input)?;
                    out(&board::update(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "communication.withdraw",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Withdraw an announcement from today; it is kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&board::withdraw(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "communication.receipts",
            permission: "communication.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who of an announcement's audience has read it, and who has not",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&board::receipts(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "communication.tell",
            permission: "communication.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Tell each audience whose announcement's first day has come, once",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(
                    async move { out(&serde_json::json!({ "told": board::tell(&ctx).await? })) },
                )
            },
        },
        ActionDef {
            name: "communication.sms_settings",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The SMS provider, whether its key can be opened, and the messages sent today and this month",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let today = ctx.today().date.format("%Y-%m-%d").to_string();
                    let month = ctx.today().date.format("%Y-%m").to_string();
                    out(&sms::shown(ctx.handle(), &today, &month).await?)
                })
            },
        },
        ActionDef {
            name: "communication.set_sms_settings",
            permission: "communication.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The owner turns SMS on or changes the provider, the sender and the sealed key",
            personal: &["key"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Setting = read(input)?;
                    out(&sms::set_settings(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "communication.sms_send",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: false,
            // An SMS leaves the workspace (spec 211 §3): gated, so never a
            // script's.
            script_safe: false,
            summary: "Send one SMS through the provider this workspace named",
            personal: &["to"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SmsSend = read(input)?;
                    let kind = input.kind.as_deref().unwrap_or("transactional");
                    out(&sms::send(&ctx, &input.to, &input.body, kind).await?)
                })
            },
        },
        ActionDef {
            name: "communication.sms_send_many",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: false,
            // An SMS leaves the workspace (spec 211 §3): gated, so never a
            // script's.
            script_safe: false,
            summary: "Send the same SMS to many numbers, each recorded once",
            personal: &["to"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SmsSendMany = read(input)?;
                    let kind = input.kind.as_deref().unwrap_or("transactional");
                    out(&serde_json::json!({
                        "items": sms::send_many(&ctx, &input.to, &input.body, kind).await?
                    }))
                })
            },
        },
        ActionDef {
            name: "communication.sms_report",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "One message's delivery report from the provider",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SmsById = read(input)?;
                    let report = sms::report(&ctx, &input.id).await?;
                    Ok(serde_json::json!({
                        "id": report.id,
                        "state": report.state.as_str(),
                        "said": report.said,
                    }))
                })
            },
        },
        ActionDef {
            name: "communication.sms_counter",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "This workspace's SMS count by state for one day",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let day = ctx.today().date.format("%Y-%m-%d").to_string();
                    out(&sms::counter(ctx.handle(), &day).await?)
                })
            },
        },
        ActionDef {
            name: "communication.sms_opt_out",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A number asks not to be written to again",
            personal: &["phone"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OptingOut = read(input)?;
                    out(&sms::opt_out(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "communication.sms_opt_in",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Lift a number's opt-out; the row stays as proof",
            personal: &["phone"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OptingIn = read(input)?;
                    out(&sms::opt_in(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "communication.sms_opt_outs",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The numbers that asked not to be written to, newest first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "rows": sms::opt_outs(ctx.handle()).await? }))
                })
            },
        },
        // Social accounts (spec 192, group D): each network's key state and
        // counts, and one message posted to one of them.
        ActionDef {
            name: "communication.social_accounts",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The social accounts this server can reach, whether each key is set, and its counts",
            personal: &[],
            handler: |_ctx, _input| {
                Box::pin(async move {
                    let accounts = social::settings().await;
                    out(&serde_json::json!({
                        "accounts": accounts,
                        "missingKey": accounts.iter().all(|account| account.missing_key),
                    }))
                })
            },
        },
        ActionDef {
            name: "communication.social_post",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post one message to one of the workspace's social accounts",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    let posting: social::Posting = read(input)?;
                    out(&social::post(posting).await?)
                })
            },
        },
        // The mail add-in (spec 192, group E): a mail logged on a partner, and
        // what the card reads back.
        ActionDef {
            name: "communication.log_mail",
            permission: "communication.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep a mail from the add-in on the partner it belongs to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let entry: addin::Entry = read(input)?;
                    out(&addin::log(&ctx, entry).await?)
                })
            },
        },
        ActionDef {
            name: "communication.partner_mails",
            permission: "communication.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The mails the add-in logged on one partner",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Of {
                        partner: String,
                    }
                    let of: Of = read(input)?;
                    out(&serde_json::json!({
                        "mails": addin::of_partner(ctx.handle(), &of.partner).await?,
                    }))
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
            "communication.create",
            "communication.log_mail",
            "communication.set_sms_settings",
            "communication.sms_opt_in",
            "communication.sms_opt_out",
            "communication.sms_report",
            "communication.sms_send",
            "communication.sms_send_many",
            "communication.social_post",
            "communication.tell",
        ],
    };
