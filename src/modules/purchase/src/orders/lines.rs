//! An order's lines: adding, reading, changing and removing them.

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use super::{
    approve_again, day_named, discount_named, get, money, places_of, refused_while_locked, row,
    tidy, variant_of, vat_named,
};
use crate::blankets::{self, ADJUST, ADJUST_AFTER, RELEASE_LINE};
use crate::model::{LineChange, LineView, NewLine, Order};

/// A line added to a draft, or to an approved order, which then waits again.
pub async fn add_line(ctx: &Ctx, input: NewLine) -> Result<LineView> {
    let handle = ctx.handle();
    let found = row(handle, &input.id).await?;
    refused_while_locked(&found)?;
    if !matches!(found.state.as_str(), "draft" | "approved") {
        return Err(AppError::new("purchase.order_not_open").on_field("state"));
    }
    if input.qty <= Decimal::ZERO {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    if input.unit_price < Decimal::ZERO {
        return Err(AppError::new("purchase.price_below_zero").on_field("unitPrice"));
    }
    let discount = discount_named(input.discount)?;
    let expected_on = day_named(input.expected_on, "expectedOn")?;
    let product = xlarge_module_products::published::by_sku(handle, &input.product)
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    let variant = variant_of(handle, &product.id, input.variant.as_deref()).await?;
    let unit = match tidy(input.unit) {
        Some(unit) => Some(unit),
        None => xlarge_module_products::published::unit_code(handle, &product.id).await?,
    };
    let vat = vat_named(handle, &input.vat_code).await?;
    let today = ctx.today().to_string();
    // An open blanket of this order's company that still has enough left sets
    // the price. Otherwise a row on the supplier's list for this quantity and
    // today replaces the figure typed in. No row leaves that figure (spec 178).
    let order_company = crate::wall::company_of(
        handle,
        "purchase_order",
        &found.id,
        "purchase.no_such_order",
    )
    .await?;
    let agreement = blankets::cover(
        handle,
        &order_company,
        &found.partner,
        &found.currency,
        &product.id,
        input.qty,
        &today,
    )
    .await?;
    let catalog = match &agreement {
        Some(agreement) => Some(money(
            agreement.unit_price,
            places_of(handle, &found.currency).await?,
        )),
        None => {
            crate::prices::for_line(
                handle,
                &product.id,
                &found.partner,
                &found.currency,
                input.qty,
                &today,
            )
            .await?
        }
    };
    let unit_price = match catalog {
        Some(price) if variant.price_extra != 0 => {
            let extra = Decimal::new(variant.price_extra, 2);
            price + money(extra, places_of(handle, &found.currency).await?)
        }
        Some(price) => price,
        None => input.unit_price,
    };
    let id = ids::new_id();
    let (open, companies) = company::bound(handle);
    handle
        .guarded(format!(
            "LET $order = type::record('purchase_order', $order_id);
             LET $next = array::len(SELECT VALUE id FROM purchase_order_line
                                    WHERE purchase_order = $order) + 1;
             CREATE type::record('purchase_order_line', $id) SET
                 purchase_order = $order, position = $next,
                 product = type::record('product', $product),
                 variant = type::record('product_variant', $variant),
                 description = $description,
                 qty = type::decimal($qty), unit = $unit ?? NONE,
                 unit_price = type::decimal($unit_price), discount = type::decimal($discount),
                 expected_on = $expected_on ?? NONE, vat_code = $vat_code,
                 vat_rate = type::decimal($vat_rate);
             IF $covered = true {{
                 LET $agreement = type::record('purchase_blanket_line', $blanket_line);
                 LET $room = (SELECT VALUE qty FROM $agreement)[0];
                 LET $used = (SELECT VALUE taken FROM $agreement)[0];
                 LET $open = (SELECT VALUE state FROM purchase_blanket
                              WHERE id = $agreement.blanket AND {READ_IN})[0];
                 IF $room = NONE OR $open != 'open' OR $room - $used < type::decimal($qty) {{
                     THROW '{{\"code\":\"purchase.blanket_short\",\"field\":\"qty\"}}'
                 }};
                 UPDATE type::record('purchase_blanket_line', $blanket_line) SET
                     taken = taken + type::decimal($qty), version = version + 1;
                 CREATE type::record('purchase_blanket_draw', $draw) SET
                     order_line = type::record('purchase_order_line', $id),
                     blanket_line = $agreement, qty = type::decimal($qty);
             }};"
        ))
        .bind("xl_open", open)
        .bind("xl_companies", companies)
        .bind("covered", agreement.is_some())
        .bind(
            "blanket_line",
            agreement
                .as_ref()
                .map(|agreement| agreement.line.clone())
                .unwrap_or_default(),
        )
        .bind("draw", ids::new_id())
        .bind("order_id", found.id.clone())
        .bind("id", id.clone())
        .bind("product", product.id)
        .bind("variant", variant.id)
        .bind(
            "description",
            tidy(input.description).unwrap_or_else(|| format!("{} {}", product.sku, product.name)),
        )
        .bind("qty", input.qty.to_string())
        .bind("unit", unit)
        .bind("unit_price", unit_price.to_string())
        .bind("discount", discount.to_string())
        .bind("expected_on", expected_on)
        .bind("vat_code", vat.code)
        .bind("vat_rate", vat.rate.to_string())
        .run()
        .await?;
    if found.state == "approved" {
        approve_again(ctx, &found.id).await?;
    }
    line(handle, &id).await
}

/// One line, with its order.
pub async fn line(handle: &Handle, id: &str) -> Result<LineView> {
    let mut response = handle
        .conn()
        .query(
            "SELECT VALUE record::id(purchase_order) FROM type::record('purchase_order_line', $id)",
        )
        .bind(("id", id.trim().to_string()))
        .await
        .map_err(AppError::from)?;
    let order: Vec<String> = response.take(0).map_err(AppError::from)?;
    let order = order
        .into_iter()
        .next()
        .ok_or_else(|| AppError::not_found("purchase.no_such_line").on_field("id"))?;
    let found = get(handle, &order).await?;
    let line = found
        .lines
        .iter()
        .find(|line| line.id == id.trim())
        .cloned()
        .ok_or_else(|| AppError::not_found("purchase.no_such_line").on_field("id"))?;
    Ok(LineView {
        can_receive: found.receivable && super::receiving::outstanding(&line).is_some(),
        line,
        order: found.row.id,
        order_code: found.row.code,
        open: found.open,
        receivable: found.receivable,
    })
}

/// A line's quantity or price changed; on an approved order it waits again.
pub async fn update_line(ctx: &Ctx, change: LineChange) -> Result<LineView> {
    let handle = ctx.handle();
    let before = line(handle, &change.id).await?;
    if before.line.version != change.version {
        return Err(AppError::conflict("purchase.stale").on_field("version"));
    }
    if change.qty.is_some_and(|qty| qty <= Decimal::ZERO) {
        return Err(AppError::new("purchase.quantity_must_be_positive").on_field("qty"));
    }
    if change.unit_price.is_some_and(|price| price < Decimal::ZERO) {
        return Err(AppError::new("purchase.price_below_zero").on_field("unitPrice"));
    }
    let discount = match change.discount {
        Some(discount) => Some(discount_named(Some(discount))?),
        None => None,
    };
    let expected_on = match change.expected_on.clone() {
        Some(day) => Some(
            day_named(Some(day), "expectedOn")?
                .ok_or_else(|| AppError::new("purchase.bad_day").on_field("expectedOn"))?,
        ),
        None => None,
    };
    let order = row(handle, &before.order).await?;
    refused_while_locked(&order)?;
    let qty = change.qty.unwrap_or(before.line.qty);
    let typed = change.unit_price.unwrap_or(before.line.unit_price);
    let product = xlarge_module_products::published::by_sku(handle, &before.line.product)
        .await?
        .ok_or_else(|| AppError::not_found("purchase.no_such_product").on_field("product"))?;
    // A line that drew a blanket keeps that price. The quantity it holds moves
    // with the line, in the same write.
    // An award snapshots the price, including a list fallback. Subsequent
    // edits keep that snapshot or the buyer's correction.
    let unit_price = if before.line.list_price_used.is_some() {
        typed
    } else if blankets::drawn(handle, &before.line.id).await? {
        before.line.unit_price
    } else {
        match crate::prices::for_line(
            handle,
            &product.id,
            &order.partner,
            &order.currency,
            qty,
            &ctx.today().to_string(),
        )
        .await?
        {
            // The variant's extra is on top of the supplier's price, as when
            // the line was added.
            Some(price) => {
                let variant =
                    variant_of(handle, &product.id, before.line.variant.as_deref()).await?;
                let extra = Decimal::new(variant.price_extra, 2);
                price + money(extra, places_of(handle, &order.currency).await?)
            }
            None => typed,
        }
    };
    handle
        .guarded(format!(
            "{ADJUST}
             LET $changed = (UPDATE type::record('purchase_order_line', $id) SET
                 qty = IF ($qty ?? NONE) = NONE THEN qty ELSE type::decimal($qty) END,
                 unit_price = type::decimal($unit_price),
                 list_price_used = IF list_price_used = true AND $corrected THEN false ELSE list_price_used END,
                 discount = IF ($discount ?? NONE) = NONE THEN discount
                            ELSE type::decimal($discount) END,
                 expected_on = IF ($expected_on ?? NONE) = NONE THEN expected_on
                               ELSE $expected_on END,
                 version = version + 1
             WHERE version = $version RETURN VALUE id);
             IF array::len($changed) = 0 {{ THROW '{{\"code\":\"purchase.stale\",\"field\":\"version\"}}' }};
             {ADJUST_AFTER}"
        ))
        .bind("corrected", unit_price != before.line.unit_price)
        .bind("fresh", ids::new_id())
        .bind("id", before.line.id.clone())
        .bind("version", change.version)
        .bind("qty", change.qty.map(|qty| qty.to_string()))
        .bind("unit_price", unit_price.to_string())
        .bind("discount", discount.as_ref().map(ToString::to_string))
        .bind("expected_on", expected_on)
        .run()
        .await?;
    let moved = change.qty.is_some_and(|qty| qty != before.line.qty)
        || unit_price != before.line.unit_price
        || discount.is_some_and(|discount| discount != before.line.discount);
    if moved && row(handle, &before.order).await?.state == "approved" {
        approve_again(ctx, &before.order).await?;
    }
    line(handle, &before.line.id).await
}

/// A line taken off a draft, or off an approved order, which then waits again.
pub async fn remove_line(ctx: &Ctx, id: &str) -> Result<Order> {
    let handle = ctx.handle();
    let before = line(handle, id).await?;
    refused_while_locked(&row(handle, &before.order).await?)?;
    handle
        .guarded(RELEASE_LINE.to_string())
        .bind("id", before.line.id.clone())
        .run()
        .await?;
    if row(handle, &before.order).await?.state == "approved" {
        approve_again(ctx, &before.order).await?;
    }
    get(handle, &before.order).await
}
