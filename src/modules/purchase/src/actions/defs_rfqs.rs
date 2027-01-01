use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        // Requests for quotation and their offers (spec 025).
        ActionDef {
            name: "purchase.rfqs",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of requests for quotation, newest first; the ones not closed unless asked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: StateFilter = read(input)?;
                    out(&rfqs::list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.rfq",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One request for quotation with its offers, the cheapest worked out",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&rfqs::get(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.rfq_quote",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One supplier's offer against a request for quotation",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&rfqs::quote(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.add_rfq",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask suppliers for one product: how much, in which currency, by when",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRfq = read(input)?;
                    let made = rfqs::add(&ctx, input).await?;
                    leading_to(&made, "screen:purchase.rfq", &made.row.id.clone())
                })
            },
        },
        ActionDef {
            name: "purchase.add_rfq_line",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a further product to a draft request for quotation",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewRfqLine = read(input)?;
                    out(&rfqs::add_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.open_rfq",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Open a request for quotation for the suppliers' offers",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&rfqs::open(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "purchase.send_rfq",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "E-mail an open request for quotation to one supplier, as a PDF",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ToSupplier = read(input)?;
                    out(&mailing::send_rfq(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.close_rfq",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Close a request for quotation, with or without an award",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&rfqs::close(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "purchase.add_quote",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A supplier's offer against an open request for quotation",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewQuote = read(input)?;
                    out(&rfqs::add_quote(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.award",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Pick this offer: the request awarded to it, or the choice moved to it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&rfqs::award(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.order_from_rfq",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Raise the winner's draft purchase order, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    #[derive(serde::Deserialize)]
                    #[serde(rename_all = "camelCase", deny_unknown_fields)]
                    struct FromOffer {
                        id: String,
                        vat_code: Option<String>,
                    }
                    let at: FromOffer = read(input)?;
                    let made = rfqs::order(&ctx, &at.id, at.vat_code.as_deref()).await?;
                    leading_to(&made, "screen:purchase.order", &made.row.id.clone())
                })
            },
        },
    ]
}
