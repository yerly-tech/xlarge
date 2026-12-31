//! A debit note on a supplier's invoice (spec 196).
//!
//! The person chooses the day. The number comes from `purchase.debit`
//! (DBT, the year of that day, nine digits). The net and the VAT raise
//! what is still open on the invoice. The note and its price-difference and
//! input-VAT posting are written together, in the invoice's currency and rate.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::{ids, series};

use crate::orders::{base_of, money, places_of};

/// What the person asks: the supplier's invoice, the day, and the extra
/// net and VAT in that invoice's currency.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewDebit {
    pub id: String,
    pub day: String,
    pub net: Decimal,
    pub vat: Decimal,
    #[serde(default)]
    pub reason: Option<String>,
}

/// The note as it was written.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct DebitNote {
    pub id: String,
    pub invoice: String,
    pub number: String,
    pub day: String,
    pub net: Decimal,
    pub vat: Decimal,
    pub reason: Option<String>,
}

fn named_day(day: &str) -> bool {
    day.len() == 10
        && day.as_bytes()[4] == b'-'
        && day.as_bytes()[7] == b'-'
        && day
            .chars()
            .enumerate()
            .all(|(at, c)| at == 4 || at == 7 || c.is_ascii_digit())
        && chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok()
}

#[derive(Debug, Deserialize, SurrealValue)]
struct InvoiceMoney {
    currency: String,
    rate: Option<Decimal>,
    partner: String,
}

async fn invoice_money(handle: &Handle, id: &str) -> Result<InvoiceMoney> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT currency, rate, record::id(partner) AS partner
             FROM type::record('purchase_invoice', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<InvoiceMoney> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_invoice").on_field("id"))
}

async fn load(handle: &Handle, id: &str) -> Result<DebitNote> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(invoice) AS invoice, number, day, net, vat, reason
             FROM type::record('purchase_debit_note', $id)",
        )
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<DebitNote> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_invoice").on_field("id"))
}

/// Write the debit note and number it from the dedicated series.
pub async fn issue(ctx: &Ctx, input: NewDebit) -> Result<DebitNote> {
    let handle = ctx.handle();
    let day = input.day.trim();
    if !named_day(day) {
        return Err(AppError::new("purchase.bad_day").on_field("day"));
    }
    let day = day.to_string();
    let invoice = input.id.trim().to_string();
    if invoice.is_empty() {
        return Err(AppError::new("field.required").on_field("id"));
    }
    let company = crate::wall::company_of(
        handle,
        "purchase_invoice",
        &invoice,
        "purchase.no_such_invoice",
    )
    .await?;
    let paper = invoice_money(handle, &invoice).await?;
    let places = places_of(handle, &paper.currency).await?;
    let net = money(input.net, places);
    let vat = money(input.vat, places);
    if net < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("net"));
    }
    if vat < Decimal::ZERO {
        return Err(AppError::new("purchase.amount_negative").on_field("vat"));
    }
    if net + vat <= Decimal::ZERO {
        return Err(AppError::new("purchase.debit_empty").on_field("net"));
    }
    let base = base_of(ctx).await?;
    let base_places = places_of(handle, &base).await?;
    let rate = paper.rate.unwrap_or(Decimal::ONE);
    let net_base = money(net * rate, base_places);
    let vat_base = money(vat * rate, base_places);
    let gross_base = net_base + vat_base;
    let reason = input
        .reason
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty());
    let key = company::series_key("purchase.debit", &company);
    series::ensure_fixed(
        handle,
        series::NewSeries {
            key: key.clone(),
            prefix: String::new(),
            padding: 9,
            reset: series::Reset::Yearly,
            show_period: false,
        },
    )
    .await?;
    let year: String = day.chars().take(4).collect();
    let take = series::taking(&key, &year, "sequence")?;
    let _one_at_a_time = series::hold(handle).await;
    series::resume(handle, &key, &year, async {
        handle
            .conn()
            .query(
                "SELECT VALUE number FROM purchase_debit_note
             WHERE company = type::record('company', $company)",
            )
            .bind(("company", company.clone()))
            .await?
            .check()
    })
    .await?;
    let id = ids::new_id();
    let books = books::statement();
    handle
        .guarded(format!(
            "{take}
             LET $number = 'DBT' + $year + $sequence;
             CREATE type::record('purchase_debit_note', $id) SET
                 invoice = type::record('purchase_invoice', $invoice),
                 number = $number, day = $day,
                 net = <decimal> $net, vat = <decimal> $vat,
                 reason = IF string::len(string::trim($reason)) = 0 THEN NONE ELSE string::trim($reason) END,
                 company = type::record('company', $company),
                 created_by = type::record('app_user', $by);
             LET $books_day = $day;
             LET $books_reference = $number;
             IF type::decimal($gross_base) > 0dec {{
                 LET $books_document = 'supplier_debit_note:' + $id;
                 LET $books_kind = $debit_kind;
                 LET $books_amount = type::decimal($gross_base);
                 LET $books_vat = type::decimal($vat_base);
                 {books};
             }};"
        ))
        .bind("id", id.clone())
        .bind("year", year)
        .bind("invoice", invoice)
        .bind("day", day)
        .bind("net", net.to_string())
        .bind("vat", vat.to_string())
        .bind("gross_base", gross_base.to_string())
        .bind("vat_base", vat_base.to_string())
        .bind("reason", reason.unwrap_or_default())
        .bind("books_company", company.clone())
        .bind("company", company)
        .bind("by", ctx.principal().user.clone())
        .bind("debit_kind", books::kind::SUPPLIER_DEBIT)
        .bind("books_partner", Some(paper.partner))
        .run()
        .await?;
    load(handle, &id).await
}
