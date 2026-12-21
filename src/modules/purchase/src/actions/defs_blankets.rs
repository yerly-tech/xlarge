use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "purchase.blankets",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Blanket orders, newest first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = blankets::list(ctx.handle()).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "purchase.blanket",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One blanket order, its period and what is left of each product",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&blankets::get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.add_blanket",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Start a blanket order for a supplier over a period",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewBlanket = read(input)?;
                    out(&blankets::add(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.add_blanket_line",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a product, a price and a total quantity to a draft blanket order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewBlanketLine = read(input)?;
                    out(&blankets::add_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.open_blanket",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Open a blanket order so a purchase line can take its price",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&blankets::open(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.close_blanket",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Close a blanket order so new purchase lines no longer draw it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&blankets::close(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.post_intercompany",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post an intercompany bill",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&intercompany::post(&ctx, at).await?)
                })
            },
        },
    ]
}
