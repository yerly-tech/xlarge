//! What this module can be asked to do (spec 117): subcontractors registered,
//! orders written, sent and received, and the bills a picker offers.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    At, ById, ForSubcontractor, NewOrder, NewSubcontractor, OrderFilter, RecordingReturn,
    SubcontractorChange,
};
use crate::orders;
use crate::portal;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:subcontracting.order", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "subcontracting.register",
        kind: "subcontractor",
        id: "id",
    },
    SubjectDef {
        action: "subcontracting.update",
        kind: "subcontractor",
        id: "id",
    },
    SubjectDef {
        action: "subcontracting.create",
        kind: "subcontract_order",
        id: "id",
    },
    SubjectDef {
        action: "subcontracting.send",
        kind: "subcontract_order",
        id: "id",
    },
    SubjectDef {
        action: "subcontracting.receive",
        kind: "subcontract_order",
        id: "id",
    },
    SubjectDef {
        action: "subcontracting.cancel",
        kind: "subcontract_order",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "subcontracting.subcontractors",
            permission: "subcontracting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The subcontractors: suppliers registered once, each with the place of stock's it holds",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&orders::subcontractors(ctx.handle(), read::<Page>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "subcontracting.register",
            permission: "subcontracting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Register a supplier as a subcontractor, once, with a place of stock's it holds",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&orders::register(&ctx, read::<NewSubcontractor>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "subcontracting.update",
            permission: "subcontracting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Edit a subcontractor's specialty and note, and archive it, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&orders::revise(&ctx, read::<SubcontractorChange>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "subcontracting.list",
            permission: "subcontracting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The subcontract orders, newest first, by state, searched by number and product",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&orders::list(&ctx, read::<OrderFilter>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "subcontracting.get",
            permission: "subcontracting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One subcontract order: its components, its fee and what may be done with it now",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: ById = read(input)?;
                    xlarge_module_stock::published::with_places(
                        &ctx,
                        out(&orders::order(&ctx, &asked.id).await?)?,
                    )
                    .await
                })
            },
        },
        ActionDef {
            name: "subcontracting.create",
            permission: "subcontracting.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new subcontract order: a subcontractor, a bill, how many and the fee a unit",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let made = orders::create(&ctx, read::<NewOrder>(input)?).await?;
                    let id = made.row.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "subcontracting.send",
            permission: "subcontracting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send a draft order's components to its subcontractor's place",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&orders::send(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "subcontracting.receive",
            permission: "subcontracting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Receive a sent order's goods back at its components' cost and the fee, the fee owed in the books",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&orders::receive(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "subcontracting.cancel",
            permission: "subcontracting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel a draft subcontract order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&orders::cancel(&ctx, read::<At>(input)?).await?) })
            },
        },
        ActionDef {
            name: "subcontracting.bills",
            permission: "subcontracting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The active bills an order may be made by, for a picker",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&orders::bills(ctx.handle(), read::<Page>(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "subcontracting.issue_link",
            permission: "subcontracting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Give a subcontractor a portal link, replacing the one before it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&portal::issue(&ctx, read::<ForSubcontractor>(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "subcontracting.withdraw_link",
            permission: "subcontracting.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Withdraw a subcontractor's link and end its sessions",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let gone = portal::withdraw(&ctx, read::<ForSubcontractor>(input)?).await?;
                    out(&serde_json::json!({ "withdrawn": gone }))
                })
            },
        },
        ActionDef {
            name: "subcontracting.portal_orders",
            permission: "subcontracting.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The orders sent to the subcontractor whose link opened this session",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&portal::orders_for(&ctx, read::<Page>(input)?).await?) })
            },
        },
        ActionDef {
            name: "subcontracting.portal_order",
            permission: "subcontracting.portal",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One of the subcontractor's orders, with what they said came back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&portal::order_for(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "subcontracting.portal_return",
            permission: "subcontracting.portal",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Say how many of an order's goods came back, in which batch",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&portal::record_return(&ctx, read::<RecordingReturn>(input)?).await?)
                })
            },
        },
    ]
}

/// Whose managers a gated write asks (`registry::WriteCompanies`).
pub const COMPANIES: xlarge_platform::registry::WriteCompanies =
    xlarge_platform::registry::WriteCompanies {
        lookups: &[],
        records: &[("subcontracting.create", "bill", "mfg_bill")],
        current: &[
            "subcontracting.issue_link",
            "subcontracting.register",
            "subcontracting.withdraw_link",
        ],
    };
