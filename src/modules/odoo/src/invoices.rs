//! Open customer invoices in an Odoo export (spec 164).
//!
//! A posted customer invoice with a residual becomes an issued invoice whose
//! number is the one Odoo showed. A credit note is refused. A vendor bill is
//! skipped. A residual of zero is settled and skipped. Drafts and cancelled
//! invoices are refused, and so is whatever the invoice module would refuse to
//! write. Nothing is written here.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;

use xlarge_module_currency::published::offered;
use xlarge_module_invoice::published::{BroughtInvoice, BroughtLine, check_brought};
use xlarge_module_products::published::by_id as product_by_id;
use xlarge_module_products::published::by_sku;
use xlarge_module_tax::published::for_sale_at;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;

use crate::plan::{self, InvoiceDraft, InvoiceLineDraft, InvoiceName, Part};
use crate::sheet::Table;

pub async fn plan(
    ctx: &Ctx,
    table: &Table,
    file: &str,
    partners: &BTreeMap<String, Option<String>>,
    skus: &BTreeMap<String, String>,
    base: &str,
) -> Result<Part> {
    let headers = plan::Headers::new(&table.headers);
    let external = headers.require(&["externalid", "id"], "externalId")?;
    let number = headers.require(&["number"], "number")?;
    let partner = headers.require(&["partner"], "partner")?;
    let date = headers.require(&["date"], "date")?;
    let due = headers.require(&["duedate"], "dueDate")?;
    let currency = headers.require(&["currency"], "currency")?;
    let total = headers.require(&["total"], "total")?;
    let residual = headers.require(&["residual"], "residual")?;
    let status = headers.require(&["status"], "status")?;
    let kind = headers.require(&["type"], "type")?;
    let product = headers.find(&["product"]);
    let sku = headers.find(&["internalreference", "defaultcode"]);
    let qty = headers.require(&["quantity"], "qty")?;
    let price = headers.require(&["unitprice"], "unitPrice")?;
    let tax = headers.require(&["tax"], "tax")?;
    let withholding = headers.find(&["withholding", "withholdingtax"]);
    let mut part = Part {
        unmapped: headers.unmapped(
            "invoices",
            file,
            &[
                "externalid",
                "id",
                "number",
                "partner",
                "date",
                "duedate",
                "currency",
                "total",
                "residual",
                "status",
                "type",
                "product",
                "internalreference",
                "defaultcode",
                "quantity",
                "unitprice",
                "tax",
                "withholding",
                "withholdingtax",
            ],
        ),
        ..Part::default()
    };
    let cols = Cols {
        external,
        number,
        partner,
        date,
        due,
        currency,
        total,
        residual,
        status,
        kind,
        product,
        sku,
        qty,
        price,
        tax,
        withholding,
    };
    let mut current: Option<Doc> = None;
    let mut seen = BTreeSet::new();
    for (index, cells) in table.rows.iter().enumerate() {
        let at = (index + 2) as u32;
        let id = plan::cell(cells, cols.external);
        match &mut current {
            Some(doc) if id.is_empty() || id == doc.id => {
                if !same_heading(doc, cells, &cols) {
                    part.rows.push(plan::done(
                        "invoices",
                        file,
                        at,
                        id,
                        plan::REFUSE,
                        Some(("externalId", "odoo.not_this_invoice")),
                        None,
                    ));
                } else {
                    doc.lines.push(line_of(cells, &cols));
                }
            }
            _ => {
                if let Some(doc) = current.take() {
                    finish(ctx, file, doc, partners, skus, base, &mut part).await?;
                }
                if id.is_empty() {
                    part.rows.push(plan::done(
                        "invoices",
                        file,
                        at,
                        "",
                        plan::REFUSE,
                        Some(("externalId", "odoo.line_without_invoice")),
                        None,
                    ));
                    continue;
                }
                if !seen.insert(id.to_string()) {
                    part.rows.push(plan::done(
                        "invoices",
                        file,
                        at,
                        id,
                        plan::REFUSE,
                        Some(("externalId", "odoo.duplicate_row")),
                        None,
                    ));
                    continue;
                }
                current = Some(Doc {
                    at,
                    id: id.to_string(),
                    number: plan::cell(cells, cols.number).to_string(),
                    partner: plan::cell(cells, cols.partner).to_string(),
                    date: plan::cell(cells, cols.date).to_string(),
                    due: plan::cell(cells, cols.due).to_string(),
                    currency: plan::cell(cells, cols.currency).to_string(),
                    total: plan::cell(cells, cols.total).to_string(),
                    residual: plan::cell(cells, cols.residual).to_string(),
                    status: plan::cell(cells, cols.status).to_string(),
                    kind: plan::cell(cells, cols.kind).to_string(),
                    lines: vec![line_of(cells, &cols)],
                });
            }
        }
    }
    if let Some(doc) = current {
        finish(ctx, file, doc, partners, skus, base, &mut part).await?;
    }
    Ok(part)
}

struct Cols {
    external: usize,
    number: usize,
    partner: usize,
    date: usize,
    due: usize,
    currency: usize,
    total: usize,
    residual: usize,
    status: usize,
    kind: usize,
    product: Option<usize>,
    sku: Option<usize>,
    qty: usize,
    price: usize,
    tax: usize,
    withholding: Option<usize>,
}

struct Doc {
    at: u32,
    id: String,
    number: String,
    partner: String,
    date: String,
    due: String,
    currency: String,
    total: String,
    residual: String,
    status: String,
    kind: String,
    lines: Vec<LineIn>,
}

struct LineIn {
    product: String,
    sku: String,
    qty: String,
    price: String,
    tax: String,
    withholding: String,
}

fn line_of(cells: &[String], cols: &Cols) -> LineIn {
    LineIn {
        product: plan::cell(cells, cols.product).to_string(),
        sku: plan::cell(cells, cols.sku).to_string(),
        qty: plan::cell(cells, cols.qty).to_string(),
        price: plan::cell(cells, cols.price).to_string(),
        tax: plan::cell(cells, cols.tax).to_string(),
        withholding: plan::cell(cells, cols.withholding).to_string(),
    }
}

/// A further line leaves the invoice's own cells empty. A filled cell that
/// disagrees with the invoice above is not that invoice's line.
fn same_heading(doc: &Doc, cells: &[String], cols: &Cols) -> bool {
    agrees(&doc.number, plan::cell(cells, cols.number))
        && agrees(&doc.partner, plan::cell(cells, cols.partner))
        && agrees(&doc.date, plan::cell(cells, cols.date))
        && agrees(&doc.due, plan::cell(cells, cols.due))
        && agrees(&doc.currency, plan::cell(cells, cols.currency))
        && agrees(&doc.total, plan::cell(cells, cols.total))
        && agrees(&doc.residual, plan::cell(cells, cols.residual))
        && agrees(&doc.status, plan::cell(cells, cols.status))
        && agrees(&doc.kind, plan::cell(cells, cols.kind))
}

fn agrees(kept: &str, cell: &str) -> bool {
    cell.is_empty() || cell == kept
}

async fn finish(
    ctx: &Ctx,
    file: &str,
    doc: Doc,
    partners: &BTreeMap<String, Option<String>>,
    skus: &BTreeMap<String, String>,
    base: &str,
    part: &mut Part,
) -> Result<()> {
    let handle = ctx.handle();
    let kind = match plan::fold_letters(&doc.kind).as_str() {
        "outinvoice" | "customerinvoice" => "sale",
        "outrefund" | "creditnote" | "customercreditnote" => "credit",
        "ininvoice" | "vendorbill" | "supplierinvoice" => "bill",
        _ => "",
    };
    if kind == "credit" {
        refuse_invoice(part, file, &doc, "type", "odoo.credit_note");
        return Ok(());
    }
    if kind == "bill" {
        part.rows.push(plan::done(
            "invoices",
            file,
            doc.at,
            &doc.id,
            plan::SKIP,
            Some(("", "odoo.vendor_bill")),
            None,
        ));
        if let Ok(amount) = money(&doc.residual)
            && amount > Decimal::ZERO
            && !doc.partner.is_empty()
            && !doc.number.is_empty()
        {
            part.bill_residuals.push(plan::PartnerMoney {
                partner: doc.partner.clone(),
                amount,
                number: doc.number.clone(),
            });
        }
        return Ok(());
    }
    if kind.is_empty() {
        refuse_invoice(part, file, &doc, "type", "odoo.unknown_type");
        return Ok(());
    }
    let status_code = match plan::fold(&doc.status).as_str() {
        "posted" => None,
        "draft" => Some("odoo.draft"),
        "cancelled" | "canceled" => Some("odoo.cancelled"),
        _ => Some("odoo.not_posted"),
    };
    if let Some(code) = status_code {
        refuse_invoice(part, file, &doc, "status", code);
        return Ok(());
    }
    let total = match money(&doc.total) {
        Ok(value) => value,
        Err(code) => {
            refuse_invoice(part, file, &doc, "total", code);
            return Ok(());
        }
    };
    let residual = match money(&doc.residual) {
        Ok(value) => value,
        Err(code) => {
            refuse_invoice(part, file, &doc, "residual", code);
            return Ok(());
        }
    };
    if residual > total {
        refuse_invoice(part, file, &doc, "residual", "odoo.residual_above_total");
        return Ok(());
    }
    if residual.is_zero() {
        part.rows.push(plan::done(
            "invoices",
            file,
            doc.at,
            &doc.id,
            plan::SKIP,
            Some(("", "odoo.settled")),
            None,
        ));
        return Ok(());
    }
    if doc.partner.is_empty() {
        refuse_invoice(part, file, &doc, "partner", "field.required");
        return Ok(());
    }
    if !partner_ready(handle, partners, &doc.partner).await? {
        refuse_invoice(part, file, &doc, "partner", "odoo.missing_partner");
        return Ok(());
    }
    if !iso(&doc.date) {
        refuse_invoice(part, file, &doc, "date", "odoo.not_a_day");
        return Ok(());
    }
    if !iso(&doc.due) {
        refuse_invoice(part, file, &doc, "dueDate", "odoo.not_a_day");
        return Ok(());
    }
    if doc.number.is_empty() {
        refuse_invoice(part, file, &doc, "number", "field.required");
        return Ok(());
    }
    let currency = doc.currency.to_ascii_uppercase();
    if !offered(handle, &currency, base).await? {
        refuse_invoice(part, file, &doc, "currency", "invoice.currency_not_offered");
        return Ok(());
    }
    if currency != base {
        refuse_invoice(part, file, &doc, "currency", "invoice.needs_a_rate");
        return Ok(());
    }
    let mut lines = Vec::new();
    let mut rate_text: Option<String> = None;
    let mut rates_differ = false;
    let mut listed_withholding = false;
    let mut line_mark = String::new();
    for line in &doc.lines {
        if !line.withholding.is_empty() {
            listed_withholding = true;
        }
        let qty = match money(&line.qty) {
            Ok(value) if value > Decimal::ZERO => value,
            Ok(_) => {
                refuse_invoice(part, file, &doc, "qty", "invoice.quantity_must_be_positive");
                return Ok(());
            }
            Err(code) => {
                refuse_invoice(part, file, &doc, "qty", code);
                return Ok(());
            }
        };
        let price = match money(&line.price) {
            Ok(value) => value,
            Err(code) => {
                refuse_invoice(part, file, &doc, "unitPrice", code);
                return Ok(());
            }
        };
        let percent = match money(&line.tax) {
            Ok(value) => value,
            Err(code) => {
                refuse_invoice(part, file, &doc, "tax", code);
                return Ok(());
            }
        };
        let Some(rate) = for_sale_at(handle, percent).await? else {
            refuse_invoice(part, file, &doc, "tax", "odoo.unknown_tax");
            return Ok(());
        };
        let shown = percent.normalize().to_string();
        if !rates_differ {
            if rate_text.as_ref().is_some_and(|kept| kept != &shown) {
                rates_differ = true;
                rate_text = None;
            } else if rate_text.is_none() {
                rate_text = Some(shown);
            }
        }
        let (sku, description) =
            match resolve_product(handle, skus, &line.product, &line.sku).await? {
                Resolved::Sku(sku) => {
                    let description = sku.clone();
                    (Some(sku), description)
                }
                Resolved::Free(text) => (None, text),
                Resolved::Refuse(field, code) => {
                    refuse_invoice(part, file, &doc, field, code);
                    return Ok(());
                }
            };
        line_mark.push_str(&line.product);
        line_mark.push('|');
        line_mark.push_str(sku.as_deref().unwrap_or(""));
        line_mark.push('|');
        line_mark.push_str(&qty.normalize().to_string());
        line_mark.push('|');
        line_mark.push_str(&price.normalize().to_string());
        line_mark.push('|');
        line_mark.push_str(&percent.normalize().to_string());
        line_mark.push(';');
        lines.push(InvoiceLineDraft {
            sku,
            description,
            qty,
            unit_price: price,
            vat_code: rate.code,
        });
    }
    let paid = total - residual;
    let total_text = total.normalize().to_string();
    let residual_text = residual.normalize().to_string();
    let mark = plan::fingerprint(&[
        ("number", &doc.number),
        ("partner", &doc.partner),
        ("date", &doc.date),
        ("due", &doc.due),
        ("currency", &currency),
        ("total", &total_text),
        ("residual", &residual_text),
        ("lines", &line_mark),
    ]);
    let mut row = match plan::remembered(handle, "invoice", &doc.id).await? {
        Some(stored) if stored == mark => {
            plan::done("invoices", file, doc.at, &doc.id, plan::LEAVE, None, None)
        }
        Some(_) => {
            part.rows.push(plan::done(
                "invoices",
                file,
                doc.at,
                &doc.id,
                plan::REFUSE,
                Some(("", "odoo.disagrees")),
                None,
            ));
            return Ok(());
        }
        None => {
            let draft = InvoiceDraft {
                external_id: doc.id.clone(),
                partner: doc.partner.clone(),
                number: doc.number.clone(),
                currency,
                written_on: doc.date.clone(),
                due_on: doc.due.clone(),
                total,
                paid,
                lines,
                fingerprint: mark,
            };
            if part.invoice_numbers.contains(&draft.number) {
                refuse_invoice(part, file, &doc, "number", "odoo.number_twice");
                return Ok(());
            }
            // The same check the write makes, so nothing is counted here that
            // it would refuse. A partner this load would create has no id yet;
            // the kind it would be given lets the same check refuse a supplier.
            let partner = plan::linked(handle, "partner", &draft.partner).await?;
            let partner_kind = if partner.is_none() {
                partners.get(&draft.partner).cloned().flatten()
            } else {
                None
            };
            if let Err(err) = check_brought(ctx, &draft.brought(partner, partner_kind)).await {
                if err.status >= 500 {
                    return Err(err);
                }
                let field = err.field.unwrap_or_default();
                refuse_invoice(part, file, &doc, &field, &err.code);
                return Ok(());
            }
            part.invoice_numbers.insert(draft.number.clone());
            part.invoices.push(draft);
            plan::done("invoices", file, doc.at, &doc.id, plan::CREATE, None, None)
        }
    };
    if listed_withholding && row.outcome == plan::CREATE {
        row.code = Some("odoo.withholding_not_stored".to_string());
    }
    row.open = Some(residual.normalize().to_string());
    row.rate = rate_text;
    if row.outcome == plan::CREATE || row.outcome == plan::LEAVE {
        part.open_residuals.push(plan::PartnerMoney {
            partner: doc.partner.clone(),
            amount: residual,
            number: doc.number.clone(),
        });
        part.invoice_names.push(InvoiceName {
            external_id: doc.id.clone(),
            number: doc.number,
        });
    }
    part.rows.push(row);
    Ok(())
}

impl InvoiceDraft {
    /// The invoice as the invoice module takes it. The dry run checks this and
    /// the commit writes it.
    pub fn brought(&self, partner: Option<String>, partner_kind: Option<String>) -> BroughtInvoice {
        BroughtInvoice {
            partner,
            partner_kind,
            number: self.number.clone(),
            currency: self.currency.clone(),
            written_on: self.written_on.clone(),
            due_on: self.due_on.clone(),
            total: self.total,
            paid: self.paid,
            lines: self
                .lines
                .iter()
                .map(|line| BroughtLine {
                    sku: line.sku.clone(),
                    description: line.description.clone(),
                    qty: line.qty,
                    unit_price: line.unit_price,
                    vat_code: line.vat_code.clone(),
                })
                .collect(),
        }
    }
}

fn refuse_invoice(part: &mut Part, file: &str, doc: &Doc, field: &str, code: &str) {
    part.rows.push(plan::done(
        "invoices",
        file,
        doc.at,
        &doc.id,
        plan::REFUSE,
        Some((field, code)),
        None,
    ));
}

fn money(cell: &str) -> std::result::Result<Decimal, &'static str> {
    if cell.is_empty() {
        return Err("field.required");
    }
    if cell.contains('(') || cell.contains(')') {
        return Err("odoo.negative");
    }
    let Ok(value) = Decimal::from_str_exact(cell) else {
        return Err("odoo.not_a_number");
    };
    if value.is_sign_negative() {
        return Err("odoo.negative");
    }
    Ok(value)
}

fn iso(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 3
        && parts[0].len() == 4
        && parts[1].len() == 2
        && parts[2].len() == 2
        && parts
            .iter()
            .all(|part| part.chars().all(|c| c.is_ascii_digit()))
        && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

enum Resolved {
    Sku(String),
    Free(String),
    Refuse(&'static str, &'static str),
}

async fn resolve_product(
    handle: &Handle,
    skus: &BTreeMap<String, String>,
    product: &str,
    sku: &str,
) -> Result<Resolved> {
    if !product.is_empty() {
        let resolved = if let Some(found) = skus.get(product) {
            Some(found.clone())
        } else if let Some(id) = plan::linked(handle, "product", product).await? {
            product_by_id(handle, &id).await?.map(|found| found.sku)
        } else {
            None
        };
        let Some(resolved) = resolved else {
            return Ok(Resolved::Refuse("product", "odoo.missing_product"));
        };
        if !sku.is_empty() && sku != resolved {
            return Ok(Resolved::Refuse("sku", "odoo.sku_disagrees"));
        }
        return Ok(Resolved::Sku(resolved));
    }
    if !sku.is_empty() {
        if skus.values().any(|one| one == sku) || by_sku(handle, sku).await?.is_some() {
            return Ok(Resolved::Sku(sku.to_string()));
        }
        return Ok(Resolved::Refuse("sku", "odoo.missing_product"));
    }
    Ok(Resolved::Free("Line".to_string()))
}

async fn partner_ready(
    handle: &Handle,
    known: &BTreeMap<String, Option<String>>,
    id: &str,
) -> Result<bool> {
    if known.contains_key(id) {
        return Ok(true);
    }
    Ok(plan::linked(handle, "partner", id).await?.is_some())
}
