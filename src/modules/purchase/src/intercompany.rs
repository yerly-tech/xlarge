//! Company B's bill for company A's issued invoice (spec 189).
//!
//! The bill has no purchase order: that shape exists only for this case.
//! It is written into B's company by the transaction that issues the invoice
//! (ADR 0050), so it is what the invoice was issued with. The unique index on
//! the source invoice is the second-bill wall. A person reads and posts it
//! through the company wall, and not before the invoice has its number: an
//! earlier version wrote the bill ahead of it. Posting accepts the draft and
//! writes the same books events a supplier invoice writes, in the bill's
//! company: stock or the cost of goods, the VAT, and the payable (spec 189).
//! A bill whose invoice withheld VAT is shown with what is withheld and is
//! not posted: the books have no account for that part yet.

use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use surrealdb::types::SurrealValue;
use xlarge_module_invoice::published::{Billed, Bills, Mirror, Written};
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

/// The bills purchase keeps. The host wires this into invoice's port.
pub struct CompanyBills;

/// One process-wide answer. The host holds it for the life of the process.
pub static BILLS: CompanyBills = CompanyBills;

impl Bills for CompanyBills {
    fn with_issue<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
        bill: Option<Mirror>,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>> {
        Box::pin(with_issue(handle, source, bill))
    }

    fn source_cancelled<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        let handle = handle.clone();
        let source = source.to_string();
        Box::pin(async move { cancel_source(&handle, &source).await })
    }
}

/// One intercompany bill, as a screen and a test read it.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct Bill {
    pub id: String,
    pub company: String,
    pub source: String,
    pub supplier: String,
    pub currency: String,
    pub issued_on: String,
    pub due_on: String,
    pub state: String,
    pub version: i64,
    /// The VAT the buyer withholds, the sum of the lines, in the bill's
    /// currency. The supplier is owed the gross less this.
    pub withheld: Decimal,
    pub lines: Vec<BillLine>,
}

/// One line copied from the source invoice.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct BillLine {
    pub id: String,
    pub position: i64,
    pub product: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate: Decimal,
    pub discount: Decimal,
    /// Copied from the invoice's line. Both absent when the line withholds
    /// nothing, and on a bill written before the fields were kept.
    pub withholding_code: Option<String>,
    pub withholding_fraction: Option<Decimal>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Head {
    id: String,
    state: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct StoredBill {
    id: String,
    company: String,
    source: String,
    supplier: String,
    currency: String,
    issued_on: String,
    due_on: String,
    state: String,
    version: i64,
}

const FIELDS: &str = "record::id(id) AS id, record::id(company) AS company, source, \
     record::id(supplier) AS supplier, currency, issued_on, due_on, state, version";

const LINE_FIELDS: &str = "record::id(id) AS id, position, \
     IF product = NONE THEN NONE ELSE record::id(product) END AS product, \
     qty, unit_price, vat_rate, discount, withholding_code, withholding_fraction";

/// The bill, when this request can see its company.
pub async fn get(handle: &Handle, id: &str) -> Result<Bill> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('intercompany_bill', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<StoredBill> = response.take(0).map_err(AppError::from)?;
    let found =
        found.ok_or_else(|| AppError::not_found("purchase.no_such_intercompany").on_field("id"))?;
    let lines = lines_of(handle, &found.id).await?;
    let places = crate::orders::places_of(handle, &found.currency).await?;
    let withheld = lines.iter().map(|line| withheld_of(line, places)).sum();
    Ok(Bill {
        id: found.id,
        company: found.company,
        source: found.source,
        supplier: found.supplier,
        currency: found.currency,
        issued_on: found.issued_on,
        due_on: found.due_on,
        state: found.state,
        version: found.version,
        withheld,
        lines,
    })
}

/// Accept the draft. The company wall is the same one a read uses: a person
/// who cannot see the bill cannot post it. The books events are a supplier
/// invoice's: stock or the cost of goods, the VAT, and the payable, in the
/// bill's own company (spec 189).
///
/// A bill that withholds VAT is refused. The supplier is owed the VAT less
/// the withheld part, and the withheld part belongs on an account the
/// accountant has not named yet. Posting the whole VAT would owe the
/// supplier too much, so nothing is posted.
///
/// A bill whose invoice has no number is refused too: it may still change.
pub async fn post(ctx: &Ctx, at: crate::model::At) -> Result<Bill> {
    let handle = ctx.handle();
    let found = get(handle, &at.id).await?;
    if found.version != at.version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if found.state != "draft" {
        return Err(AppError::new("purchase.intercompany_cannot_move").on_field("state"));
    }
    if !xlarge_module_invoice::published::has_a_number(handle, &found.source).await? {
        return Err(AppError::new("purchase.intercompany_not_issued"));
    }
    if found.lines.iter().any(withholds) {
        return Err(AppError::new("purchase.intercompany_withholding"));
    }
    let (stock, cost, vat) = in_base(ctx, &found).await?;
    let (open, companies) = company::bound(handle);
    let books_statement = books::statement();
    handle
        .guarded(format!(
            "LET $changed = (UPDATE type::record('intercompany_bill', $id) SET \
                 state = 'posted', version = version + 1 \
             WHERE {READ_IN} AND state = 'draft' AND version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{
                 THROW '{{\"code\":\"purchase.no_such_intercompany\",\"field\":\"id\"}}'
             }};
             IF type::decimal($stock_base) > 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id + ':stock';
                 LET $books_kind = $stock_kind;
                 LET $books_amount = type::decimal($stock_base);
                 {books_statement};
             }};
             IF type::decimal($cost_base) > 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id + ':cost';
                 LET $books_kind = $cost_kind;
                 LET $books_amount = type::decimal($cost_base);
                 {books_statement};
             }};
             IF type::decimal($vat_base) > 0dec {{
                 LET $books_document = 'supplier_invoice:' + $id;
                 LET $books_kind = $vat_kind;
                 LET $books_amount = type::decimal($vat_base);
                 {books_statement};
             }};"
        ))
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("stock_base", stock.to_string())
        .bind("cost_base", cost.to_string())
        .bind("vat_base", vat.to_string())
        .bind("stock_kind", books::kind::RECEIPT_STOCK)
        .bind("cost_kind", books::kind::DROPSHIP_COST)
        .bind("vat_kind", books::kind::SUPPLIER_VAT)
        .bind("books_day", found.issued_on)
        .bind("books_reference", found.source)
        .bind("books_partner", Some(found.supplier))
        .bind("books_company", found.company)
        .run()
        .await?;
    get(handle, &at.id).await
}

/// The bill's net split into stock and cost of goods, and its VAT, in the
/// workspace currency. A stocked or consumable line is stock. A service, or
/// a line with no product, is the cost of goods. Each line is rounded once,
/// the way a supplier invoice rounds, and the sum is what the books post.
async fn in_base(ctx: &Ctx, bill: &Bill) -> Result<(Decimal, Decimal, Decimal)> {
    let handle = ctx.handle();
    let places = crate::orders::places_of(handle, &bill.currency).await?;
    let mut stock = Decimal::ZERO;
    let mut cost = Decimal::ZERO;
    let mut vat = Decimal::ZERO;
    for line in &bill.lines {
        let (net, line_vat) = amounts_of(line, places);
        vat += line_vat;
        let stocked = match &line.product {
            Some(id) => is_stock(
                &xlarge_module_products::published::kind_of(handle, id)
                    .await?
                    .unwrap_or_else(|| "stocked".to_string()),
            ),
            None => false,
        };
        if stocked {
            stock += net;
        } else {
            cost += net;
        }
    }
    let base = crate::orders::base_of(ctx).await?;
    let base_places = crate::orders::places_of(handle, &base).await?;
    let rate = if bill.currency == base {
        Decimal::ONE
    } else {
        xlarge_module_currency::published::rate_on(handle, &bill.currency, &bill.issued_on)
            .await?
            .ok_or_else(|| {
                AppError::new("purchase.no_rate")
                    .with("currency", &bill.currency)
                    .on_field("day")
            })?
            .rate
    };
    let into = |amount: Decimal| crate::orders::money(amount * rate, base_places);
    Ok((into(stock), into(cost), into(vat)))
}

/// One line's net and VAT, each rounded once at the currency's places.
fn amounts_of(line: &BillLine, places: u32) -> (Decimal, Decimal) {
    let net = crate::orders::discounted(line.qty, line.unit_price, line.discount, places);
    let vat = crate::orders::money(net * line.vat_rate / Decimal::ONE_HUNDRED, places);
    (net, vat)
}

/// Whether the source invoice's line withheld VAT.
fn withholds(line: &BillLine) -> bool {
    line.withholding_code.is_some() || line.withholding_fraction.is_some()
}

/// The VAT the buyer withholds on one line: the fraction of the rounded VAT,
/// rounded half up, as the invoice works it out.
fn withheld_of(line: &BillLine, places: u32) -> Decimal {
    let (_, vat) = amounts_of(line, places);
    crate::orders::money(
        vat * line.withholding_fraction.unwrap_or(Decimal::ZERO),
        places,
    )
}

/// Stock and consumable goods take the warehouse account. A service does not.
fn is_stock(kind: &str) -> bool {
    kind == "stocked" || kind == "consumable"
}

async fn lines_of(handle: &Handle, id: &str) -> Result<Vec<BillLine>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {LINE_FIELDS} FROM intercompany_bill_line \
             WHERE bill = type::record('intercompany_bill', $id) ORDER BY position"
        ))
        .bind(("id", id.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// The bill for this source, across companies. The issuer need not belong
/// to B. The company wall is on [`get`] and [`post`]. A workspace that never
/// turned purchase on has no such table, and so no bill.
async fn find_by_source(handle: &Handle, source: &str) -> Result<Option<Head>> {
    let found: Vec<Head> = match handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, state FROM intercompany_bill \
             WHERE source = $source LIMIT 1",
        )
        .bind(("source", source.to_string()))
        .await
        .and_then(|mut response| response.take(0))
    {
        Ok(found) => found,
        Err(err) if err.to_string().contains("does not exist") => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    Ok(found.into_iter().next())
}

/// The bill of an invoice that is being issued, written whole. One an earlier
/// version left, with what the draft said then, goes first: the new one keeps
/// its id and moves its version, so a buyer who has it open is told. With no
/// company to bill it only goes. `intercompany_bill_kept` stops a posted one.
const WRITTEN_WITH_THE_ISSUE: &str = "
    LET $left_version = (SELECT VALUE version
        FROM type::record('intercompany_bill', $company_bill.id))[0] ?? 0;
    DELETE intercompany_bill_line
        WHERE bill = type::record('intercompany_bill', $company_bill.id);
    DELETE type::record('intercompany_bill', $company_bill.id);
    IF $company_bill.company != NONE {
        CREATE type::record('intercompany_bill', $company_bill.id) SET
            company = type::record('company', $company_bill.company),
            source = $company_bill.source,
            supplier = type::record('partner', $company_bill.supplier),
            currency = $company_bill.currency,
            issued_on = $company_bill.issued_on,
            due_on = $company_bill.due_on,
            state = 'draft',
            version = $left_version + 1;
        FOR $line IN $company_bill_lines {
            CREATE intercompany_bill_line SET
                bill = type::record('intercompany_bill', $company_bill.id),
                position = $line.position,
                product = $line.product,
                qty = $line.qty,
                unit_price = $line.unit_price,
                vat_rate = $line.vat_rate,
                discount = $line.discount,
                withholding_code = $line.withholding_code,
                withholding_fraction = $line.withholding_fraction;
        };
    };";

/// What the issue of `source` runs. A posted bill is left, with the warning.
/// Nothing can post one between this and the issue: the invoice has no number.
async fn with_issue(handle: &Handle, source: &str, bill: Option<Mirror>) -> Result<Billed> {
    let left = find_by_source(handle, source).await?;
    if left.as_ref().is_some_and(|left| left.state == "posted") {
        return Ok(Billed {
            write: None,
            warning: Some("purchase.intercompany_posted".into()),
        });
    }
    if left.is_none() && bill.is_none() {
        return Ok(Billed::default());
    }
    let id = left.map_or_else(xlarge_platform::new_id, |left| left.id);
    let mut values = json!({ "id": id, "source": source });
    if let Some(bill) = bill {
        values["company"] = json!(bill.company);
        values["supplier"] = json!(bill.supplier);
        values["currency"] = json!(bill.currency);
        values["issued_on"] = json!(bill.issued_on);
        values["due_on"] = json!(bill.due_on);
    }
    Ok(Billed {
        write: Some(Written {
            statement: WRITTEN_WITH_THE_ISSUE,
            bind: "company_bill",
            values,
        }),
        warning: None,
    })
}

/// Cancel a draft bill for this source. A posted bill is left as it is and
/// the warning code is the answer. No bill is nothing to do.
async fn cancel_source(handle: &Handle, source: &str) -> Result<Option<String>> {
    let Some(found) = find_by_source(handle, source).await? else {
        return Ok(None);
    };
    if found.state == "posted" {
        return Ok(Some("purchase.intercompany_posted".to_string()));
    }
    if found.state != "draft" {
        return Ok(None);
    }
    let mut response = handle
        .conn()
        .query(
            "UPDATE type::record('intercompany_bill', $id) SET state = 'cancelled', \
                 version = version + 1 WHERE state = 'draft'",
        )
        .bind(("id", found.id))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<serde_json::Value> = response.take(0).map_err(AppError::from)?;
    if changed.is_empty() {
        let again = find_by_source(handle, source).await?;
        if again.is_some_and(|row| row.state == "posted") {
            return Ok(Some("purchase.intercompany_posted".to_string()));
        }
    }
    Ok(None)
}
