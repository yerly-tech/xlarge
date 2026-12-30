//! A payment against one supplier invoice (spec 142).
//!
//! What is open is worked out, never stored: what the invoice asks, its net
//! and its VAT, minus payments that still count, minus the gross of returns
//! that name that invoice, and never below nought. What a return leaves over
//! is what the supplier owes the workspace, shown apart, and a payment does
//! not settle it. A payment above what is open is refused, by the action and
//! by the database. A mistake is voided with a reason by a manager or the
//! owner; the row stays, and it is never edited and never deleted. The same
//! transaction tells the books, 320 against the profile for how the money
//! left. A closed month refuses the payment and keeps the attempt as a finding.

use chrono::Datelike;
use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::identity::Role;
use xlarge_platform::ids;

use crate::model::{NewSupplierPayment, SupplierInvoiceView, SupplierPayment, VoidSupplierPayment};
use crate::orders::{places_of, tidy};

const FIELDS: &str = "record::id(id) AS id, record::id(invoice) AS invoice, \
     invoice.number AS invoice_number, invoice.currency AS currency, paid_on, amount, method, \
     reference, created_by.email AS recorded_by, \
     IF voided_at = NONE THEN NONE ELSE <string> voided_at END AS voided_at, \
     IF voided_by = NONE THEN NONE ELSE voided_by.email END AS voided_by, void_reason, version, \
     voided_at = NONE AS live";

/// How the money left. A cheque given is `cheque`; the books post it to 103.
pub const METHODS: [&str; 5] = ["cash", "transfer", "card", "cheque", "other"];

/// What an invoice comes to, and the payments recorded against it.
#[derive(Debug, Clone)]
pub struct Settled {
    pub id: String,
    pub number: String,
    pub currency: String,
    pub partner: String,
    /// The invoice's company. The books entry names it (spec 189).
    pub company: String,
    /// The invoice's rate into the workspace's currency, when it has one.
    pub rate: Option<Decimal>,
    /// What the paper asks, net and VAT, in the invoice's currency.
    pub gross: Decimal,
    pub paid: Decimal,
    pub returned: Decimal,
    /// Never below nought.
    pub open: Decimal,
    /// What the supplier owes the workspace, when returns pass what is open.
    pub credit: Decimal,
    pub version: i64,
    pub payments: Vec<SupplierPayment>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Head {
    id: String,
    number: String,
    currency: String,
    partner: String,
    company: String,
    net: Decimal,
    vat: Decimal,
    rate: Option<Decimal>,
    owed: Decimal,
    version: i64,
}

fn at_places(mut amount: Decimal, places: u32) -> Decimal {
    amount.rescale(places);
    amount
}

/// One supplier invoice and what is still open on it.
pub async fn settled(handle: &Handle, id: &str) -> Result<Settled> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, currency, record::id(partner) AS partner,
                    record::id(company ?? type::record('company', 'the')) AS company,
                    net, vat, rate, <decimal> owed AS owed, version
             FROM type::record('purchase_invoice', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id.trim().to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Option<Head> = response.take(0).map_err(AppError::from)?;
    let found =
        found.ok_or_else(|| AppError::not_found("purchase.no_such_invoice").on_field("id"))?;
    // An intercompany payment counts here too, or what came back is wrong:
    // `owed` already subtracts it (spec 189).
    let mut payments = list(handle, &found.id).await?;
    payments.extend(crate::intercompany_pay::of_invoice(handle, &found.id).await?);
    let places = places_of(handle, &found.currency).await?;
    let gross = at_places(found.net + found.vat, places);
    let paid = at_places(
        payments
            .iter()
            .filter(|payment| payment.live)
            .map(|payment| payment.amount)
            .sum(),
        places,
    );
    // `owed` is the one sum the database keeps: gross, less payments, less
    // returns. What came back is whatever that leaves beside what was paid.
    let returned = at_places(gross - paid - found.owed, places);
    let open = at_places(found.owed.max(Decimal::ZERO), places);
    let credit = at_places((-found.owed).max(Decimal::ZERO), places);
    Ok(Settled {
        id: found.id,
        number: found.number,
        currency: found.currency,
        partner: found.partner,
        company: found.company,
        rate: found.rate,
        gross,
        paid,
        returned,
        open,
        credit,
        version: found.version,
        payments,
    })
}

async fn list(handle: &Handle, invoice: &str) -> Result<Vec<SupplierPayment>> {
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM purchase_payment
             WHERE invoice = type::record('purchase_invoice', $id) ORDER BY created_at, id"
        ))
        .bind(("id", invoice.to_string()))
        .await
        .map_err(AppError::from)?;
    response.take(0).map_err(AppError::from)
}

/// One supplier invoice for its screen: the paper, what is still open, and
/// every payment recorded against it.
pub async fn shown(handle: &Handle, id: &str) -> Result<SupplierInvoiceView> {
    #[derive(Deserialize, SurrealValue)]
    struct Paper {
        day: String,
        net: Decimal,
        vat: Decimal,
    }
    let found = settled(handle, id).await?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT day, net, vat FROM type::record('purchase_invoice', $id) WHERE {READ_IN}"
        ))
        .bind(("id", found.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let paper: Option<Paper> = response.take(0).map_err(AppError::from)?;
    let paper =
        paper.ok_or_else(|| AppError::not_found("purchase.no_such_invoice").on_field("id"))?;
    Ok(SupplierInvoiceView {
        payable: found.open > Decimal::ZERO,
        id: found.id.clone(),
        number: found.number,
        day: paper.day,
        currency: found.currency,
        net: paper.net,
        vat: paper.vat,
        open: found.open,
        credit: found.credit,
        payments: found.payments,
        terms: crate::terms::of_bill(handle, &found.id).await?,
    })
}

/// One payment, reached through its supplier invoice (spec 189). Read on the
/// editor connection, which sees the invoice of every company; the predicate is
/// the wall.
pub async fn payment(handle: &Handle, id: &str) -> Result<SupplierPayment> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {FIELDS} FROM type::record('purchase_payment', $id)
             WHERE ($xl_open = true
                    OR record::id(invoice.company ?? type::record('company', 'the')) IN $xl_companies)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<SupplierPayment> = response.take(0).map_err(AppError::from)?;
    found.ok_or_else(|| AppError::not_found("purchase.no_such_payment").on_field("id"))
}

fn day(text: &str) -> Result<String> {
    chrono::NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map(|day| day.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::new("purchase.bad_day").on_field("paidOn"))
}

/// The payment, and the invoice's version moved with it, so two payments at
/// once meet on one row. The database then refuses the one that would pass
/// what the first left open (`purchase_payment_within_what_is_open`).
pub(crate) const PAYMENT_RECORDED: &str =
    "CREATE type::record('purchase_payment', $supplier_payment.id) SET
         invoice = type::record('purchase_invoice', $supplier_payment.invoice),
         paid_on = $supplier_payment.paid_on,
         amount = type::decimal($supplier_payment.amount),
         method = $supplier_payment.method,
         reference = $supplier_payment.reference ?? NONE,
         created_by = type::record('app_user', $supplier_payment.by);
     UPDATE type::record('purchase_invoice', $supplier_payment.invoice) SET version = version + 1;";

/// A payment checked and written down, not yet run. A module whose own write
/// must land with it runs `PAYMENT_RECORDED` inside its own transaction.
pub(crate) struct PaymentWrite {
    pub id: String,
    pub values: serde_json::Value,
}

pub(crate) async fn payment_write(ctx: &Ctx, input: NewSupplierPayment) -> Result<PaymentWrite> {
    let handle = ctx.handle();
    let invoice = settled(handle, &input.id).await?;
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
    let method = input.method.trim().to_ascii_lowercase();
    if !METHODS.contains(&method.as_str()) {
        return Err(AppError::new("purchase.no_such_method").on_field("method"));
    }
    let paid_on = day(&input.paid_on)?;
    if paid_on > ctx.today().to_string() {
        return Err(AppError::new("purchase.paid_in_the_future").on_field("paidOn"));
    }
    // A closed month stays closed. The payment is not recorded and its day is
    // not moved; the books keep the attempt so the check can name it (spec 142).
    if month_closed(ctx, &paid_on).await? {
        refused(ctx, &invoice, &paid_on, input.amount).await?;
        return Err(AppError::new("purchase.month_closed")
            .with("period", paid_on[..7].to_string())
            .on_field("paidOn"));
    }
    let id = ids::new_id();
    Ok(PaymentWrite {
        id: id.clone(),
        values: serde_json::json!({
            "id": id,
            "invoice": invoice.id,
            "paid_on": paid_on,
            "amount": input.amount.normalize().to_string(),
            "method": method,
            "kind": kind_of(&method, false),
            "reference": tidy(input.reference),
            "number": invoice.number,
            "partner": invoice.partner,
            "company": invoice.company,
            "rate": invoice.rate.map(|rate| rate.normalize().to_string()),
            "by": ctx.principal().user,
        }),
    })
}

/// The payment and what the books are owed, as one statement. The bank's
/// confirm runs the same words inside its own transaction (spec 142).
pub(crate) fn recorded_statement() -> String {
    let books = books::statement();
    format!(
        "{PAYMENT_RECORDED}
         LET $books_document = 'supplier_payment:' + $supplier_payment.id;
         LET $books_kind = $supplier_payment.kind;
         LET $books_day = $supplier_payment.paid_on;
         LET $books_reference = $supplier_payment.reference ?? $supplier_payment.number;
         LET $books_partner = $supplier_payment.partner;
         LET $books_company = $supplier_payment.company;
         LET $books_amount = type::decimal($supplier_payment.amount) * (IF ($supplier_payment.rate ?? NONE) = NONE THEN 1dec ELSE type::decimal($supplier_payment.rate) END);
         {books}"
    )
}

/// Money that left against a supplier invoice, never more than is open.
pub async fn record(ctx: &Ctx, input: NewSupplierPayment) -> Result<SupplierPayment> {
    let handle = ctx.handle();
    let write = payment_write(ctx, input).await?;
    handle
        .guarded(recorded_statement())
        .bind("supplier_payment", write.values)
        .run()
        .await?;
    payment(handle, &write.id).await
}

/// The payment voided and its invoice's version moved, read as `$voided_payment`.
pub(crate) const PAYMENT_VOIDED: &str =
    "UPDATE type::record('purchase_payment', $voided_payment.id) SET voided_at = time::now(),
         voided_by = type::record('app_user', $voided_payment.by),
         void_reason = $voided_payment.reason, version = version + 1;
     UPDATE type::record('purchase_invoice', $voided_payment.invoice) SET version = version + 1;";

pub(crate) async fn void_write(ctx: &Ctx, input: VoidSupplierPayment) -> Result<serde_json::Value> {
    let found = payment(ctx.handle(), &input.id).await?;
    if found.version != input.version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if !found.live {
        return Err(AppError::new("purchase.already_voided").on_field("voidReason"));
    }
    let reason = tidy(input.void_reason)
        .ok_or_else(|| AppError::new("purchase.void_needs_a_reason").on_field("voidReason"))?;
    let invoice = settled(ctx.handle(), &found.invoice).await?;
    // The reversal is another entry, in an open month. The closed month's
    // payment, and the invoice's VAT, stay where they were posted.
    let day = reversal_day(ctx).await?;
    Ok(serde_json::json!({
        "id": found.id,
        "invoice": found.invoice,
        "by": ctx.principal().user,
        "reason": reason,
        "kind": kind_of(&found.method, true),
        "day": day,
        "amount": found.amount.normalize().to_string(),
        "rate": invoice.rate.map(|rate| rate.normalize().to_string()),
        "partner": invoice.partner,
        "company": invoice.company,
        "number": invoice.number,
    }))
}

/// The void and the opposite books entry, as one statement. Undoing a bank
/// match runs the same words (spec 142).
pub(crate) fn voided_statement() -> String {
    let books = books::statement();
    format!(
        "{PAYMENT_VOIDED}
         LET $books_document = 'supplier_payment:' + $voided_payment.id + ':void';
         LET $books_kind = $voided_payment.kind;
         LET $books_day = $voided_payment.day;
         LET $books_reference = $voided_payment.number;
         LET $books_partner = $voided_payment.partner;
         LET $books_company = $voided_payment.company;
         LET $books_amount = type::decimal($voided_payment.amount) * (IF ($voided_payment.rate ?? NONE) = NONE THEN 1dec ELSE type::decimal($voided_payment.rate) END);
         {books}"
    )
}

/// A payment that was a mistake stops counting. The row stays, with who voided
/// it, when and why. A manager or the owner does it. Undoing a bank match
/// voids through the door instead: matching is the accountant's.
pub async fn void(ctx: &Ctx, input: VoidSupplierPayment) -> Result<SupplierPayment> {
    if !matches!(ctx.role(), Role::Owner | Role::Manager) {
        return Err(AppError::forbidden("purchase.void_needs_a_manager"));
    }
    let handle = ctx.handle();
    let values = void_write(ctx, input).await?;
    let id = values["id"].as_str().unwrap_or_default().to_string();
    handle
        .guarded(voided_statement())
        .bind("voided_payment", values)
        .run()
        .await?;
    payment(handle, &id).await
}

/// How the money left, as the posting profile the books post it by.
fn kind_of(method: &str, back: bool) -> &'static str {
    use books::kind::{
        SUPPLIER_PAYMENT_CARD, SUPPLIER_PAYMENT_CARD_BACK, SUPPLIER_PAYMENT_CASH,
        SUPPLIER_PAYMENT_CASH_BACK, SUPPLIER_PAYMENT_CHEQUE, SUPPLIER_PAYMENT_CHEQUE_BACK,
        SUPPLIER_PAYMENT_OTHER, SUPPLIER_PAYMENT_OTHER_BACK, SUPPLIER_PAYMENT_TRANSFER,
        SUPPLIER_PAYMENT_TRANSFER_BACK,
    };
    match (method, back) {
        ("cash", false) => SUPPLIER_PAYMENT_CASH,
        ("transfer", false) => SUPPLIER_PAYMENT_TRANSFER,
        ("card", false) => SUPPLIER_PAYMENT_CARD,
        ("cheque", false) => SUPPLIER_PAYMENT_CHEQUE,
        ("other", false) => SUPPLIER_PAYMENT_OTHER,
        ("cash", true) => SUPPLIER_PAYMENT_CASH_BACK,
        ("transfer", true) => SUPPLIER_PAYMENT_TRANSFER_BACK,
        ("card", true) => SUPPLIER_PAYMENT_CARD_BACK,
        ("cheque", true) => SUPPLIER_PAYMENT_CHEQUE_BACK,
        ("other", true) => SUPPLIER_PAYMENT_OTHER_BACK,
        _ => SUPPLIER_PAYMENT_OTHER,
    }
}

/// Whether the ledger has closed the month of this day. With no ledger, no
/// month is closed.
pub(crate) async fn month_closed(ctx: &Ctx, day: &str) -> Result<bool> {
    if day.len() < 7 || !ctx.workspace_keeps_records("accounting").await? {
        return Ok(false);
    }
    xlarge_module_accounting::published::month_is_closed(ctx.handle(), &day[..7]).await
}

/// The day a void's reversal is written. Today, when today is open; otherwise
/// the first day of the next month that is open. The payment's own day stays.
async fn reversal_day(ctx: &Ctx) -> Result<String> {
    let today = ctx.today().to_string();
    if !month_closed(ctx, &today).await? {
        return Ok(today);
    }
    let mut day = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d")
        .map_err(|_| AppError::new("purchase.bad_day").on_field("paidOn"))?;
    for _ in 0..36 {
        day = day.with_day(1).unwrap_or(day) + chrono::Months::new(1);
        let text = day.format("%Y-%m-%d").to_string();
        if !month_closed(ctx, &text).await? {
            return Ok(text);
        }
    }
    Err(AppError::new("purchase.month_closed")
        .with("period", today[..7].to_string())
        .on_field("paidOn"))
}

/// The refused attempt, for the ledger's check. Not a payment, and not posted.
async fn refused(ctx: &Ctx, invoice: &Settled, paid_on: &str, amount: Decimal) -> Result<()> {
    let books = books::statement();
    ctx.handle()
        .guarded(format!(
            "LET $books_document = $refused_payment.document;
             LET $books_kind = $refused_payment.kind;
             LET $books_day = $refused_payment.paid_on;
             LET $books_reference = $refused_payment.number;
             LET $books_partner = $refused_payment.partner;
             LET $books_company = $refused_payment.company;
             LET $books_amount = type::decimal($refused_payment.amount) * (IF ($refused_payment.rate ?? NONE) = NONE THEN 1dec ELSE type::decimal($refused_payment.rate) END);
             {books}"
        ))
        .bind(
            "refused_payment",
            serde_json::json!({
                "document": format!("supplier_payment_refused:{}", ids::new_id()),
                "kind": books::kind::SUPPLIER_PAYMENT_REFUSED,
                "paid_on": paid_on,
                "amount": amount.normalize().to_string(),
                "rate": invoice.rate.map(|rate| rate.normalize().to_string()),
                "partner": invoice.partner,
                "company": invoice.company,
                "number": invoice.number,
            }),
        )
        .run()
        .await?;
    Ok(())
}
