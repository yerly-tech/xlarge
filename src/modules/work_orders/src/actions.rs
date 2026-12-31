//! What this module can be asked to do (spec 110): jobs written, given,
//! moved one step at a time and closed by another, as the registry
//! dispatches it.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::jobs;
use crate::model::{At, ById, Giving, JobChange, JobFilter, NewJob, Saying};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

/// An answer that opens its record's own screen next.
fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:work_orders.order", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "work_orders.create",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.update",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.give",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.take_off",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.start",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.ask_close",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.approve",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.send_back",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.link",
        kind: "work_order",
        id: "id",
    },
    SubjectDef {
        action: "work_orders.cancel",
        kind: "work_order",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "work_orders.list",
            permission: "work_orders.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The jobs, newest first, by state, kind and person, searched by number and title",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: JobFilter = read(input)?;
                    out(&jobs::list(&ctx, filter).await?)
                })
            },
        },
        ActionDef {
            name: "work_orders.get",
            permission: "work_orders.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One job: its people, its state and what names it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    out(&jobs::job(&ctx, &asked.id).await?)
                })
            },
        },
        ActionDef {
            name: "work_orders.create",
            permission: "work_orders.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new job, numbered, given to its people, who are told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = jobs::create(&ctx, read::<NewJob>(input)?).await?;
                    let id = made.listed.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "work_orders.update",
            permission: "work_orders.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change a job's title, kind, priority, due day or description; never its state or its people",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::update(&ctx, read::<JobChange>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.give",
            permission: "work_orders.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a job to one more person, who is told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::give(&ctx, read::<Giving>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.take_off",
            permission: "work_orders.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take one person off a job, who is told; its state is left",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::take_off(&ctx, read::<Giving>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.start",
            permission: "work_orders.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Begin work on an open job",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::start(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.ask_close",
            permission: "work_orders.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask for a job in progress to be closed, saying what was done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::ask_close(&ctx, read::<Saying>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.approve",
            permission: "work_orders.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a job waiting for approval; never by whoever asked for the close",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::approve(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.send_back",
            permission: "work_orders.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Send a job waiting for approval back to work, with the reason its people are told",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::send_back(&ctx, read::<Saying>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.cancel",
            permission: "work_orders.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a job that is not closed, with the reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&jobs::cancel(&ctx, read::<Saying>(input)?).await?) })
            },
        },
        ActionDef {
            name: "work_orders.link",
            permission: "work_orders.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a nonconformity, an incident or a complaint as answered by this job",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&jobs::link(&ctx, read::<crate::model::Linking>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "work_orders.of_card",
            permission: "work_orders.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The jobs still to be done of the person a staff card is",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    jobs::of_card(&ctx, &asked.id).await
                })
            },
        },
        ActionDef {
            name: "work_orders.people",
            permission: "work_orders.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The people a job may be given to: those of its company",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: xlarge_platform::page::Page = read(input.clone())?;
                    out(&jobs::people(ctx.handle(), &page, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "work_orders.calendar",
            permission: "work_orders.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The jobs due between two days, for the month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    jobs::calendar(&ctx, xlarge_platform::calendar::range(input)?).await
                })
            },
        },
        ActionDef {
            name: "work_orders.figures",
            permission: "work_orders.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "How many jobs are still to be done, and how many of them are overdue",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&jobs::figures(&ctx).await?) }),
        },
    ]
}

/// A job on an instrument follows it; a job on none is the current company's.
const WRITE_COMPANIES: &[xlarge_platform::registry::WriteCompany] =
    &[xlarge_platform::registry::WriteCompany {
        action: "work_orders.create",
        fields: &["instrument"],
        resolve: |ctx, input| {
            Box::pin(async move {
                let named = xlarge_platform::wire::read(input["instrument"].clone())?;
                let company = xlarge_platform::company::write_company(ctx.handle(), None)?;
                match crate::jobs::an_instrument(ctx, named, &company).await? {
                    Some(id) => {
                        let handle = ctx.handle();
                        xlarge_platform::registry::record_company(
                            handle,
                            "equipment",
                            &id,
                            "instrument",
                        )
                        .await
                    }
                    None => Ok(None),
                }
            })
        },
    }];

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: WRITE_COMPANIES,
        records: &[],
        current: &[],
    };
