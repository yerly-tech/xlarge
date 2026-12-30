use rust_decimal::Decimal;
use xlarge_platform::company::{self};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{
    At, Availability, ComponentStock, MergeWith, NewOrder, OrderRow, Split, SplitAt,
};

use super::confirming::leaf_parts;
use super::{bill_row, make, not_now, order_row, stale, step};

/// A draft split in two of the same bill. The quantity kept and the quantity
/// opened add up to what the draft was. A confirmed order is refused: its
/// copy is already frozen.
pub async fn split(ctx: &Ctx, input: SplitAt) -> Result<Split> {
    let handle = ctx.handle();
    let order = order_row(handle, &input.id).await?;
    company::write_company(handle, Some(&order.company))?;
    if order.version != input.version {
        return Err(stale(&input.id));
    }
    if order.state != "draft" {
        return Err(not_now());
    }
    if input.qty <= Decimal::ZERO || input.qty >= order.qty {
        return Err(AppError::new("manufacturing.bad_split").on_field("qty"));
    }
    let rest = order.qty - input.qty;
    set_draft_qty(handle, &order.id, input.version, input.qty).await?;
    let opened = match make(
        ctx,
        NewOrder {
            bill: order.bill.clone(),
            qty: rest,
            planned_on: order.planned_on.clone(),
            shelf: Some(order.shelf.clone()),
            note: None,
        },
    )
    .await
    {
        Ok(row) => row,
        Err(err) => {
            set_draft_qty(handle, &order.id, input.version + 1, order.qty).await?;
            return Err(err);
        }
    };
    let kept = order_row(handle, &order.id).await?;
    Ok(Split {
        id: kept.id,
        code: kept.code,
        qty: kept.qty,
        opened: opened.id,
        opened_code: opened.code,
        opened_qty: opened.qty,
    })
}

/// Two drafts of the same bill on the same shelf become one. The other is
/// cancelled. A confirmed order is refused: its copy is already frozen.
pub async fn merge(ctx: &Ctx, input: MergeWith) -> Result<OrderRow> {
    let handle = ctx.handle();
    let order = order_row(handle, &input.id).await?;
    company::write_company(handle, Some(&order.company))?;
    if order.version != input.version {
        return Err(stale(&input.id));
    }
    let other = order_row(handle, &input.other)
        .await
        .map_err(|_| AppError::not_found("manufacturing.no_such_order").on_field("other"))?;
    if super::orders_for(
        handle,
        Default::default(),
        Default::default(),
        Some(super::Scope::Merge(&order)),
        Some(&other.id),
    )
    .await?
    .rows
    .is_empty()
    {
        return Err(AppError::new("manufacturing.cannot_merge").on_field("other"));
    }
    let combined = order.qty + other.qty;
    set_draft_qty(handle, &order.id, order.version, combined).await?;
    if let Err(err) = step(
        ctx,
        At {
            id: other.id.clone(),
            version: other.version,
        },
        &["draft"],
        "cancelled",
    )
    .await
    {
        set_draft_qty(handle, &order.id, order.version + 1, order.qty).await?;
        return Err(err);
    }
    order_row(handle, &order.id).await
}

async fn set_draft_qty(handle: &Handle, id: &str, version: i64, qty: Decimal) -> Result<()> {
    let order = order_row(handle, id).await?;
    company::write_company(handle, Some(&order.company))?;
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('mfg_order', $id) SET qty = <decimal>$qty, version = version + 1
                 WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", id.to_string())
        .bind("version", version)
        .bind("qty", qty.to_string())
        .run()
        .await?;
    Ok(())
}

async fn on_shelf_all(handle: &Handle, sku: &str, shelf: &str, today: &str) -> Result<Decimal> {
    let loose = xlarge_module_stock::published::qty_of(handle, sku, shelf, None).await?;
    let batches = xlarge_module_stock::published::batches_on(handle, sku, shelf, today).await?;
    Ok(loose + batches.iter().map(|batch| batch.qty).sum::<Decimal>())
}

/// What the order will use against what its shelf holds. A draft is scaled
/// from its bill, scrap included, the way confirming will copy it. A later
/// order uses the copy it already keeps.
pub async fn availability(ctx: &Ctx, id: &str) -> Result<Availability> {
    let handle = ctx.handle();
    let day = super::today(ctx);
    let order = order_row(handle, id).await?;
    let mut lines: Vec<(String, String, Decimal)> = Vec::new();
    if order.state == "draft" {
        let bill = bill_row(handle, &order.bill).await?;
        let scaled = leaf_parts(handle, &bill.parts, order.qty / bill.yields).await?;
        for part in scaled {
            lines.push((part.sku, part.name, part.qty));
        }
    } else {
        for part in &order.copied_parts {
            lines.push((part.sku.clone(), part.name.clone(), part.qty));
        }
    }
    let mut rows: Vec<ComponentStock> = Vec::new();
    for (sku, name, qty) in lines {
        if let Some(row) = rows.iter_mut().find(|row| row.sku == sku) {
            row.required += qty;
            continue;
        }
        let on_hand = on_shelf_all(handle, &sku, &order.shelf, &day).await?;
        rows.push(ComponentStock {
            sku,
            name,
            required: qty,
            on_hand,
            short: false,
        });
    }
    for row in &mut rows {
        row.required = row.required.normalize();
        row.on_hand = row.on_hand.normalize();
        row.short = row.on_hand < row.required;
    }
    Ok(Availability { items: rows })
}
