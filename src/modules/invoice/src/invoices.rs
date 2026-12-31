//! Invoices (spec 020).
//!
//! A draft, written by hand or once from a confirmed sales order, with the
//! customer as they are on that day (docs/invariants.md 385) and a due day from
//! its payment terms (394). Issuing counts those days again from the issue
//! day (411). The invoice takes its profile — e-Fatura for a
//! customer marked as an e-invoice user, export for one abroad, e-Archive for
//! anybody else — and its number from that profile's gapless yearly series:
//! three letters, the year and nine digits (386–389). An invoice in another
//! currency keeps the Central Bank's buying rate of its issue day, typed in
//! until spec 023 fetches it, with its kind and its day (the Yerly Tech
//! session). Issued, it changes no more; it may be cancelled before it is
//! sent, keeping its number (397, 398).

use rust_decimal::Decimal;
use rust_decimal::RoundingStrategy;
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::{Guarded, Handle};
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::page::{Cursor, Listing, Page};
use xlarge_platform::{ids, series};

use crate::model::{
    At, Invoice, InvoiceChange, InvoiceFilter, InvoiceRow, InvoiceSummary, Issuing, Line, LineRow,
    NewInvoice, NewLine, VatShare, WithholdingCode,
};

const FIELDS: &str = "record::id(id) AS id, number, profile, state, brought ?? false AS brought, \
     record::id(partner) AS partner, \
     IF sales_order = NONE THEN NONE ELSE record::id(sales_order) END AS sales_order, \
     IF sales_order = NONE THEN NONE ELSE sales_order.code END AS sales_order_code, \
     currency, base_currency, places, \
     IF salesperson = NONE THEN NONE ELSE record::id(salesperson) END AS salesperson, \
     rate, rate_kind, rate_day, written_on, issued_on, payment_days, \
     due_on, payment_term_name, payment_discount_percent, payment_discount_days, \
     IF payment_term = NONE THEN NONE ELSE record::id(payment_term) END AS payment_term, \
     note, rounding ?? 0dec AS rounding, rounding_account, incoterm, \
     transport_mode, sold_abroad, file_rules, \
     auto_post ?? 'no' AS auto_post, post_on, \
     post_refused, post_refused_params, \
     customer_name, customer_tax_number, customer_tax_office, customer_address, \
     customer_city, customer_district, customer_first_name, customer_family_name, \
     customer_country, customer_e_invoice, cancelled_on, kind, refers_to_number, \
     refers_to_date, registered_export ?? false AS registered_export, \
     seller_account.iban AS seller_iban, seller_account.bic AS seller_bic, version";

const LINE_FIELDS: &str = "record::id(id) AS id, position, \
     IF product = NONE THEN NONE ELSE product.sku END AS product, description, qty, unit, \
     unit_price, discount, vat_code, vat_rate, exemption_code, exemption_reason, customs_code, \
     withholding_code, withholding_fraction, declaration_tag, vat_formula, \
     line_kind ?? 'product' AS line_kind, signed_gross, loyalty_discount ?? 0 AS loyalty_discount, \
     IF down_payment = NONE THEN NONE ELSE record::id(down_payment) END AS down_payment";

/// What each profile's series is called.
/// The series an invoice of each profile is numbered from.
pub(crate) const SERIES: [&str; 3] = ["invoice.efatura", "invoice.earsiv", "invoice.export"];

pub(crate) fn series_of(profile: &str) -> &'static str {
    match profile {
        "efatura" | "ticari" | "kamu" => "invoice.efatura",
        "export" => "invoice.export",
        _ => "invoice.earsiv",
    }
}

pub(crate) fn tidy(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

/// Write a line share of a loyalty code discount on a draft (spec 200). A
/// published door may only read, so the write lives here.
pub(crate) async fn set_line_loyalty(
    ctx: &Ctx,
    line: &str,
    invoice: &str,
    loyalty: i64,
) -> Result<()> {
    let found = get(ctx.handle(), invoice).await?;
    let said = found
        .lines
        .iter()
        .find(|one| one.row.id == line)
        .map_or("", |one| one.row.description.as_str());
    let loyalty = loyalty_at(ctx.handle(), &found.row, loyalty, said).await?;
    let _turn = xlarge_platform::series::hold(ctx.handle()).await;
    onto(ctx.handle(), &found.row)
        .and(
            "UPDATE type::record('invoice_line', $line) SET loyalty_discount = $loyalty
             WHERE invoice = type::record('invoice', $invoice)",
        )
        .bind("line", line.to_string())
        .bind("invoice", invoice.to_string())
        .bind("loyalty", loyalty)
        .run()
        .await?;
    Ok(())
}

async fn base_of(ctx: &Ctx) -> Result<String> {
    Ok(xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency)
}

pub(crate) async fn places_of(handle: &Handle, currency: &str) -> Result<u32> {
    Ok(xlarge_module_currency::published::by_code(handle, currency)
        .await?
        .and_then(|found| u32::try_from(found.places).ok())
        .unwrap_or(2))
}

/// The places the tax authority's file prints an amount at.
const FILE_PLACES: u32 = 2;

/// How many places a new invoice's amounts are rounded to. A workspace that
/// keeps its books in lira files its invoices, and the file prints two
/// decimals, so a currency of three (a dinar) is counted at two from the first
/// line on: what the draft shows is what the file says, what the invoice keeps
/// and what the books post. Another workspace's keep their currency's own.
pub(crate) async fn file_places_of(handle: &Handle, currency: &str, base: &str) -> Result<u32> {
    Ok(file_places(places_of(handle, currency).await?, base))
}

/// Notes start with the places saved on the sale.
pub(crate) fn file_places(own: u32, base: &str) -> u32 {
    if base == "TRY" {
        own.min(FILE_PLACES)
    } else {
        own
    }
}

/// An amount that comes from elsewhere (a payment, an order's discount) and is
/// finer than the invoice counts cannot be written on it rightly, so it is
/// refused with the line it is on.
pub(crate) fn fits(amount: Decimal, places: u32, line: &str, currency: &str) -> Result<()> {
    if amount.normalize().scale() <= places {
        return Ok(());
    }
    Err(AppError::new("invoice.file_has_two_places")
        .with("line", line)
        .with("amount", amount.normalize().to_string())
        .with("currency", currency)
        .on_field("lines"))
}

/// The start of a write to a draft's lines: the draft is held to what it was
/// when the line's amounts were asked whether they fit it, still a draft, in
/// the same currency at the same places. Somebody who changed it in between is
/// found inside the write's own transaction, and nothing is written. The caller
/// adds its statements with `and`, and holds the workspace's turn, as an issue
/// and a change of currency do: a new line meets no row of theirs, so the
/// database alone would let both through.
pub(crate) fn onto<'a>(handle: &'a Handle, draft: &InvoiceRow) -> Guarded<'a> {
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $onto_now = (SELECT state, currency, places
                 FROM type::record('invoice', $onto.id) WHERE {READ_IN})[0];
             IF $onto_now = NONE OR $onto_now.state != 'draft'
                 OR $onto_now.currency != $onto.currency OR $onto_now.places != $onto.places {{
                 THROW '{{\"code\":\"invoice.stale\",\"field\":\"version\"}}'
             }}"
        ))
        .bind(
            "onto",
            serde_json::json!({
                "id": draft.id, "currency": draft.currency, "places": draft.places,
            }),
        )
        .bind("xl_open", open)
        .bind("xl_companies", companies)
}

/// What each discount kept in minor units is in another currency of `places`:
/// the same amount. One that has no such amount refuses the change before
/// anything is written, and so does an advance taken off, whose gross is typed
/// and never rounded.
fn rescaled(found: &Invoice, currency: &str, places: u32) -> Result<Vec<serde_json::Value>> {
    let from = u32::try_from(found.row.places).unwrap_or(2);
    let mut out = Vec::new();
    for line in &found.lines {
        let row = &line.row;
        let off = xlarge_module_sales::published::money_of(row.loyalty_discount, from);
        for amount in [off, row.signed_gross.unwrap_or(Decimal::ZERO).abs()] {
            if amount.normalize().scale() > places {
                return Err(AppError::new("invoice.currency_does_not_fit")
                    .with("line", &row.description)
                    .with("amount", amount.normalize().to_string())
                    .with("currency", currency)
                    .on_field("currency"));
            }
        }
        if row.loyalty_discount != 0 {
            out.push(serde_json::json!({
                "id": row.id, "loyalty": crate::allocation::minor(off, places)?,
            }));
        }
    }
    Ok(out)
}

/// A discount in the currency's own minor units, in the invoice's.
pub(crate) async fn loyalty_at(
    handle: &Handle,
    invoice: &InvoiceRow,
    loyalty: i64,
    line: &str,
) -> Result<i64> {
    let own = places_of(handle, &invoice.currency).await?;
    let places = u32::try_from(invoice.places).unwrap_or(2);
    if own == places || loyalty == 0 {
        return Ok(loyalty);
    }
    let amount = xlarge_module_sales::published::money_of(loyalty, own);
    fits(amount, places, line, &invoice.currency)?;
    crate::allocation::minor(amount, places)
}

pub(crate) fn day_after(day: &str, days: i64) -> Result<String> {
    let start = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d")
        .map_err(|_| AppError::internal("invoice.bad_day"))?;
    Ok((start + chrono::Duration::days(days))
        .format("%Y-%m-%d")
        .to_string())
}

async fn currency_named(handle: &Handle, given: Option<&str>, base: &str) -> Result<String> {
    let code = given
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .unwrap_or(base)
        .to_ascii_uppercase();
    if !xlarge_module_currency::published::offered(handle, &code, base).await? {
        return Err(AppError::new("invoice.currency_not_offered")
            .with("currency", &code)
            .on_field("currency"));
    }
    Ok(code)
}

/// The customer as an invoice names them today: the partner's own details,
/// read through its door, and what invoice keeps on it.
pub(crate) struct Customer {
    id: String,
    name: String,
    tax_number: Option<String>,
    tax_office: Option<String>,
    address: Option<String>,
    city: Option<String>,
    district: Option<String>,
    first_name: Option<String>,
    family_name: Option<String>,
    country: String,
    e_invoice: bool,
}

/// Whether this partner kind may be invoiced: `customer` or `both`.
pub(crate) fn customer_kind(kind: Option<&str>) -> Result<()> {
    match kind {
        Some(k)
            if xlarge_module_partners::published::Party::Customer
                .kinds()
                .contains(&k) =>
        {
            Ok(())
        }
        Some(_) => Err(AppError::new("invoice.not_a_customer").on_field("partner")),
        None => Err(AppError::not_found("invoice.no_such_partner").on_field("partner")),
    }
}

pub(crate) async fn customer_named(handle: &Handle, id: &str) -> Result<Customer> {
    let kind = xlarge_module_partners::published::kind_of(handle, id).await?;
    customer_kind(kind.as_deref())?;
    let fiscal = xlarge_module_partners::published::fiscal_of(handle, id)
        .await?
        .ok_or_else(|| AppError::not_found("invoice.no_such_partner").on_field("partner"))?;
    let own = crate::identity::partner_fiscal(handle, id).await?;
    Ok(Customer {
        id: fiscal.id,
        name: fiscal.name,
        tax_number: fiscal.tax_number,
        tax_office: own.tax_office,
        address: fiscal.address,
        city: fiscal.city,
        district: fiscal.district,
        first_name: fiscal.first_name,
        family_name: fiscal.family_name,
        country: own.country,
        e_invoice: own.e_invoice,
    })
}

/// Local amounts need no conversion, even on a restored row with a rate.
pub(crate) fn exchange_rate(
    currency: &str,
    base: &str,
    stored: Option<Decimal>,
) -> Option<Decimal> {
    if currency.eq_ignore_ascii_case(base) {
        None
    } else {
        stored
    }
}

pub(crate) async fn row(handle: &Handle, id: &str) -> Result<InvoiceRow> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM invoice WHERE id = type::record('invoice', $id) AND {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<InvoiceRow> = response.take(0).map_err(AppError::from)?;
    let mut found =
        found.ok_or_else(|| AppError::not_found("invoice.no_such_invoice").on_field("id"))?;
    found.rate = exchange_rate(&found.currency, &found.base_currency, found.rate);
    // `app_user` grants nothing to this session (spec 177). The id is on the
    // invoice; the address is read on the editor connection.
    if let Some(person) = found.salesperson.clone()
        && let Ok(user) = xlarge_platform::identity::get_by_id(handle, &person).await
    {
        found.salesperson = Some(user.email);
    }
    Ok(found)
}

/// The company stored on this invoice. A row from before the field is
/// `company:the`. A company this request cannot see is the same as no invoice.
pub(crate) async fn company_of(handle: &Handle, id: &str) -> Result<String> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(company ?? type::record('company', 'the')) \
             FROM invoice WHERE id = type::record('invoice', $id) AND {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<String> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("invoice.no_such_invoice").on_field("id"))
}

mod drafts;
mod editing;
mod figures;
mod issuing;
mod orders;
mod rates;
mod reading;

pub use drafts::*;
pub use editing::*;
pub(crate) use figures::{Base, KEEP_FIGURES, at_issue, figures_of};
pub use figures::{backfill_figures, drafts_at_the_file_s_places, keep_figures};
pub use issuing::*;
pub use orders::*;
pub use rates::*;
pub use reading::*;

#[cfg(test)]
mod withholding_load;
