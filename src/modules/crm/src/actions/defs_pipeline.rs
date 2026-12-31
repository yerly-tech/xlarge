use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.pipeline",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The pipeline's figures: by stage, by month, and why leads were lost",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&pipeline::pipeline(&ctx).await?) }),
        },
        ActionDef {
            name: "crm.form",
            permission: "crm.admin",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The website's form as the owner set it",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&pipeline::form(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "crm.set_form",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Switch the website's form on or off, its sentence and what it asks",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: FormChange = read(input)?;
                    out(&pipeline::set_form(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "crm.people",
            permission: "crm.write",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The people who may own a lead or an activity: those of its company",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input.clone())?;
                    out(&pipeline::people(ctx.handle(), &page, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "crm.partner_leads",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A partner's leads, for the partner's screen",
            personal: PERSONAL,
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    pipeline::of_partner(ctx.handle(), &at.id).await
                })
            },
        },
        ActionDef {
            name: "crm.pipelines",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The pipelines, Sales first",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&deals::pipelines(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "crm.add_pipeline",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Another pipeline, with none of Sales' stages",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let pipeline: NewPipeline = read(input)?;
                    out(&deals::add_pipeline(ctx.handle(), pipeline).await?)
                })
            },
        },
    ]
}
