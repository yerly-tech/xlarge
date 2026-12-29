//! What this module can be asked to do (spec 118): a staff card's personnel
//! card read and changed, its schools and its photo; the coming week's
//! birthdays; and the emergency contacts of those who have left cleared.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::card;
use crate::model::{ById, NewSchool, Photo, SchoolAt};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// Every field of the card that is somebody's personal data, as it crosses
/// the wire: the chain keeps that one changed, never what it said.
pub const PERSONAL: &[&str] = &[
    "workEmail",
    "birthDay",
    "emergencyName",
    "emergencyRelation",
    "emergencyPhone",
    "notes",
    "school",
    "field",
    "year",
    "photo",
];

/// What each write is about, for the chain (spec 008): the card it changes.
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "personnel.update",
        kind: "personnel_card",
        id: "id",
    },
    SubjectDef {
        action: "personnel.add_school",
        kind: "personnel_card",
        id: "id",
    },
    SubjectDef {
        action: "personnel.remove_school",
        kind: "personnel_card",
        id: "id",
    },
    SubjectDef {
        action: "personnel.set_photo",
        kind: "personnel_card",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "personnel.of_card",
            permission: "personnel.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A staff card's personnel card, to the person themself and to HR alone",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&card::of_card(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.mine",
            permission: "personnel.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One's own personnel card",
            personal: PERSONAL,
            handler: |ctx, _input| Box::pin(async move { out(&card::mine(&ctx).await?) }),
        },
        ActionDef {
            name: "personnel.update",
            permission: "personnel.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a personnel card's work e-mail, birth day, emergency contact or notes",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    match input["id"].as_str() {
                        Some(card_id) => ctx.remember(&card::of_card(&ctx, card_id).await?),
                        None => ctx.remember(&card::mine(&ctx).await?),
                    }
                    out(&card::update(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.add_school",
            permission: "personnel.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a school to a personnel card",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSchool = read(input)?;
                    out(&card::add_school(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.remove_school",
            permission: "personnel.own",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a school off a personnel card, by its place in the list",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: SchoolAt = read(input)?;
                    out(&card::remove_school(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.set_photo",
            permission: "personnel.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a personnel card its photo, uploaded first",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Photo = read(input)?;
                    out(&card::set_photo(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "personnel.birthdays",
            permission: "personnel.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The birthdays of the coming seven days: names and days, never a year",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&card::birthdays(&ctx).await?) }),
        },
        ActionDef {
            name: "personnel.tidy",
            permission: "personnel.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Clear the emergency contact of everybody who has left",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "cleared": card::tidy(ctx.handle()).await? }))
                })
            },
        },
    ]
    .into_iter()
    .chain(crate::annual_leave::definitions())
    .collect()
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "personnel.accrue_annual",
            "personnel.catch_up_annual",
            "personnel.correct_annual",
            "personnel.tidy",
        ],
    };
