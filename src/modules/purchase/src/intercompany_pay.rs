//! Company A pays company B's supplier invoice from A's bank (spec 189).
//!
//! A does not hold the supplier payable, so A's entry debits the intercompany
//! receivable (136) in the name of B's company partner and credits A's bank.
//! B's entry debits the supplier (320) and credits the intercompany payable
//! (336). The two books events are one transaction, unique on this payment.
//! Both sides are reconciled because they commit together: the invoice's open
//! amount falls by what was paid, and the row stores `reconciled`.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use surrealdb::types::SurrealValue;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity;
use xlarge_platform::ids;

use crate::model::SupplierPayment;
use crate::orders::{places_of, tidy};

/// What the bank asks purchase to pay across companies.
pub struct IntercompanyPay {
    /// The company whose bank the money leaves. Company A.
    pub payer_company: String,
    /// The bank account's id. Purchase does not read the bank table.
    pub bank_account: String,
    /// The ledger code copied off that account when the money left.
    pub ledger_account: String,
    /// The bank account's currency.
    pub currency: String,
    /// Company B's supplier invoice.
    pub invoice: String,
    pub amount: Decimal,
    pub paid_on: String,
    pub reference: Option<String>,
}

/// The payment, as it was written. `reconciled` is true because both books
/// events committed with the row.
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[serde(rename_all = "camelCase")]
pub struct IntercompanyPayment {
    pub id: String,
    pub company: String,
    pub invoice: String,
    pub bank_account: String,
    pub ledger_account: String,
    pub amount: Decimal,
    pub paid_on: String,
    pub supplier: String,
    pub bill_company: String,
    pub counterparty: String,
    pub reference: Option<String>,
    pub payer_document: String,
    pub bill_document: String,
    pub reconciled: bool,
}

const FIELDS: &str = "record::id(id) AS id, record::id(company) AS company, \
     record::id(invoice) AS invoice, bank_account, ledger_account, amount, paid_on, \
     record::id(supplier) AS supplier, record::id(bill_company) AS bill_company, \
     record::id(counterparty) AS counterparty, reference, payer_document, bill_document, \
     reconciled";

/// Pay company B's supplier invoice from company A's bank. One pair, once.
pub async fn pay(ctx: &Ctx, input: IntercompanyPay) -> Result<IntercompanyPayment> {
    let handle = ctx.handle();
    let invoice = crate::payments::settled(handle, &input.invoice).await?;
    let bill_company = crate::wall::company_of(
        handle,
        "purchase_invoice",
        &invoice.id,
        "purchase.no_such_invoice",
    )
    .await?;
    let payer = input.payer_company.trim();
    // Before the amount, so a same-company call is not hidden by an open balance.
    if bill_company == payer {
        return Err(AppError::new("purchase.not_another_company").on_field("invoice"));
    }
    if !input
        .currency
        .trim()
        .eq_ignore_ascii_case(&invoice.currency)
    {
        return Err(AppError::new("purchase.intercompany_currency").on_field("account"));
    }
    if input.amount <= Decimal::ZERO {
        return Err(AppError::new("purchase.amount_must_be_positive").on_field("amount"));
    }
    let places = places_of(handle, &invoice.currency).await?;
    if input.amount.scale() > places && input.amount.normalize().scale() > places {
        return Err(AppError::new("purchase.amount_places")
            .with("places", places.to_string())
            .on_field("amount"));
    }
    if input.amount > invoice.open {
        return Err(AppError::new("purchase.pays_more_than_open")
            .with("open", invoice.open.to_string())
            .with("currency", &invoice.currency)
            .on_field("amount"));
    }
    let paid_on = day(&input.paid_on)?;
    if paid_on > ctx.today().to_string() {
        return Err(AppError::new("purchase.paid_in_the_future").on_field("paidOn"));
    }
    if crate::payments::month_closed(ctx, &paid_on).await? {
        return Err(AppError::new("purchase.month_closed")
            .with("period", paid_on[..7].to_string())
            .on_field("paidOn"));
    }
    let counterparty = identity::company_of(handle, &bill_company)
        .await?
        .partner
        .ok_or_else(|| {
            AppError::new("purchase.intercompany_needs_a_partner").on_field("invoice")
        })?;
    let company = company::write_company(handle, Some(payer))?;
    let id = ids::new_id();
    let payer_document = format!("intercompany_payment:{id}");
    let bill_document = format!("intercompany_payment:{id}:bill");
    let books = books::statement();
    handle
        .guarded(format!(
            "CREATE type::record('intercompany_payment', $pay.id) SET
                 company = type::record('company', $pay.company),
                 invoice = type::record('purchase_invoice', $pay.invoice),
                 bank_account = $pay.bank_account,
                 ledger_account = $pay.ledger,
                 amount = type::decimal($pay.amount),
                 paid_on = $pay.paid_on,
                 supplier = type::record('partner', $pay.supplier),
                 bill_company = type::record('company', $pay.bill_company),
                 counterparty = type::record('partner', $pay.counterparty),
                 created_by = type::record('app_user', $pay.by),
                 reference = $pay.reference ?? NONE,
                 payer_document = $pay.payer_document,
                 bill_document = $pay.bill_document,
                 reconciled = true;
             UPDATE type::record('purchase_invoice', $pay.invoice) SET version = version + 1;
             LET $books_document = $pay.payer_document;
             LET $books_kind = $pay.out_kind;
             LET $books_day = $pay.paid_on;
             LET $books_reference = $pay.reference ?? $pay.number;
             LET $books_partner = $pay.counterparty;
             LET $books_account = $pay.ledger;
             LET $books_company = $pay.company;
             LET $books_amount = type::decimal($pay.amount) * (IF ($pay.rate ?? NONE) = NONE THEN 1dec ELSE type::decimal($pay.rate) END);
             {books};
             LET $books_document = $pay.bill_document;
             LET $books_kind = $pay.bill_kind;
             LET $books_partner = $pay.supplier;
             LET $books_account = NONE;
             LET $books_company = $pay.bill_company;
             {books};"
        ))
        .bind(
            "pay",
            serde_json::json!({
                "id": id,
                "company": company,
                "invoice": invoice.id,
                "bank_account": input.bank_account.trim(),
                "ledger": input.ledger_account.trim(),
                "amount": input.amount.normalize().to_string(),
                "paid_on": paid_on,
                "supplier": invoice.partner,
                "bill_company": bill_company,
                "counterparty": counterparty,
                "by": ctx.principal().user,
                "reference": tidy(input.reference),
                "payer_document": payer_document,
                "bill_document": bill_document,
                "number": invoice.number,
                "rate": invoice.rate.map(|rate| rate.normalize().to_string()),
                "out_kind": books::kind::INTERCOMPANY_PAYMENT_OUT,
                "bill_kind": books::kind::INTERCOMPANY_PAYMENT_BILL,
            }),
        )
        .run()
        .await?;
    get(handle, &id).await
}

/// The payments company A made on this invoice. The row's company is A, and
/// a reader of B's bill still sees them: the invoice was already filtered.
pub(crate) async fn of_invoice(handle: &Handle, invoice: &str) -> Result<Vec<SupplierPayment>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(invoice) AS invoice, \
                    invoice.number AS invoice_number, invoice.currency AS currency, \
                    paid_on, amount, 'transfer' AS method, reference, \
                    created_by.email AS recorded_by, \
                    NONE AS voided_at, NONE AS voided_by, NONE AS void_reason, \
                    1 AS version, true AS live \
             FROM intercompany_payment \
             WHERE invoice = type::record('purchase_invoice', $id) \
             ORDER BY paid_on, id",
        )
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

async fn get(handle: &Handle, id: &str) -> Result<IntercompanyPayment> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('intercompany_payment', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<IntercompanyPayment> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_invoice").on_field("id"))
}

fn day(text: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("purchase.bad_day").on_field("paidOn"))
}
