use serde_json::Value;

use xlarge_module_accounting::published::OpeningLine;
use xlarge_module_accounting::published::add_account;
use xlarge_module_accounting::published::{Once, add_entry_once, posted_under};
use xlarge_module_invoice::published::bring as bring_invoice;
use xlarge_module_invoice::published::mark_e_invoice;
use xlarge_module_invoice::published::{BroughtInvoice, BroughtLine};
use xlarge_module_partners::published::Brought as BroughtPartner;
use xlarge_module_partners::published::bring as bring_partner;
use xlarge_module_products::published::Brought as BroughtProduct;
use xlarge_module_products::published::bring as bring_product;
use xlarge_platform::context::Ctx;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention};

use crate::plan::{
    self, AccountDraft, InvoiceDraft, PartnerDraft, PdfDraft, ProductDraft, Row, Unmapped,
};

use super::Report;
use super::screen::{link, store_row};

pub(super) async fn apply(ctx: &Ctx, role: &str, part: plan::Part) -> Result<Vec<Row>> {
    match role {
        "accounts" => apply_accounts(ctx, part).await,
        "partners" => apply_partners(ctx, part).await,
        "products" => apply_products(ctx, part).await,
        "invoices" => apply_invoices(ctx, part).await,
        "pdfs" => apply_pdfs(ctx, part).await,
        "opening" => apply_opening(ctx, part).await,
        _ => Err(AppError::internal("action.bad_output")),
    }
}

async fn apply_accounts(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    for (code, side) in &part.sides {
        if plan::linked(ctx.handle(), "account_side", code)
            .await?
            .is_none()
        {
            link(ctx, "account_side", code, side, side).await?;
        }
    }
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let draft = account_draft(&part.accounts, &row.external_id)?;
            let code = draft.code.clone();
            let name = draft.name.clone();
            let kind = draft.kind.clone();
            let fingerprint = draft.fingerprint.clone();
            match add_account(ctx, &code, &name, &kind).await {
                Ok(id) => link(ctx, "account", &code, &id, &fingerprint).await?,
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn account_draft<'a>(drafts: &'a [AccountDraft], code: &str) -> Result<&'a AccountDraft> {
    drafts
        .iter()
        .find(|draft| draft.code == code)
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

async fn apply_partners(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let (brought, fingerprint, e_invoice) =
                partner_brought(&part.partners, &row.external_id)?;
            let external_id = row.external_id.clone();
            match bring_partner(ctx.handle(), brought).await {
                Ok(id) => {
                    if let Some(flag) = e_invoice
                        && let Err(err) = mark_e_invoice(ctx, &id, flag).await
                    {
                        refuse_row(&mut row, err);
                        out.push(settled(ctx, row).await?);
                        continue;
                    }
                    link(ctx, "partner", &external_id, &id, &fingerprint).await?;
                }
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn partner_brought(
    drafts: &[PartnerDraft],
    external_id: &str,
) -> Result<(BroughtPartner, String, Option<bool>)> {
    let draft = drafts
        .iter()
        .find(|draft| draft.external_id == external_id)
        .ok_or_else(|| AppError::internal("action.bad_output"))?;
    Ok((
        BroughtPartner {
            name: draft.name.clone(),
            kind: draft.kind.clone(),
            tax_number: draft.tax_number.clone(),
            email: draft.email.clone(),
            phone: draft.phone.clone(),
            address: draft.address.clone(),
            city: draft.city.clone(),
        },
        draft.fingerprint.clone(),
        draft.e_invoice,
    ))
}

async fn apply_products(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let (brought, fingerprint) = product_brought(&part.products, &row.external_id)?;
            let external_id = row.external_id.clone();
            match bring_product(ctx.handle(), brought).await {
                Ok(id) => link(ctx, "product", &external_id, &id, &fingerprint).await?,
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn product_brought(drafts: &[ProductDraft], external_id: &str) -> Result<(BroughtProduct, String)> {
    let draft = drafts
        .iter()
        .find(|draft| draft.external_id == external_id)
        .ok_or_else(|| AppError::internal("action.bad_output"))?;
    Ok((
        BroughtProduct {
            sku: draft.sku.clone(),
            name: draft.name.clone(),
            barcode: draft.barcode.clone(),
            customs_code: draft.customs_code.clone(),
            kind: draft.kind.clone(),
            unit: draft.unit.clone(),
        },
        draft.fingerprint.clone(),
    ))
}

async fn apply_invoices(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let draft = invoice_draft(&part.invoices, &row.external_id)?;
            let external_id = draft.external_id.clone();
            let fingerprint = draft.fingerprint.clone();
            let Some(partner) = plan::linked(ctx.handle(), "partner", &draft.partner).await? else {
                refuse_row(
                    &mut row,
                    AppError::new("erp_import.missing_partner").on_field("partner"),
                );
                out.push(settled(ctx, row).await?);
                continue;
            };
            match bring_invoice(ctx, brought_invoice(draft, partner)).await {
                Ok(id) => link(ctx, "invoice", &external_id, &id, &fingerprint).await?,
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

fn invoice_draft(drafts: &[InvoiceDraft], external_id: &str) -> Result<InvoiceDraft> {
    drafts
        .iter()
        .find(|draft| draft.external_id == external_id)
        .cloned()
        .ok_or_else(|| AppError::internal("action.bad_output"))
}

fn brought_invoice(draft: InvoiceDraft, partner: String) -> BroughtInvoice {
    BroughtInvoice {
        partner,
        number: draft.number,
        currency: draft.currency,
        written_on: draft.written_on,
        due_on: draft.due_on,
        total: draft.total,
        paid: draft.paid,
        lines: draft
            .lines
            .into_iter()
            .map(|line| BroughtLine {
                sku: line.sku,
                description: line.description,
                qty: line.qty,
                unit_price: line.unit_price,
                vat_code: line.vat_code,
            })
            .collect(),
    }
}

async fn apply_pdfs(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let Some(draft) = pdf_draft(&part.pdfs, &row.external_id) else {
                return Err(AppError::internal("action.bad_output"));
            };
            let Some(id) = plan::linked(ctx.handle(), "invoice", &draft.external_id).await? else {
                refuse_row(
                    &mut row,
                    AppError::new("erp_import.pdf_unmatched").on_field("file"),
                );
                out.push(settled(ctx, row).await?);
                continue;
            };
            match files::attach(
                ctx.handle(),
                ctx.files(),
                ctx.tenant(),
                &ctx.principal().user,
                NewAttachment {
                    name: &draft.name,
                    content_type: "application/pdf",
                    bytes: draft.bytes.clone(),
                    about: Some(format!("invoice:{id}")),
                    retention: Retention::Ordinary,
                },
            )
            .await
            {
                Ok(_) => {}
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

async fn apply_opening(ctx: &Ctx, part: plan::Part) -> Result<Vec<Row>> {
    let draft = part.opening.clone();
    let mut out = Vec::new();
    for mut row in part.rows {
        if row.outcome == plan::CREATE {
            let Some(draft) = draft.clone() else {
                return Err(AppError::internal("action.bad_output"));
            };
            match write_opening(ctx, &draft).await {
                Ok(Once::Written(id)) => link_opening(ctx, &draft, &id).await?,
                // Posted by a commit that stopped before its link, or by one
                // running beside this one: link it, do not post it again.
                Ok(Once::Same(id)) => {
                    link_opening(ctx, &draft, &id).await?;
                    row.outcome = plan::LEAVE.to_string();
                }
                Ok(Once::Differs(_)) => refuse_row(&mut row, AppError::new("erp_import.disagrees")),
                Err(err) => refuse_row(&mut row, err),
            }
        }
        out.push(settled(ctx, row).await?);
    }
    Ok(out)
}

/// The opening's link, once: a commit beside this one may have made it.
async fn link_opening(ctx: &Ctx, draft: &plan::OpeningDraft, id: &str) -> Result<()> {
    if plan::linked(ctx.handle(), "opening", &draft.day)
        .await?
        .as_deref()
        == Some(id)
    {
        return Ok(());
    }
    match link(ctx, "opening", &draft.day, id, &draft.fingerprint).await {
        Ok(()) => Ok(()),
        Err(err) => match plan::linked(ctx.handle(), "opening", &draft.day).await? {
            Some(linked) if linked == id => Ok(()),
            _ => Err(err),
        },
    }
}

/// The opening entry, posted once per company and day: the key is the
/// company's because the ledger's posting index is not.
async fn write_opening(ctx: &Ctx, draft: &plan::OpeningDraft) -> Result<Once> {
    let mut lines = Vec::new();
    for line in &draft.lines {
        let partner = match &line.partner {
            Some(external_id) => Some(
                plan::linked(ctx.handle(), "partner", external_id)
                    .await?
                    .ok_or_else(|| {
                        AppError::new("erp_import.missing_partner").on_field("partner")
                    })?,
            ),
            None => None,
        };
        lines.push(OpeningLine {
            account: line.code.clone(),
            partner,
            debit: line.debit,
            credit: line.credit,
            note: line.note.clone(),
        });
    }
    let company = xlarge_platform::company::write_company(ctx.handle(), None)?;
    let posting = opening_posting(ctx, &company, &draft.day).await?;
    add_entry_once(
        ctx,
        &posting,
        &draft.day,
        crate::opening::DESCRIPTION,
        lines,
    )
    .await
}

/// The opening's posting key. An earlier build posted it under the module's
/// earlier key, and the ledger keeps an entry as it was written, key and all:
/// an opening that build posted and did not link is found under that key, and
/// linked, rather than posted a second time under the key now.
async fn opening_posting(ctx: &Ctx, company: &str, day: &str) -> Result<String> {
    let earlier = format!("{}.opening:{company}:{day}", crate::EARLIER_KEY);
    if posted_under(ctx.handle(), &earlier).await?.is_some() {
        return Ok(earlier);
    }
    Ok(format!("erp_import.opening:{company}:{day}"))
}
fn pdf_draft<'a>(drafts: &'a [PdfDraft], external_id: &str) -> Option<&'a PdfDraft> {
    drafts.iter().find(|draft| draft.external_id == external_id)
}

/// A committed row, settled and kept in the screen's report at once.
async fn settled(ctx: &Ctx, row: Row) -> Result<Row> {
    let row = settle(row);
    store_row(ctx, &row).await?;
    Ok(row)
}

fn settle(mut row: Row) -> Row {
    row.outcome = match row.outcome.as_str() {
        plan::CREATE => "created",
        plan::LEAVE => "left",
        plan::REFUSE => "refused",
        plan::SKIP => "skipped",
        other => other,
    }
    .to_string();
    row
}

fn refuse_row(row: &mut Row, err: AppError) {
    row.outcome = plan::REFUSE.to_string();
    row.field = err.field;
    row.code = Some(err.code);
    row.detail = None;
}

pub(super) fn refused_file(role: &str, file: &str, err: AppError) -> Row {
    Row {
        role: role.to_string(),
        file: file.to_string(),
        row: 0,
        external_id: String::new(),
        outcome: plan::REFUSE.to_string(),
        field: err.field,
        code: Some(err.code),
        detail: None,
        open: None,
        rate: None,
    }
}

pub(super) fn report(rows: Vec<Row>, unmapped: Vec<Unmapped>) -> Result<Value> {
    serde_json::to_value(Report { rows, unmapped })
        .map_err(|_| AppError::internal("action.bad_output"))
}
