use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "accounting.analytic_plans",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Analytic plans and the accounts on them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let query = page.searched().map(str::to_string);
                    let mut rows = crate::analytic::plans(ctx.handle()).await?;
                    rows.retain(|plan| {
                        crate::analytic::named(query.as_deref(), &plan.code, &plan.name)
                    });
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "accounting.add_analytic_plan",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An analytic plan added: its code and name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: crate::analytic::NewPlan = read(input)?;
                    out(&crate::analytic::add_plan(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.add_analytic_account",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An analytic account added on a plan",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: crate::analytic::NewAnalyticAccount = read(input)?;
                    out(&crate::analytic::add_account(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.set_distribution",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An analytic distribution on a document line, shares adding to 100",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // The invoice form sends the invoice id and one account.
                    // A caller that already names the document and the shares
                    // is unchanged. Extra keys from the screen are ignored.
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Asked {
                        #[serde(default)]
                        document: Option<String>,
                        #[serde(default)]
                        id: Option<String>,
                        #[serde(default)]
                        line: Option<String>,
                        #[serde(
                            default,
                            deserialize_with = "xlarge_platform::wire::optional_whole"
                        )]
                        base_kurus: Option<i64>,
                        #[serde(default)]
                        account: Option<String>,
                        #[serde(default)]
                        percent: Option<Decimal>,
                        #[serde(default)]
                        shares: Vec<crate::analytic::ShareInput>,
                    }
                    let asked: Asked = read(input)?;
                    let document = match asked
                        .document
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty())
                    {
                        Some(document) => document,
                        None => match asked
                            .id
                            .map(|text| text.trim().to_string())
                            .filter(|text| !text.is_empty())
                        {
                            Some(id) => format!("invoice:{id}"),
                            None => {
                                return Err(AppError::new("field.required").on_field("document"));
                            }
                        },
                    };
                    let line = asked
                        .line
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| "1".to_string());
                    let base_kurus = asked
                        .base_kurus
                        .ok_or_else(|| AppError::new("field.required").on_field("baseKurus"))?;
                    let shares = if !asked.shares.is_empty() {
                        asked.shares
                    } else {
                        vec![crate::analytic::ShareInput {
                            account: asked.account.unwrap_or_default(),
                            percent: asked.percent.unwrap_or(Decimal::from(100)),
                        }]
                    };
                    if shares.iter().any(|share| share.account.trim().is_empty()) {
                        return Err(AppError::new("field.required").on_field("account"));
                    }
                    let stored = crate::analytic::set_distribution(
                        &ctx,
                        crate::analytic::NewDistribution {
                            document,
                            line,
                            base_kurus,
                            shares,
                        },
                    )
                    .await?;
                    out(&stored)
                })
            },
        },
        ActionDef {
            name: "accounting.analytic_accounts",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Analytic accounts, one row each, for a picker and a list",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    let query = page.searched().map(str::to_string);
                    let plans = crate::analytic::plans(ctx.handle()).await?;
                    let rows: Vec<_> = plans
                        .into_iter()
                        .flat_map(|plan| plan.accounts)
                        .filter(|account| {
                            crate::analytic::named(query.as_deref(), &account.code, &account.name)
                        })
                        .collect();
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "accounting.add_analytic_model",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An analytic model: shares for one ledger account, or for every line",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: crate::analytic::NewModel = read(input)?;
                    out(&crate::analytic::add_model(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.deferrals",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Lines spread over months, earliest first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let rows = crate::deferral::list(ctx.handle()).await?;
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "accounting.add_deferral",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Spread one income or expense line over months; each month is posted when it arrives",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: crate::deferral::NewDeferral = read(input)?;
                    out(&crate::deferral::add(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.recognize_deferrals",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post every deferral month that has arrived by a day and was not posted yet",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: crate::deferral::RecognizeAsk = read(input)?;
                    let run = crate::deferral::recognize(&ctx, input).await?;
                    let mut answer = out(&run)?;
                    if !run.waiting.is_empty() {
                        let items = run
                            .waiting
                            .iter()
                            .map(|w| format!("{} ({}) — {}", w.description, w.period, w.message))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        answer["said"] = serde_json::json!({"code":"accounting.deferrals_waiting","waits":true,"params":{"items":items}});
                    }
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "accounting.analytic_report",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Analytic minor units by account and period",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let query: crate::analytic::ReportQuery = if input.is_null() {
                        crate::analytic::ReportQuery::default()
                    } else {
                        read(input)?
                    };
                    let ledger = query.ledger;
                    let rows = crate::analytic::report(&ctx, query).await?;
                    Ok(serde_json::json!({ "ledger": ledger, "rows": rows }))
                })
            },
        },
    ]
}
