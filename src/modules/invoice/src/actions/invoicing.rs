use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind};
use xlarge_platform::wire::read;

use crate::model::{
    At, ById, FromOrder, InvoiceChange, InvoiceFilter, Issuing, NewInvoice, NewLine,
};
use crate::{files, identity, invoices, ubl};

use super::support::{leading_to, out};

/// One of the files beside UBL-TR. A draft has no number, so it has no file.
async fn xml_file(
    handle: &xlarge_platform::db::Handle,
    input: serde_json::Value,
    kind: files::Kind,
) -> Result<serde_json::Value> {
    let at: ById = read(input)?;
    let invoice = invoices::get(handle, &at.id).await?;
    let Some(number) = invoice.row.number.clone() else {
        return Err(AppError::new("invoice.not_issued").on_field("state"));
    };
    let seller = identity::of_invoice(handle, &invoice.row.id).await?;
    Ok(serde_json::json!({
        "rows": invoice.lines,
        "printed": {
            "xml": files::written(handle, &invoice, &seller, kind).await?,
            "filename": files::filename(&number, kind),
        },
    }))
}

/// The Factur-X PDF. The export route redraws a page, so the PDF travels
/// as base64 on this action; the CII file is `invoice.facturx`.
async fn facturx_pdf(
    handle: &xlarge_platform::db::Handle,
    input: serde_json::Value,
) -> Result<serde_json::Value> {
    let at: ById = read(input)?;
    let invoice = invoices::get(handle, &at.id).await?;
    let Some(number) = invoice.row.number.clone() else {
        return Err(AppError::new("invoice.not_issued").on_field("state"));
    };
    let seller = identity::of_invoice(handle, &invoice.row.id).await?;
    let pdf = files::facturx_pdf(handle, &invoice, &seller).await?;
    Ok(serde_json::json!({
        "pdf": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, pdf),
        "filename": format!("{number}-factur-x.pdf"),
    }))
}

/// The partner a YerlyBot open bound for this person, or nothing.
///
/// A `partner` field on the posted action is not read. The filter exists
/// only when the open token resolves for this person and this screen
/// (spec 150).
fn partner_open(ctx: &xlarge_platform::context::Ctx, input: &serde_json::Value) -> Option<String> {
    let token = input.get("open").and_then(serde_json::Value::as_str)?;
    xlarge_platform::agents::open::bound(token, ctx.actor(), "invoice.invoices", "partner")
        .map(|(id, _)| id)
}

pub(super) fn definitions() -> Vec<ActionDef> {
    vec![
        ActionDef {
            name: "invoice.invoices",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "A page of invoices, newest first, by state",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let filter: InvoiceFilter = read(input.clone())?;
                    let page: Page = read(input.clone())?;
                    let partner = partner_open(&ctx, &input);
                    out(&invoices::list(ctx.handle(), page, filter, partner.as_deref()).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.orders_to_invoice",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The confirmed sales orders not yet invoiced, newest first",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&invoices::orders_to_invoice(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.invoice",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One invoice, its lines and what they come to",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    invoices::presented(ctx.handle(), &at.id).await
                })
            },
        },
        ActionDef {
            name: "invoice.create",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            // An invoice is money (spec 211 §3): gated, so never a script's.
            script_safe: false,
            summary: "A new draft invoice for a customer",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewInvoice = read(input)?;
                    leading_to(&invoices::create(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.from_order",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "A draft invoice from a confirmed sales order, once",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let from: FromOrder = read(input)?;
                    leading_to(&invoices::from_order(&ctx, &from.sales_order).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.update",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            // An invoice is money (spec 211 §3): gated, so never a script's.
            script_safe: false,
            summary: "Change a draft invoice's customer, currency, payment terms or note",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let change: InvoiceChange = read(input)?;
                    ctx.remember(&invoices::get(ctx.handle(), &change.id).await?);
                    out(&invoices::update(&ctx, change).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.add_line",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add a line to a draft invoice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: NewLine = read(input)?;
                    out(&invoices::add_line(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.remove_line",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Take a line off a draft invoice",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&invoices::remove_line(&ctx, &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.delete_draft",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Throw a draft invoice away with its lines",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    invoices::delete_draft(&ctx, at).await?;
                    Ok(serde_json::json!({ "deleted": true }))
                })
            },
        },
        ActionDef {
            name: "invoice.issue",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Issue a draft invoice: its profile, its number, and it changes no more",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: Issuing = read(input)?;
                    out(&invoices::issue(&ctx, input).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.cancel",
            permission: "invoice.write",
            kind: ActionKind::Write,
            confirm: true,
            script_safe: false,
            summary: "Cancel an issued invoice before it is sent; it keeps its number",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: At = read(input)?;
                    out(&invoices::cancel(&ctx, at).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.sheet",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An invoice as a printed document",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input.clone())?;
                    let language = input.get("language").and_then(|language| language.as_str());
                    invoices::sheet(ctx.handle(), &at.id, language).await
                })
            },
        },
        ActionDef {
            name: "invoice.ubl",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An issued invoice as its UBL-TR 1.2 file",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    let invoice = invoices::get(ctx.handle(), &at.id).await?;
                    let Some(number) = invoice.row.number.clone() else {
                        return Err(AppError::new("invoice.not_issued").on_field("state"));
                    };
                    let seller = identity::of_invoice(ctx.handle(), &invoice.row.id).await?;
                    let xml = ubl::file(ctx.handle(), &invoice, &seller).await?;
                    let missing = crate::needs::lacks(&invoice, &seller, &xml);
                    Ok(serde_json::json!({
                        "rows": invoice.lines,
                        "state": crate::needs::state_of(&missing),
                        "missing": missing,
                        "printed": { "xml": xml, "filename": format!("{number}.xml") },
                    }))
                })
            },
        },
        ActionDef {
            name: "invoice.peppol",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An issued invoice as Peppol BIS Billing 3.0",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { xml_file(ctx.handle(), input, files::Kind::Peppol).await })
            },
        },
        ActionDef {
            name: "invoice.cii",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An issued invoice as UN/CEFACT CII D16B",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { xml_file(ctx.handle(), input, files::Kind::Cii).await })
            },
        },
        ActionDef {
            name: "invoice.xrechnung_ubl",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An issued invoice as XRechnung 3.0 UBL",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { xml_file(ctx.handle(), input, files::Kind::XrechnungUbl).await },
                )
            },
        },
        ActionDef {
            name: "invoice.xrechnung_cii",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An issued invoice as XRechnung 3.0 CII",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(
                    async move { xml_file(ctx.handle(), input, files::Kind::XrechnungCii).await },
                )
            },
        },
        ActionDef {
            name: "invoice.facturx",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An issued invoice as Factur-X CII (EN 16931)",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move { xml_file(ctx.handle(), input, files::Kind::FacturX).await })
            },
        },
        ActionDef {
            name: "invoice.facturx_pdf",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: false,
            summary: "An issued invoice as a Factur-X PDF/A-3 with factur-x.xml attached",
            personal: &[],
            handler: |ctx, input| Box::pin(async move { facturx_pdf(ctx.handle(), input).await }),
        },
        ActionDef {
            name: "invoice.withholding_codes",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "The withholding codes. The table ships empty until a dated list is copied in",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&invoices::withholding_codes(ctx.handle(), &page).await?)
                })
            },
        },
    ]
}
