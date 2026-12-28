use super::*;

#[derive(Debug, Deserialize)]
struct ById {
    id: String,
}

#[derive(Debug, Deserialize)]
struct AtVersion {
    id: String,
    version: i64,
}

#[derive(Debug, Deserialize)]
struct ReplyTo {
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    company: Option<String>,
}

/// Only this mail setting accepts a workspace company instead of
/// using the one the person is working in.
pub const WRITE_COMPANIES: &[crate::registry::WriteCompany] = &[crate::registry::WriteCompany {
    action: "mail.set_reply_to",
    fields: &["company"],
    resolve: |ctx, input| {
        Box::pin(async move {
            let given: ReplyTo = crate::wire::read(input)?;
            Ok(Some(reply_company(ctx, given.company)))
        })
    },
}];

/// What each write of the outbox is about, for the chain (spec 008): the mail.
pub const SUBJECTS: &[crate::registry::SubjectDef] = &[
    crate::registry::SubjectDef {
        action: "mail.again",
        kind: "mail",
        id: "id",
    },
    crate::registry::SubjectDef {
        action: "mail.correct",
        kind: "mail",
        id: "id",
    },
    crate::registry::SubjectDef {
        action: "mail.send_draft",
        kind: "mail",
        id: "id",
    },
];

/// The address is personal: never shown to an agent that reads answers
/// masked, and kept out of the chain (spec 076).
const ADDRESSED: &[&str] = &["address"];

/// The outbox's actions (spec 076): its jobs, and the Sent mail screen's.
pub fn definitions() -> Vec<crate::registry::ActionDef> {
    use crate::registry::{ActionDef, ActionKind};
    vec![
        ActionDef {
            name: "mail.send",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send the mail that is due, within the limits, and try again what the mail server put off",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let done = drain(&ctx, &Post::current(), Limits::from_environment()).await?;
                    serde_json::to_value(done).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.forget",
            permission: "platform.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Clear the address of every mail sent or given up more than 90 days ago",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let cleared = forget(ctx.handle()).await?;
                    Ok(serde_json::json!({ "cleared": cleared }))
                })
            },
        },
        ActionDef {
            name: "mail.list",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Every mail the workspace sent or is sending, newest first",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: crate::page::Page = crate::wire::read(input)?;
                    let listing = page(ctx.handle(), &at).await?;
                    crate::page::answer(listing).await
                })
            },
        },
        ActionDef {
            name: "mail.one",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One mail: its words, its state, and what may be done with it",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = crate::wire::read(input)?;
                    let opened = open(ctx.handle(), &at.id).await?;
                    serde_json::to_value(opened)
                        .map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.standing",
            permission: ADMIN,
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "This hour's and this month's mail against their limits, and where answers go",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let now = shown(&ctx, Limits::from_environment()).await?;
                    serde_json::to_value(now).map_err(|_| AppError::internal("action.bad_output"))
                })
            },
        },
        ActionDef {
            name: "mail.again",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a mail given up or held back again, its address allowed again",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: AtVersion = crate::wire::read(input)?;
                    let mail = again(&ctx, &at.id, at.version).await?;
                    let mut answer = serde_json::to_value(mail)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    answer["said"] = serde_json::json!({ "code": "mail.sent_again" });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "mail.correct",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Correct a draft's address, subject or words before it goes",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Correcting = crate::wire::read(input)?;
                    let mail = correct(&ctx, input).await?;
                    let mut answer = serde_json::to_value(mail)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    answer["said"] = serde_json::json!({ "code": "mail.corrected" });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "mail.send_draft",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a draft as it is now",
            personal: ADDRESSED,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: AtVersion = crate::wire::read(input)?;
                    let mail = send_draft(&ctx, &at.id, at.version).await?;
                    let mut answer = serde_json::to_value(mail)
                        .map_err(|_| AppError::internal("action.bad_output"))?;
                    answer["said"] = serde_json::json!({ "code": "mail.queued" });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "mail.set_reply_to",
            permission: ADMIN,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say where answers to the mail of the company you work in go, or that none do",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let given: ReplyTo = crate::wire::read(input)?;
                    let kept = set_reply_to(&ctx, given.address, given.company).await?;
                    Ok(serde_json::json!({
                        "address": kept,
                        "said": match &kept {
                            Some(address) => serde_json::json!({
                                "code": "mail.reply_to_set", "params": { "address": address },
                            }),
                            None => serde_json::json!({ "code": "mail.reply_to_cleared" }),
                        },
                    }))
                })
            },
        },
    ]
}
