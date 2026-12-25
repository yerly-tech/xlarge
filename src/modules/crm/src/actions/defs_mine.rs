use super::*;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "crm.mine",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Ask the lead-data provider for companies by country, sector, size and role, and write each new one as a lead",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filters: crate::mine::Filters = read(input)?;
                    out(&crate::mine::run(&ctx, filters).await?)
                })
            },
        },
        ActionDef {
            name: "crm.reveal",
            permission: "crm.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The website reveal switch and its rules",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&crate::reveal::settings(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "crm.set_reveal",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Turn the website reveal channel on or off",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: crate::reveal::Change = read(input)?;
                    out(&crate::reveal::save(ctx.handle(), change).await?)
                })
            },
        },
        ActionDef {
            name: "crm.add_reveal_rule",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a country-and-page rule for revealing a website visitor's company",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let rule: crate::reveal::NewRule = read(input)?;
                    out(&crate::reveal::add_rule(ctx.handle(), rule).await?)
                })
            },
        },
        ActionDef {
            name: "crm.archive_reveal_rule",
            permission: "crm.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Switch off one website reveal rule",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: crate::reveal::At = read(input)?;
                    out(&crate::reveal::archive_rule(ctx.handle(), at).await?)
                })
            },
        },
        ActionDef {
            name: "crm.reveal_visitor",
            permission: "crm.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Look a website visitor's address up once and write the company as a lead when a rule allows it",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let asking: crate::reveal::Asking = read(input)?;
                    out(&crate::reveal::ask(&ctx, asking).await?)
                })
            },
        },
    ]
}
