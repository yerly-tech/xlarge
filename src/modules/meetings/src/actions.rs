//! What this module can be asked to do (spec 124): meetings written,
//! attended, held and cancelled; the action items decided in them, closed,
//! reopened and deleted; and the meetings on the month.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::calendar;
use crate::model::{
    ActionAt, ActionFilter, ById, Cancelling, Holding, Inviting, MeetingChange, MeetingFilter,
    NewAction, NewMeeting,
};
use crate::register;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:meetings.meeting", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "meetings.create",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "meetings.add_event",
        kind: "calendar_event",
        id: "id",
    },
    SubjectDef {
        action: "meetings.answer_invite",
        kind: "calendar_invite",
        id: "id",
    },
    SubjectDef {
        action: "meetings.update_event",
        kind: "calendar_event",
        id: "id",
    },
    SubjectDef {
        action: "meetings.update",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "meetings.hold",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "meetings.cancel",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "meetings.invite",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "meetings.uninvite",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "meetings.add_action",
        kind: "meeting",
        id: "id",
    },
    SubjectDef {
        action: "meetings.close_action",
        kind: "meeting_action",
        id: "id",
    },
    SubjectDef {
        action: "meetings.reopen_action",
        kind: "meeting_action",
        id: "id",
    },
    SubjectDef {
        action: "meetings.delete_action",
        kind: "meeting_action",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "meetings.list",
            permission: "meetings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The meetings, the latest first, by state, searched by number, title and place",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: MeetingFilter = read(input)?;
                    out(&register::list(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.get",
            permission: "meetings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One meeting: when, where, who attends, its agenda, minutes and action items",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&register::meeting(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.create",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new meeting, numbered and planned, its organiser attending",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewMeeting = read(input)?;
                    let made = register::create(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "meetings.update",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A planned meeting's title, place or agenda, or a held one's minutes",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: MeetingChange = read(input)?;
                    out(&register::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.hold",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Mark a planned meeting held, with its minutes",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Holding = read(input)?;
                    out(&register::hold(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.cancel",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a planned meeting, with the reason; those attending are told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Cancelling = read(input)?;
                    out(&register::cancel(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.invite",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "One more who attends a planned meeting, told once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Inviting = read(input)?;
                    out(&register::invite(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.uninvite",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "One less who attends a planned meeting",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Inviting = read(input)?;
                    out(&register::uninvite(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.add_action",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An action item decided in a meeting: a person, a due day and what to do",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAction = read(input)?;
                    out(&register::add_action(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.action",
            permission: "meetings.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One action item, with where it stands today",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let item = register::action(&ctx, &at.id).await?;
                    let mut answer = out(&item)?;
                    let may_move = register::may_move(&ctx, &item.row).await.is_ok();
                    let may_delete = item.open
                        && register::row(ctx.handle(), &item.row.meeting)
                            .await
                            .is_ok_and(|meeting| register::may_change(&ctx, &meeting).is_ok());
                    answer["mayClose"] = (item.open && may_move).into();
                    answer["mayReopen"] = (item.closed && may_move).into();
                    answer["mayDelete"] = may_delete.into();
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "meetings.actions",
            permission: "meetings.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The action items, soonest due first: one's own or everybody's, open, overdue or closed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: ActionFilter = read(input)?;
                    if filter.whose.as_deref() == Some("everybody")
                        && !xlarge_platform::permission::allows_for(
                            ctx.principal(),
                            "meetings.read",
                        )
                    {
                        return Err(AppError::forbidden("meetings.not_yours"));
                    }
                    let page = register::actions(&ctx, filter).await?;
                    out(&serde_json::json!({ "rows": page.rows, "nextCursor": page.next_cursor }))
                })
            },
        },
        ActionDef {
            name: "meetings.close_action",
            permission: "meetings.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close an action item: one's own, or one of a meeting one organised",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ActionAt = read(input)?;
                    out(&register::close_action(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.reopen_action",
            permission: "meetings.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Reopen a closed action item",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ActionAt = read(input)?;
                    out(&register::reopen_action(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.delete_action",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Delete an open action item of a meeting one organised",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    register::delete_action(&ctx, &at.id).await
                })
            },
        },
        ActionDef {
            name: "meetings.people",
            permission: "meetings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to invite or to give an action item to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input)?;
                    out(&register::people(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.calendar",
            permission: "meetings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The meetings between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    register::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        // ── calendar events (spec 178, B43) ──
        ActionDef {
            name: "meetings.events",
            permission: "meetings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Calendar events between two days, including each repeat",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&calendar::events(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "meetings.add_event",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a calendar event, with a repeat and the people invited",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&calendar::add(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "meetings.update_event",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move or change a calendar event; its reminders follow its new time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&calendar::update(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "meetings.send_reminders",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send every reminder that is due, once, to the organiser and the guests who did not decline",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({
                        "sent": calendar::send_due(&ctx).await?,
                    }))
                })
            },
        },
        ActionDef {
            name: "meetings.answer_invite",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Accept or decline an invitation to a calendar event",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&calendar::answer(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "meetings.export_ics",
            permission: "meetings.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One calendar event written as an iCalendar file",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: calendar::OfEvent = read(input)?;
                    out(&calendar::export_ics(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "meetings.import_ics",
            permission: "meetings.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Read calendar events out of an iCalendar file",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&calendar::import_ics(&ctx, read(input)?).await?) })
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
            "meetings.add_event",
            "meetings.answer_invite",
            "meetings.create",
            "meetings.import_ics",
            "meetings.send_reminders",
        ],
    };
