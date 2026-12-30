//! The actions on routes, pickings and procurements, and what they take.

use rust_decimal::Decimal;
use serde::Deserialize;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use super::{pickings_of, procurement_of, procurements, rules_of, set_flow, set_supply, validate};

fn definitions_of_flow() -> ActionDef {
    ActionDef {
        name: "stock.set_warehouse_flow",
        permission: "stock.write",
        kind: ActionKind::Write,
        confirm: false,
        script_safe: false,
        summary: "Set a warehouse's receipt and delivery steps",
        personal: &[],
        handler: |ctx, input| {
            Box::pin(async move {
                let input: FlowInput = read(input)?;
                out(&set_flow(
                    ctx.handle(),
                    &input.code,
                    input.receipt_steps,
                    input.delivery_steps,
                    input.quality_on_receipt,
                )
                .await?)
            })
        },
    }
}

pub fn definitions() -> Vec<ActionDef> {
    vec![
        definitions_of_flow(),
        ActionDef {
            name: "stock.routes",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The routes of a warehouse",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OfWarehouse = read(input).unwrap_or(OfWarehouse { warehouse: None });
                    let code = match input.warehouse {
                        Some(code) => code,
                        None => crate::warehouses::usual(ctx.handle()).await?,
                    };
                    out(&rules_of(ctx.handle(), &code).await?)
                })
            },
        },
        ActionDef {
            name: "stock.set_supply",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set how a product is supplied",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SupplyInput = read(input)?;
                    set_supply(ctx.handle(), &input.sku, &input.supply).await?;
                    out(&serde_json::json!({ "sku": input.sku, "supply": input.supply }))
                })
            },
        },
        ActionDef {
            name: "stock.pickings",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The transfers a demand opened",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OfOrigin = read(input).unwrap_or(OfOrigin { origin: None });
                    let origin = input.origin.unwrap_or_default();
                    out(&pickings_of(ctx.handle(), &origin).await?)
                })
            },
        },
        ActionDef {
            name: "stock.procurements",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The procurements a demand asked for, and whether they were handed on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: OfState = read(input).unwrap_or(OfState { state: None });
                    out(&procurements(ctx.handle(), input.state.as_deref()).await?)
                })
            },
        },
        ActionDef {
            name: "stock.procurement",
            permission: "stock.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One procurement, by its id",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    let mut request = procurement_of(ctx.handle(), &at.id).await?;
                    request.open &= crate::fulfil::available(&ctx, &request.kind);
                    out(&request)
                })
            },
        },
        ActionDef {
            name: "stock.fulfil_procurement",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hand one procurement on to purchase or manufacturing, as its kind says",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&crate::fulfil::one(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "stock.validate_picking",
            permission: "stock.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Validate a transfer, and backorder or cancel what is left",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ValidateInput = read(input)?;
                    out(&validate(
                        ctx.handle(),
                        &ctx.principal().user,
                        &ctx.today().to_string(),
                        &input.id,
                        input.done,
                        input.rest.as_deref(),
                    )
                    .await?)
                })
            },
        },
    ]
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FlowInput {
    code: String,
    /// A screen types these; a caller may send the number. Both are whole.
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    receipt_steps: i64,
    #[serde(deserialize_with = "xlarge_platform::wire::whole")]
    delivery_steps: i64,
    #[serde(default)]
    quality_on_receipt: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfWarehouse {
    #[serde(default)]
    warehouse: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SupplyInput {
    sku: String,
    supply: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfOrigin {
    #[serde(default)]
    origin: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OfState {
    #[serde(default)]
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct At {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ValidateInput {
    id: String,
    done: Decimal,
    #[serde(default)]
    rest: Option<String>,
}

fn out<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}
