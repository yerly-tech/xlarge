//! E-mailing an issued invoice (spec 178).
//!
//! The PDF and the UBL file are attached and the mail is queued in the
//! platform's outbox (`xlarge_platform::outgoing`). This module does not
//! open a mail connection and does not bring its own mail crate: the worker
//! `mail.send` hands the letter to the workspace's mail server, which keeps
//! the mail secret. The same invoice to the same address is queued once, and
//! the mark already written is what a second ask gets back.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::outgoing::{self, Outgoing};
use xlarge_platform::report::{Column, Table};

use crate::model::Invoice;

/// A mail's kind in the outbox.
pub const KIND: &str = "invoice.mail";

const FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, address, sent_at, mail";

/// The mark that an invoice was handed to the outbox.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub id: String,
    pub invoice: String,
    pub address: Option<String>,
    pub sent_at: DateTime<Utc>,
    pub mail: String,
}

/// Hand an issued invoice to the outbox, with its PDF and its UBL file, and
/// record when and to which address. A customer with no e-mail is refused.
/// The same invoice to the same address answers the mark already written.
pub async fn send(ctx: &Ctx, id: &str) -> Result<Sent> {
    let handle = ctx.handle();
    let invoice = crate::invoices::get(handle, id).await?;
    if !invoice.issued || invoice.row.number.is_none() {
        return Err(AppError::new("invoice.not_issued").on_field("state"));
    }
    let partner = invoice.row.partner.clone();
    let fiscal = xlarge_module_partners::published::fiscal_of(handle, &partner)
        .await?
        .ok_or_else(|| AppError::not_found("invoice.no_such_partner").on_field("partner"))?;
    let address = fiscal
        .email
        .as_deref()
        .map(str::trim)
        .filter(|email| !email.is_empty())
        .ok_or_else(|| AppError::new("invoice.no_email").on_field("email"))?
        .to_string();
    if let Some(kept) = marked(handle, &invoice.row.id, &address).await? {
        return Ok(kept);
    }

    let number = invoice.row.number.clone().unwrap_or_default();
    let seller = crate::identity::of_invoice(handle, &invoice.row.id).await?;
    let xml = crate::ubl::file(handle, &invoice, &seller).await?;
    let mut table = page(ctx, &invoice, &number);
    if let Some(text) = crate::epc::for_invoice(handle, &invoice).await? {
        let label = xlarge_platform::i18n::say_from(
            crate::dictionary,
            ctx.language(),
            "invoice.qr.pay",
            &[],
        );
        table = table.with_qr(text, Some(label));
    } else if let Some(picture) = crate::invoices::emv_picture(handle, &invoice).await? {
        let label = xlarge_platform::i18n::say_from(
            crate::dictionary,
            ctx.language(),
            "invoice.qr.emv",
            &[],
        );
        table = table.with_qr(picture.payload, Some(label));
    }
    let pdf = xlarge_platform::report::to_pdf(&table)?;
    let about = format!("invoice:{}", invoice.row.id);
    let actor = ctx.principal().user.as_str();
    let pdf_file = files::attach(
        handle,
        ctx.files(),
        ctx.tenant(),
        actor,
        NewAttachment {
            name: &format!("{number}.pdf"),
            content_type: "application/pdf",
            bytes: pdf,
            about: Some(about.clone()),
            retention: Retention::Ordinary,
        },
    )
    .await?;
    let xml_file = files::attach(
        handle,
        ctx.files(),
        ctx.tenant(),
        actor,
        NewAttachment {
            name: &format!("{number}.xml"),
            content_type: "application/xml",
            bytes: xml.into_bytes(),
            about: Some(about.clone()),
            retention: Retention::Ordinary,
        },
    )
    .await?;
    let params = [("number", number.as_str())];
    let queued = outgoing::queue(
        ctx,
        Outgoing {
            kind: KIND.into(),
            about: about.clone(),
            address: address.clone(),
            subject: xlarge_platform::i18n::say_from(
                crate::dictionary,
                ctx.language(),
                "invoice.mail.subject",
                &params,
            ),
            body: xlarge_platform::i18n::say_from(
                crate::dictionary,
                ctx.language(),
                "invoice.mail.body",
                &params,
            ),
            files: vec![pdf_file.id, xml_file.id],
            draft: false,
            for_whom: Some(format!("partner:{partner}")),
        },
    )
    .await?;
    let mail = match queued {
        Some(mail) => mail.id,
        None => {
            if let Some(kept) = marked(handle, &invoice.row.id, &address).await? {
                return Ok(kept);
            }
            let listing = outgoing::page(handle, &xlarge_platform::page::Page::default()).await?;
            listing
                .rows
                .into_iter()
                .find(|mail| mail.kind == KIND && mail.about == about)
                .map(|mail| mail.id)
                .ok_or_else(|| AppError::internal("invoice.mail_not_queued"))?
        }
    };
    write_mark(handle, &invoice.row.id, &partner, &address, &mail).await
}

fn page(ctx: &Ctx, invoice: &Invoice, number: &str) -> Table {
    let say =
        |code: &str| xlarge_platform::i18n::say_from(crate::dictionary, ctx.language(), code, &[]);
    let mut table = Table::new(
        number,
        vec![
            Column::new("description", say("invoice.field.description")),
            Column::new("qty", say("invoice.field.qty")).numeric(),
            Column::new("net", say("invoice.field.net")).numeric(),
        ],
        invoice
            .lines
            .iter()
            .map(|line| {
                serde_json::json!({
                    "description": line.row.description,
                    "qty": line.row.qty.to_string(),
                    "net": line.net.to_string(),
                })
            })
            .collect(),
    );
    table.closing = vec![xlarge_platform::report::Line {
        label: say("invoice.field.gross"),
        value: format!("{} {}", invoice.gross, invoice.row.currency),
    }];
    table
}

async fn marked(handle: &Handle, invoice: &str, address: &str) -> Result<Option<Sent>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM invoice_sent
             WHERE invoice = type::record('invoice', $invoice) AND address = $address
             LIMIT 1"
        ))
        .bind(("invoice", invoice.to_string()))
        .bind(("address", address.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Sent> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

async fn write_mark(
    handle: &Handle,
    invoice: &str,
    partner: &str,
    address: &str,
    mail: &str,
) -> Result<Sent> {
    let id = xlarge_platform::ids::new_id();
    let mut response = handle
        .guarded(format!(
            "CREATE type::record('invoice_sent', $id) SET
                 invoice = type::record('invoice', $invoice),
                 partner = type::record('partner', $partner),
                 address = $address, mail = $mail
             RETURN {FIELDS}"
        ))
        .bind("id", id)
        .bind("invoice", invoice.to_string())
        .bind("partner", partner.to_string())
        .bind("address", address.to_string())
        .bind("mail", mail.to_string())
        .run()
        .await?;
    let written: Option<Sent> = response.take(0)?;
    written.ok_or_else(|| AppError::internal("invoice.mail_not_marked"))
}
