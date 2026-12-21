use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::model::{ApplyPaymentTerm, NewPaymentTerm};
use crate::{collections, grids, tax_engine, terms};

use super::support::{leading_to, out};

/// Which month, `YYYY-MM`; this one when left out.
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct OfMonth {
    #[serde(default)]
    month: Option<String>,
}

/// The tag report takes no arguments.
#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct TaxByTagQuery {}

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "invoice.save_payment_term",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Save a payment term: a name, optional early discount, and installments by percentage and days",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewPaymentTerm = read(input)?;
                    out(&terms::save(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.apply_payment_term",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Copy a payment term onto a draft and set the due day to the latest installment",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: ApplyPaymentTerm = read(input)?;
                    leading_to(&terms::apply(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.invoiced_month",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each salesperson's invoiced month against their target, with the commission",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let of: OfMonth = read(input)?;
                    out(&collections::invoiced_month(&ctx, of.month.as_deref()).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.tax_by_tag",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "VAT of issued invoices, summed by the declaration tag each line carries",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let _query: TaxByTagQuery = read(input)?;
                    out(&grids::by_tag(ctx.handle()).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.tax_policy",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Whether prices include tax, and whether rounding is per line or per document",
            personal: &[],
            handler: |ctx, _input| {
                Box::pin(async move {
                    out(&tax_engine::TaxPolicy::from(
                        tax_engine::policy(ctx.handle()).await?,
                    ))
                })
            },
        },
        ActionDef {
            name: "invoice.set_tax_policy",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Choose included or excluded prices, and rounding per line or per document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: tax_engine::PolicyChange = read(input)?;
                    out(&tax_engine::set_policy(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.add_tax_group",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a tax group a charge can name",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: tax_engine::NewTaxGroup = read(input)?;
                    out(&tax_engine::add_group(&ctx, input).await?)
                })
            },
        },
    ]
}
