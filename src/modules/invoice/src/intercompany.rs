//! An invoice to the partner that is another company (spec 189, ADR 0050).
//!
//! Invoice owns the question. Purchase knows how the other company's bill is
//! written, because that bill is purchase's table and invoice does not depend
//! on purchase. The host wires the writer. It hands its statement back, and
//! the issue runs it in the transaction that takes the number: there is a bill
//! when there is a number, and it is what that invoice was issued with: its
//! figures are the ones the invoice's lines kept, and nothing is worked out
//! again. A cancel takes the bill back the same way, in its own transaction. An
//! intercompany invoice with no writer is refused, so it is not issued without
//! its bill.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::Invoice;
use crate::published::Written;

/// What company B's bill says of company A's invoice, as it would be issued
/// now. The bill itself is read in the issue's own transaction ([`AS_ISSUED`]);
/// this is what one already posted is held to before a number is taken.
#[derive(Debug, Clone)]
pub struct Mirror {
    /// A's company partner.
    pub supplier: String,
    /// B, the company the bill is written in.
    pub company: String,
    pub currency: String,
    pub net: Decimal,
    pub vat: Decimal,
    /// The VAT the buyer withholds.
    pub withheld: Decimal,
    /// The signed difference a cash step made.
    pub rounding: Decimal,
    /// What the buyer owes: net, VAT and rounding, less what is withheld.
    pub payable: Decimal,
    pub lines: Vec<MirrorLine>,
}

/// One line of the invoice, with what it comes to.
#[derive(Debug, Clone)]
pub struct MirrorLine {
    pub position: i64,
    /// The product's SKU.
    pub product: Option<String>,
    pub qty: Decimal,
    pub unit_price: Decimal,
    pub vat_rate: Decimal,
    pub discount: Decimal,
    pub withholding_code: Option<String>,
    pub withholding_fraction: Option<Decimal>,
    pub net: Decimal,
    pub vat: Decimal,
    pub withheld: Decimal,
}

/// What an issue or a cancel does about the other company's bill.
#[derive(Debug, Clone, Default)]
pub struct Billed {
    /// Run in the invoice's own transaction, once the invoice is written. An
    /// issue sets what [`AS_ISSUED`] names before it.
    pub write: Option<Written>,
    /// Why the bill is left as it is, when the other company has posted one.
    pub warning: Option<String>,
}

/// Sets, from the issued invoice `$id`, `$company_bill_lines` (`position`,
/// `product`, `qty`, `unit_price`, `vat_rate`, `discount`, `withholding_code`,
/// `withholding_fraction`, and the `net`, `vat` and `withheld` the line kept)
/// and `$company_bill_sums` (`currency`, `issued_on`, `due_on`, `net`, `vat`,
/// `withheld`, the signed `rounding`, its `rounding_account` and `payable`).
pub const AS_ISSUED: &str = "
    LET $company_bill_lines = (SELECT position, product, qty, unit_price, vat_rate, discount,
            withholding_code, withholding_fraction,
            issued_net AS net, issued_vat AS vat, issued_withheld AS withheld
        FROM invoice_line WHERE invoice = type::record('invoice', $id) ORDER BY position);
    LET $company_bill_sums = (SELECT currency, issued_on, due_on, rounding_account,
            rounding ?? 0dec AS rounding,
            <decimal> math::sum($company_bill_lines.net) AS net,
            <decimal> math::sum($company_bill_lines.vat) AS vat,
            <decimal> math::sum($company_bill_lines.withheld) AS withheld,
            <decimal> (math::sum($company_bill_lines.net) + math::sum($company_bill_lines.vat)
                + (rounding ?? 0dec) - math::sum($company_bill_lines.withheld)) AS payable
        FROM type::record('invoice', $id))[0];";

/// The future is boxed so the host can hold one implementation.
pub trait Bills: Send + Sync {
    /// What to run when the invoice `source` is issued. `bill` is absent when
    /// its customer is not a company: then a bill left from before goes. A
    /// bill already posted that is not this one refuses the issue, before its
    /// number. Writes nothing itself.
    fn with_issue<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
        bill: Option<Mirror>,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>>;

    /// What to run when the invoice `source` is cancelled or thrown away: a
    /// draft bill is cancelled, and a posted one is left with the warning.
    /// Writes nothing itself.
    fn source_cancelled<'a>(
        &'a self,
        handle: &'a Handle,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Billed>> + Send + 'a>>;
}

/// The one implementation the host wired. Empty until `wire`, and a second
/// `wire` is ignored.
static PORT: OnceLock<&'static dyn Bills> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(bills: &'static dyn Bills) {
    let _ = PORT.set(bills);
}

/// Whether the host has wired a writer.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

fn need_purchase() -> AppError {
    AppError::new("invoice.intercompany_unwired").with("module", "purchase")
}

async fn writer(ctx: &Ctx) -> Result<Option<&'static dyn Bills>> {
    if !ctx.workspace_keeps_records("purchase").await? {
        return Ok(None);
    }
    PORT.get().copied().map(Some).ok_or_else(need_purchase)
}

/// What the issue of this invoice does about company B's bill, when its
/// customer is company B and the invoice is not B's own. An ordinary customer
/// needs no writer. A company customer with no writer is refused.
pub(crate) async fn with_issue(
    ctx: &Ctx,
    invoice: &Invoice,
    rounding: Decimal,
    issuer: &str,
) -> Result<Billed> {
    let handle = ctx.handle();
    // A company created by hand, before its partner was written, receives
    // one now, so the lookup sees it.
    crate::company_partner::ensure_all(handle).await?;
    let buyer = buyer_of(handle, &invoice.row.partner, issuer).await?;
    // A new bill needs Purchase now. Even an ordinary issue must check for
    // an old mirror written before the customer changed.
    if buyer.is_some() && !ctx.workspace_has("purchase") {
        return Err(need_purchase());
    }
    let Some(bills) = writer(ctx).await? else {
        return Ok(Billed::default());
    };
    let bill = match buyer {
        Some(company) => Some(Mirror {
            supplier: crate::company_partner::partner_id(handle, issuer)
                .await?
                .ok_or_else(|| AppError::new("invoice.company_has_no_partner"))?,
            company,
            currency: invoice.row.currency.clone(),
            net: invoice.net,
            vat: invoice.vat,
            withheld: invoice.withheld,
            rounding,
            payable: invoice.net + invoice.vat + rounding - invoice.withheld,
            lines: invoice.lines.iter().map(mirrored).collect(),
        }),
        None => None,
    };
    bills.with_issue(handle, &invoice.row.id, bill).await
}

fn mirrored(line: &crate::model::Line) -> MirrorLine {
    let row = &line.row;
    MirrorLine {
        position: row.position,
        product: row.product.clone(),
        qty: row.qty,
        unit_price: row.unit_price,
        vat_rate: row.vat_rate,
        discount: row.discount,
        withholding_code: row.withholding_code.clone(),
        withholding_fraction: row.withholding_fraction,
        net: line.net,
        vat: line.vat,
        withheld: line.withheld,
    }
}

/// What a cancel of this invoice runs about B's bill, and the warning when B
/// has already posted it. Only a workspace without Purchase records can
/// proceed without a writer.
pub(crate) async fn with_cancel(ctx: &Ctx, invoice_id: &str) -> Result<Billed> {
    match writer(ctx).await? {
        Some(bills) => bills.source_cancelled(ctx.handle(), invoice_id).await,
        None => Ok(Billed::default()),
    }
}

/// Cancel B's draft on its own, or warn when B has already posted: for an
/// invoice that is thrown away already.
pub async fn on_cancelled(ctx: &Ctx, invoice_id: &str) -> Result<Option<String>> {
    let handle = ctx.handle();
    let billed = with_cancel(ctx, invoice_id).await?;
    if let Some(write) = billed.write {
        handle
            .guarded(write.statement)
            .bind(write.bind, write.values)
            .run()
            .await?;
    }
    Ok(billed.warning)
}

/// Where an invoice stands for the bill made from it.
#[derive(Debug, Clone)]
pub struct Standing {
    /// `issued` or `cancelled`.
    pub state: String,
    pub partner: String,
    /// Every line keeps what it came to.
    pub kept: bool,
    /// What the lines keep is what the invoice's own books took at issue. Lines
    /// an upgrade filled may keep what a later tax policy made of them.
    pub proven: bool,
    /// Its books took the total converted once, with the net what the VAT left
    /// of it. An invoice older than that has its net and its VAT converted each.
    pub whole: bool,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Stands {
    state: String,
    partner: String,
    kept: bool,
    whole: bool,
    net: Decimal,
    vat: Decimal,
    withheld: Decimal,
    rate: Option<Decimal>,
    currency: String,
    base_currency: String,
    base: crate::invoices::Base,
}

/// The invoice behind a bill, once it has a number. The amounts it is proven by
/// are compared here and not handed on.
pub async fn standing(handle: &Handle, invoice_id: &str) -> Result<Option<Standing>> {
    let mut response = handle
        .conn()
        .query(
            "LET $lines = SELECT issued_net, issued_vat, issued_withheld FROM invoice_line
                 WHERE invoice = type::record('invoice', $id);
             SELECT state, record::id(partner) AS partner, rate, currency, base_currency,
                 array::len($lines[WHERE issued_net = NONE OR issued_vat = NONE
                     OR issued_withheld = NONE]) = 0 AS kept,
                 base_net != NONE AS whole,
                 <decimal> math::sum($lines.map(|$line| $line.issued_net ?? 0dec)) AS net,
                 <decimal> math::sum($lines.map(|$line| $line.issued_vat ?? 0dec)) AS vat,
                 <decimal> math::sum($lines.map(|$line| $line.issued_withheld ?? 0dec)) AS withheld,
                 { base_net: base_net, base_vat: base_vat, base_owed: base_owed } AS base
             FROM type::record('invoice', $id) WHERE number != NONE",
        )
        .bind(("id", invoice_id.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Option<Stands> = response.take(1).map_err(AppError::from)?;
    let Some(found) = found else {
        return Ok(None);
    };
    let at = crate::invoices::places_of(handle, &found.base_currency).await?;
    let rate = crate::invoices::exchange_rate(&found.currency, &found.base_currency, found.rate);
    Ok(Some(Standing {
        proven: found.kept
            && found
                .base
                .proves(found.net, found.vat, found.withheld, rate, at)?,
        state: found.state,
        partner: found.partner,
        kept: found.kept,
        whole: found.whole,
    }))
}

/// The other company whose partner is this customer. The issuer's own
/// partner is not a bill to itself. Several matches take the first id.
async fn buyer_of(handle: &Handle, partner: &str, issuer: &str) -> Result<Option<String>> {
    xlarge_platform::identity::company_for_partner(handle, partner, issuer).await
}
