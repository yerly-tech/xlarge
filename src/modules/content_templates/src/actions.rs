//! What this module can be asked to do (spec 122): ready texts written, put
//! away, offered to a screen's box and filled from the record it is about.

use serde::Serialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{At, ById, Filling, TextFilter, Writing};
use crate::texts;

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

fn leading_to<T: Serialize>(value: &T, id: &str) -> Result<serde_json::Value> {
    let mut answer = out(value)?;
    answer["next"] =
        serde_json::json!({ "screen": "screen:content_templates.text", "about": { "id": id } });
    Ok(answer)
}

/// What each write is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "content_templates.write",
        kind: "ready_text",
        id: "id",
    },
    SubjectDef {
        action: "content_templates.archive",
        kind: "ready_text",
        id: "id",
    },
    SubjectDef {
        action: "content_templates.restore",
        kind: "ready_text",
        id: "id",
    },
];

pub fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "content_templates.texts",
            permission: "content_templates.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The ready texts, by kind of record and language, searched by words",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: TextFilter = read(input)?;
                    out(
                        &serde_json::json!({ "rows": texts::texts(ctx.handle(), filter).await?, "nextCursor": null }),
                    )
                })
            },
        },
        ActionDef {
            name: "content_templates.text",
            permission: "content_templates.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One ready text, with the placeholders its kind may use",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let found = texts::text(ctx.handle(), &at.id).await?;
                    let mut answer = out(&found)?;
                    answer["placeholders"] = serde_json::json!(
                        texts::placeholders(&found.kind)
                            .unwrap_or(&[])
                            .iter()
                            .map(|name| format!("{{{name}}}"))
                            .collect::<Vec<_>>()
                            .join("  ")
                    );
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "content_templates.write",
            permission: "content_templates.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Write a ready text, or a new one; its placeholders are checked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Writing = read(input)?;
                    let made = texts::write(&ctx, input).await?;
                    let id = made.id.clone();
                    leading_to(&made, &id)
                })
            },
        },
        ActionDef {
            name: "content_templates.archive",
            permission: "content_templates.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a ready text away",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&texts::archive(&ctx, &at.id, at.version, true).await?)
                })
            },
        },
        ActionDef {
            name: "content_templates.restore",
            permission: "content_templates.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a ready text back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&texts::archive(&ctx, &at.id, at.version, false).await?)
                })
            },
        },
        ActionDef {
            name: "content_templates.fill",
            permission: "content_templates.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A ready text filled from the record a screen is about",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Filling = read(input)?;
                    out(&texts::fill(&ctx, input).await?)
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
        current: &[],
    };
