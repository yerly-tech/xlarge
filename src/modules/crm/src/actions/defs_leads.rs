use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.leads",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The leads, newest first, by state, stage and priority",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    let filter: LeadFilter = read(input)?;
                    out(&pipeline::leads(&ctx, page, filter).await?)
                })
            },
        },
        ActionDef {
            name: "crm.lead",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One lead, its activities and what may be done with it",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let card = pipeline::lead(&ctx, &at.id).await?;
                    with_unfinished(&card, &card.activities)
                })
            },
        },
        ActionDef {
            name: "crm.create",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "A lead, active, in the pipeline's first stage unless another is named",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let lead: NewLead = read(input)?;
                    Ok(to_the_lead(out(&pipeline::create(&ctx, lead).await?)?))
                })
            },
        },
        ActionDef {
            name: "crm.update",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Change what a lead's card says, at the version read",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: LeadChange = read(input)?;
                    ctx.remember(&pipeline::lead_row(ctx.handle(), &change.id).await?);
                    out(&pipeline::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "crm.move",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Move an active lead into another stage",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let moving: Moving = read(input)?;
                    ctx.remember(&pipeline::lead_row(ctx.handle(), &moving.id).await?);
                    out(&pipeline::move_to(&ctx, moving).await?)
                })
            },
        },
        ActionDef {
            name: "crm.win",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark an active lead won",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let winning: Winning = read(input)?;
                    ctx.remember(&pipeline::lead_row(ctx.handle(), &winning.id).await?);
                    out(&pipeline::win(&ctx, winning).await?)
                })
            },
        },
        ActionDef {
            name: "crm.lose",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark an active lead lost, with one of the reasons or words of its own",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let losing: Losing = read(input)?;
                    ctx.remember(&pipeline::lead_row(ctx.handle(), &losing.id).await?);
                    out(&pipeline::lose(&ctx, losing).await?)
                })
            },
        },
        ActionDef {
            name: "crm.reopen",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Put a won or lost lead back to active, in the stage it was in",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&pipeline::lead_row(ctx.handle(), &at.id).await?);
                    out(&pipeline::reopen(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "crm.make_partner",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Make a partner from a won lead's company or contact, its address and phone",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    ctx.remember(&pipeline::lead_row(ctx.handle(), &at.id).await?);
                    out(&pipeline::make_partner(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "crm.quote",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A quote draft for a won lead's partner, opened",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    let quote = pipeline::quote(&ctx, at).await?;
                    Ok(serde_json::json!({
                        "id": quote,
                        "next": { "screen": "screen:sales.quote", "about": { "id": quote } },
                    }))
                })
            },
        },
        ActionDef {
            name: "crm.add_activity",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A call, a meeting, an e-mail, a note or a to-do on a lead",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let activity: NewActivity = read(input)?;
                    out(&pipeline::add_activity(&ctx, activity).await?)
                })
            },
        },
        ActionDef {
            name: "crm.done_activity",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Mark an activity done",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at = selected_activity(input)?;
                    out(&pipeline::done_activity(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "crm.merge",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Join two leads into the older one. The other stays, marked as merged, and is not deleted",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let pair: MergePair = read(input)?;
                    Ok(to_the_lead(out(&merge::merge(&ctx, pair).await?)?))
                })
            },
        },
        ActionDef {
            name: "crm.tag",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Put a tag on a lead. The same name again changes nothing",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let tag: NewTag = read(input)?;
                    out(&merge::tag(&ctx, tag).await?)
                })
            },
        },
        ActionDef {
            name: "crm.activities_due",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Tell each person of the activities due today, once: the morning's run",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    Ok(serde_json::json!({ "told": pipeline::due_today(&ctx).await? }))
                })
            },
        },
    ]
}
