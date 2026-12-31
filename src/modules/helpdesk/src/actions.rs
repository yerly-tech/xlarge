//! What this module can be asked to do (spec 121): tickets opened, given,
//! moved and answered; the portal's side for the customer; the knowledge
//! base drafted and published; and the owner's settings.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::desk;
use crate::model::{
    ArticleFilter, ArticleWriting, Assigning, At, ById, Linking, Moving, NewTicket, PortalOpening,
    PortalWriting, Replying, SettingsChange, TicketFilter,
};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// What a customer writes may be about a person: the chain keeps that a
/// message was written, never what it said.
pub const PERSONAL: &[&str] = &["body", "title"];

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "helpdesk.create",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.assign",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.move",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.reply",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.link_article",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.portal_open",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.portal_write",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.portal_reopen",
        kind: "ticket",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.write_article",
        kind: "kb_article",
        id: "id",
    },
    SubjectDef {
        action: "helpdesk.publish",
        kind: "kb_article",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    let mut actions = vec![
        ActionDef {
            name: "helpdesk.tickets",
            permission: "helpdesk.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The tickets, newest first, by state, searched by number, subject and customer",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: TicketFilter = read(input)?;
                    out(&desk::tickets(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.ticket",
            permission: "helpdesk.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One ticket with its whole thread, the internal notes included",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&desk::ticket(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.create",
            permission: "helpdesk.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Open a ticket for a customer, with its first message",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTicket = read(input)?;
                    let made = desk::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:helpdesk.ticket", &id)
                })
            },
        },
        ActionDef {
            name: "helpdesk.assign",
            permission: "helpdesk.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a ticket to somebody, who is told",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Assigning = read(input)?;
                    out(&desk::assign(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.move",
            permission: "helpdesk.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a ticket: in progress, waiting, solved, closed, or reopened",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Moving = read(input)?;
                    out(&desk::move_to(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.reply",
            permission: "helpdesk.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write on a ticket, or an internal note the customer never sees",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Replying = read(input)?;
                    out(&desk::reply(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.link_article",
            permission: "helpdesk.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Point a ticket to an article of the knowledge base",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Linking = read(input)?;
                    out(&desk::link_article(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.people",
            permission: "helpdesk.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The people a ticket may be given to: those of its company",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    out(&desk::people(ctx.handle(), &page, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.portal_tickets",
            permission: "helpdesk.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A customer's own tickets, newest first",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&desk::portal_tickets(&ctx, &page).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.portal_ticket",
            permission: "helpdesk.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A customer's own ticket and its thread, never an internal note",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&desk::portal_ticket(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.portal_open",
            permission: "helpdesk.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A customer opens a ticket from the portal",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PortalOpening = read(input)?;
                    let made = desk::portal_open(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, "screen:helpdesk.portal_ticket", &id)
                })
            },
        },
        ActionDef {
            name: "helpdesk.portal_write",
            permission: "helpdesk.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A customer writes on their own ticket",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PortalWriting = read(input)?;
                    out(&desk::portal_write(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.portal_reopen",
            permission: "helpdesk.portal",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A customer reopens their own ticket, within the company's days",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&desk::portal_reopen(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.portal_articles",
            permission: "helpdesk.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The published articles, where the owner shows them in the portal",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: ArticleFilter = read(input)?;
                    out(&desk::portal_articles(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.articles",
            permission: "helpdesk.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The knowledge base, searched by words in any case",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: ArticleFilter = read(input)?;
                    out(&desk::articles(ctx.handle(), filter, false).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.article",
            permission: "helpdesk.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One article, its draft and what was last published",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&desk::article_row(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.write_article",
            permission: "helpdesk.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write an article's draft, or a new one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ArticleWriting = read(input)?;
                    let made = desk::write_article(&ctx, input).await?;
                    let id = made.id.clone();
                    leading_to(&made, "screen:helpdesk.article", &id)
                })
            },
        },
        ActionDef {
            name: "helpdesk.publish",
            permission: "helpdesk.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Publish an article's draft; every published text is kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&desk::publish(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "helpdesk.settings",
            permission: "helpdesk.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Hours by priority, the days a customer may reopen, and the portal's articles",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&desk::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "helpdesk.set_settings",
            permission: "helpdesk.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Set the days a customer may reopen and whether the portal shows the articles: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: SettingsChange = read(input)?;
                    out(&desk::set_settings(&ctx, change).await?)
                })
            },
        },
    ];
    actions.push(
        xlarge_platform::similar::definition("helpdesk")
            .expect("helpdesk declares a similar source"),
    );
    actions
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &["helpdesk.create", "helpdesk.set_settings"],
    };
