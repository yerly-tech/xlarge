//! What this module can be asked to do (spec 115): incidents reported by
//! anybody and investigated, their actions as jobs; the health readers; the
//! risk register and its reviews.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    At, ById, Causing, HealthChange, IncidentFilter, Investigating, Naming, NewAction, NewRisk,
    Reopening, Reporting, Reviewing, RiskChange, RiskFilter,
};
use crate::{incidents, risks};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, screen: &str, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] = serde_json::json!({ "screen": screen, "about": { "id": id } });
    Ok(answer)
}

/// The fields of an incident that are somebody's health: never in the chain.
const HEALTH: &[&str] = &["hurtEmployee", "hurtOther", "injury"];

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "ohs.report",
        kind: "ohs_incident",
        id: "id",
    },
    SubjectDef {
        action: "ohs.set_health",
        kind: "ohs_incident",
        id: "id",
    },
    SubjectDef {
        action: "ohs.investigate",
        kind: "ohs_incident",
        id: "id",
    },
    SubjectDef {
        action: "ohs.to_actions",
        kind: "ohs_incident",
        id: "id",
    },
    SubjectDef {
        action: "ohs.add_action",
        kind: "ohs_incident",
        id: "id",
    },
    SubjectDef {
        action: "ohs.close",
        kind: "ohs_incident",
        id: "id",
    },
    SubjectDef {
        action: "ohs.reopen",
        kind: "ohs_incident",
        id: "id",
    },
    SubjectDef {
        action: "ohs.add_risk",
        kind: "ohs_risk",
        id: "id",
    },
    SubjectDef {
        action: "ohs.update_risk",
        kind: "ohs_risk",
        id: "id",
    },
    SubjectDef {
        action: "ohs.review_risk",
        kind: "ohs_risk",
        id: "id",
    },
    SubjectDef {
        action: "ohs.archive_risk",
        kind: "ohs_risk",
        id: "id",
    },
    SubjectDef {
        action: "ohs.restore_risk",
        kind: "ohs_risk",
        id: "id",
    },
    SubjectDef {
        action: "ohs.set_blood_group",
        kind: "ohs_health_card",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "ohs.report",
            permission: "ohs.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Report an incident or a near miss: what happened, where and when, who was hurt and how, a photo",
            personal: HEALTH,
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = incidents::report(&ctx, read::<Reporting>(input)?).await?;
                    let id = made.listed.id.clone();
                    leading_to(&made, "screen:ohs.incident", &id)
                })
            },
        },
        ActionDef {
            name: "ohs.mine",
            permission: "ohs.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The incidents one has reported, newest first",
            personal: HEALTH,
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&incidents::list(&ctx, read::<IncidentFilter>(input)?, true).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.list",
            permission: "ohs.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The incident register, newest first, by state and kind, searched by number and words",
            personal: HEALTH,
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&incidents::list(&ctx, read::<IncidentFilter>(input)?, false).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.get",
            permission: "ohs.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One incident: its investigation, its actions and what may be done with it now",
            personal: HEALTH,
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&incidents::incident(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.set_health",
            permission: "ohs.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write or put right who was hurt and how: the workspace's health readers alone",
            personal: HEALTH,
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&incidents::set_health(&ctx, read::<HealthChange>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.investigate",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start an incident's investigation and name who investigates it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&incidents::investigate(&ctx, read::<Investigating>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.to_actions",
            permission: "ohs.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write an incident's causes and go on to its actions",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&incidents::to_actions(&ctx, read::<Causing>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.add_action",
            permission: "ohs.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An incident's action, opened as a work order given to a person",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&incidents::add_action(&ctx, read::<NewAction>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.close",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close an incident once every action's work order is closed or cancelled",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&incidents::close(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "ohs.reopen",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Reopen a closed incident, with the reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&incidents::reopen(&ctx, read::<Reopening>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "ohs.figures",
            permission: "ohs.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "How many incidents this year, by kind and month, and how many are open: counts, never names",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&incidents::figures(&ctx, None).await?) })
            },
        },
        ActionDef {
            name: "ohs.health_readers",
            permission: "ohs.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who reads the health details of incidents, as the owner named them",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&serde_json::json!({ "rows": incidents::readers(ctx.handle()).await? }))
                })
            },
        },
        ActionDef {
            name: "ohs.add_health_reader",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Name a person to read the health details of incidents: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let named: Naming = read(input)?;
                    out(
                        &serde_json::json!({ "rows": incidents::name_reader(&ctx, &named.person, true).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "ohs.remove_health_reader",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a person off those who read the health details: the owner alone",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let named: Naming = read(input)?;
                    out(
                        &serde_json::json!({ "rows": incidents::name_reader(&ctx, &named.person, false).await? }),
                    )
                })
            },
        },
        ActionDef {
            name: "ohs.health_card",
            permission: "ohs.own",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A staff card's blood group, to the health readers alone",
            personal: &["bloodGroup"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: crate::model::ById = read(input)?;
                    out(&crate::health::of_card(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.set_blood_group",
            permission: "ohs.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write a staff card's blood group: a health reader alone",
            personal: &["bloodGroup"],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: crate::health::BloodGroup = read(input)?;
                    out(&crate::health::set_blood_group(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.people",
            permission: "ohs.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Everybody who may sign in, to investigate, own a risk or take an action",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input)?;
                    out(&risks::people(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.risks",
            permission: "ohs.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The risk register, by whether a review is due, searched by number, hazard and place",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&risks::list(&ctx, read::<RiskFilter>(input)?).await?) })
            },
        },
        ActionDef {
            name: "ohs.risk",
            permission: "ohs.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One risk: its scores before and after its controls, banded, and its reviews",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&risks::risk(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.add_risk",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A new risk: its hazard, place, likelihood and severity before and after its controls, owner and review cycle",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = risks::create(&ctx, read::<NewRisk>(input)?).await?;
                    let id = made.listed.row.id.clone();
                    leading_to(&made, "screen:ohs.risk", &id)
                })
            },
        },
        ActionDef {
            name: "ohs.update_risk",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a risk's words, scores, owner or review cycle",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&risks::update(&ctx, read::<RiskChange>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "ohs.review_risk",
            permission: "ohs.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Review a risk on a day: kept, and its next review a cycle after",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&risks::review(&ctx, read::<Reviewing>(input)?).await?) })
            },
        },
        ActionDef {
            name: "ohs.archive_risk",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a risk away: no longer reviewed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&risks::set_archived(&ctx, &asked.id, true).await?)
                })
            },
        },
        ActionDef {
            name: "ohs.restore_risk",
            permission: "ohs.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a put-away risk back into the register",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&risks::set_archived(&ctx, &asked.id, false).await?)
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
            "ohs.add_health_reader",
            "ohs.add_risk",
            "ohs.remove_health_reader",
        ],
    };
