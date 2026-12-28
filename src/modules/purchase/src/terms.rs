//! A payment term on a supplier's invoice (spec 178, A5). The term itself
//! lives with invoices. This copies it onto the bill and works the due days
//! out from the bill's own day. The bill's figures stay as entered. Applying
//! again replaces the copy, so the installments are not added twice.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::ApplyBillTerm;
use crate::orders::{money, places_of};

/// Copy a payment term onto a supplier's invoice. The schedule is what the
/// paper asks (net plus VAT), split in whole minor units.
pub async fn apply(
    ctx: &Ctx,
    input: ApplyBillTerm,
) -> Result<xlarge_module_invoice::published::PaymentSchedule> {
    let handle = ctx.handle();
    let bill = paper(handle, &input.id).await?;
    let term = xlarge_module_invoice::published::payment_term(handle, &input.term).await?;
    let places = places_of(handle, &bill.currency).await?;
    let total = money(bill.net + bill.vat, places);
    let schedule = xlarge_module_invoice::published::payment_schedule(
        &bill.day,
        total,
        places,
        &term.name,
        &term.lines,
        term.discount_percent,
        term.discount_days,
    )?;
    let lines: Vec<serde_json::Value> = term
        .lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            serde_json::json!({
                "id": ids::new_id(),
                "position": at + 1,
                "percent": line.percent.to_string(),
                "days": line.days,
            })
        })
        .collect();
    handle
        .guarded(
            "LET $bill = type::record('purchase_invoice', $id);
             LET $old = (SELECT VALUE id FROM purchase_invoice_term WHERE invoice = $bill);
             DELETE purchase_invoice_term_line WHERE term IN $old;
             DELETE purchase_invoice_term WHERE invoice = $bill;
             LET $term = type::record('purchase_invoice_term', $term_id);
             CREATE $term SET
                 invoice = $bill,
                 name = $name,
                 discount_percent = IF $set_discount THEN type::decimal($discount_percent) ELSE NONE END,
                 discount_days = IF $set_discount THEN $discount_days ELSE NONE END;
             FOR $line IN $lines {
                 CREATE type::record('purchase_invoice_term_line', $line.id) SET
                     term = $term,
                     position = $line.position,
                     percent = type::decimal($line.percent),
                     days = $line.days;
             };",
        )
        .bind("id", bill.id)
        .bind("term_id", ids::new_id())
        .bind("name", term.name)
        .bind("set_discount", schedule.discount.is_some())
        .bind(
            "discount_percent",
            schedule
                .discount
                .as_ref()
                .map(|discount| discount.percent.to_string())
                .unwrap_or_else(|| "0".to_string()),
        )
        .bind(
            "discount_days",
            schedule
                .discount
                .as_ref()
                .map(|discount| discount.days)
                .unwrap_or(0),
        )
        .bind("lines", lines)
        .run()
        .await?;
    Ok(schedule)
}

/// The schedule copied onto a bill, worked out again from what the paper asks.
/// None when no term was applied.
pub async fn of_bill(
    handle: &Handle,
    id: &str,
) -> Result<Option<xlarge_module_invoice::published::PaymentSchedule>> {
    let bill = match paper(handle, id).await {
        Ok(bill) => bill,
        Err(err) if err.code == "purchase.no_such_invoice" => return Ok(None),
        Err(err) => return Err(err),
    };
    #[derive(Debug, Deserialize, SurrealValue)]
    struct Head {
        id: String,
        name: String,
        discount_percent: Option<Decimal>,
        discount_days: Option<i64>,
    }
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, name, discount_percent, discount_days
             FROM purchase_invoice_term
             WHERE invoice = type::record('purchase_invoice', $id)",
        )
        .bind(("id", bill.id.clone()))
        .await
        .map_err(AppError::from)?;
    let heads: Vec<Head> = response.take(0).map_err(AppError::from)?;
    let Some(head) = heads.into_iter().next() else {
        return Ok(None);
    };
    let mut response = handle
        .conn()
        .query(
            "SELECT percent, days FROM purchase_invoice_term_line
             WHERE term = type::record('purchase_invoice_term', $term) ORDER BY position",
        )
        .bind(("term", head.id))
        .await
        .map_err(AppError::from)?;
    let lines: Vec<xlarge_module_invoice::published::PaymentInstallment> =
        response.take(0).map_err(AppError::from)?;
    if lines.is_empty() {
        return Ok(None);
    }
    let places = places_of(handle, &bill.currency).await?;
    xlarge_module_invoice::published::payment_schedule(
        &bill.day,
        money(bill.net + bill.vat, places),
        places,
        &head.name,
        &lines,
        head.discount_percent,
        head.discount_days,
    )
    .map(Some)
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Paper {
    id: String,
    day: String,
    currency: String,
    net: Decimal,
    vat: Decimal,
}

async fn paper(handle: &Handle, id: &str) -> Result<Paper> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, day, currency, net, vat
             FROM type::record('purchase_invoice', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Paper> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_invoice").on_field("id"))
}
