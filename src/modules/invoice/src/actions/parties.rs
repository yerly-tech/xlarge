use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::identity;
use crate::model::{ById, IdentityChange, PartnerFiscalChange};

use super::support::out;

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "invoice.identity",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The workspace's fiscal identity, as its invoices print it",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move { out(&identity::get(ctx.handle()).await?) })
            },
        },
        ActionDef {
            name: "invoice.set_identity",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change the workspace's fiscal identity",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: IdentityChange = read(input)?;
                    out(&identity::set(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.partner_fiscal",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What invoice keeps on a partner: e-invoice user, tax office, country",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let partner = identity::partner_fiscal(ctx.handle(), &at.id).await?;
                    let positions = crate::fiscal::positions(ctx.handle()).await?;
                    let mut shown = out(&partner)?;
                    shown["positionName"] = out(&positions
                        .iter()
                        .find(|p| Some(&p.id) == partner.fiscal_position.as_ref())
                        .map(|p| &p.name))?;
                    shown["positions"] = positions
                        .into_iter()
                        .filter(|p| crate::fiscal::available(p.archived))
                        .map(|p| serde_json::json!({"id":p.id, "name":p.name}))
                        .collect();
                    Ok(shown)
                })
            },
        },
        ActionDef {
            name: "invoice.set_partner_fiscal",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Change whether a partner is an e-invoice user, its tax office or country",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: PartnerFiscalChange = read(input)?;
                    // Here, not in set_partner_fiscal: a load calls that for
                    // every row, and the first value remembered is kept.
                    ctx.remember(&identity::partner_fiscal(ctx.handle(), &change.id).await?);
                    out(&identity::set_partner_fiscal(&ctx, change).await?)
                })
            },
        },
    ]
}
