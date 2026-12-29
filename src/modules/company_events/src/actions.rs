//! What this module can be asked to do (spec 111), as the registry dispatches
//! it.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::agenda as events;
use crate::badges;
use crate::booths;
use crate::exhibit;
use crate::mails;
use crate::model::{
    Answering, ById, CancelRegistration, Cancelling, EventChange, EventFilter, ExhibitorChange,
    ForEvent, NewBooth, NewBoothSpot, NewCompany, NewEvent, NewEventMail, NewQuestion, NewSession,
    NewSponsor, NewTicket, NewType, TicketCode,
};
use crate::questions;
use crate::sessions;
use crate::tickets;
use crate::types;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// The ticket code is the visitor's way onto the page. A list the organiser
/// reads, and the chain behind it, do not carry it.
fn without_codes(rows: &[crate::model::Registration]) -> Result<serde_json::Value> {
    let mut value = out(&rows)?;
    if let Some(list) = value.as_array_mut() {
        for row in list {
            if let Some(object) = row.as_object_mut() {
                object.remove("ticketCode");
            }
        }
    }
    Ok(value)
}

pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "company_events.create",
        kind: "event",
        id: "id",
    },
    SubjectDef {
        action: "company_events.update",
        kind: "event",
        id: "id",
    },
    SubjectDef {
        action: "company_events.answer",
        kind: "event",
        id: "id",
    },
    SubjectDef {
        action: "company_events.cancel",
        kind: "event",
        id: "id",
    },
    SubjectDef {
        action: "company_events.create_ticket",
        kind: "event_ticket_type",
        id: "id",
    },
    SubjectDef {
        action: "company_events.cancel_registration",
        kind: "event_registration",
        id: "id",
    },
    SubjectDef {
        action: "company_events.add_session",
        kind: "event_session",
        id: "id",
    },
    SubjectDef {
        action: "company_events.add_booth",
        kind: "event_booth_type",
        id: "id",
    },
    SubjectDef {
        action: "company_events.add_booth_spot",
        kind: "event_booth",
        id: "id",
    },
    SubjectDef {
        action: "company_events.add_sponsor",
        kind: "event_sponsor",
        id: "id",
    },
    SubjectDef {
        action: "company_events.set_exhibitor",
        kind: "event_sponsor",
        id: "id",
    },
    SubjectDef {
        action: "company_events.create_type",
        kind: "event_type",
        id: "id",
    },
    SubjectDef {
        action: "company_events.add_question",
        kind: "event_question",
        id: "id",
    },
    SubjectDef {
        action: "company_events.add_mail",
        kind: "event_mail",
        id: "id",
    },
    SubjectDef {
        action: "company_events.set_company",
        kind: "event_registration",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "company_events.list",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The events, the latest first, by state, searched by title and place",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: EventFilter = read(input)?;
                    out(&events::list(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.get",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One event: when, where, for whom, and who is coming",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&events::event(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.create",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new event: a day or two moments, a place, for everybody, a department or a team",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = events::create(&ctx, read::<NewEvent>(input)?).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:company_events.event", "about": { "id": made.row.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "company_events.update",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change an event's title, place or note, or mark it done; its organiser's or a manager's",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&events::update(&ctx, read::<EventChange>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "company_events.answer",
            permission: "company_events.read",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say whether this person is coming to an event",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&events::answer(&ctx, read::<Answering>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "company_events.cancel",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel an event, with the reason; those coming are told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&events::cancel(&ctx, read::<Cancelling>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "company_events.calendar",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The events between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    events::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "company_events.create_ticket",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            // A price is money. A script is not granted it.
            script_safe: false,
            summary: "A ticket type for an event: its price in whole kuruş, its seats and its sale window",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&tickets::create_for(&ctx, read::<NewTicket>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.list_tickets",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The ticket types of one event, for its organiser or a manager",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ForEvent = read(input)?;
                    out(&tickets::list_for(&ctx, &asked.event).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.list_registrations",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Who registered for an event, for its organiser or a manager",
            personal: &["name", "email"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ForEvent = read(input)?;
                    without_codes(&tickets::registrations_for(&ctx, &asked.event).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.cancel_registration",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel one registration; a freed seat goes to the waiting list",
            personal: &["name", "email"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: CancelRegistration = read(input)?;
                    without_codes(&[tickets::cancel_for(&ctx, &asked.id).await?]).and_then(
                        |value| {
                            value
                                .as_array()
                                .and_then(|rows| rows.first().cloned())
                                .ok_or_else(|| AppError::internal("action.bad_output"))
                        },
                    )
                })
            },
        },
        ActionDef {
            name: "company_events.check_in",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Check a ticket in at the door by the code on it; a second scan says when",
            personal: &["name"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: TicketCode = read(input)?;
                    let done = tickets::check_in(&ctx, &asked.code).await?;
                    let mut answer = out(&done)?;
                    answer["said"] = serde_json::json!({
                        "code": if done.already {
                            "company_events.already_checked_in"
                        } else {
                            "company_events.checked_in"
                        },
                        "params": { "name": done.name, "when": done.when },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "company_events.add_session",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A session on an event: its time, its room, its speakers with a biography and a photo, its tags, a course code when the quiz is that course, and a live link",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&sessions::add(&ctx, read::<NewSession>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "company_events.add_booth",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            // A price is money. A script is not granted it.
            script_safe: false,
            summary: "A booth type for an event: its price in whole kuruş and how many of them there are",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&exhibit::add_booth(&ctx, read::<NewBooth>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "company_events.add_booth_spot",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "One named booth of a type, free until an exhibitor books it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&booths::add_spot(&ctx, read::<NewBoothSpot>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.add_sponsor",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A sponsor on an event: a name, a level and a logo address, shown on the public page",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&exhibit::add_sponsor(&ctx, read::<NewSponsor>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.set_exhibitor",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "An exhibitor's description, website link and booth, shown on the public page",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&exhibit::describe(&ctx, read::<ExhibitorChange>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.create_type",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "An event type: a name and default seats, copied onto events made from it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = types::create(&ctx, read::<NewType>(input)?).await?;
                    let mut answer = out(&made)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:company_events.types",
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "company_events.add_question",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A question on an event: text, one choice or several, asked of each registration or each attendee",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&questions::add(&ctx, read::<NewQuestion>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "company_events.add_mail",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A mail schedule on an event: after registration, before the event or after it, from a mail template",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&mails::add(&ctx, read::<NewEventMail>(input)?).await?) })
            },
        },
        ActionDef {
            name: "company_events.send_due",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Queue the event mails that are due, once per registration and schedule",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&mails::send_due(&ctx).await?) }),
        },
        ActionDef {
            name: "company_events.release_booths",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Free booths whose payment was not finished in time",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let freed = booths::release_abandoned(&ctx).await?;
                    let answer = serde_json::json!({ "freed": freed });
                    if freed == 0 {
                        Ok(xlarge_platform::registry::unchanged(answer))
                    } else {
                        Ok(answer)
                    }
                })
            },
        },
        ActionDef {
            name: "company_events.badges",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            // The ticket code is the visitor's way in. A script is not given it.
            script_safe: false,
            summary: "Every confirmed attendee's badge: name, company, ticket and the code the QR carries",
            personal: &["name", "company"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    let rows = badges::of_event(&ctx, &asked.id).await?;
                    out(&serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "company_events.badge",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One confirmed attendee's badge: name, company, ticket and the code the QR carries",
            personal: &["name", "company"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    let badge = badges::one(&ctx, &asked.id).await?;
                    out(&serde_json::json!({ "rows": [badge] }))
                })
            },
        },
        ActionDef {
            name: "company_events.set_company",
            permission: "company_events.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The company printed on one confirmed attendee's badge",
            personal: &["company"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: NewCompany = read(input)?;
                    out(&badges::set_company(&ctx, &asked.id, &asked.company).await?)
                })
            },
        },
        ActionDef {
            name: "company_events.list_types",
            permission: "company_events.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The event types, the one made first first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input)?;
                    out(&types::list_for(&ctx, page).await?)
                })
            },
        },
    ]
}

/// A default event type, once: the picker and a new event have something to
/// copy from (spec 190).
pub async fn seed(handle: &xlarge_platform::db::Handle) -> xlarge_platform::error::Result<usize> {
    handle
        .guarded(
            "UPSERT type::record('event_type', 'conference') SET name = 'Conference', seat_limit = 100;",
        )
        .run()
        .await?;
    Ok(1)
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "company_events.check_in",
            "company_events.create",
            "company_events.create_ticket",
            "company_events.create_type",
            "company_events.release_booths",
            "company_events.send_due",
        ],
    };
