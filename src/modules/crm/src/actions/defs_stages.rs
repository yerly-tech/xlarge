use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.stages",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The pipeline's stages in their order, archived ones last",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&pipeline::stages(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "crm.stage",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One stage of the pipeline",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&pipeline::stage(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "crm.open_stages",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The open stages, in their order, for a lead to be moved to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&pipeline::open_stages(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "crm.add_stage",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A stage after another, or last",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let stage: NewStage = read(input)?;
                    out(&pipeline::add_stage(ctx.handle(), stage).await?)
                })
            },
        },
        ActionDef {
            name: "crm.rename_stage",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: true,
            summary: "Rename a stage, at the version read",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let naming: Naming = read(input)?;
                    out(&pipeline::rename_stage(ctx.handle(), naming).await?)
                })
            },
        },
        ActionDef {
            name: "crm.archive_stage",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Archive a stage: it takes no new lead",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&pipeline::archive_stage(ctx.handle(), at, true).await?)
                })
            },
        },
        ActionDef {
            name: "crm.restore_stage",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Bring an archived stage back",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&pipeline::archive_stage(ctx.handle(), at, false).await?)
                })
            },
        },
        ActionDef {
            name: "crm.remove_stage",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take away a stage no lead was ever in; one with leads is archived instead",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    pipeline::remove_stage(ctx.handle(), at).await?;
                    Ok(serde_json::json!({ "removed": true }))
                })
            },
        },
        ActionDef {
            name: "crm.reasons",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The reasons a lead is lost, for a picker",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&pipeline::open_reasons(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "crm.add_reason",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A reason a lead is lost",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let reason: NewReason = read(input)?;
                    out(&pipeline::add_reason(ctx.handle(), reason).await?)
                })
            },
        },
        ActionDef {
            name: "crm.archive_reason",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Archive a reason: it is offered no more",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    pipeline::archive_reason(ctx.handle(), at).await?;
                    Ok(serde_json::json!({ "archived": true }))
                })
            },
        },
    ]
}
