//! A supplier's invoice held until its day (spec 196).
//!
//! `enter` refuses a future day and then keeps the bill. This row is the
//! opt-in: the daily job calls `enter` once the day has arrived, and only
//! while the supplier still opts in.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;
use xlarge_platform::wire::tidy;

use crate::model::NewSupplierInvoice;
use crate::supplier_invoices;

/// The host wires this into accounting's bill port.
pub struct Held;

pub static HELD: Held = Held;

impl xlarge_module_accounting::published::DueBills for Held {
    fn post_due<'a>(
        &'a self,
        ctx: &'a Ctx,
    ) -> Pin<Box<dyn Future<Output = Result<u32>> + Send + 'a>> {
        let ctx = ctx.clone();
        Box::pin(async move { post_due(&ctx).await })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct HeldBill {
    pub id: String,
    pub day: String,
    pub state: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Waiting {
    id: String,
    order: String,
    number: String,
    day: String,
    net: Option<Decimal>,
    vat: Option<Decimal>,
    partner: String,
}

/// Hold the supplier's invoice until `day`, which is after today. The
/// supplier must already have opted in.
pub async fn hold(ctx: &Ctx, input: NewSupplierInvoice) -> Result<HeldBill> {
    let handle = ctx.handle();
    let number = tidy(Some(input.number.clone()))
        .ok_or_else(|| AppError::new("field.required").on_field("number"))?;
    let day = chrono::NaiveDate::parse_from_str(input.day.trim(), "%Y-%m-%d")
        .map_err(|_| AppError::new("purchase.bad_day").on_field("day"))?;
    if day <= ctx.today().date {
        return Err(AppError::new("purchase.hold_is_for_a_future_day").on_field("day"));
    }
    let day = day.to_string();
    let Ordered { partner, company } = ordered(handle, &input.id).await?;
    if !xlarge_module_partners::published::auto_post(handle, &partner).await? {
        return Err(AppError::new("purchase.partner_does_not_autopost").on_field("id"));
    }
    // The bill is the order's company's, as the invoice it becomes is, and its
    // number is unique there (spec 189): another company may hold the same one.
    let company = company::write_company(handle, Some(&company))?;
    if already(handle, &partner, &number, &company).await? {
        return Err(AppError::new("purchase.bill_already_held").on_field("number"));
    }
    let id = ids::new_id();
    let net = input.net.flatten().map(|amount| amount.to_string());
    let vat = input.vat.flatten().map(|amount| amount.to_string());
    let written = handle
        .conn()
        .query(
            "CREATE type::record('supplier_bill_draft', $id) SET
                 order = type::record('purchase_order', $order),
                 partner = type::record('partner', $partner),
                 number = $number, day = $day,
                 net = IF $net = NONE THEN NONE ELSE <decimal> $net END,
                 vat = IF $vat = NONE THEN NONE ELSE <decimal> $vat END,
                 state = 'draft',
                 company = type::record('company', $company)",
        )
        .bind(("id", id.clone()))
        .bind(("order", input.id.trim().to_string()))
        .bind(("partner", partner))
        .bind(("number", number))
        .bind(("day", day.clone()))
        .bind(("net", net))
        .bind(("vat", vat))
        .bind(("company", company))
        .await
        .map_err(AppError::from)?;
    written.check().map_err(AppError::from)?;
    Ok(HeldBill {
        id,
        day,
        state: "draft".into(),
    })
}

/// Enter every held bill whose day has arrived and whose supplier still
/// opts in. One that `enter` refuses is left, the rest are entered, and the
/// first refusal is the answer.
pub async fn post_due(ctx: &Ctx) -> Result<u32> {
    let handle = ctx.handle();
    let today = ctx.today().to_string();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, record::id(order) AS order, number, day,
                    net, vat, record::id(partner) AS partner
             FROM supplier_bill_draft
             WHERE state = 'draft' AND day <= $today AND {READ_IN}"
        ))
        .bind(("today", today))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let waiting: Vec<Waiting> = response.take(0).map_err(AppError::from)?;
    let mut posted = 0u32;
    let mut first = None;
    for row in waiting {
        if !xlarge_module_partners::published::auto_post(handle, &row.partner).await? {
            continue;
        }
        let entered = supplier_invoices::enter(
            ctx,
            NewSupplierInvoice {
                id: row.order.clone(),
                number: row.number.clone(),
                day: row.day.clone(),
                net: Some(row.net),
                vat: Some(row.vat),
            },
        )
        .await;
        let invoice = match entered {
            Ok(invoice) => invoice,
            Err(err) if err.status >= 500 => return Err(err),
            Err(err) => {
                first.get_or_insert(err);
                continue;
            }
        };
        let (open, companies) = company::bound(handle);
        let written = handle
            .conn()
            .query(format!(
                "UPDATE type::record('supplier_bill_draft', $id) SET
                     state = 'entered',
                     invoice = type::record('purchase_invoice', $invoice),
                     version = version + 1
                 WHERE state = 'draft' AND {READ_IN}"
            ))
            .bind(("id", row.id))
            .bind(("invoice", invoice.id))
            .bind(("xl_open", open))
            .bind(("xl_companies", companies))
            .await
            .map_err(AppError::from)?;
        written.check().map_err(AppError::from)?;
        posted += 1;
    }
    first.map_or(Ok(posted), Err)
}

/// Whom an order is placed with, and the company that placed it.
#[derive(Debug, Deserialize, SurrealValue)]
struct Ordered {
    partner: String,
    company: String,
}

async fn ordered(handle: &Handle, order: &str) -> Result<Ordered> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(partner) AS partner,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM type::record('purchase_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", order.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Ordered> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_order").on_field("id"))
}

async fn already(handle: &Handle, partner: &str, number: &str, company: &str) -> Result<bool> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(id) FROM supplier_bill_draft
             WHERE partner = type::record('partner', $partner)
               AND number = $number
               AND record::id(company ?? type::record('company', 'the')) = $company
             ORDER BY id LIMIT 1",
        )
        .bind(("partner", partner.to_string()))
        .bind(("number", number.to_string()))
        .bind(("company", company.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    Ok(found.is_some())
}
