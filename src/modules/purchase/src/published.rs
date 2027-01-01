//! What another module may ask of this one, without reading its tables
//! (contract rule 10): what is on order of a product, and a material request
//! raised for one (spec 117: planning).

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::wall::ORDER_IN;

/// What is on its way of a product: the material requests not refused,
/// delivered or turned into an order, and what the open purchase orders have
/// still to bring.
pub async fn on_order(handle: &Handle, product: &str) -> Result<Decimal> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "LET $product = type::record('product', $id);
             LET $asked = <decimal> math::sum(SELECT VALUE qty FROM material_request
                 WHERE product = $product AND purchase_order = NONE
                   AND state IN ['pending', 'approved'] AND {READ_IN});
             LET $lines = (SELECT id, qty FROM purchase_order_line
                 WHERE product = $product
                   AND purchase_order.state IN ['draft', 'waiting', 'approved', 'partly_received']
                   AND {ORDER_IN});
             LET $ordered = <decimal> math::sum($lines.qty);
             LET $received = <decimal> math::sum(SELECT VALUE qty FROM purchase_receipt
                 WHERE order_line INSIDE $lines.id);
             RETURN $asked + $ordered - $received;"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Decimal> = response.take(5).map_err(AppError::from)?;
    Ok(found.unwrap_or_default().max(Decimal::ZERO))
}

/// A material request raised for a product, as a person raises one, by
/// planning (spec 117): its number. It is `company`'s, the company of the
/// record it is raised for, or that of the company worked in.
pub async fn raise_request(
    ctx: &Ctx,
    sku: &str,
    qty: Decimal,
    note: Option<String>,
    company: Option<&str>,
) -> Result<String> {
    let made = crate::requests::raise_in(
        ctx,
        crate::model::NewRequest {
            product: sku.to_string(),
            qty,
            unit: None,
            note,
            needed_by: None,
        },
        company,
    )
    .await?;
    Ok(made.request.code)
}

/// The one partner named, when the list names exactly one. Empty names are
/// not a partner. Two names are not a guess (spec 178, C18, ADR 0050).
pub fn only_partner(ids: &[String]) -> Option<String> {
    let mut distinct: Vec<&str> = ids
        .iter()
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    match distinct.as_slice() {
        [one] => Some((*one).to_string()),
        _ => None,
    }
}

/// A dropship purchase order for one sales line (spec 178, C18).
///
/// Exactly one supplier with a price in the workspace currency, covering the
/// quantity, is the supplier. None, or more than one, leaves the procurement
/// open: a supplier is not guessed, and a price in another currency is not
/// turned. The order is a draft, marked dropship, and its origin is the sales
/// order's id. The note stays empty. It is `company`'s, the company that sold
/// the goods, or that of the company worked in.
pub async fn raise_dropship(
    ctx: &Ctx,
    sku: &str,
    qty: Decimal,
    origin: &str,
    company: Option<&str>,
) -> Result<Option<String>> {
    if qty <= Decimal::ZERO || sku.trim().is_empty() {
        return Ok(None);
    }
    let handle = ctx.handle();
    let Some(product) = xlarge_module_products::published::by_sku(handle, sku.trim()).await? else {
        return Ok(None);
    };
    let base = crate::orders::base_of(ctx).await?;
    let today = ctx.today().to_string();
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(partner) FROM supplier_price
             WHERE product = type::record('product', $product)
               AND currency = $currency
               AND min_qty <= type::decimal($qty)
               AND (valid_from = NONE OR valid_from <= $on)
               AND (valid_to = NONE OR valid_to >= $on)",
        )
        .bind(("product", product.id.clone()))
        .bind(("currency", base.clone()))
        .bind(("qty", qty.to_string()))
        .bind(("on", today.clone()))
        .await
        .map_err(AppError::from)?;
    let partners: Vec<String> = response.take(0).map_err(AppError::from)?;
    let Some(partner) = only_partner(&partners) else {
        return Ok(None);
    };
    if crate::orders::supplier_named(handle, &partner)
        .await
        .is_err()
    {
        return Ok(None);
    }
    let Some(price) =
        crate::prices::for_line(handle, &product.id, &partner, &base, qty, &today).await?
    else {
        return Ok(None);
    };
    let id = crate::orders::write_order(
        ctx,
        crate::orders::OrderDraft {
            partner: &partner,
            currency: &base,
            note: None,
            dropship: true,
            service: false,
            origin: Some(origin.to_string()),
            company,
        },
    )
    .await?;
    let added = crate::orders::add_line(
        ctx,
        crate::model::NewLine {
            id: id.clone(),
            product: product.sku,
            variant: None,
            qty,
            unit: None,
            unit_price: price,
            discount: None,
            expected_on: None,
            vat_code: "KDV20A".into(),
            description: None,
        },
    )
    .await;
    if let Err(err) = added {
        let _ = crate::orders::cancel(
            ctx,
            crate::model::At {
                id: id.clone(),
                version: 1,
            },
        )
        .await;
        return Err(err);
    }
    let order = crate::orders::get(handle, &id).await?;
    Ok(Some(order.row.code))
}

/// Include the fee in the transaction sending the goods. Hold the series
/// while running the returned write, just as in [`raise_service`].
pub use crate::orders::prepare_service;

/// A purchase order for one subcontracting fee (spec 178, C27).
///
/// One service line at the fee given, in the workspace's currency. The
/// line's VAT rate is a placeholder of nought: the supplier's invoice
/// carries the VAT. It is `company`'s, as the work it pays for is. Answers
/// the order's id.
pub async fn raise_service(
    ctx: &Ctx,
    partner: &str,
    sku: &str,
    qty: Decimal,
    unit_price: Decimal,
    origin: &str,
    company: &str,
) -> Result<String> {
    let (id, write) = prepare_service(ctx, partner, sku, qty, unit_price, origin, company).await?;
    let _one_at_a_time = xlarge_platform::series::hold(ctx.handle()).await;
    write.run().await?;
    Ok(id)
}

/// Store the supplier's e-despatch number on a dropship order (spec 178, C18).
pub async fn note_despatch(ctx: &Ctx, order_id: &str, number: &str) -> Result<String> {
    let order = crate::orders::note_despatch(ctx, order_id, number).await?;
    Ok(order.row.supplier_despatch.unwrap_or_default())
}

/// Enter the supplier invoice purchase already has, for a draft that names
/// the order (spec 184). The amounts are what the paper said, in the order's
/// currency. Answers the invoice's id.
pub async fn enter_supplier_invoice(
    ctx: &Ctx,
    order: &str,
    number: &str,
    day: &str,
    net: Decimal,
    vat: Decimal,
) -> Result<String> {
    let invoice = crate::supplier_invoices::enter(
        ctx,
        crate::model::NewSupplierInvoice {
            id: order.to_string(),
            number: number.to_string(),
            day: day.to_string(),
            net: Some(Some(net)),
            vat: Some(Some(vat)),
        },
    )
    .await?;
    Ok(invoice.id)
}

/// The supplier invoice already stored for this order and number, when a
/// confirm's enter committed and its own row did not. None when this order
/// has no invoice under that number.
pub async fn entered_supplier_invoice(
    ctx: &Ctx,
    order: &str,
    number: &str,
) -> Result<Option<String>> {
    crate::supplier_invoices::id_on_order(ctx.handle(), order, number).await
}

/// An open supplier invoice a bank line may settle (spec 142).
#[derive(Debug, Clone)]
pub struct Payable {
    pub id: String,
    pub number: String,
    pub supplier_name: String,
    pub currency: String,
    pub open: Decimal,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct OpenInvoice {
    id: String,
    number: String,
    supplier_name: String,
    currency: String,
    open: Decimal,
}

/// The company this purchase order is written in. A company this request cannot
/// see is the same as no order.
pub async fn order_company(handle: &Handle, id: &str) -> Result<String> {
    crate::wall::company_of(handle, "purchase_order", id, "purchase.no_such_order").await
}

/// The company stored on this supplier invoice. A row from before the field
/// is `company:the`. A company this request cannot see is the same as no invoice.
pub async fn invoice_company(handle: &Handle, id: &str) -> Result<String> {
    crate::wall::company_of(handle, "purchase_invoice", id, "purchase.no_such_invoice").await
}

/// Supplier invoices with something still open, oldest first. What is open is
/// worked out, never stored. A line for less than that is not a match.
pub async fn open_payables(ctx: &Ctx) -> Result<Vec<Payable>> {
    let handle = ctx.handle();
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT record::id(id) AS id, number, partner.name AS supplier_name, currency,
                    IF <decimal> owed < 0dec THEN 0dec ELSE <decimal> owed END AS open
             FROM purchase_invoice
             WHERE <decimal> owed > 0dec AND {READ_IN}
             ORDER BY day, id"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<OpenInvoice> = response.take(0).map_err(AppError::from)?;
    Ok(rows
        .into_iter()
        .map(|row| Payable {
            id: row.id,
            number: row.number,
            supplier_name: row.supplier_name,
            currency: row.currency,
            open: row.open,
        })
        .collect())
}

/// SurrealQL for another module to run inside its own transaction, with the
/// values it reads: the caller's write and this payment land together or
/// neither does (spec 071, spec 142). The values are bound under `bind`.
#[derive(Debug, Clone)]
pub struct Written {
    pub statement: String,
    pub bind: &'static str,
    pub values: serde_json::Value,
}

/// A payment an outgoing bank line brought: by transfer, its reference the
/// bank's own id for the line, checked as a payment typed by hand is, and
/// handed back unwritten so the line taken and the payment recorded are one
/// transaction. Its id, and what to run.
pub async fn transfer(
    ctx: &Ctx,
    invoice: &str,
    paid_on: &str,
    amount: Decimal,
    reference: Option<String>,
) -> Result<(String, Written)> {
    let write = crate::payments::payment_write(
        ctx,
        crate::model::NewSupplierPayment {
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
            statement: crate::payments::recorded_statement(),
            bind: "supplier_payment",
            values: write.values,
        },
    ))
}

/// Whether a payment still counts: false once it was voided on the supplier's invoice.
pub async fn payment_is_live(handle: &Handle, id: &str) -> Result<bool> {
    Ok(crate::payments::payment(handle, id).await?.live)
}

/// That payment voided, with a reason, when the match that made it is undone.
/// Handed back unwritten, so the payment voided and the line opened again are
/// one transaction. The hand-typed void stays with a manager or the owner;
/// undoing a match is the accountant's, which is who matches a line.
pub async fn transfer_voided(ctx: &Ctx, payment: &str, reason: &str) -> Result<Written> {
    let found = crate::payments::payment(ctx.handle(), payment).await?;
    let values = crate::payments::void_write(
        ctx,
        crate::model::VoidSupplierPayment {
            id: found.id,
            version: found.version,
            void_reason: Some(reason.to_string()),
        },
    )
    .await?;
    Ok(Written {
        statement: crate::payments::voided_statement(),
        bind: "voided_payment",
        values,
    })
}

pub use crate::intercompany_pay::{IntercompanyPay, IntercompanyPayment};

/// Company A pays company B's supplier invoice from A's bank (spec 189).
/// The bank resolved the account. This writes the one intercompany pair.
pub async fn pay_intercompany(ctx: &Ctx, input: IntercompanyPay) -> Result<IntercompanyPayment> {
    crate::intercompany_pay::pay(ctx, input).await
}
