use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "purchase.record_payment",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Money that left against a supplier invoice, never more than is open",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSupplierPayment = read(input)?;
                    out(&payments::record(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.payment",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One payment to a supplier, and whether it still counts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&payments::payment(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.void_payment",
            permission: "purchase.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A payment that was a mistake stops counting, with a reason; it is never deleted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: VoidSupplierPayment = read(input)?;
                    out(&payments::void(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.supplier_invoice",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One supplier invoice, what is still open on it, and the payments against it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&payments::shown(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.supplier_prices",
            permission: "purchase.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of supplier prices, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: SupplierPriceFilter = read(input)?;
                    out(&prices::list(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "purchase.set_supplier_price",
            permission: "purchase.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Record what a supplier charges for a product, or correct that break",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewSupplierPrice = read(input)?;
                    out(&prices::set(&ctx, input).await?)
                })
            },
        },
    ]
}
