//! What this module can be asked to do (spec 127): visitors expected,
//! checked in and out, cancelled; who is in the building; and the keeping.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{At, ById, Filter, NewVisit, SettingsChange, VisitChange};
use crate::reception;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:visitors.visit", "about": { "id": id } });
    Ok(answer)
}

/// A visitor's name and company are somebody's: the chain keeps that they
/// were written, never what.
pub const PERSONAL: &[&str] = &["name", "company"];

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "visitors.expect",
        kind: "visit",
        id: "id",
    },
    SubjectDef {
        action: "visitors.update",
        kind: "visit",
        id: "id",
    },
    SubjectDef {
        action: "visitors.check_in",
        kind: "visit",
        id: "id",
    },
    SubjectDef {
        action: "visitors.check_out",
        kind: "visit",
        id: "id",
    },
    SubjectDef {
        action: "visitors.cancel",
        kind: "visit",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "visitors.list",
            permission: "visitors.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The visits: today's, those in the building, those expected, or all; searched by name and company",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&reception::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.get",
            permission: "visitors.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One visit: who, whom they visit, and where it stands",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&reception::visit(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.expect",
            permission: "visitors.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A visitor expected on a day: their name, company, purpose and whom they visit",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewVisit = read(input)?;
                    {
                        let made = reception::expect(&ctx, input).await?;
                        let id = made.row.id.clone();
                        leading_to(&made, &id)
                    }
                })
            },
        },
        ActionDef {
            name: "visitors.update",
            permission: "visitors.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A visit's name, company, purpose, host or note; never where it stands",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: VisitChange = read(input)?;
                    out(&reception::update(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.check_in",
            permission: "visitors.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Check an expected visitor in at reception, at the server's time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&reception::check_in(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.check_out",
            permission: "visitors.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Check a visitor in the building out, at the server's time",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&reception::check_out(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.cancel",
            permission: "visitors.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel an expected visit",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&reception::cancel(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.people",
            permission: "visitors.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to be visited",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: xlarge_platform::page::Page = read(input)?;
                    out(&reception::people(ctx.handle(), &input).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.settings",
            permission: "visitors.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "How many days a visitor is kept once their day has passed",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&reception::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "visitors.set_settings",
            permission: "visitors.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "How many days a visitor is kept once their day has passed: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SettingsChange = read(input)?;
                    out(&reception::set_settings(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "visitors.sweep",
            permission: "visitors.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Erase every visitor kept past the keeping period",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "erased": reception::sweep(&ctx).await? }))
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
        current: &["visitors.expect", "visitors.set_settings", "visitors.sweep"],
    };
