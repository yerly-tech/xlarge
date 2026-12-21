use serde::Deserialize;
use xlarge_platform::error::AppError;
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::fiscal;
use crate::model::ById;

use super::support::out;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "invoice.fiscal_positions",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Fiscal positions: a country or a partner, and the export one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&fiscal::list(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.fiscal_position",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One fiscal position, with the taxes and accounts it maps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&fiscal::get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.save_fiscal_position",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add or change a fiscal position: its name, country or export mark",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: fiscal::PositionInput = read(input)?;
                    let saved = fiscal::save(ctx.handle(), input).await?;
                    let mut answer = out(&saved)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:invoice.fiscal_position",
                        "about": { "id": saved.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "invoice.map_fiscal_tax",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Map one selling rate to another on a fiscal position, with an exemption",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // The position screen sends the record it is about as `id`.
                    // A caller that already names `position` is unchanged.
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Asked {
                        #[serde(default)]
                        position: Option<String>,
                        #[serde(default)]
                        id: Option<String>,
                        #[serde(default)]
                        from_code: String,
                        #[serde(default)]
                        to_code: String,
                        #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
                        exemption_code: Option<Option<String>>,
                    }
                    let asked: Asked = read(input)?;
                    let position = asked
                        .position
                        .or(asked.id)
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty())
                        .ok_or_else(|| AppError::new("field.required").on_field("position"))?;
                    out(&fiscal::map_tax(
                        ctx.handle(),
                        fiscal::TaxMapInput {
                            position,
                            from_code: asked.from_code,
                            to_code: asked.to_code,
                            exemption_code: asked.exemption_code,
                        },
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "invoice.map_fiscal_account",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Map one ledger account to another on a fiscal position",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: fiscal::AccountMapInput = read(input)?;
                    out(&fiscal::map_account(ctx.handle(), input).await?)
                })
            },
        },
    ]
}
