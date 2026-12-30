//! What this module can be asked to do (spec 158): plan an inspection, give
//! it to an authorised inspector, do the copied checklist, and freeze the report.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    Amending, Assigning, At, Authorising, ById, Cancelling, Changing, Conclusion, Filter, Issuing,
    NamedNew, NewInspection, NewItem, Photo, PhotoGone, Reviewing, Ticking,
};
use crate::{photos, register, reports, retention, visits};

const PERSONAL: &[&str] = &[
    "partner_name",
    "inspector_name",
    "photo_taker_names",
    "reason",
];

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:inspection.one", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "inspection.plan",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.assign",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.update",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.cancel",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.amend",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.start",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.tick",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.add_photo",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.remove_photo",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.complete",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.conclude",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.issue",
        kind: "inspection",
        id: "id",
    },
    SubjectDef {
        action: "inspection.review_retention",
        kind: "inspection_report",
        id: "id",
    },
    SubjectDef {
        action: "inspection.add_region",
        kind: "inspection_region",
        id: "id",
    },
    SubjectDef {
        action: "inspection.add_scheme",
        kind: "inspection_scheme",
        id: "id",
    },
    SubjectDef {
        action: "inspection.add_template",
        kind: "inspection_template",
        id: "id",
    },
    SubjectDef {
        action: "inspection.add_item",
        kind: "inspection_template",
        id: "id",
    },
    SubjectDef {
        action: "inspection.authorise",
        kind: "inspection_authorisation",
        id: "id",
    },
    SubjectDef {
        action: "inspection.withdraw",
        kind: "inspection_authorisation",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "inspection.list",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The inspections, by the day they are planned, searched by number, item and customer",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: Filter = read(input)?;
                    out(&visits::list(&ctx, page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.get",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One inspection: its checklist, its photos and its reports",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    let mut found = visits::inspection(ctx.handle(), &input.id).await?;
                    retention::may_read(&ctx, &found.reports)?;
                    // The door checks retention permission on the form. The
                    // reviewer must also be allowed to work on this visit.
                    found.can_issue =
                        found.can_issue && visits::can_work_on(&ctx, &found.row).await?;
                    out(&found)
                })
            },
        },
        ActionDef {
            name: "inspection.today",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The inspections given to the person asking, for today",
            personal: PERSONAL,
            handler: |ctx, _input| Box::pin(async move { out(&visits::today_s(&ctx).await?) }),
        },
        ActionDef {
            name: "inspection.regions",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The regions an inspector may be authorised for",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&register::regions(&ctx, page).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.schemes",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The schemes an inspection is carried out under",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&register::schemes(&ctx, page).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.templates",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The checklist templates an inspection copies when it starts",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&register::templates(&ctx, page).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.template",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One checklist template and its items, in order",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&register::template(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.authorisations",
            permission: "inspection.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Who may inspect under a scheme, and in which regions",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&register::authorisations(&ctx, page).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.plan",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Plan an inspection for a customer, an item and a day, and give it when an inspector is named",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewInspection = read(input)?;
                    let made = visits::plan(&ctx, input).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "inspection.assign",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give an open inspection to an inspector authorised for its scheme and its region",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Assigning = read(input)?;
                    out(&visits::assign(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.update",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change an open inspection's item or site",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Changing = read(input)?;
                    out(&visits::update(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.cancel",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel an inspection that is planned or in progress",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Cancelling = read(input)?;
                    out(&visits::cancel(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.amend",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Freeze a second report that names the first number and the reason, and mark the first replaced",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Amending = read(input)?;
                    out(&reports::amend(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.add_region",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a region an inspector may be authorised for",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NamedNew = read(input)?;
                    out(&register::add_region(&ctx, &input.name).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.add_scheme",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a scheme an inspection is carried out under",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NamedNew = read(input)?;
                    out(&register::add_scheme(&ctx, &input.name).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.add_template",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Name a checklist template",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NamedNew = read(input)?;
                    out(&register::add_template(&ctx, &input.name).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.add_item",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add an item to a checklist template, in order",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewItem = read(input)?;
                    out(&register::add_item(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.authorise",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Authorise an inspector for a scheme and for regions, naming the basis when there is one",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Authorising = read(input)?;
                    out(&register::authorise(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.withdraw",
            permission: "inspection.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Withdraw an inspector's authorisation for a scheme",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&register::withdraw(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.start",
            permission: "inspection.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start an inspection and copy its checklist as the template is now",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&visits::start(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.tick",
            permission: "inspection.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record a verdict on one copied checklist item",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Ticking = read(input)?;
                    out(&visits::tick(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.add_photo",
            permission: "inspection.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a photo to one checklist item",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Photo = read(input)?;
                    out(&photos::add(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.remove_photo",
            permission: "inspection.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Take a photo off a checklist item before a report exists",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: PhotoGone = read(input)?;
                    out(&photos::remove(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.complete",
            permission: "inspection.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Complete an inspection once every required item has a verdict",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: At = read(input)?;
                    out(&visits::complete(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.conclude",
            permission: "inspection.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write the conclusion, until a report exists",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Conclusion = read(input)?;
                    out(&visits::conclude(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.issue",
            permission: "inspection.retention",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Freeze the report with its purpose, readers and finite retention",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Issuing = read(input)?;
                    out(&reports::issue(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.retention_queue",
            permission: "inspection.retention",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Legacy reports waiting for a purpose and finite retention decision",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&retention::queue(&ctx, page).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.retention_report",
            permission: "inspection.retention",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One report's purpose, readers, retention and legal hold",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&reports::by_id(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.review_retention",
            permission: "inspection.retention",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Record a report's purpose, finite retention and optional legal hold",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Reviewing = read(input)?;
                    out(&retention::review(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "inspection.sweep_retention",
            permission: "inspection.retention",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Expire due report files and restore ordinary readers when a hold ends",
            personal: PERSONAL,
            handler: |ctx, _input| Box::pin(async move { out(&retention::sweep(&ctx).await?) }),
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[],
        current: &[
            "inspection.add_item",
            "inspection.add_region",
            "inspection.add_scheme",
            "inspection.add_template",
            "inspection.authorise",
            "inspection.plan",
            "inspection.sweep_retention",
        ],
    };
