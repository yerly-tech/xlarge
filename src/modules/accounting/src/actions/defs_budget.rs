use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        // Period budgets: a line watches an account, maybe a cost centre, over
        // the header's days; the actuals are read from the journal beside the
        // amount, and a `block` budget refuses the entry that would pass it.
        ActionDef {
            name: "accounting.budgets",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every budget line with the actuals read against its amount",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { crate::budget::answer(&ctx, input).await }),
        },
        ActionDef {
            name: "accounting.add_budget",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A period budget: its name, its first and last day, and whether exceeding it warns or refuses the entry",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&crate::budget::add(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "accounting.update_budget",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A budget's name, days or answer changed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: crate::budget::BudgetChange = read(input)?;
                    ctx.remember(&crate::budget::one(ctx.handle(), &change.id).await?);
                    out(&crate::budget::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.archive_budget",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Put a budget away: out of every list, its lines stop watching",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: crate::budget::At = read(input)?;
                    ctx.remember(&crate::budget::one(ctx.handle(), &at.id).await?);
                    out(&crate::budget::archive(&ctx, &at).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.restore_budget",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring a budget back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: crate::budget::At = read(input)?;
                    ctx.remember(&crate::budget::one(ctx.handle(), &at.id).await?);
                    out(&crate::budget::restore(&ctx, &at).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.add_budget_line",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A budget line: the account, maybe the cost centre, and the amount for the period",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&crate::budget::add_line(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "accounting.update_budget_line",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A budget line's amount changed",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&crate::budget::update_line(&ctx, read(input)?).await?) })
            },
        },
    ]
}
