//! What this module can be asked to do (spec 127): weighing tickets
//! written, weighed a second time and deleted by a manager.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{ById, Deleting, Filter, NewTicket, Second};
use crate::tickets;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:weighbridge.ticket", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "weighbridge.create",
        kind: "weighing",
        id: "id",
    },
    SubjectDef {
        action: "weighbridge.second",
        kind: "weighing",
        id: "id",
    },
    SubjectDef {
        action: "weighbridge.delete",
        kind: "weighing",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "weighbridge.list",
            permission: "weighbridge.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The weighing tickets, the latest first, in or out, searched by number and plate",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filter = read(input)?;
                    out(&tickets::list(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "weighbridge.get",
            permission: "weighbridge.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One weighing ticket, with its net weight",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ById = read(input)?;
                    out(&tickets::ticket(&ctx, &input.id).await?)
                })
            },
        },
        ActionDef {
            name: "weighbridge.create",
            permission: "weighbridge.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A new weighing ticket: the plate, a partner and a product where named, in or out, and its first weight",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewTicket = read(input)?;
                    {
                        let made = tickets::create(&ctx, input).await?;
                        let id = made.row.id.clone();
                        leading_to(&made, &id)
                    }
                })
            },
        },
        ActionDef {
            name: "weighbridge.second",
            permission: "weighbridge.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A ticket's second weight, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Second = read(input)?;
                    out(&tickets::second(&ctx, input).await?)
                })
            },
        },
        // The local scale through the device bridge (spec 192, group H).
        ActionDef {
            name: "weighbridge.scale",
            permission: "weighbridge.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Read the weighbridge's scale through the local device bridge",
            personal: &[],
            handler: |_ctx, input| {
                Box::pin(async move {
                    #[derive(Default, serde::Deserialize)]
                    struct Ask {
                        #[serde(default)]
                        device: Option<String>,
                    }
                    let ask: Ask = read(input)?;
                    let device = ask.device.unwrap_or_else(|| "scale".into());
                    let grams = crate::read_scale(&device).await?;
                    out(&serde_json::json!({ "device": device, "grams": grams }))
                })
            },
        },
        ActionDef {
            name: "weighbridge.delete",
            permission: "weighbridge.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Delete a ticket, a manager's alone, with the reason; its number is never used again",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Deleting = read(input)?;
                    tickets::delete(&ctx, input).await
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
        current: &["weighbridge.create"],
    };
