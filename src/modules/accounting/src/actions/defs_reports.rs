use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        // Statements, worked out from the journal when they are read.
        ActionDef {
            name: "accounting.profitability",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What the business earned in a period: revenue, the cost of what was sold and the gross margin against the period before, by product and by customer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let period = xlarge_platform::clock::Period::handed(
                        &input,
                        "this_month",
                        ctx.today().date,
                    )?;
                    let ask: LedgerAsk = read(input)?;
                    out(&crate::profit::profitability_in(&ctx, period, ask.ledger).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.overview",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The ledger on the management overview: revenue, gross margin and what customers owe against the period before, and the workspace's own figures against their targets",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let period = xlarge_platform::clock::Period::handed(
                        &input,
                        "this_month",
                        ctx.today().date,
                    )?;
                    crate::profit::overview(&ctx, &period).await
                })
            },
        },
        ActionDef {
            name: "accounting.kpis",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's own figures, with their target and value for a month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { crate::kpi::list(&ctx, read(input)?).await })
            },
        },
        ActionDef {
            name: "accounting.add_kpi",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Keep a figure of the workspace's own: its name, unit and whether more or less is better",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&crate::kpi::add(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "accounting.set_kpi",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set a figure's target or the value it reached for a month",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // Answered under the name it was asked by, too.
                    let mut answer = out(&crate::kpi::set(&ctx, read(input)?).await?)?;
                    answer["kpi"] = answer["id"].clone();
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "accounting.trial_balance",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Every account that moved in a range of days, its debits, credits and balance",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::statements::trial_balance(&ctx, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.statutory_trial_balance",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The trial balance as statutory output: always VUK, whichever ledger a shared report query asks for",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::statements::statutory_trial_balance(&ctx, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.consolidated_trial_balance",
            permission: "accounting.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "Every company's books in a range of days, one column per company and the total",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::statements::consolidated_trial_balance(&ctx, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.balance_sheet",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What the workspace has and owes on a day, the year's result beside it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::statements::balance_sheet(&ctx, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.income_statement",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Income less expenses for a range of days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::statements::income_statement(&ctx, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.partner_statement",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A partner's movements in date order with a running balance, opening with what came before",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    out(&crate::statements::partner_statement(&ctx, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.partner_balance",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A partner's balance today, from the journal",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&crate::statements::partner_balance(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.receivables",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What customers owe, from their balances in the journal",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&crate::statements::receivables(&ctx).await?) })
            },
        },
        ActionDef {
            name: "accounting.findings",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Documents and the journal compared: not posted, posted at another amount, waiting on a closed month",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = crate::check::findings(&ctx).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "accounting.check",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Compare documents and the journal, and tell the owner and the accountant of errors",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let checked = crate::check::check(&ctx).await?;
                    Ok(xlarge_platform::registry::unchanged(out(&checked)?))
                })
            },
        },
        ActionDef {
            name: "accounting.periods",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The months with entries, and whether each is open or closed",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let periods = ledger::periods(&ctx).await?;
                    Ok(serde_json::json!({ "rows": periods }))
                })
            },
        },
        ActionDef {
            name: "accounting.close_period",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A month closed by the owner: nothing more is posted into it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Closing = read(input)?;
                    out(&ledger::close(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.reopen_period",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A closed month opened again by the owner, with a reason",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Reopening = read(input)?;
                    out(&ledger::reopen(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.exceptions",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Lock exceptions: one person, one month, until a date",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = ledger::exceptions(ctx.handle()).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "accounting.grant_exception",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "The owner grants one person a closed month, until a date, and the grant is kept",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ExceptionGrant = read(input)?;
                    out(&ledger::grant_exception(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.check_seal",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Walk one journal's inalterability hash and say where the chain breaks",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SealAsk = read(input)?;
                    let report = ledger::check_seal(&ctx, input).await?;
                    if !report.ok {
                        return Err(AppError::new("accounting.seal_broken")
                            .with("number", report.broken.unwrap_or_default()));
                    }
                    out(&report)
                })
            },
        },
        ActionDef {
            name: "accounting.payables",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What suppliers are owed, from their balances in the journal",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&crate::statements::payables(&ctx).await?) })
            },
        },
    ]
}
