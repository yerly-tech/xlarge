//! Open customer invoices in an export from another ERP (spec 164).
//!
//! A posted customer invoice with a residual becomes an issued invoice whose
//! number is the one the other system showed. A credit note is refused. A vendor bill is
//! skipped. A residual of zero is settled and skipped. Drafts and cancelled
//! invoices are refused. Nothing is written here.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;

use xlarge_module_currency::published::offered;
use xlarge_module_products::published::by_id as product_by_id;
use xlarge_module_products::published::by_sku;
use xlarge_module_tax::published::for_sale_at;
use xlarge_platform::db::Handle;
use xlarge_platform::error::Result;
use xlarge_platform::formula;
use xlarge_platform::money::Rounding;

use crate::plan::{self, InvoiceDraft, InvoiceLineDraft, InvoiceName, Part};
use crate::sheet::Table;

pub async fn plan(
    handle: &Handle,
    table: &Table,
    file: &str,
    partners: &BTreeSet<String>,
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
                        Some(("externalId", "erp_import.not_this_invoice")),
                        None,
                    ));
                } else {
                    doc.lines.push(line_of(cells, &cols));
                }
            }
            _ => {
                if let Some(doc) = current.take() {
                    finish(handle, file, doc, partners, skus, base, &mut part).await?;
                }
                if id.is_empty() {
                    part.rows.push(plan::done(
                        "invoices",
                        file,
                        at,
                        "",
                        plan::REFUSE,
                        Some(("externalId", "erp_import.line_without_invoice")),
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
                        Some(("externalId", "erp_import.duplicate_row")),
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
        finish(handle, file, doc, partners, skus, base, &mut part).await?;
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
    handle: &Handle,
    file: &str,
    doc: Doc,
    partners: &BTreeSet<String>,
    skus: &BTreeMap<String, String>,
    base: &str,
    part: &mut Part,
) -> Result<()> {
    let kind = match plan::fold_letters(&doc.kind).as_str() {
        "outinvoice" | "customerinvoice" => "sale",
        "outrefund" | "creditnote" | "customercreditnote" => "credit",
        "ininvoice" | "vendorbill" | "supplierinvoice" => "bill",
        _ => "",
    };
    if kind == "credit" {
        refuse_invoice(part, file, &doc, "type", "erp_import.credit_note");
        return Ok(());
    }
    if kind == "bill" {
        part.rows.push(plan::done(
            "invoices",
            file,
            doc.at,
            &doc.id,
            plan::SKIP,
            Some(("", "erp_import.vendor_bill")),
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
        refuse_invoice(part, file, &doc, "type", "erp_import.unknown_type");
        return Ok(());
    }
    let status_code = match plan::fold(&doc.status).as_str() {
        "posted" => None,
        "draft" => Some("erp_import.draft"),
        "cancelled" | "canceled" => Some("erp_import.cancelled"),
        _ => Some("erp_import.not_posted"),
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
        refuse_invoice(
            part,
            file,
            &doc,
            "residual",
            "erp_import.residual_above_total",
        );
        return Ok(());
    }
    if residual.is_zero() {
        part.rows.push(plan::done(
            "invoices",
            file,
            doc.at,
            &doc.id,
            plan::SKIP,
            Some(("", "erp_import.settled")),
            None,
        ));
        return Ok(());
    }
    if doc.partner.is_empty() {
        refuse_invoice(part, file, &doc, "partner", "field.required");
        return Ok(());
    }
    if !partner_ready(handle, partners, &doc.partner).await? {
        refuse_invoice(part, file, &doc, "partner", "erp_import.missing_partner");
        return Ok(());
    }
    if !iso(&doc.date) {
        refuse_invoice(part, file, &doc, "date", "erp_import.not_a_day");
        return Ok(());
    }
    if !iso(&doc.due) {
        refuse_invoice(part, file, &doc, "dueDate", "erp_import.not_a_day");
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
    let places = xlarge_module_currency::published::by_code(handle, &currency)
        .await?
        .and_then(|found| u32::try_from(found.places).ok())
        .unwrap_or(2);
    let mut lines = Vec::new();
    let mut gross = Decimal::ZERO;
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
            refuse_invoice(part, file, &doc, "tax", "erp_import.unknown_tax");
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
        gross += line_gross(qty, price, percent, places)?;
        lines.push(InvoiceLineDraft {
            sku,
            description,
            qty,
            unit_price: price,
            vat_code: rate.code,
        });
    }
    if !same_money(gross, total, places) {
        refuse_invoice(part, file, &doc, "total", "erp_import.total_disagrees");
        return Ok(());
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
                Some(("", "erp_import.disagrees")),
                None,
            ));
            return Ok(());
        }
        None => {
            part.invoices.push(InvoiceDraft {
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
            });
            plan::done("invoices", file, doc.at, &doc.id, plan::CREATE, None, None)
        }
    };
    if listed_withholding && row.outcome == plan::CREATE {
        row.code = Some("erp_import.withholding_not_stored".to_string());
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
        return Err("erp_import.negative");
    }
    let Ok(value) = Decimal::from_str_exact(cell) else {
        return Err("erp_import.not_a_number");
    };
    if value.is_sign_negative() {
        return Err("erp_import.negative");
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

fn same_money(left: Decimal, right: Decimal, places: u32) -> bool {
    let mut left = left;
    let mut right = right;
    left.rescale(places);
    right.rescale(places);
    left == right
}

fn line_gross(qty: Decimal, price: Decimal, rate: Decimal, places: u32) -> Result<Decimal> {
    // The same rounding a sale line uses at a zero discount: net, then VAT,
    // each half up at the currency's places.
    let hundred = Decimal::ONE_HUNDRED;
    let mut net = Rounding::HalfUp.apply(formula::multiply(qty, price)?, places);
    let mut vat = Rounding::HalfUp.apply(
        formula::divide(formula::multiply(net, rate)?, hundred)?,
        places,
    );
    net.rescale(places);
    vat.rescale(places);
    Ok(net + vat)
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
            return Ok(Resolved::Refuse("product", "erp_import.missing_product"));
        };
        if !sku.is_empty() && sku != resolved {
            return Ok(Resolved::Refuse("sku", "erp_import.sku_disagrees"));
        }
        return Ok(Resolved::Sku(resolved));
    }
    if !sku.is_empty() {
        if skus.values().any(|one| one == sku) || by_sku(handle, sku).await?.is_some() {
            return Ok(Resolved::Sku(sku.to_string()));
        }
        return Ok(Resolved::Refuse("sku", "erp_import.missing_product"));
    }
    Ok(Resolved::Free("Line".to_string()))
}

async fn partner_ready(handle: &Handle, known: &BTreeSet<String>, id: &str) -> Result<bool> {
    if known.contains(id) {
        return Ok(true);
    }
    Ok(plan::linked(handle, "partner", id).await?.is_some())
}
