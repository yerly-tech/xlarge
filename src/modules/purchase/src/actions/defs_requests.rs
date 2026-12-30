use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "purchase.requests",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of material requests, newest first, by state and by who asked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: RequestFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&requests::list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.request",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One material request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let found = requests::get(ctx.handle(), &at.id).await?;
                    let mut data = out(&found)?;
                    data["decidable"] = requests::decision(&ctx, &found).is_ok().into();
                    Ok(data)
                })
            },
        },
        ActionDef {
            name: "purchase.raise_request",
            permission: "purchase.own",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask for something you need",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRequest = read(input)?;
                    let made = requests::raise(&ctx, input).await?;
                    leading_to(&made, "screen:purchase.request", &made.request.id.clone())
                })
            },
        },
        ActionDef {
            name: "purchase.approve_request",
            permission: requests::DECIDE,
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Approve a material request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&requests::approve(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.reject_request",
            permission: requests::DECIDE,
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Reject a material request",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&requests::reject(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.advance_request",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a material request on: preparing, ready, delivered",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&requests::advance(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.order_from_request",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Write an approved material request as a draft purchase order",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Ordering = read(input)?;
                    let made = requests::order(&ctx, input).await?;
                    leading_to(&made, "screen:purchase.order", &made.row.id.clone())
                })
            },
        },
    ]
}
