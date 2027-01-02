//! What another module may ask of this one (contract rule 10): the customer
//! portal shows a customer their issued invoices (spec 020), and purchase
//! writes the invoice a return to a supplier needs (spec 025), the ledger
//! reads what to post (spec 027), a counter receipt prints the fiscal
//! identity, and a counter sale writes one paid e-Archive draft (spec 088).

use rust_decimal::Decimal;
use serde::Deserialize;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

pub use crate::down::{
    ADVANCE_BILLS, ADVANCE_RECEIPTS, advance_invoice, advance_order, check_down_payment,
    discard_unissued_advances, guard_advance_collections, issue_down_payment,
    issue_down_payment_checked, refresh_paid_advance,
};
pub use crate::exemption::ExemptionList;
pub use crate::intercompany::{
    AS_ISSUED, Billed, Bills, Mirror, MirrorLine, Standing, standing as intercompany_standing,
};
pub use crate::invoices::keep_figures;
pub use crate::model::{Identity, Invoice, PaymentInstallment, PaymentSchedule};
pub use crate::purchases::{Bought, Purchases, SentBack};
pub use crate::terms::PaymentTerm;

/// What a counter receipt prints of the workspace (spec 020, spec 088): the
/// legal name, tax number, office and address. A field nobody has set is
/// empty, and the receipt leaves it off.
#[derive(Debug, Clone, Default)]
pub struct Seller {
    pub legal_name: Option<String>,
    pub tax_number: Option<String>,
    pub tax_office: Option<String>,
    pub address: Option<String>,
    pub city: Option<String>,
}

/// The workspace's fiscal identity, as a receipt prints it.
pub async fn seller(handle: &Handle) -> Result<Seller> {
    let found = crate::identity::get(handle).await?;
    Ok(Seller {
        legal_name: found.legal_name,
        tax_number: found.tax_number,
        tax_office: found.tax_office,
        address: found.address,
        city: found.city,
    })
}

/// The tax authority's rules, which edocument's checks read as well.
pub use crate::rules;

/// The writer of a party and an address on the tax authority's files, for the
/// module that writes the despatch advice: one shape for both files.
pub use crate::ubl::{PartyOf, address as party_address, party_parts};

/// The seller as those files name it: the whole fiscal identity.
pub async fn seller_identity(handle: &Handle) -> Result<crate::model::Identity> {
    crate::identity::get(handle).await
}

/// Refuse, naming what is missing, when the seller or this customer lacks
/// something the tax authority's files cannot go without. Answers the
/// customer as the file names them, with their country.
pub async fn file_parties(
    handle: &Handle,
    partner: &str,
) -> Result<(xlarge_module_partners::published::Fiscal, String)> {
    crate::needs::parties(handle, partner).await
}

/// The same customer with nothing asked, for a file whose number was taken
/// before anything was: what is on the card now, or none when the partner is
/// gone.
pub async fn file_parties_as_they_are(
    handle: &Handle,
    partner: &str,
) -> Result<Option<(xlarge_module_partners::published::Fiscal, String)>> {
    crate::needs::known(handle, partner).await
}

/// What an old document's file lacks, in the words a new one is refused with:
/// one shape for the invoice's file and the despatch advice's.
pub use crate::needs::{Missing, each_once, parties_lack, state_of};

/// The three letters a delivery note's file number starts with. `EIR` until
/// the workspace changes them (spec 163).
pub async fn despatch_letters(handle: &Handle) -> Result<String> {
    Ok(crate::identity::get(handle).await?.eirsaliye_letters)
}

/// A customer's issued invoices, newest first.
pub async fn issued_for_customer(handle: &Handle, partner: &str) -> Result<Vec<Invoice>> {
    crate::invoices::for_customer(handle, partner).await
}

/// Whether `partner` already has an issued sale invoice for `sales_order`,
/// looked up directly by order however many invoices came after it.
pub async fn has_issued_for_order(
    handle: &Handle,
    partner: &str,
    sales_order: &str,
) -> Result<bool> {
    crate::invoices::has_issued_for_order(handle, partner, sales_order).await
}

/// Goods going back to the supplier they were bought from (spec 025).
#[derive(Debug, Clone, Deserialize)]
pub struct ReturnToSupplier {
    /// The supplier, by id.
    pub partner: String,
    pub currency: String,
    /// The supplier's own invoice this return undoes: its number and day.
    pub refers_to_number: String,
    pub refers_to_date: String,
    /// Why; the invoice's note says the return's number before it.
    pub note: Option<String>,
    pub lines: Vec<ReturnLine>,
}

/// One line as it was bought: VAT and price as the purchase had them, the
/// quantity sent back. The price never includes the VAT, whatever the
/// workspace chose for its own prices: the line's net is the quantity times it.
#[derive(Debug, Clone, Deserialize)]
pub struct ReturnLine {
    pub sku: String,
    pub description: String,
    pub qty: Decimal,
    pub unit: Option<String>,
    pub unit_price: Decimal,
    pub vat_code: String,
    pub vat_rate: Decimal,
}

/// The return invoice, a sealed draft to be issued from its own screen: its
/// id, and what to run. Handed back unwritten, so the goods, the return and
/// its invoice are one transaction. The caller sets `$return_code`, the
/// return's number, before the statement, which opens the note with it, and
/// binds `xl_open` and `xl_companies`.
pub async fn return_to_supplier(ctx: &Ctx, input: ReturnToSupplier) -> Result<(String, Written)> {
    crate::invoices::return_write(ctx, input, None).await
}

/// [`return_to_supplier`] of one company: that of the order the goods were
/// bought on, whichever company the person works in.
pub async fn return_to_supplier_in_company(
    ctx: &Ctx,
    input: ReturnToSupplier,
    company: &str,
) -> Result<(String, Written)> {
    crate::invoices::return_write(ctx, input, Some(company)).await
}

/// An invoice's number, once issued.
pub async fn number_of(handle: &Handle, id: &str) -> Result<Option<String>> {
    Ok(crate::invoices::get(handle, id).await?.row.number)
}

pub use crate::posting::{Sold, ToPost};

/// What was sold between two days, line by line, in the workspace's currency,
/// returns below nought: what a profit by product and customer is read from
/// (spec 079).
pub async fn sold(handle: &Handle, from: &str, to: &str) -> Result<Vec<Sold>> {
    crate::posting::sold(handle, from, to).await
}

/// Every document the ledger posts: issued invoices, payments, their refunds
/// and customers' returns, in the workspace's currency, standing or undone (spec 027).
pub async fn to_post(ctx: &Ctx, timezone: &str) -> Result<Vec<ToPost>> {
    crate::posting::to_post(ctx, timezone).await
}

/// Account codes a partner's fiscal position replaces, as `(from, to)`.
/// Empty when no position applies (spec 178). The ledger substitutes these
/// as it posts; this module does not write the journal.
pub async fn account_maps(handle: &Handle, partner: &str) -> Result<Vec<(String, String)>> {
    crate::fiscal::account_maps(handle, partner).await
}

pub use crate::model::Receivable;

/// The company stored on this invoice. A row from before the field is
/// `company:the`. A company this request cannot see is the same as no invoice.
pub async fn company_of(handle: &Handle, id: &str) -> Result<String> {
    crate::invoices::company_of(handle, id).await
}

/// Issued invoices with something still open, oldest first: what a bank line
/// may pay (spec 028).
pub async fn open_receivables(ctx: &Ctx) -> Result<Vec<Receivable>> {
    Ok(
        crate::collections::receivables(ctx, crate::model::ReceivableFilter::default(), None)
            .await?
            .rows,
    )
}

/// SurrealQL for another module to run inside its own transaction, with the
/// values it reads: the caller's write and this module's land together or
/// neither does (spec 071). The values are bound under `bind`.
#[derive(Debug, Clone)]
pub struct Written {
    pub statement: &'static str,
    pub bind: &'static str,
    pub values: serde_json::Value,
}

/// A payment a bank line brought: by transfer, its reference the bank's own
/// id for the line (spec 028), checked as a payment typed by hand is, and
/// handed back unwritten, so the line taken and the payment recorded are one
/// transaction (spec 071). Its id, and what to run.
pub async fn transfer(
    ctx: &Ctx,
    invoice: &str,
    paid_on: &str,
    amount: Decimal,
    reference: Option<String>,
) -> Result<(String, Written)> {
    let write = crate::collections::payment_write(
        ctx,
        crate::model::NewPayment {
            id: invoice.to_string(),
            paid_on: paid_on.to_string(),
            amount,
            method: "transfer".into(),
            reference,
        },
    )
    .await?;
    Ok((
        write.id,
        Written {
            statement: crate::collections::PAYMENT_RECORDED,
            bind: "invoice_payment",
            values: write.values,
        },
    ))
}

/// A payment checked as `record_payment` checks one and handed back unwritten,
/// so a caller's own write and the payment are one transaction: a settled
/// card or transfer payment and the transaction that names it (spec 185).
/// Its id, and what to run.
pub async fn payment_unwritten(ctx: &Ctx, input: NewPayment) -> Result<(String, Written)> {
    prepare_payment(ctx, input, None).await
}

/// The payment engine claims the reviewed transaction in the same write.
/// Only its own issued advance can take the excess as customer credit.
pub async fn reviewed_advance(
    ctx: &Ctx,
    input: NewPayment,
    transaction: &str,
) -> Result<(String, Written)> {
    prepare_payment(ctx, input, Some(transaction)).await
}

async fn prepare_payment(
    ctx: &Ctx,
    input: NewPayment,
    reviewed: Option<&str>,
) -> Result<(String, Written)> {
    let write = crate::collections::checked_payment(ctx, input, reviewed).await?;
    Ok((
        write.id,
        Written {
            statement: crate::collections::PAYMENT_RECORDED,
            bind: "invoice_payment",
            values: write.values,
        },
    ))
}

/// Whether a payment still counts: false once it was voided on its invoice.
pub async fn payment_is_live(handle: &Handle, id: &str) -> Result<bool> {
    Ok(crate::collections::payment(handle, id).await?.live)
}

/// That payment voided, with a reason, when the match that made it is undone
/// (spec 028): the posting run reverses it, and the journal is never edited.
/// A payment something was given back of is refused.
/// Handed back unwritten, so the payment voided and the line opened again are
/// one transaction (spec 071).
pub async fn transfer_voided(ctx: &Ctx, payment: &str, reason: &str) -> Result<Written> {
    let found = crate::collections::payment(ctx.handle(), payment).await?;
    let values = crate::collections::void_write(
        ctx,
        crate::model::Voiding {
            id: found.id,
            version: found.version,
            void_reason: Some(reason.to_string()),
        },
    )
    .await?;
    Ok(Written {
        statement: crate::collections::PAYMENT_VOIDED,
        bind: "voided_payment",
        values,
    })
}

/// What was given back of a payment, all of it or a part (spec 185): a refund
/// row of its own, dated today, with its rate and what it comes to in the
/// workspace's own currency. The payment is not touched, and a full refund
/// does not void it. Handed back unwritten, so the caller's own write and the
/// refund are one transaction (spec 071); the caller also binds `xl_open` and
/// `xl_companies`. Another document recorded against the invoice meanwhile
/// refuses the write with `invoice.stale`: ask for it again. The posting
/// intake (`to_post`) reports `refund:<id>` and its exchange difference.
pub async fn payment_refunded(ctx: &Ctx, payment: &str, amount: Decimal) -> Result<Written> {
    Ok(Written {
        statement: crate::collections::REFUND_RECORDED,
        bind: "invoice_refund",
        values: crate::collections::refund_write(ctx, payment, amount).await?,
    })
}

/// A line of a draft another module writes (spec 090): a product by its SKU,
/// or words alone, at a price before VAT and a VAT rate's code.
#[derive(Debug, Clone)]
pub struct DraftLine {
    pub product: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit_price: Decimal,
    /// A discount on the line, in per cent, before VAT (spec 088).
    pub discount: Option<Decimal>,
    /// The part of a loyalty code discount taken off this line, in whole
    /// minor units (spec 200).
    pub loyalty_discount: i64,
    pub vat_code: String,
}

/// A draft invoice another module writes for a customer (spec 090): a done
/// service job's chargeable lines.
#[derive(Debug, Clone)]
pub struct DraftInvoice {
    pub partner: String,
    pub note: Option<String>,
    pub lines: Vec<DraftLine>,
}

/// Preview the same routing check as counter_draft. The unique index on
/// pos_sale remains the final check when two people invoice at once.
pub async fn can_invoice_sale(ctx: &Ctx, sale: &str, partner: &str) -> Result<bool> {
    use xlarge_platform::company::{self, READ_IN};
    match crate::invoices::counter_customer(ctx, partner).await {
        Ok(()) => {}
        Err(e)
            if matches!(
                e.code.as_str(),
                "invoice.not_earsiv" | "invoice.not_a_customer" | "invoice.no_such_partner"
            ) =>
        {
            return Ok(false);
        }
        Err(e) => return Err(e),
    }
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let rows: Vec<String> = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM invoice WHERE pos_sale = $sale AND {READ_IN} LIMIT 1"
        ))
        .bind(("sale", sale.to_owned()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await?
        .take(0)?;
    Ok(rows.is_empty())
}

/// An e-Archive draft for a counter sale (spec 088). A customer abroad or an
/// e-invoice user is refused. It is of the sale's company, whichever the
/// person works in. The sale itself is linked by pos, which owns that field.
pub async fn counter_draft(
    ctx: &Ctx,
    partner: &str,
    lines: Vec<DraftLine>,
    company: &str,
) -> Result<String> {
    crate::invoices::counter_draft(ctx, partner, lines, company).await
}

/// Write a draft and its lines, as a person would by hand, and answer its id.
/// A line refused throws the draft away, so nothing half-written is left.
pub async fn draft(ctx: &Ctx, draft: DraftInvoice) -> Result<String> {
    write_draft(ctx, xlarge_platform::ids::new_id(), draft, false, None).await
}

/// [`draft`] of one company: that of the record it is written from,
/// whichever company the person works in.
pub async fn draft_in_company(ctx: &Ctx, draft: DraftInvoice, company: &str) -> Result<String> {
    let id = xlarge_platform::ids::new_id();
    write_draft(ctx, id, draft, false, Some(company)).await
}

/// Resume a draft with a caller-chosen id, of the company of the record it is
/// written from. Existing lines are kept and only lines not yet written are
/// added, so a caller can recover after a crash.
pub async fn draft_with_id(
    ctx: &Ctx,
    id: &str,
    draft: DraftInvoice,
    company: &str,
) -> Result<String> {
    write_draft(ctx, id.to_string(), draft, true, Some(company)).await
}

async fn write_draft(
    ctx: &Ctx,
    id: String,
    draft: DraftInvoice,
    resumable: bool,
    company: Option<&str>,
) -> Result<String> {
    let expected = draft.lines.len();
    let invoice = match crate::invoices::get(ctx.handle(), &id).await {
        Ok(invoice) => invoice,
        Err(err) if err.code == "invoice.no_such_invoice" => match crate::invoices::create_with_id(
            ctx,
            crate::model::NewInvoice {
                partner: draft.partner,
                currency: None,
                payment_days: None,
                note: draft.note,
            },
            id.clone(),
            company,
        )
        .await
        {
            Ok(invoice) => invoice,
            Err(err) => match crate::invoices::get(ctx.handle(), &id).await {
                Ok(invoice) => invoice,
                Err(_) => return Err(err),
            },
        },
        Err(err) => return Err(err),
    };
    if invoice.row.state != "draft" || invoice.lines.len() > expected {
        return Err(AppError::internal("action.bad_output"));
    }
    for line in draft.lines.into_iter().skip(invoice.lines.len()) {
        let loyalty_discount = line.loyalty_discount;
        let written = crate::invoices::add_line(
            ctx,
            crate::model::NewLine {
                id: id.clone(),
                product: line.product,
                description: Some(line.description),
                qty: line.qty,
                unit: None,
                unit_price: line.unit_price,
                discount: line.discount,
                vat_code: line.vat_code,
                withholding_code: None,
            },
        )
        .await;
        let created = match written {
            Ok(created) => created,
            Err(err) => {
                if !resumable && let Err(dropped) = drop_draft(ctx, &id).await {
                    tracing::warn!(kind = %dropped.code, "an invoice draft with a refused line was left");
                }
                return Err(err);
            }
        };
        // The part of a loyalty code discount taken off this line is written
        // after the line, because add_line owns its price fields (spec 200).
        // A draft takes it; an issued line never does.
        if loyalty_discount > 0
            && let Err(err) =
                crate::invoices::set_line_loyalty(ctx, &created.row.id, &id, loyalty_discount).await
        {
            if !resumable && let Err(dropped) = drop_draft(ctx, &id).await {
                tracing::warn!(kind = %dropped.code, "an invoice draft with a refused line was left");
            }
            return Err(err);
        }
    }
    Ok(id)
}

/// One line of an invoice brought from another program (spec 164).
#[derive(Debug, Clone)]
pub struct BroughtLine {
    /// The product's SKU, when the line names one this workspace has.
    pub sku: Option<String>,
    pub description: String,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_code: String,
}

/// An issued customer invoice brought from another program (spec 164).
///
/// The number is the one that program showed. No series number is taken, no
/// profile is chosen and no UBL file is written. `paid` is recorded so the
/// open amount is the residual, and that payment is not posted.
#[derive(Debug, Clone)]
pub struct BroughtInvoice {
    /// The customer, by id. None asks [`check_brought`] about one the same load
    /// would still write; [`bring`] needs it.
    pub partner: Option<String>,
    /// The kind a load would give a partner it creates, when `partner` is
    /// None. Ignored when `partner` is Some: the stored kind is asked instead.
    pub partner_kind: Option<String>,
    pub number: String,
    pub currency: String,
    pub written_on: String,
    pub due_on: String,
    /// What the lines add up to, in the invoice currency.
    pub total: Decimal,
    /// Already paid. Zero records no payment.
    pub paid: Decimal,
    pub lines: Vec<BroughtLine>,
}

/// Whether [`bring`] would write this invoice, without writing it: the
/// partner's kind when given, the shape of its number, the number free in
/// this company, no payment dated after today, and the lines adding up under
/// the workspace's tax policy. The refusal is the one [`bring`] answers.
pub async fn check_brought(ctx: &Ctx, brought: &BroughtInvoice) -> Result<()> {
    crate::invoices::check_brought(ctx, brought).await
}

/// Write a brought invoice and answer its id. What [`check_brought`] refuses
/// is refused before anything is written; a line refused later throws the
/// draft away.
pub async fn bring(ctx: &Ctx, brought: BroughtInvoice) -> Result<String> {
    crate::invoices::bring(ctx, brought).await
}

/// Mark a partner as an e-invoice user, or clear that mark (spec 164). The
/// column is optional on a load: absence leaves the flag as it was.
pub async fn mark_e_invoice(ctx: &Ctx, partner: &str, e_invoice: bool) -> Result<()> {
    let before = crate::identity::partner_fiscal(ctx.handle(), partner).await?;
    crate::identity::set_partner_fiscal(
        ctx,
        crate::model::PartnerFiscalChange {
            id: before.id,
            version: before.version,
            e_invoice: Some(e_invoice),
            e_despatch: None,
            e_profile: None,
            tax_office: None,
            country: None,
            fiscal_position: None,
        },
    )
    .await?;
    Ok(())
}

/// A draft already holds the order, just as an issued invoice does.
pub async fn order_has_invoice(handle: &Handle, order: &str) -> Result<bool> {
    let there: Vec<serde_json::Value> = handle
        .conn()
        .query("SELECT VALUE id FROM type::record('invoice_of_order', $order)")
        .bind(("order", order.to_string()))
        .await
        .map_err(AppError::from)?
        .take(0)
        .map_err(AppError::from)?;
    Ok(!there.is_empty())
}

/// Sales orders that already have an invoice, by the order's id (spec 178,
/// A40). The id of `invoice_of_order` is the order's. A caller that offers
/// an open order drops these.
pub async fn invoiced_orders(handle: &Handle) -> Result<Vec<String>> {
    handle
        .conn()
        .query("SELECT VALUE record::id(id) FROM invoice_of_order")
        .await
        .map_err(xlarge_platform::error::AppError::from)?
        .take(0)
        .map_err(xlarge_platform::error::AppError::from)
}

/// Throw away a draft another module wrote and could not use (spec 090).
pub async fn drop_draft(ctx: &Ctx, id: &str) -> Result<()> {
    let now = crate::invoices::get(ctx.handle(), id).await?;
    crate::invoices::delete_draft(
        ctx,
        crate::model::At {
            id: now.row.id.clone(),
            version: now.row.version,
        },
    )
    .await
}

/// What a ready text may say of an invoice (spec 122): its number once it has
/// one, the day it is due and its customer.
pub async fn invoice_words(
    handle: &Handle,
    id: &str,
) -> Result<Option<std::collections::BTreeMap<String, String>>> {
    let Ok(invoice) = crate::invoices::get(handle, id).await else {
        return Ok(None);
    };
    let mut words = std::collections::BTreeMap::new();
    if let Some(number) = invoice.row.number.clone() {
        words.insert("invoice.number".to_string(), number);
    }
    words.insert("invoice.due_on".to_string(), invoice.row.due_on.clone());
    words.insert(
        "invoice.partner".to_string(),
        invoice.row.customer_name.clone(),
    );
    Ok(Some(words))
}

/// The export fiscal position, and any rate map it does not have yet.
/// A country package calls this (spec 186). A position already there is
/// left as the workspace set it.
pub async fn ensure_export_position(handle: &Handle) -> Result<()> {
    crate::fiscal::ensure(handle).await
}

/// One withholding code a dated list asks the table to hold. The fraction
/// is the list's, already a decimal between zero and one.
pub struct WithholdingToLoad {
    pub code: String,
    pub name: String,
    pub fraction: Decimal,
}

/// Copy withholding codes into the table. A code already there is left as
/// it is, so a second load adds nothing. The table still has no screen that
/// types a code: this is the only way a row arrives (spec 163, spec 186).
pub async fn load_withholding_codes(handle: &Handle, rows: &[WithholdingToLoad]) -> Result<usize> {
    crate::invoices::load_withholding_codes(handle, rows).await
}

/// A saved payment term, for another module to copy onto its own document
/// (spec 178). Purchase uses this for a supplier's invoice.
pub async fn payment_term(handle: &Handle, id: &str) -> Result<crate::terms::PaymentTerm> {
    crate::terms::load(handle, id).await
}

/// Installments of `total` from `anchor`, in whole minor units of the
/// currency, the remainder on the latest. The same rule an invoice uses.
pub fn payment_schedule(
    anchor: &str,
    total: Decimal,
    places: u32,
    name: &str,
    lines: &[crate::model::PaymentInstallment],
    discount_percent: Option<Decimal>,
    discount_days: Option<i64>,
) -> Result<crate::model::PaymentSchedule> {
    let mut schedule = crate::terms::compute(
        anchor,
        total,
        places,
        lines,
        discount_percent,
        discount_days,
    )?;
    schedule.name = name.to_string();
    Ok(schedule)
}

pub use crate::epc::EuroAccount;
pub use crate::model::NewPayment;
pub use crate::payee::SellerAccount;

/// What a payment needs of an invoice (spec 185): whether it is issued, in
/// which currency, to how many places, and what is still open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceToPay {
    pub id: String,
    /// What the payer knows it by, once issued.
    pub number: Option<String>,
    pub currency: String,
    /// The currency's own places: the minor units a card is charged in.
    pub places: i64,
    /// The places the invoice counts at, never more than `places`: a part
    /// paid or given back that is finer cannot be recorded on it.
    pub counted: i64,
    pub paid: Decimal,
    pub open: Decimal,
    pub issued: bool,
    pub cancelled: bool,
}

/// The invoice a pay link would collect, or the error a missing one already
/// raises. The open amount is what a person can still record.
pub async fn invoice_to_pay(handle: &Handle, id: &str) -> Result<InvoiceToPay> {
    let invoice = crate::invoices::get(handle, id).await?;
    let places = crate::invoices::places_of(handle, &invoice.row.currency).await?;
    Ok(InvoiceToPay {
        id: invoice.row.id,
        number: invoice.row.number,
        currency: invoice.row.currency,
        places: i64::from(places),
        counted: invoice.row.places,
        paid: invoice.paid,
        open: invoice.open,
        issued: invoice.issued,
        cancelled: invoice.row.state == "cancelled",
    })
}

/// A payment fee at the posting day's rate, rounded once in the ledger currency.
pub async fn fee_in_base(ctx: &Ctx, currency: &str, day: &str, fee: Decimal) -> Result<Decimal> {
    let base = xlarge_platform::tenant::get_by_handle(ctx)
        .await?
        .base_currency;
    if currency.eq_ignore_ascii_case(&base) {
        return Ok(fee);
    }
    let rate = xlarge_module_currency::published::rate_on(ctx.handle(), currency, day)
        .await?
        .ok_or_else(|| AppError::new("invoice.no_rate_for_the_day"))?;
    let places = crate::invoices::places_of(ctx.handle(), &base).await?;
    let minor = crate::allocation::converted(fee, Some(rate.rate), places)?;
    Ok(crate::allocation::amount(minor, places))
}

/// The invoice that received a payment, including one taken for an order.
pub async fn invoice_of_payment(handle: &Handle, payment: &str) -> Result<InvoiceToPay> {
    let paid = crate::collections::payment(handle, payment).await?;
    invoice_to_pay(handle, &paid.invoice).await
}

/// Record money the customer paid, once, for the amount they paid (spec 185).
/// The id returned is the payment's, so the caller can refuse a second one.
pub async fn record_payment(ctx: &Ctx, input: NewPayment) -> Result<String> {
    Ok(crate::collections::record_payment(ctx, input).await?.id)
}

/// Drafts whose day has arrived and whose partner opted in (spec 196).
pub async fn autopost_due(ctx: &Ctx) -> Result<u32> {
    crate::invoices::autopost_due(ctx).await
}

/// The final invoice, if this order has already reached invoicing.
pub async fn final_invoice(handle: &Handle, order: &str) -> Result<Option<InvoiceToPay>> {
    let mut result = handle
        .conn()
        .query("SELECT VALUE record::id(invoice) FROM type::record('invoice_of_order',$order)")
        .bind(("order", order.to_owned()))
        .await
        .map_err(AppError::from)?;
    let ids: Vec<String> = result.take(0).map_err(AppError::from)?;
    match ids.first() {
        Some(id) => invoice_to_pay(handle, id).await.map(Some),
        None => Ok(None),
    }
}
