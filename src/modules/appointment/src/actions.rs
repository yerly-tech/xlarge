//! What this module can be asked to do (spec 125): appointment types and
//! their slots; appointments booked, done, cancelled or a no-show; the
//! portal's side for the customer; and the owner's settings.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::booking;
use crate::model::{
    Assigning, At, Booking, ById, Cancelling, Filter, NewType, SettingsChange, SlotFilter,
    TypeChange, TypeFilter,
};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "appointment.create_type",
        kind: "appointment_type",
        id: "id",
    },
    SubjectDef {
        action: "appointment.create",
        kind: "appointment",
        id: "id",
    },
    SubjectDef {
        action: "appointment.update_type",
        kind: "appointment_type",
        id: "id",
    },
    SubjectDef {
        action: "appointment.done",
        kind: "appointment",
        id: "id",
    },
    SubjectDef {
        action: "appointment.no_show",
        kind: "appointment",
        id: "id",
    },
    SubjectDef {
        action: "appointment.cancel",
        kind: "appointment",
        id: "id",
    },
    SubjectDef {
        action: "appointment.assign",
        kind: "appointment",
        id: "id",
    },
    SubjectDef {
        action: "appointment.portal_cancel",
        kind: "appointment",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "appointment.types",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The appointment types, the latest first, searched by name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TypeFilter = read(input)?;
                    out(&booking::kinds(ctx.handle(), input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.type",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One appointment type: its length, how many at once, its days and hours",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&booking::kind(ctx.handle(), &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.create_type",
            permission: "appointment.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new appointment type: its length, how many at once, whether customers may book it, its days and hours",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewType = read(input)?;
                    {
                        let made = booking::create_type(&ctx, input).await?;
                        let id = made.row.id.clone();
                        leading_to(&made, "screen:appointment.type", &id)
                    }
                })
            },
        },
        ActionDef {
            name: "appointment.update_type",
            permission: "appointment.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "An appointment type's name, how many at once, whether customers may book it, its days or hours; or it put away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: TypeChange = read(input)?;
                    out(&booking::update_type(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.slots",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The slots of a type on a day, with the places left in each",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SlotFilter = read(input)?;
                    out(
                        &serde_json::json!({ "rows": booking::slots(&ctx, input, false).await?, "nextCursor": null }),
                    )
                })
            },
        },
        ActionDef {
            name: "appointment.list",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The appointments of a day, or from today on, soonest first, by state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&booking::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.get",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One appointment: its type, customer, time, who takes it and where it stands",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&booking::appointment(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.create",
            permission: "appointment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Book an appointment on a type's grid for a customer, with who takes it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Booking = read(input)?;
                    {
                        let made = booking::create(&ctx, input).await?;
                        let id = made.row.id.clone();
                        leading_to(&made, "screen:appointment.appointment", &id)
                    }
                })
            },
        },
        ActionDef {
            name: "appointment.done",
            permission: "appointment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark a booked appointment done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&booking::done(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.no_show",
            permission: "appointment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Mark a booked appointment a no-show",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&booking::no_show(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.cancel",
            permission: "appointment.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a booked appointment; its place is free again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Cancelling = read(input)?;
                    out(&booking::cancel(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.assign",
            permission: "appointment.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Who takes a booked appointment, free at its time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Assigning = read(input)?;
                    out(&booking::assign(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.people",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to take an appointment",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: xlarge_platform::page::Page = read(input)?;
                    out(&booking::people(ctx.handle(), &input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.calendar",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The appointments between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    booking::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "appointment.settings",
            permission: "appointment.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Whether customers may book in the portal, and up to how many hours before they may cancel",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&booking::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "appointment.set_settings",
            permission: "appointment.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Turn booking in the portal on or off, and the hours before a customer may still cancel: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SettingsChange = read(input)?;
                    out(&booking::set_settings(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.portal_appointments",
            permission: "appointment.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The customer's own appointments, the latest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page = if input.is_null() {
                        xlarge_platform::page::Page::default()
                    } else {
                        read(input)?
                    };
                    out(&booking::portal_appointments(&ctx, &page).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.portal_appointment",
            permission: "appointment.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One of the customer's own appointments",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&booking::portal_appointment(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.portal_types",
            permission: "appointment.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The appointment types a customer may book",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&booking::portal_kinds(&ctx).await?) })
            },
        },
        ActionDef {
            name: "appointment.portal_slots",
            permission: "appointment.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The open slots of a type a customer may book, on a day",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SlotFilter = read(input)?;
                    out(
                        &serde_json::json!({ "rows": booking::portal_slots(&ctx, input).await?, "nextCursor": null }),
                    )
                })
            },
        },
        ActionDef {
            name: "appointment.portal_slot",
            permission: "appointment.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One slot a customer may book",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&booking::portal_slot(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "appointment.portal_book",
            permission: "appointment.portal",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Book a slot for oneself",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    {
                        let made = booking::portal_book(&ctx, &input.id).await?;
                        let id = made.row.id.clone();
                        leading_to(&made, "screen:appointment.portal_appointment", &id)
                    }
                })
            },
        },
        ActionDef {
            name: "appointment.portal_cancel",
            permission: "appointment.portal",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel one's own appointment, up to the hours the business allows",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&booking::portal_cancel(&ctx, input).await?)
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
            "appointment.create",
            "appointment.create_type",
            "appointment.set_settings",
        ],
    };
