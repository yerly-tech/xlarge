//! What this module can be asked to do (spec 123): campaigns written, given
//! their recipients, scheduled and sent; consent recorded and withdrawn; what
//! a campaign brought back; and the owner's switch.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::iys;
use crate::mailing;
use crate::model::{
    Adding, At, Attributing, Bounce, ById, Change, Consenting, Filter, ListAdding, ListChange,
    NewCampaign, NewList, NewSegment, Scheduling, SegmentChange, SettingsChange, TrialStart,
    Withdrawing,
};
use crate::sending;
use crate::sms;
use crate::trial;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:campaigns.campaign", "about": { "id": id } });
    Ok(answer)
}

/// An address and a partner's name are somebody's: the chain keeps that one
/// was written, never which.
pub const PERSONAL: &[&str] = &["address", "name"];

/// The addresses typed when recipients are added, kept one a recipient.
pub const ADDING: &[&str] = &["address", "addresses", "name"];

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "campaigns.create",
        kind: "campaign",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.update",
        kind: "campaign",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.add_recipients",
        kind: "campaign",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.schedule",
        kind: "campaign",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.unschedule",
        kind: "campaign",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.cancel",
        kind: "campaign",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.attribute",
        kind: "campaign",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.create_list",
        kind: "mailing_list",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.update_list",
        kind: "mailing_list",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.create_segment",
        kind: "mailing_segment",
        id: "id",
    },
    SubjectDef {
        action: "campaigns.update_segment",
        kind: "mailing_segment",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "campaigns.list",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The campaigns, newest first, by state, searched by title and subject",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: Filter = read(input)?;
                    out(&sending::campaigns(ctx.handle(), filter).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.get",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One campaign: its recipients by where they stand, and what it brought back",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&sending::campaign(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.create",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new campaign draft with its purpose, readers and finite retention",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewCampaign = read(input)?;
                    let made = sending::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "campaigns.update",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A draft's words, or a campaign's cost",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: Change = read(input)?;
                    out(&sending::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.add_recipients",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a draft's recipients: partners of a kind and a city, and addresses typed",
            personal: ADDING,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Adding = read(input)?;
                    out(&sending::add_recipients(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.schedule",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Schedule a campaign to go at a time, to those whose consent stands then",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Scheduling = read(input)?;
                    out(&sending::schedule(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.unschedule",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a scheduled campaign back to a draft",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&sending::unschedule(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.cancel",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a campaign that has not gone",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&sending::cancel(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.consents",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The consents recorded, and those withdrawn",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: Filter = read(input)?;
                    out(&sending::consents(ctx.handle(), filter).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.record_consent",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record an address's consent to be written to: the day and how it was given",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Consenting = read(input)?;
                    out(&serde_json::json!({ "rows": sending::record_consent(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "campaigns.withdraw_consent",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Record that an address no longer consents, from today",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Withdrawing = read(input)?;
                    out(&serde_json::json!({ "rows": sending::withdraw(&ctx, input).await? }))
                })
            },
        },
        ActionDef {
            name: "campaigns.lists",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The mailing lists, searched by name",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: Filter = read(input)?;
                    out(&serde_json::json!({
                        "rows": mailing::lists(ctx.handle(), filter.query).await?,
                        "nextCursor": null,
                    }))
                })
            },
        },
        ActionDef {
            name: "campaigns.create_list",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new mailing list",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewList = read(input)?;
                    out(&mailing::create_list(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.update_list",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a mailing list at the version you read",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: ListChange = read(input)?;
                    out(&mailing::update_list(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.archive_list",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a mailing list away without deleting it",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&mailing::archive_list(ctx.handle(), &at.id, at.version).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.add_list_members",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add partners of a kind and city, or typed addresses, to a mailing list",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ListAdding = read(input)?;
                    out(&mailing::add_list_members(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.segments",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The saved segments over contacts who agreed, and how many each chooses",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: Filter = read(input)?;
                    out(&serde_json::json!({
                        "rows": mailing::segments(&ctx, filter.query).await?,
                        "nextCursor": null,
                    }))
                })
            },
        },
        ActionDef {
            name: "campaigns.create_segment",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save a filter over contacts who agreed: a list, a kind, a city, a word",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSegment = read(input)?;
                    out(&mailing::create_segment(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.update_segment",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change a saved segment at the version you read",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: SegmentChange = read(input)?;
                    out(&mailing::update_segment(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.archive_segment",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a saved segment away",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&mailing::archive_segment(ctx.handle(), &at.id, at.version).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.note_bounce",
            permission: "campaigns.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record a bounce the mail server reported: hard marks the address, soft counts",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Bounce = read(input)?;
                    let counted = sending::note_bounce(
                        &ctx,
                        input.id.as_deref(),
                        &input.address,
                        input.hard,
                        input.why.as_deref(),
                    )
                    .await?;
                    let answer = serde_json::json!({ "counted": counted });
                    if counted {
                        Ok(answer)
                    } else {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    }
                })
            },
        },
        ActionDef {
            name: "campaigns.attribute",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a lead or a sales order as brought by a campaign",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Attributing = read(input)?;
                    out(&sending::attribute(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.settings",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Whether the owner has turned sending on",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&sending::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "campaigns.set_settings",
            permission: "campaigns.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Turn the sending of campaigns on or off: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: SettingsChange = read(input)?;
                    out(&sending::set_settings(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.start_trial",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Try two subjects on a sample, then send the one opened more",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TrialStart = read(input)?;
                    let id = input.id.clone();
                    trial::start(&ctx, input).await?;
                    out(&sending::campaign(&ctx, &id).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.note_open",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record that a sample mail of a subject trial was opened",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let counted = trial::note_open(&ctx, &input.id).await?;
                    let answer = serde_json::json!({ "counted": counted });
                    if counted {
                        Ok(answer)
                    } else {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    }
                })
            },
        },
        ActionDef {
            name: "campaigns.send_due",
            permission: "campaigns.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start the campaigns whose time has come and queue their share of the day",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let sent = sending::send_due(
                        &ctx,
                        xlarge_platform::outgoing::Limits::from_environment(),
                        sending::share_from_environment(),
                    )
                    .await?;
                    out(&sent)
                })
            },
        },
        ActionDef {
            name: "campaigns.iys_evidence",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Current IYS evidence with its registry reference, status, check and validity",
            personal: &["phone"],
            handler: |ctx, _input| {
                Box::pin(
                    async move { out(&serde_json::json!({ "rows": iys::evidence(&ctx).await? })) },
                )
            },
        },
        ActionDef {
            name: "campaigns.check_iys",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Check a number through the configured IYS registry and record its evidence",
            personal: &["phone"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: iys::Checking = read(input)?;
                    out(&iys::check(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.import_iys_evidence",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Import dated registry evidence through the configured IYS port",
            personal: &["phone"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: iys::Importing = read(input)?;
                    out(&iys::import(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.sms_campaigns",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The SMS campaigns, newest first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({
                        "rows": sms::campaigns(ctx.handle()).await?,
                        "evidence": iys::evidence(&ctx).await?
                    }))
                })
            },
        },
        ActionDef {
            name: "campaigns.sms_campaign",
            permission: "campaigns.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One SMS campaign, its numbers and what was skipped",
            personal: &["phone", "name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&sms::campaign(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.create_sms_campaign",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A draft SMS campaign with its purpose, readers and finite retention",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: sms::NewSmsCampaign = read(input)?;
                    out(&sms::create(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.add_sms_recipients",
            permission: "campaigns.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Add numbers to an SMS campaign and record their IYS consent",
            personal: &["phones"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: sms::SmsNumbers = read(input)?;
                    out(&sms::add_recipients(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.send_sms_campaign",
            permission: "campaigns.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send an SMS campaign once, honouring IYS consent and the opt-out list",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: sms::SmsAt = read(input)?;
                    out(&sms::send(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "campaigns.sweep_retention",
            permission: "campaigns.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Erase expired campaign content and consent evidence past its three-year limit",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&crate::privacy::sweep(&ctx).await?) })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[
            ("campaigns.add_list_members", "list", "mailing_list"),
            ("campaigns.add_sms_recipients", "id", "sms_campaign"),
            ("campaigns.archive_list", "id", "mailing_list"),
            ("campaigns.archive_segment", "id", "mailing_segment"),
            ("campaigns.attribute", "id|campaign", "campaign"),
            ("campaigns.create_segment", "list", "mailing_list"),
            ("campaigns.note_bounce", "id", "campaign"),
            ("campaigns.note_open", "id", "campaign_recipient"),
            ("campaigns.send_sms_campaign", "id", "sms_campaign"),
            ("campaigns.start_trial", "id", "campaign"),
        ],
        current: &[
            "campaigns.check_iys",
            "campaigns.create",
            "campaigns.create_list",
            "campaigns.create_sms_campaign",
            "campaigns.import_iys_evidence",
            "campaigns.record_consent",
            "campaigns.send_due",
            "campaigns.set_settings",
            "campaigns.sweep_retention",
            "campaigns.withdraw_consent",
        ],
    };
