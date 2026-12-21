use xlarge_platform::error::Result;
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::model::{Autopost, ById, ReceivableFilter};
use crate::{collections, invoices, mailing, notes, rounding, tags};

use super::support::out;

/// A return opens its own screen next, where its lines are added.
fn leading_to_return(found: &crate::model::Return) -> Result<serde_json::Value> {
    let mut answer = out(found)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:invoice.return",
        "about": { "id": found.row.id },
    });
    Ok(answer)
}

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        // ─────────── spec 026: payments, returns, what is owed ───────────
        ActionDef {
            name: "invoice.record_payment",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Money received against an issued invoice, never more than is open",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&collections::record_payment(&ctx, read(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "invoice.payment",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "One payment, and whether it still counts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&collections::payment(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.void_payment",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A payment that was a mistake stops counting, with a reason; it is never deleted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&collections::void_payment(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "invoice.start_return",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Goods a customer returned against an issued invoice, with the document that carries them",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    leading_to_return(&collections::start_return(&ctx, read(input)?).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.return",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One return, its lines, and what may still come back of each invoice line",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&collections::get_return(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.add_return_line",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "An invoice line, or part of it, on a return: never more than was invoiced",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { out(&collections::add_return_line(&ctx, read(input)?).await?) },
                )
            },
        },
        ActionDef {
            name: "invoice.void_return",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "A return that was a mistake stops counting, with a reason; it is never deleted",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&collections::void_return(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "invoice.return_sheet",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "The workspace's own return document as a printed page",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    collections::return_sheet(ctx.handle(), &at.id).await
                })
            },
        },
        ActionDef {
            name: "invoice.receivables",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The issued invoices still open, or every one, with what was paid and returned",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: ReceivableFilter = read(input.clone())?;
                    let page: Page = read(input)?;
                    out(&collections::receivables_page(&ctx, filter, page).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.credits",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "What the workspace owes its customers: returns past what was open",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&collections::credits(&ctx).await?) }),
        },
        ActionDef {
            name: "invoice.aging",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Each customer's open amount by how long past due, and their credit",
            personal: &[],
            handler: |ctx, _input| Box::pin(async move { out(&collections::aging(&ctx).await?) }),
        },
        ActionDef {
            name: "invoice.credit_note",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A price or discount credit note against an issued sale: amounts, never quantities",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&notes::credit_note(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "invoice.debit_note",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A price debit note against an issued sale: a price difference or late interest, as amounts",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&notes::debit_note(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "invoice.rewrite_tax_tags",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "From a chosen day, replace one declaration tag already stored on issued lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&tags::rewrite(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "invoice.set_rounding",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Turn cash rounding on or off: a step, and the account the difference posts to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&rounding::set(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "invoice.set_incoterm",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Set or clear an Incoterms 2020 code on a draft",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { out(&rounding::set_incoterm(&ctx, read(input)?).await?) })
            },
        },
        ActionDef {
            name: "invoice.set_autopost",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Post a draft on a chosen future day, or leave it for a person to issue",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Autopost = read(input)?;
                    ctx.remember(&invoices::get(ctx.handle(), &input.id).await?);
                    out(&invoices::set_autopost(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.send",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "E-mail an issued invoice, with its PDF and its UBL file",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&mailing::send(&ctx, &at.id).await?)
                })
            },
        },
    ]
}
