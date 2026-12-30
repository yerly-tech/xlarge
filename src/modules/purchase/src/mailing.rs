//! E-mailing a purchase order or a request for quotation (spec 178).
//!
//! The PDF is attached and the mail is queued in the platform's outbox
//! (`xlarge_platform::outgoing`). This module does not open a mail connection
//! and does not bring its own mail crate: the worker `mail.send` hands the
//! letter to the workspace's mail server. The same document to the same
//! address is queued once, and the mark already written is what a second ask
//! gets back.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::files::{self, NewAttachment, Retention};
use xlarge_platform::outgoing::{self, Outgoing};
use xlarge_platform::report::{Column, Table};

use crate::model::{Order, Rfq, ToSupplier};

/// A mail's kind in the outbox.
pub const KIND: &str = "purchase.mail";

const FIELDS: &str = "record::id(id) AS id, kind, document, record::id(partner) AS partner, \
     address, sent_at, mail";

/// The mark that a document was handed to the outbox.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Sent {
    pub id: String,
    pub kind: String,
    pub document: String,
    pub partner: String,
    pub address: String,
    pub sent_at: DateTime<Utc>,
    pub mail: String,
}

/// Hand an approved order to its supplier, with its PDF. A draft, a waiting
/// order and a cancelled order are refused. A supplier with no e-mail is
/// refused. The same order to the same address answers the mark already written.
pub async fn send_order(ctx: &Ctx, id: &str) -> Result<Sent> {
    let handle = ctx.handle();
    let order = crate::orders::get(handle, id).await?;
    if !order.sendable {
        return Err(AppError::new("purchase.order_not_sendable").on_field("state"));
    }
    let partner = order.row.partner.clone();
    let address = supplier_address(handle, &partner).await?;
    let code = order.row.code.clone();
    let about = format!("purchase_order:{}", order.row.id);
    hand(
        ctx,
        "order",
        &order.row.id,
        &partner,
        &address,
        &about,
        &code,
        "purchase.mail.order_subject",
        "purchase.mail.order_body",
        &format!("{code}.pdf"),
        order_page(ctx, &order),
    )
    .await
}

/// Hand an open request for quotation to one supplier, with its PDF. A
/// request that is not open is refused, and so is a partner who is not a
/// supplier, and a supplier with no e-mail. The same request to the same
/// address answers the mark already written.
pub async fn send_rfq(ctx: &Ctx, input: ToSupplier) -> Result<Sent> {
    let handle = ctx.handle();
    let rfq = crate::rfqs::get(handle, &input.id).await?;
    if !rfq.mailable {
        return Err(AppError::new("purchase.rfq_not_sendable").on_field("state"));
    }
    let partner = input.partner.trim().to_string();
    let address = supplier_address(handle, &partner).await?;
    let code = rfq.row.code.clone();
    let about = format!("rfq:{}", rfq.row.id);
    let lines = asked(handle, &rfq).await?;
    hand(
        ctx,
        "rfq",
        &rfq.row.id,
        &partner,
        &address,
        &about,
        &code,
        "purchase.mail.rfq_subject",
        "purchase.mail.rfq_body",
        &format!("{code}.pdf"),
        rfq_page(ctx, &rfq, &lines),
    )
    .await
}

#[derive(Debug, Deserialize, SurrealValue)]
struct AskedLine {
    product: String,
    name: String,
    qty: Decimal,
    #[serde(default)]
    unit: Option<String>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct AskedLines {
    lines: Vec<AskedLine>,
}

async fn asked(handle: &Handle, rfq: &Rfq) -> Result<Vec<AskedLine>> {
    let (open, companies) = xlarge_platform::company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT array::map(lines ?? [], |$line| {{
                 product: $line.sku, name: $line.name, qty: $line.qty, unit: $line.unit
             }}) AS lines FROM type::record('rfq', $id) WHERE {READ_IN}"
        ))
        .bind(("id", rfq.row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<AskedLines> = response.take(0).map_err(AppError::from)?;
    let mut lines = vec![AskedLine {
        product: rfq.row.product.clone(),
        name: rfq.row.product_name.clone(),
        qty: rfq.row.qty,
        unit: rfq.row.unit.clone(),
    }];
    if let Some(more) = found {
        lines.extend(more.lines);
    }
    Ok(lines)
}

pub(crate) async fn supplier_address(handle: &Handle, partner: &str) -> Result<String> {
    let kind = xlarge_module_partners::published::kind_of(handle, partner)
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_partner").on_field("partner"))?;
    if !matches!(kind.as_str(), "supplier" | "both") {
        return Err(AppError::new("purchase.not_a_supplier").on_field("partner"));
    }
    xlarge_module_partners::published::email_of(handle, partner)
        .await?
        .ok_or_else(|| AppError::new("purchase.no_email").on_field("email"))
}

#[allow(clippy::too_many_arguments)]
async fn hand(
    ctx: &Ctx,
    kind: &str,
    document: &str,
    partner: &str,
    address: &str,
    about: &str,
    code: &str,
    subject: &str,
    body: &str,
    file_name: &str,
    page: Table,
) -> Result<Sent> {
    let handle = ctx.handle();
    if let Some(kept) = marked(handle, kind, document, address).await? {
        return Ok(kept);
    }
    let pdf = xlarge_platform::report::to_pdf(&page)?;
    let actor = ctx.principal().user.as_str();
    let pdf_file = files::attach(
        handle,
        ctx.files(),
        ctx.tenant(),
        actor,
        NewAttachment {
            name: file_name,
            content_type: "application/pdf",
            bytes: pdf,
            about: Some(about.to_string()),
            retention: Retention::Ordinary,
        },
    )
    .await?;
    let params = [("code", code)];
    let queued = outgoing::queue(
        ctx,
        Outgoing {
            kind: KIND.into(),
            about: about.to_string(),
            address: address.to_string(),
            subject: xlarge_platform::i18n::say_from(
                crate::dictionary,
                ctx.language(),
                subject,
                &params,
            ),
            body: xlarge_platform::i18n::say_from(crate::dictionary, ctx.language(), body, &params),
            files: vec![pdf_file.id],
            draft: false,
            for_whom: Some(format!("partner:{partner}")),
        },
    )
    .await?;
    let company = match kind {
        "order" => {
            crate::wall::company_of(handle, "purchase_order", document, "purchase.no_such_order")
                .await?
        }
        _ => crate::wall::company_of(handle, "rfq", document, "purchase.no_such_rfq").await?,
    };
    let mail = match queued {
        Some(mail) => mail.id,
        None => {
            if let Some(kept) = marked(handle, kind, document, address).await? {
                return Ok(kept);
            }
            let listing = outgoing::page(handle, &xlarge_platform::page::Page::default()).await?;
            listing
                .rows
                .into_iter()
                .find(|mail| {
                    mail.kind == KIND
                        && mail.about == about
                        && mail.address.as_deref() == Some(address)
                })
                .map(|mail| mail.id)
                .ok_or_else(|| AppError::internal("purchase.mail_not_queued"))?
        }
    };
    write_mark(handle, &company, kind, document, partner, address, &mail).await
}

fn order_page(ctx: &Ctx, order: &Order) -> Table {
    let say =
        |code: &str| xlarge_platform::i18n::say_from(crate::dictionary, ctx.language(), code, &[]);
    let mut table = Table::new(
        &order.row.code,
        vec![
            Column::new("product", say("purchase.field.product")),
            Column::new("qty", say("purchase.field.qty")).numeric(),
            Column::new("unit_price", say("purchase.field.unit_price")).numeric(),
            Column::new("net", say("purchase.field.net")).numeric(),
        ],
        order
            .lines
            .iter()
            .map(|line| {
                serde_json::json!({
                    "product": line.description,
                    "qty": line.qty.to_string(),
                    "unit_price": line.unit_price.to_string(),
                    "net": line.net.to_string(),
                })
            })
            .collect(),
    );
    table.footer = Some(order.row.partner_name.clone());
    table.closing = vec![xlarge_platform::report::Line {
        label: say("purchase.field.net"),
        value: format!("{} {}", order.net, order.row.currency),
    }];
    table
}

fn rfq_page(ctx: &Ctx, rfq: &Rfq, lines: &[AskedLine]) -> Table {
    let say =
        |code: &str| xlarge_platform::i18n::say_from(crate::dictionary, ctx.language(), code, &[]);
    let mut table = Table::new(
        &rfq.row.code,
        vec![
            Column::new("product", say("purchase.field.product")),
            Column::new("qty", say("purchase.field.qty")).numeric(),
            Column::new("unit", say("purchase.field.unit")),
        ],
        lines
            .iter()
            .map(|line| {
                serde_json::json!({
                    "product": line.name,
                    "qty": line.qty.to_string(),
                    "unit": line.unit.clone().unwrap_or_default(),
                })
            })
            .collect(),
    );
    if let Some(day) = rfq.row.needed_by.clone() {
        table.closing = vec![xlarge_platform::report::Line {
            label: say("purchase.field.needed_by"),
            value: day,
        }];
    }
    table
}

async fn marked(
    handle: &Handle,
    kind: &str,
    document: &str,
    address: &str,
) -> Result<Option<Sent>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM purchase_sent
             WHERE kind = $kind AND document = $document AND address = $address{READ_AND}
             LIMIT 1"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("kind", kind.to_string()))
        .bind(("document", document.to_string()))
        .bind(("address", address.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<Sent> = response.take(0).map_err(AppError::from)?;
    Ok(rows.into_iter().next())
}

/// The mark is its document's company's.
async fn write_mark(
    handle: &Handle,
    company: &str,
    kind: &str,
    document: &str,
    partner: &str,
    address: &str,
    mail: &str,
) -> Result<Sent> {
    let company = company::write_company(handle, Some(company))?;
    let id = xlarge_platform::ids::new_id();
    let mut response = handle
        .guarded(format!(
            "CREATE type::record('purchase_sent', $id) SET
                 company = type::record('company', $company),
                 kind = $kind, document = $document,
                 partner = type::record('partner', $partner),
                 address = $address, mail = $mail
             RETURN {FIELDS}"
        ))
        .bind("id", id)
        .bind("company", company)
        .bind("kind", kind.to_string())
        .bind("document", document.to_string())
        .bind("partner", partner.to_string())
        .bind("address", address.to_string())
        .bind("mail", mail.to_string())
        .run()
        .await?;
    let written: Option<Sent> = response.take(0)?;
    written.ok_or_else(|| AppError::internal("purchase.mail_not_marked"))
}
