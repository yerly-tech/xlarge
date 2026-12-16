//! What this module publishes (spec 020): invoices, their lines, issuing and
//! cancelling, the printed page and the UBL-TR file, the workspace's fiscal
//! identity and what invoice keeps on a partner.

use serde::{Deserialize, Serialize};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::Page;
use xlarge_platform::registry::{ActionDef, ActionKind, SubjectDef};
use xlarge_platform::wire::read;

use crate::model::{
    ApplyPaymentTerm, At, Autopost, ById, FromOrder, IdentityChange, InvoiceChange, InvoiceFilter,
    Issuing, NewInvoice, NewLine, NewPaymentTerm, PartnerFiscalChange, ReceivableFilter,
};
use crate::{
    collections, files, fiscal, grids, identity, invoices, mailing, notes, rounding, tags,
    tax_engine, terms, ubl,
};

fn out<T: Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|_| AppError::internal("action.bad_output"))
}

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
    let seller = identity::get(handle).await?;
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
    let seller = identity::get(handle).await?;
    let pdf = files::facturx_pdf(handle, &invoice, &seller).await?;
    Ok(serde_json::json!({
        "pdf": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, pdf),
        "filename": format!("{number}-factur-x.pdf"),
    }))
}

/// An answer that leads the client to the invoice's own screen next.
fn leading_to(invoice: &crate::model::Invoice) -> Result<serde_json::Value> {
    let mut answer = out(invoice)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:invoice.invoice",
        "about": { "id": invoice.row.id },
    });
    Ok(answer)
}

/// What each of this module's writes is about, for the chain (spec 008).
pub const SUBJECTS: &[SubjectDef] = &[
    SubjectDef {
        action: "invoice.create",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.from_order",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.update",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.remove_line",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.issue",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.set_autopost",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.cancel",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.set_partner_fiscal",
        kind: "partner",
        id: "id",
    },
    SubjectDef {
        action: "invoice.save_fiscal_position",
        kind: "fiscal_position",
        id: "id",
    },
    SubjectDef {
        action: "invoice.map_fiscal_tax",
        kind: "fiscal_position",
        id: "id",
    },
    SubjectDef {
        action: "invoice.map_fiscal_account",
        kind: "fiscal_position",
        id: "id",
    },
    // What was paid and returned is in the invoice's own history (spec 026).
    SubjectDef {
        action: "invoice.record_payment",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.void_payment",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.start_return",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.add_return_line",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.void_return",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.credit_note",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.debit_note",
        kind: "invoice",
        id: "invoice",
    },
    SubjectDef {
        action: "invoice.set_incoterm",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.apply_payment_term",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.save_payment_term",
        kind: "payment_term",
        id: "id",
    },
    SubjectDef {
        action: "invoice.send",
        kind: "invoice",
        id: "id",
    },
    SubjectDef {
        action: "invoice.set_product_letter",
        kind: "product",
        id: "product",
    },
    SubjectDef {
        action: "invoice.set_tax_policy",
        kind: "invoice_tax_policy",
        id: "rounding",
    },
    SubjectDef {
        action: "invoice.add_tax_group",
        kind: "invoice_tax_group",
        id: "id",
    },
];

/// A return opens its own screen next, where its lines are added.
fn leading_to_return(found: &crate::model::Return) -> Result<serde_json::Value> {
    let mut answer = out(found)?;
    answer["next"] = serde_json::json!({
        "screen": "screen:invoice.return",
        "about": { "id": found.row.id },
    });
    Ok(answer)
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

pub fn definitions() -> Vec<ActionDef> {
    let mut actions = vec![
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
                    let seller = identity::get(ctx.handle()).await?;
                    Ok(serde_json::json!({
                        "rows": invoice.lines,
                        "printed": {
                            "xml": ubl::file(ctx.handle(), &invoice, &seller).await?,
                            "filename": format!("{number}.xml"),
                        },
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
                    out(&identity::partner_fiscal(ctx.handle(), &at.id).await?)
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
        ActionDef {
            name: "invoice.fiscal_positions",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "Fiscal positions: a country or a partner, and the export one",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let page: Page = read(input)?;
                    out(&fiscal::list(ctx.handle(), &page).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.fiscal_position",
            permission: "invoice.read",
            kind: ActionKind::Read,
            confirm: false,
            script_safe: true,
            summary: "One fiscal position, with the taxes and accounts it maps",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let at: ById = read(input)?;
                    out(&fiscal::get(ctx.handle(), &at.id).await?)
                })
            },
        },
        ActionDef {
            name: "invoice.save_fiscal_position",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Add or change a fiscal position: its name, country or export mark",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: fiscal::PositionInput = read(input)?;
                    let saved = fiscal::save(ctx.handle(), input).await?;
                    let mut answer = out(&saved)?;
                    answer["next"] = serde_json::json!({
                        "screen": "screen:invoice.fiscal_position",
                        "about": { "id": saved.id },
                    });
                    Ok(answer)
                })
            },
        },
        ActionDef {
            name: "invoice.map_fiscal_tax",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Map one selling rate to another on a fiscal position, with an exemption",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    // The position screen sends the record it is about as `id`.
                    // A caller that already names `position` is unchanged.
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Asked {
                        #[serde(default)]
                        position: Option<String>,
                        #[serde(default)]
                        id: Option<String>,
                        #[serde(default)]
                        from_code: String,
                        #[serde(default)]
                        to_code: String,
                        #[serde(default, deserialize_with = "xlarge_platform::wire::mentioned")]
                        exemption_code: Option<Option<String>>,
                    }
                    let asked: Asked = read(input)?;
                    let position = asked
                        .position
                        .or(asked.id)
                        .map(|text| text.trim().to_string())
                        .filter(|text| !text.is_empty())
                        .ok_or_else(|| AppError::new("field.required").on_field("position"))?;
                    out(&fiscal::map_tax(
                        ctx.handle(),
                        fiscal::TaxMapInput {
                            position,
                            from_code: asked.from_code,
                            to_code: asked.to_code,
                            exemption_code: asked.exemption_code,
                        },
                    )
                    .await?)
                })
            },
        },
        ActionDef {
            name: "invoice.map_fiscal_account",
            permission: "invoice.admin",
            kind: ActionKind::Write,
            confirm: false,
            script_safe: false,
            summary: "Map one ledger account to another on a fiscal position",
            personal: &[],
            handler: |ctx, input| {
                Box::pin(async move {
                    let input: fiscal::AccountMapInput = read(input)?;
                    out(&fiscal::map_account(ctx.handle(), input).await?)
                })
            },
        },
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
    ];
    actions.extend(crate::margins::definitions());
    actions.extend(crate::letters::definitions());
    actions
}
