use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.forecast",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Expected revenue by expected closing month, per salesperson and team, and its weighted value",
            personal: &[],
            handler: |ctx, _| Box::pin(async move { out(&crate::forecast::forecast(&ctx).await?) }),
        },
        ActionDef {
            name: "crm.duplicates",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The leads and partners that share a lead's e-mail, phone or company name",
            personal: &["email", "phone"],
            handler: |ctx, input| {
                Box::pin(async move { crate::duplicates::show(ctx.handle(), input).await })
            },
        },
    ]
}
