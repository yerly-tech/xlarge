use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.deals",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The deals, newest first; active unless won or lost is asked",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: DealFilter = read(input)?;
                    out(&deals::deals(&ctx, page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "crm.schedule_meeting",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Plan a meeting from a deal: its title, its time and who attends",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let mut asked: crate::meetings::NewDealMeeting = read(input)?;
                    // The deal must be this workspace's; its own row answers.
                    let deal = deals::deal_row(ctx.handle(), &asked.deal).await?;
                    asked.deal = crate::meetings::reference(&deal.id);
                    out(&crate::meetings::schedule(&ctx, asked).await?)
                })
            },
        },
        ActionDef {
            name: "crm.deal",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One deal and the to-dos written on it",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let card = deals::deal(&ctx, &at.id).await?;
                    with_unfinished(&card, &card.activities)
                })
            },
        },
        ActionDef {
            name: "crm.open_deal",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A deal for a customer the workspace already has, with no lead",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let deal: NewDeal = read(input)?;
                    let row = deals::open_deal(&ctx, deal).await?;
                    let mut answer = out(&row)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:crm.deal",
                        "about": { "id": row.id }
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "crm.move_deal",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move a deal to another stage of its own pipeline",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let moving: MovingDeal = read(input)?;
                    out(&deals::move_deal(&ctx, moving).await?)
                })
            },
        },
        ActionDef {
            name: "crm.win_deal",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark an active deal won; its stage stays",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&deals::shown_row(&ctx, &at.id).await?);
                    out(&deals::win_deal(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "crm.lose_deal",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark an active deal lost, with one of the reasons and an optional note",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let losing: Losing = read(input)?;
                    ctx.remember(&deals::shown_row(&ctx, &losing.id).await?);
                    out(&deals::lose_deal(&ctx, losing).await?)
                })
            },
        },
        ActionDef {
            name: "crm.reopen_deal",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a won or lost deal back to active, in the stage it was in",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&deals::shown_row(&ctx, &at.id).await?);
                    out(&deals::reopen_deal(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "crm.open_deal_stages",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The open stages of one deal's pipeline",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&deals::open_deal_stages(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "crm.figures",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Active deals by pipeline and stage, and won and lost apart",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&deals::figures(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "crm.set_stage_robot",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "How many days a deal may sit in a stage, and the one action then",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let robot: StageRobot = read(input)?;
                    out(&deals::set_stage_robot(ctx.handle(), robot).await?)
                })
            },
        },
        ActionDef {
            name: "crm.stage_robot",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "The night's run: one action per overdue deal, then quiet",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    Ok(serde_json::json!({ "acted": deals::stage_robot(&ctx).await? }))
                })
            },
        },
        ActionDef {
            name: "crm.robot_remind",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Tell the deal's salesperson, once for this stay",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: DealRef = read(input)?;
                    deals::robot_remind(&ctx, asked).await?;
                    Ok(serde_json::json!({ "reminded": true }))
                })
            },
        },
        ActionDef {
            name: "crm.robot_todo",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A to-do on the deal, due today, for its salesperson",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: DealRef = read(input)?;
                    deals::robot_todo(&ctx, asked).await?;
                    Ok(serde_json::json!({ "written": true }))
                })
            },
        },
        ActionDef {
            name: "crm.robot_quote",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A quote draft for the deal's customer, left unsent",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asked: DealRef = read(input)?;
                    deals::robot_quote(&ctx, asked).await?;
                    Ok(serde_json::json!({ "drafted": true }))
                })
            },
        },
    ]
}
