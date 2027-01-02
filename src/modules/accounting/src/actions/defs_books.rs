use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "accounting.accounts",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of the chart of accounts by code; archived ones when asked",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: AccountFilter = read(input)?;
                    out(&ledger::accounts(ctx.handle(), page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.account",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One account of the chart by id or code",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    if input.get("id").is_none()
                        && let Some(code) = input["code"].as_str()
                    {
                        let account =
                            ledger::by_code(ctx.handle(), code).await?.ok_or_else(|| {
                                AppError::not_found("accounting.no_such_account").with("code", code)
                            })?;
                        return out(&account);
                    }
                    let at: ById = read(input)?;
                    out(&ledger::account(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.add_account",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An account added to the chart: its code, name and kind",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAccount = read(input)?;
                    let made = ledger::add_account(&ctx, input).await?;
                    leading_to(&made, "screen:accounting.account", &made.id.clone())
                })
            },
        },
        ActionDef {
            name: "accounting.load_chart",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Load the uniform chart: add every official account the workspace does not have; leave the rest",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: crate::chart::ChartRequest = if input.is_null() {
                        crate::chart::ChartRequest::default()
                    } else {
                        read(input)?
                    };
                    let key = crate::chart::resolve(asked.template.as_deref())?;
                    let loaded = crate::chart::load(ctx.handle(), key).await?;
                    let answer = out(&loaded)?;
                    Ok(if loaded.added == 0 {
                        xlarge_platform::registry::unchanged(answer)
                    } else {
                        answer
                    })
                })
            },
        },
        ActionDef {
            name: "accounting.update_account",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "An account's name changed, or the account archived or restored",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: AccountChange = read(input)?;
                    ctx.remember(&ledger::account(ctx.handle(), &change.id).await?);
                    out(&ledger::update_account(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.entries",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of journal entries, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let ask: ledger::EntryAsk = read(input)?;
                    let mut page =
                        out(
                            &ledger::entries_page_in_ledger(ctx.handle(), ask.page, ask.ledger)
                                .await?,
                        )?;
                    page["yearEndChoices"] =
                        out(&ledger::year_end_choices(ctx.handle(), ask.ledger).await?)?;
                    Ok(page)
                })
            },
        },
        ActionDef {
            name: "accounting.entry",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One journal entry with its lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let entry = ledger::entry(ctx.handle(), &at.id).await?;
                    let mut answer = out(&entry)?;
                    let needs_reason = entry.reversal_needs_reason();
                    answer["reversible"] =
                        out(&(needs_reason.is_ok() && entry.ensure_unreversed().is_ok()))?;
                    answer["needsReason"] = out(&needs_reason.unwrap_or(false))?;
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "accounting.add_entry",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A journal entry written by hand: balanced, whole, never changed afterwards",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewEntry = read(input)?;
                    let made = ledger::add_entry(&ctx, input).await?;
                    leading_to(&made, "screen:accounting.entry", &made.id.clone())
                })
            },
        },
        ActionDef {
            name: "accounting.add_simple_entry",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A journal entry of two lines: one account debited, one credited, by one amount",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SimpleEntry = read(input)?;
                    let typed = serde_json::json!({
                        "debitAccount": input.debit_account,
                        "creditAccount": input.credit_account,
                        "amount": input.amount,
                        "partner": input.partner,
                    });
                    let ordinary = input.year_end.as_deref() == Some("ordinary");
                    let made = ledger::add_simple_entry(&ctx, input).await?;
                    let mut answer =
                        leading_to(&made, "screen:accounting.entry", &made.id.clone())?;
                    // Ordinary entries have no stored mark. Keep the explicit form choice.
                    if ordinary && made.year_end.is_none() {
                        answer["yearEnd"] = serde_json::json!("ordinary");
                    }
                    // What was typed comes back under its own names, beside
                    // the entry it made.
                    for (key, value) in typed.as_object().into_iter().flatten() {
                        answer[key.as_str()] = value.clone();
                    }
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "accounting.hold_entry",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Hold two lines until a future day; the daily job posts them then and numbers the entry",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: SimpleEntry = read(input)?;
                    out(&crate::autopost::hold_simple(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.autopost",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post drafts, invoices and vendor bills whose day has arrived and that opted in",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let ran = crate::autopost::run(&ctx).await?;
                    let answer = out(&ran)?;
                    Ok(if ran.drafts == 0 && ran.invoices == 0 && ran.bills == 0 {
                        xlarge_platform::registry::unchanged(answer)
                    } else {
                        answer
                    })
                })
            },
        },
        ActionDef {
            name: "accounting.adjust",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A balanced adjustment to one ledger of a base entry, with a reason and a retry key",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewAdjustment = read(input)?;
                    ctx.remember(&ledger::entry(ctx.handle(), &input.id).await?);
                    out(&ledger::adjust(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "accounting.reverse",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "An entry reversed: every line mirrored in an open month, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Reversing = read(input)?;
                    let reason = input.reason.clone();
                    let made = ledger::reverse(&ctx, input).await?;
                    let mut answer =
                        leading_to(&made, "screen:accounting.entry", &made.id.clone())?;
                    answer["reason"] = serde_json::json!(reason);
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "accounting.profiles",
            permission: "accounting.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Which accounts each kind of document moves when it is posted",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    // One row a line, so a screen shows every account a
                    // profile moves.
                    let rows: Vec<serde_json::Value> = crate::posting::profiles(ctx.handle())
                        .await?
                        .into_iter()
                        .flat_map(|profile| {
                            profile.lines.into_iter().map(move |line| {
                                serde_json::json!({
                                    "id": format!("{}#{}", profile.id, line.position),
                                    "profile": profile.id,
                                    "position": line.position,
                                    "side": line.side,
                                    "amount": line.amount,
                                    "account": line.account,
                                    "partner": line.partner,
                                })
                            })
                        })
                        .collect();
                    Ok(serde_json::json!({ "rows": rows }))
                })
            },
        },
        ActionDef {
            name: "accounting.update_profile",
            permission: "accounting.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "One line of a posting profile sent to another account, from then on",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: crate::posting::ProfileChange = read(input)?;
                    let typed = serde_json::json!({ "position": change.position, "account": change.account });
                    ctx.remember(&crate::posting::profile(ctx.handle(), &change.id).await?);
                    let mut answer = out(&crate::posting::update_profile(&ctx, change).await?)?;
                    answer["position"] = typed["position"].clone();
                    answer["account"] = typed["account"].clone();
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "accounting.post",
            permission: "accounting.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Post every issued invoice, payment and return not yet posted, once; reverse what was undone",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    let ran = crate::posting::run(&ctx).await?;
                    let answer = out(&ran)?;
                    // A run that wrote nothing is no change in the chain.
                    Ok(if ran.posted == 0 && ran.reversed == 0 {
                        xlarge_platform::registry::unchanged(answer)
                    } else {
                        answer
                    })
                })
            },
        },
    ]
}
