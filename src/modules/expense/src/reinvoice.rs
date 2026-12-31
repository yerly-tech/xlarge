//! Re-invoicing a claim to a customer (spec 178, A40).
//!
//! An approved or paid claim writes one record, once. Each expense becomes a
//! line on the customer's open sales order: confirmed, and not yet invoiced.
//! Several open orders need a choice. None means a draft invoice. The order
//! and the draft are of the claim's own company. The line's
//! amount is the expense without VAT. Its VAT is the re-invoice product's
//! default sales VAT, and that VAT can still be changed on the sales line.
//! A category with no re-invoice product is refused, and the message names
//! the setting.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_module_sales::published::{CustomerOrder, PricedLine};
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::categories;
use crate::claims;
use crate::model::{Claim, LineRow, ReInvoicing};

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Advice {
    pub id: String,
    pub claim: String,
    pub customer: String,
    pub project: Option<String>,
    pub amount: Decimal,
    pub currency: String,
    /// `ordered` on a sales order, `invoiced` on a draft invoice. `advice` is
    /// only a row written before the line was a document.
    pub state: String,
    pub sales_order: Option<String>,
    pub invoice: Option<String>,
    pub by: Option<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub version: i64,
}

const FIELDS: &str = "record::id(id) AS id, record::id(claim) AS claim, customer, project, \
     amount, currency, state, sales_order, invoice, by.email AS by, created_at, version";

/// One expense as a sales line: the category's product, the net, and the
/// product's default sales VAT.
struct SaleLine {
    sku: String,
    name: String,
    net: Decimal,
    vat: Option<String>,
    description: Option<String>,
}

pub async fn row(handle: &Handle, id: &str) -> Result<Advice> {
    let mut found = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('expense_reinvoice', $id)"
        ))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let one: Option<Advice> = found.take(0).map_err(AppError::from)?;
    one.ok_or_else(|| AppError::not_found("expense.no_such_reinvoice").with("id", id))
}

/// The customer a person named, by code or by id. A supplier is refused.
async fn customer(
    handle: &Handle,
    named: &str,
) -> Result<xlarge_module_partners::published::PartnerRef> {
    let named = named.trim();
    let found = match xlarge_module_partners::published::by_code(handle, named).await? {
        Some(partner) => Some(partner),
        None => xlarge_module_partners::published::by_id(handle, named).await?,
    };
    let Some(partner) = found else {
        return Err(AppError::not_found("expense.no_such_customer")
            .with("customer", named)
            .on_field("customer"));
    };
    match xlarge_module_partners::published::kind_of(handle, &partner.id)
        .await?
        .as_deref()
    {
        Some("customer") | Some("both") => Ok(partner),
        _ => Err(AppError::new("expense.not_a_customer")
            .with("customer", partner.name)
            .on_field("customer")),
    }
}

/// Confirmed orders of this customer in the claim's company that do not have
/// an invoice yet.
async fn open_orders(handle: &Handle, partner: &str, company: &str) -> Result<Vec<CustomerOrder>> {
    let handle = &handle.only_in(company)?;
    let confirmed = xlarge_module_sales::published::confirmed_for_partner(handle, partner).await?;
    let invoiced = xlarge_module_invoice::published::invoiced_orders(handle).await?;
    Ok(confirmed
        .into_iter()
        .filter(|order| !invoiced.iter().any(|id| id == &order.id))
        .collect())
}

fn codes_of(orders: &[CustomerOrder]) -> String {
    let codes: Vec<&str> = orders.iter().map(|order| order.code.as_str()).collect();
    if codes.is_empty() {
        "—".to_string()
    } else {
        codes.join(", ")
    }
}

/// The order the lines go on. A named one must be open. Several, and no
/// name, asks for the choice. One is used. None means a draft invoice later.
fn chosen<'a>(open: &'a [CustomerOrder], named: Option<&str>) -> Result<Option<&'a CustomerOrder>> {
    let Some(wanted) = named else {
        return if open.len() > 1 {
            Err(AppError::new("expense.choose_an_order")
                .with("orders", codes_of(open))
                .on_field("order"))
        } else {
            Ok(open.first())
        };
    };
    match open
        .iter()
        .find(|order| order.id == wanted || order.code.eq_ignore_ascii_case(wanted))
    {
        Some(order) => Ok(Some(order)),
        None => Err(AppError::new("expense.order_not_open")
            .with("order", wanted)
            .with("orders", codes_of(open))
            .on_field("order")),
    }
}

async fn sale_lines(handle: &Handle, lines: &[LineRow]) -> Result<(Vec<SaleLine>, Decimal)> {
    let mut sales = Vec::with_capacity(lines.len());
    let mut amount = Decimal::ZERO;
    for line in lines {
        let category = categories::get(handle, &line.category).await?;
        let Some(sku) = category
            .reinvoice_product
            .as_deref()
            .map(str::trim)
            .filter(|sku| !sku.is_empty())
        else {
            return Err(AppError::new("expense.reinvoice_product_needed")
                .with("category", category.name)
                .with("setting", "re-invoice product")
                .on_field("category"));
        };
        let product = xlarge_module_products::published::by_sku(handle, sku)
            .await?
            .ok_or_else(|| {
                AppError::not_found("expense.no_such_product")
                    .with("product", sku)
                    .on_field("category")
            })?;
        let (_price, vat) = xlarge_module_sales::published::list_price(handle, &product.id).await?;
        if line.net <= Decimal::ZERO {
            return Err(AppError::new("expense.not_approved").on_field("state"));
        }
        amount += line.net;
        sales.push(SaleLine {
            sku: product.sku,
            name: product.name,
            net: line.net,
            vat,
            description: line.note.clone(),
        });
    }
    if amount <= Decimal::ZERO {
        return Err(AppError::new("expense.not_approved").on_field("state"));
    }
    Ok((sales, amount))
}

fn sales_vat(line: &SaleLine) -> Result<String> {
    line.vat
        .clone()
        .filter(|code| !code.is_empty())
        .ok_or_else(|| {
            AppError::new("expense.reinvoice_vat_needed")
                .with("product", line.sku.clone())
                .on_field("category")
        })
}

async fn draft_invoice(
    ctx: &Ctx,
    partner: &str,
    project: Option<String>,
    lines: &[SaleLine],
    company: &str,
) -> Result<String> {
    let mut drafted = Vec::with_capacity(lines.len());
    for line in lines {
        drafted.push(xlarge_module_invoice::published::DraftLine {
            product: Some(line.sku.clone()),
            description: line
                .description
                .clone()
                .unwrap_or_else(|| line.name.clone()),
            qty: Decimal::ONE,
            unit_price: line.net,
            discount: None,
            loyalty_discount: 0,
            vat_code: sales_vat(line)?,
        });
    }
    xlarge_module_invoice::published::draft_in_company(
        ctx,
        xlarge_module_invoice::published::DraftInvoice {
            partner: partner.to_string(),
            note: project,
            lines: drafted,
        },
        company,
    )
    .await
}

pub(crate) fn eligible(ctx: &Ctx, was: &crate::model::ClaimRow) -> Result<()> {
    if !claims::is_admin(ctx) {
        return Err(AppError::forbidden("expense.not_yours"));
    }
    if !matches!(was.state.as_str(), "approved" | "paid") {
        return Err(AppError::new("expense.not_approved").on_field("state"));
    }
    if was.reinvoice.is_some() {
        return Err(AppError::new("expense.invoiced_already").on_field("state"));
    }
    Ok(())
}

pub async fn reinvoice(ctx: &Ctx, input: ReInvoicing) -> Result<Claim> {
    let handle = ctx.handle();
    let was = claims::row(handle, &input.id).await?;
    eligible(ctx, &was)?;
    let named = tidy(Some(input.customer))
        .ok_or_else(|| AppError::new("expense.customer_needed").on_field("customer"))?;
    let partner = customer(handle, &named).await?;
    let project = tidy(input.project);
    let lines = claims::lines_of(handle, &was.id).await?;
    let (sales, amount) = sale_lines(handle, &lines).await?;
    let open = open_orders(handle, &partner.id, &was.company).await?;
    let picked = chosen(&open, tidy(input.order).as_deref())?;
    let (write, order, invoice, state) = if let Some(open) = picked {
        let lines = sales
            .into_iter()
            .map(|line| PricedLine {
                order: Some(open.id.clone()),
                product: Some(line.sku),
                description: line.description,
                qty: Decimal::ONE,
                unit_price: line.net,
                vat_code: line.vat,
            })
            .collect();
        let (write, _) =
            xlarge_module_sales::published::priced_lines(ctx, lines, "confirmed").await?;
        (write, Some(open.id.clone()), None, "ordered")
    } else {
        let invoice =
            draft_invoice(ctx, &partner.id, project.clone(), &sales, &was.company).await?;
        (handle.guarded(""), None, Some(invoice), "invoiced")
    };
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    let moved = write
        .and(format!(
            "CREATE type::record('expense_reinvoice', $id) SET
                 claim = type::record('expense_claim', $claim), customer = $customer,
                 project = $project ?? NONE, amount = <decimal>$amount,
                 currency = $currency, sales_order = $order ?? NONE,
                 invoice = $invoice ?? NONE, state = $state,
                 by = type::record('app_user', $me);
             LET $linked = (UPDATE type::record('expense_claim', $claim) SET
                 bill_to = $customer, project = $project ?? NONE,
                 reinvoice = type::record('expense_reinvoice', $id),
                 reinvoiced_at = time::now(), version = version + 1
                 WHERE state IN ['approved', 'paid'] AND reinvoice = NONE AND {READ_IN}
                 RETURN VALUE id);
             IF array::len($linked) = 0 {{
                 THROW '{{\"code\":\"expense.invoiced_already\",\"field\":\"state\"}}'
             }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", &id)
        .bind("claim", &was.id)
        .bind("customer", partner.name.clone())
        .bind("project", project)
        .bind("amount", amount.to_string())
        .bind("currency", &was.currency)
        .bind("order", order)
        .bind("invoice", &invoice)
        .bind("state", state)
        .bind("me", ctx.actor())
        .run()
        .await;
    if let Err(err) = moved {
        if !err.outcome_is_unknown()
            && let Some(draft) = invoice
            && let Err(cancel) = xlarge_module_invoice::published::drop_draft(ctx, &draft).await
        {
            tracing::warn!(kind = %cancel.code, "a re-invoice draft was left");
        }
        return Err(err);
    }
    claims::claim(ctx, &was.id).await
}
