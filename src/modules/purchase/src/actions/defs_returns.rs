use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        // Returns to a supplier, with the invoice their returner issues (spec 025).
        ActionDef {
            name: "purchase.returns",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of goods sent back to their suppliers, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&returns::list(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "purchase.receipts",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of receipts, newest first, with how much of each may still go back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&returns::receipts(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "purchase.return_to_supplier",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Send goods of a receipt back to their supplier, writing the return invoice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewReturn = read(input)?;
                    out(&returns::send_back(&ctx, input).await?)
                })
            },
        },
        // Supplier scorecards (spec 025).
        ActionDef {
            name: "purchase.scorecard",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each scored supplier's averages and overall score, worked out from the rows",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let cards = scorecards::scorecard(ctx.handle()).await?;
                    Ok(serde_json::json!({ "rows": cards }))
                })
            },
        },
        ActionDef {
            name: "purchase.evaluations",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of supplier scores, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&scorecards::list(ctx.handle(), read(input)?).await?) })
            },
        },
        ActionDef {
            name: "purchase.analysis",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What was bought, by supplier, product and the month the order was approved",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = orders::analysis(ctx.handle(), ctx.timezone()).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "purchase.evaluate",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Score a supplier for a period, once: quality, delivery and price, 1 to 5",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewEvaluation = read(input)?;
                    out(&scorecards::evaluate(&ctx, input).await?)
                })
            },
        },
    ]
}
