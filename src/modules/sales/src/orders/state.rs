//! Moving an order between its states: confirming it and cancelling it.

use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Guarded;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::event;

use crate::actions::moved;
use crate::model::At;

use super::model::Order;
use super::read::{get, lines_of, row};
use super::write::a_draft;

/// Confirm a draft order that has lines: what it says is then what is
/// delivered, and stock reserves for it (stock's after-hook on this action).
/// An order whose prepayment is still due stays a draft.
pub async fn confirm(ctx: &Ctx, at: At) -> Result<Order> {
    confirm_inner(ctx, at, false, std::convert::identity).await
}

/// The payment engine settled the prepayment. Confirms the order and marks
/// the prepayment paid, without asking for the money again.
pub async fn settle_prepayment(ctx: &Ctx, id: &str) -> Result<Order> {
    settle_prepayment_checked(ctx, id, std::convert::identity).await
}

/// The payment engine checks the money in the confirmation transaction.
pub async fn settle_prepayment_checked<'a>(
    ctx: &'a Ctx,
    id: &str,
    check: impl FnOnce(Guarded<'a>) -> Guarded<'a>,
) -> Result<Order> {
    let order = get(ctx, id).await?;
    if order.row.state == "confirmed" {
        return Ok(order);
    }
    settle_priced_prepayment(ctx, id, order.row.version, check).await
}

/// The amount being checked was priced at this version. A changed line
/// invalidates it just like a change to the percentage or currency.
pub async fn settle_priced_prepayment<'a>(
    ctx: &'a Ctx,
    id: &str,
    version: i64,
    check: impl FnOnce(Guarded<'a>) -> Guarded<'a>,
) -> Result<Order> {
    confirm_inner(
        ctx,
        At {
            id: id.to_owned(),
            version,
        },
        true,
        check,
    )
    .await
}

pub(super) fn has_lines<T>(lines: &[T]) -> Result<()> {
    if lines.is_empty() {
        return Err(AppError::new("sales.order_has_no_lines"));
    }
    Ok(())
}

async fn confirm_inner<'a>(
    ctx: &'a Ctx,
    at: At,
    settling: bool,
    check: impl FnOnce(Guarded<'a>) -> Guarded<'a>,
) -> Result<Order> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    a_draft(&before)?;
    has_lines(&lines_of(handle, std::slice::from_ref(&before.id)).await?)?;
    if !settling && before.prepayment_state.as_deref() == Some("due") {
        if before.version != at.version {
            return Err(AppError::conflict("sales.stale").on_field("version"));
        }
        let order = get(ctx, &at.id).await?;
        crate::prepay::ask(ctx, &order).await?;
        let again = get(ctx, &at.id).await?;
        if again.row.state == "confirmed" {
            return Ok(again);
        }
        return Err(AppError::new("sales.prepayment_due").on_field("state"));
    }
    // What the customer's card earns is read before the order moves, in the
    // same shape the confirmed order will show, and published with the write
    // so loyalty learns of it after the fact (spec 178, A54).
    let before = get(ctx, &at.id).await?;
    let advance = crate::prepay::requested(&before)?;
    let payload = serde_json::json!({
        "order": before.row.id,
        "code": before.row.code,
        "partner": before.row.partner,
        "gross": before.gross.to_string(),
        "day": ctx.today().to_string(),
    });
    let (open, companies) = company::bound(handle);
    let write = handle
        .guarded(format!(
            "LET $moved = (UPDATE type::record('sales_order', $id)
                 SET state = 'confirmed', confirmed_on = $today, confirmed_advance = $confirmed_advance ?? NONE,
                     prepayment_state = IF $paid THEN 'paid' ELSE prepayment_state END,
                     version = version + 1
             WHERE version = $version AND {READ_IN} RETURN VALUE record::id(id));
             IF array::len($moved) = 0 {{
                 THROW '{{\"code\":\"sales.stale\",\"field\":\"version\"}}'
             }}"
        ))
        .and(event::statement())
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("id", at.id.clone())
        .bind("version", at.version)
        .bind("today", ctx.today().to_string())
        .bind("paid", settling)
        .bind("confirmed_advance", advance)
        .bind("event_name", "sales.order_confirmed")
        .bind("event_payload", payload)
        .bind("script_depth", i64::from(event::script_depth()));
    check(write).run().await?;
    get(ctx, &at.id).await
}

pub(super) fn may_cancel(before: &super::OrderRow) -> Result<()> {
    if before.state == "cancelled" {
        return Err(AppError::new("sales.order_cannot_move")
            .with("from", "sales.order_state.cancelled")
            .with("to", "sales.order_state.cancelled")
            .on_field("state"));
    }
    Ok(())
}

/// Cancel a draft or confirmed order. Stock refuses it once anything has been
/// shipped (its guard on this action) and releases what it reserved after.
pub async fn cancel(ctx: &Ctx, at: At) -> Result<Order> {
    let handle = ctx.handle();
    let before = row(handle, &at.id).await?;
    may_cancel(&before)?;
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "UPDATE type::record('sales_order', $id)
             SET state = 'cancelled', cancelled_on = $today, version = version + 1
             WHERE version = $version AND {READ_IN}
             RETURN VALUE record::id(id)"
        ))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .bind(("id", at.id.clone()))
        .bind(("version", at.version))
        .bind(("today", ctx.today().to_string()))
        .await
        .map_err(AppError::from)?;
    let changed: Vec<String> = response.take(0).map_err(AppError::from)?;
    moved(&changed)?;
    get(ctx, &at.id).await
}
