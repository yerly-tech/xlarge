//! A prepayment is a down-payment invoice (spec 191).
//!
//! The percent lives on the quote, the template and the order. The amount is
//! the order's gross in whole minor units, half up. Sales does not take the
//! money: the host wires a port, and nothing wired leaves the order a draft
//! until the payment is done.

use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::money::Rounding;

use crate::orders::Order;

/// Takes the prepayment for one order. The host implements it with the
/// payment engine (ADR 0050). Sales does not name that engine.
pub trait Take: Send + Sync {
    fn instructions<'a>(
        &'a self,
        _ctx: &'a Ctx,
        _order: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Option<String>>> + Send + 'a>> {
        Box::pin(async { Ok(None) })
    }

    /// Refresh an outstanding request after a draft edit without collecting money.
    fn refresh<'a>(
        &'a self,
        _ctx: &'a Ctx,
        _order: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn take<'a>(
        &'a self,
        ctx: &'a Ctx,
        order: &'a str,
        amount_minor: i64,
        currency: &'a str,
        idempotency_key: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>>;
}

static PORT: OnceLock<&'static dyn Take> = OnceLock::new();

/// The host calls this once, from the place it builds the registry.
pub fn wire(port: &'static dyn Take) {
    let _ = PORT.set(port);
}

/// Whether the host has wired a way to take the prepayment.
pub fn is_wired() -> bool {
    PORT.get().is_some()
}

/// None is no prepayment. A percent is an integer from 1 to 100.
pub fn checked(value: Option<i64>) -> Result<Option<i64>> {
    match value {
        None => Ok(None),
        Some(percent) if (1..=100).contains(&percent) => Ok(Some(percent)),
        Some(_) => Err(AppError::new("sales.prepayment_percent").on_field("prepaymentPercent")),
    }
}

/// `round_half_up(gross_minor * percent / 100)`, for a positive gross.
pub fn prepaid_minor(gross_minor: i64, percent: i64) -> i64 {
    let product = gross_minor.saturating_mul(percent);
    if product >= 0 {
        (product + 50) / 100
    } else {
        -((product.saturating_neg() + 50) / 100)
    }
}

/// Whole minor units of an amount already written at `places`, or a refusal
/// when the conversion or the result cannot hold it.
pub fn minor_of(amount: Decimal, places: u32) -> Result<i64> {
    let factor = Decimal::from(10i64.saturating_pow(places));
    amount
        .checked_mul(factor)
        .map(|scaled| Rounding::HalfUp.apply(scaled, 0))
        .and_then(|rounded| rounded.to_i64())
        .ok_or_else(|| AppError::new("sales.amount_too_large"))
}

/// Minor units back to an amount at `places`.
pub fn money_of(minor: i64, places: u32) -> Decimal {
    let factor = Decimal::from(10i64.saturating_pow(places));
    let mut amount = Decimal::from(minor) / factor;
    amount.rescale(places);
    amount
}

/// Split a gross into net and VAT at `rate_percent`.
///
/// The net is the gross divided by one plus the rate, half up to the minor
/// unit. The VAT is the gross minus that net, so the gross is always exact.
/// The sign is the caller's: this function takes the absolute gross.
pub fn split_gross(gross_minor: i64, rate_percent: Decimal) -> (i64, i64) {
    let gross = gross_minor.abs();
    let divisor = Decimal::ONE_HUNDRED + rate_percent;
    let net = if divisor.is_zero() {
        gross
    } else {
        let raw = Decimal::from(gross) * Decimal::ONE_HUNDRED / divisor;
        Rounding::HalfUp.apply(raw, 0).to_i64().unwrap_or(0)
    };
    (net, gross - net)
}

/// What an invoice needs of the order the prepayment belongs to.
#[derive(Debug, Clone)]
pub struct Head {
    pub version: i64,
    pub code: String,
    pub state: String,
    pub quote: Option<String>,
    pub gross_minor: i64,
    pub advance_minor: Option<i64>,
    pub id: String,
    pub partner: String,
    pub currency: String,
    pub salesperson: String,
    /// The company stored on the order. A down-payment invoice takes this.
    pub company: String,
    pub places: u32,
    pub vat_code: String,
    pub vat_rate: Decimal,
}

pub(crate) fn requested(order: &Order) -> Result<Option<i64>> {
    let places = u32::try_from(order.places).unwrap_or(2);
    order
        .row
        .prepayment_percent
        .map(|percent| minor_of(order.gross, places).map(|gross| prepaid_minor(gross, percent)))
        .transpose()
}

/// The order, and the rate on the line with the greatest gross. The earliest
/// line wins a tie. An order with no lines is refused.
pub async fn head(handle: &Handle, id: &str) -> Result<Head> {
    let order = crate::orders::priced(handle, id).await?;
    let places = u32::try_from(order.places).unwrap_or(2);
    let mut best: Option<(i64, usize)> = None;
    for (index, line) in order.lines.iter().enumerate() {
        let gross = minor_of(line.gross, places)?;
        let replace = match best {
            None => true,
            Some((so_far, _)) => gross > so_far,
        };
        if replace {
            best = Some((gross, index));
        }
    }
    let Some((_, index)) = best else {
        return Err(AppError::new("sales.order_has_no_lines"));
    };
    let line = &order.lines[index];
    #[derive(Deserialize, SurrealValue)]
    struct Who {
        confirmed_advance: Option<i64>,
        salesperson: String,
        company: String,
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT confirmed_advance, record::id(salesperson ?? created_by) AS salesperson,
                    record::id(company ?? type::record('company', 'the')) AS company
             FROM type::record('sales_order', $id) WHERE {READ_IN}"
        ))
        .bind(("id", order.row.id.clone()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let who: Option<Who> = response.take(0).map_err(AppError::from)?;
    let who = who.ok_or_else(|| AppError::not_found("sales.order_not_found"))?;
    let gross_minor = minor_of(order.gross, places)?;
    let advance_minor = if order.row.prepayment_state.as_deref() != Some("paid") {
        requested(&order)?
    } else {
        // Older confirmations have no snapshot. Today's lines cannot
        // tell us that the customer paid too little back then.
        who.confirmed_advance
    };
    Ok(Head {
        version: order.row.version,
        code: order.row.code,
        gross_minor,
        advance_minor,
        quote: order.row.quote,
        state: order.row.state,
        id: order.row.id,
        partner: order.row.partner,
        currency: order.row.currency,
        salesperson: who.salesperson,
        company: who.company,
        places,
        vat_code: line.row.vat_code.clone(),
        vat_rate: line.row.vat_rate,
    })
}

/// Start a prepayment requested by a manual order confirmation. Acceptance
/// uses the durable intent below; this path keeps the existing order action.
pub async fn ask(ctx: &Ctx, order: &Order) -> Result<()> {
    let Some(percent) = order.row.prepayment_percent else {
        return Ok(());
    };
    if order.row.state == "confirmed" || order.row.prepayment_state.as_deref() == Some("paid") {
        return Ok(());
    }
    let places = u32::try_from(order.places).unwrap_or(2);
    let prepaid = prepaid_minor(minor_of(order.gross, places)?, percent);
    if prepaid <= 0 {
        return Err(AppError::new("sales.prepayment_empty").on_field("prepaymentPercent"));
    }
    match PORT.get().copied() {
        Some(port) => {
            let key = ctx
                .handle()
                .keyed_digest("sales.order-prepayment", &order.row.id);
            port.take(ctx, &order.row.id, prepaid, &order.row.currency, &key)
                .await
        }
        None => Ok(()),
    }
}

/// The stable identity of one accepted version of a quote. The same key names
/// its order, intent and payment attempt, so a retry cannot make another one.
pub(crate) fn acceptance_key(handle: &Handle, quote: &str, accepted_version: i64) -> String {
    handle.keyed_digest("sales.acceptance", &format!("{quote}:{accepted_version}"))
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Intent {
    id: String,
    order: String,
    amount_minor: i64,
    currency: String,
    key: String,
    state: String,
}

async fn intent_of_quote(handle: &Handle, quote: &str) -> Result<Option<Intent>> {
    let mut response = handle
        .conn()
        .query(
            "SELECT record::id(id) AS id, record::id(`order`) AS `order`,
                    amount_minor, currency, key, state
             FROM sales_payment_intent
             WHERE quote = type::record('quote', $quote) LIMIT 1",
        )
        .bind(("quote", quote.to_string()))
        .await
        .map_err(AppError::from)?;
    let found: Vec<Intent> = response.take(0).map_err(AppError::from)?;
    Ok(found.into_iter().next())
}

/// Whether the quote screen should offer to resume a payment whose call failed.
pub(crate) async fn pending(handle: &Handle, quote: &str) -> Result<bool> {
    Ok(intent_of_quote(handle, quote)
        .await?
        .is_some_and(|intent| intent.state == "pending"))
}

/// Follow the durable intent after its local commit. A failure stays pending
/// and is returned to the caller, which leaves the accepted result visible.
pub(crate) async fn resume(ctx: &Ctx, quote: &str) -> Result<()> {
    let Some(intent) = intent_of_quote(ctx.handle(), quote).await? else {
        return Ok(());
    };
    if intent.state == "requested" {
        return Ok(());
    }
    let Some(port) = PORT.get().copied() else {
        return Ok(());
    };
    port.take(
        ctx,
        &intent.order,
        intent.amount_minor,
        &intent.currency,
        &intent.key,
    )
    .await?;
    ctx.handle()
        .guarded(
            "UPDATE type::record('sales_payment_intent', $id)
             SET state = 'requested' WHERE state = 'pending'",
        )
        .bind("id", intent.id)
        .run()
        .await?;
    Ok(())
}

/// An edit is committed before this call. A refused replacement leaves
/// the old request intact and the order can ask again on confirmation.
pub async fn refresh_advance(ctx: &Ctx, order: &str) {
    if let Some(port) = PORT.get()
        && ctx.workspace_has("payment")
        && !ctx.is_read_only("payment")
        && let Err(err) = port.refresh(ctx, order).await
    {
        tracing::warn!(reason = %err.code, "the edited order still needs a payment request");
    }
}

pub(crate) async fn instructions(ctx: &Ctx, order: &str) -> Result<Option<String>> {
    match PORT.get() {
        Some(port) if ctx.workspace_has("payment") => port.instructions(ctx, order).await,
        _ => Ok(Some(xlarge_platform::i18n::say_from(
            crate::dictionary,
            ctx.language(),
            "sales.no_payment",
            &[],
        ))),
    }
}

/// A portal quote has already been read for its customer. Only an
/// outstanding advance on that customer's order has payment instructions.
pub async fn quote_instructions(ctx: &Ctx, quote: &str, partner: &str) -> Result<Option<String>> {
    if let Some(order) = crate::orders::of_quote(ctx.handle(), quote).await?.first() {
        let order = crate::orders::priced(ctx.handle(), &order.id).await?;
        if order.row.partner == partner
            && !order.lines.is_empty()
            && order.draft
            && order.row.prepayment_state.as_deref() == Some("due")
        {
            return instructions(ctx, &order.row.id).await;
        }
    }
    Ok(None)
}

/// Claim late money against exactly the draft the seller can still see.
pub fn require_waiting_order<'a>(
    write: xlarge_platform::db::Guarded<'a>,
    order: &Head,
) -> xlarge_platform::db::Guarded<'a> {
    write
        .and(format!(
            "LET $waiting = (UPDATE type::record('sales_order',$target) SET version+=1
          WHERE state='draft' AND version=$order_version {READ_AND} RETURN VALUE id);
         IF array::len($waiting)=0 {{ THROW '{{\"code\":\"sales.stale\"}}' }}"
        ))
        .bind("order_version", order.version)
}

/// Numbering an advance and cancelling the draft both write the order.
pub fn require_active_order<'a>(
    handle: &Handle,
    write: xlarge_platform::db::Guarded<'a>,
    order: &str,
) -> xlarge_platform::db::Guarded<'a> {
    let (open, companies) = company::bound(handle);
    write
        .and(format!(
            r#"LET $active = (UPDATE type::record('sales_order', $advance_order) SET version += 1
             WHERE state != 'cancelled' {READ_AND} RETURN VALUE id);
           IF array::len($active) = 0 {{
               THROW '{{"code":"sales.order_cancelled","field":"state"}}'
           }}"#
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("advance_order", order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gross_with_no_exact_net_splits_half_up() {
        let (net, vat) = split_gross(1197, Decimal::from(20));
        assert_eq!((net, vat), (998, 199));
        assert_eq!(net + vat, 1197);
        assert_eq!(money_of(1197, 2), Decimal::new(1197, 2));
        assert_eq!(money_of(998, 2), Decimal::new(998, 2));
    }

    #[test]
    fn thirty_percent_of_an_uneven_total_is_half_up() {
        assert_eq!(prepaid_minor(100_001, 30), 30_000);
    }

    /// Minor units are the currency's own: two places for TRY's kurus, three
    /// for a three-place currency, none for a zero-place one (spec 200).
    #[test]
    fn minor_units_use_the_currencys_own_places() {
        assert_eq!(minor_of(Decimal::new(12_000, 2), 2).expect("TRY"), 12_000);
        assert_eq!(money_of(12_000, 2), Decimal::new(12_000, 2));

        assert_eq!(
            minor_of(Decimal::new(120_000, 3), 3).expect("three places"),
            120_000
        );
        assert_eq!(money_of(120_000, 3), Decimal::new(120_000, 3));

        assert_eq!(minor_of(Decimal::from(120), 0).expect("zero places"), 120);
        assert_eq!(money_of(120, 0), Decimal::from(120));
        assert!(minor_of(Decimal::MAX, 2).is_err());
    }
}
