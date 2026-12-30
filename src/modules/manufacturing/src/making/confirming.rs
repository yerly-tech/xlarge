use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;

use rust_decimal::Decimal;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use crate::model::{At, BillRow, Centre, NewOrder, OrderRow};

use super::boms::all_centres;
use super::ordering::booked_minutes;
use super::ordering::day_capacity;
use super::{BILL_FIELDS, bill_row, make, not_now, order_row, stale, step, with_scrap};

pub(super) async fn confirmable(handle: &Handle, order: &OrderRow) -> Result<BillRow> {
    if order.state != "draft" {
        return Err(not_now());
    }
    let bill = bill_row(handle, &order.bill).await?;
    if bill.parts.is_empty() {
        return Err(AppError::new("manufacturing.no_parts").on_field("bill"));
    }
    if bill.kind == "phantom" {
        return Err(AppError::new("manufacturing.kit_is_not_made").on_field("bill"));
    }
    Ok(bill)
}

/// Confirmed: the bill copied onto the order, scaled to what it makes, once
/// (293, 294). A phantom bill is a kit and is not made. A component that is
/// itself manufactured, and has a normal bill, opens its own order.
/// Those children are confirmed before this order is committed. If that
/// fails, a child that already reached confirmed is cancelled and this one
/// stays a draft, so a cycle leaves every order a draft.
pub async fn confirm(ctx: &Ctx, at: At) -> Result<OrderRow> {
    let mut making = HashSet::new();
    let mut opened = Vec::new();
    let result = confirm_within(ctx, at, &mut making, &mut opened).await;
    if result.is_err() {
        cancel_opened(ctx, &opened).await?;
    }
    result
}

fn confirm_within<'a>(
    ctx: &'a Ctx,
    at: At,
    making: &'a mut HashSet<String>,
    opened: &'a mut Vec<String>,
) -> Pin<Box<dyn Future<Output = Result<OrderRow>> + Send + 'a>> {
    Box::pin(confirm_body(ctx, at, making, opened))
}

async fn confirm_body(
    ctx: &Ctx,
    at: At,
    making: &mut HashSet<String>,
    opened: &mut Vec<String>,
) -> Result<OrderRow> {
    let handle = ctx.handle();
    let order = order_row(handle, &at.id).await?;
    company::write_company(handle, Some(&order.company))?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    let bill = confirmable(handle, &order).await?;
    if !making.insert(bill.product.clone()) {
        return Err(AppError::new("manufacturing.bom_cycle").on_field("bill"));
    }
    let scale = order.qty / bill.yields;
    let parts = leaf_parts(handle, &bill.parts, scale).await?;
    let byproducts: Vec<serde_json::Value> = bill
        .byproducts
        .iter()
        .map(|line| {
            serde_json::json!({
                "sku": line.sku, "name": line.name,
                "qty": (line.qty * scale).normalize().to_string(),
                "share": line.share.to_string(),
            })
        })
        .collect();
    // The centres' rates as they are at this moment: the copy keeps them.
    // A centre whose day is already full gives the operation to its
    // alternative, when the bill named one (spec 178).
    let centres = all_centres(handle).await?;
    let by_code: HashMap<String, Centre> = centres
        .values()
        .map(|centre| (centre.code.clone(), centre.clone()))
        .collect();
    let mut placed: HashMap<String, Decimal> = HashMap::new();
    let mut steps = Vec::new();
    for step in &bill.steps {
        let minutes = (step.minutes * scale).normalize();
        let mut chosen = step.centre.clone();
        if let Some(day) = order.planned_on.as_deref()
            && let Some(centre) = by_code.get(&chosen)
        {
            let capacity = day_capacity(ctx, centre, day).await?;
            if let Some(capacity) = capacity {
                let booked = booked_minutes(handle, &chosen, day).await?
                    + placed.get(&chosen).copied().unwrap_or_default();
                if booked + minutes > Decimal::from(capacity)
                    && let Some(alternative) = step.alternative.as_deref()
                    && by_code.contains_key(alternative)
                {
                    chosen = alternative.to_string();
                }
            }
        }
        let centre = by_code.get(&chosen);
        *placed.entry(chosen.clone()).or_default() += minutes;
        steps.push(serde_json::json!({
            "name": step.name,
            "centre": chosen,
            "centre_name": centre.map(|row| row.name.clone()).unwrap_or_else(|| step.centre_name.clone()),
            "rate": centre.map(|row| row.rate).unwrap_or_default().to_string(),
            "minutes": minutes.to_string(),
            "instruction": step.instruction,
            "depends_on": step.depends_on,
            "alternative": step.alternative,
        }));
    }
    // Children first. The commit below is what makes this order confirmed,
    // so a refusal while opening them leaves it a draft.
    open_children(ctx, &order.id, &order.shelf, &parts, making, opened).await?;
    let parts_json: Vec<serde_json::Value> = parts.iter().map(part_value).collect();
    handle
        .guarded(
            "LET $copied = (UPDATE type::record('mfg_order', $id) SET state = 'confirmed',
                 copied_parts = array::map($parts, |$p| { sku: $p.sku, name: $p.name,
                     product: IF ($p.product ?? '') = '' THEN NONE ELSE $p.product END,
                     qty: <decimal>$p.qty, scrap_pct: <decimal>$p.scrap_pct }),
                 copied_byproducts = array::map($byproducts, |$p| { sku: $p.sku, name: $p.name,
                     qty: <decimal>$p.qty, share: <decimal>$p.share }),
                 copied_steps = array::map($steps, |$s| { name: $s.name, centre: $s.centre,
                     centre_name: $s.centre_name, rate: <decimal>$s.rate, minutes: <decimal>$s.minutes,
                     instruction: $s.instruction ?? NONE, state: 'planned',
                     depends_on: $s.depends_on ?? NONE, alternative: $s.alternative ?? NONE }),
                 version = version + 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($copied) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", &at.id)
        .bind("version", at.version)
        .bind("parts", parts_json)
        .bind("byproducts", byproducts)
        .bind("steps", steps)
        .run()
        .await?;
    making.remove(&bill.product);
    order_row(handle, &at.id).await
}

/// A phantom component is replaced by its own components, scaled. A normal
/// component stays, scrap included.
pub(super) async fn leaf_parts(
    handle: &Handle,
    parts: &[crate::model::Part],
    scale: Decimal,
) -> Result<Vec<crate::model::Part>> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    walk_parts(handle, parts, scale, &mut seen, &mut out).await?;
    Ok(out)
}

fn part_value(part: &crate::model::Part) -> serde_json::Value {
    serde_json::json!({
        "product": part.product,
        "sku": part.sku,
        "name": part.name,
        "qty": part.qty.to_string(),
        "scrap_pct": part.scrap_pct.to_string(),
    })
}

fn walk_parts<'a>(
    handle: &'a Handle,
    parts: &[crate::model::Part],
    scale: Decimal,
    seen: &'a mut HashSet<String>,
    out: &'a mut Vec<crate::model::Part>,
) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
    let parts = parts.to_vec();
    Box::pin(async move {
        for part in &parts {
            if let Some(phantom) = phantom_of(handle, &part.product).await? {
                if !seen.insert(part.product.clone()) {
                    return Err(AppError::new("manufacturing.bom_cycle").on_field("bill"));
                }
                let next = with_scrap(part.qty * scale, part.scrap_pct) / phantom.yields;
                walk_parts(handle, &phantom.parts, next, seen, out).await?;
                seen.remove(&part.product);
            } else {
                out.push(crate::model::Part {
                    product: part.product.clone(),
                    sku: part.sku.clone(),
                    name: part.name.clone(),
                    qty: with_scrap(part.qty * scale, part.scrap_pct).normalize(),
                    scrap_pct: part.scrap_pct,
                });
            }
        }
        Ok(())
    })
}

async fn phantom_of(handle: &Handle, product: &str) -> Result<Option<BillRow>> {
    if product.is_empty() {
        return Ok(None);
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .conn()
        .query(format!(
            "SELECT {BILL_FIELDS} FROM mfg_bill
             WHERE product = type::record('product', $product) AND active = true AND kind = 'phantom' {READ_AND}
             ORDER BY id LIMIT 2"
        ))
        .bind(("product", product.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<BillRow> = response.take(0).map_err(AppError::from)?;
    if rows.len() > 1 {
        return Err(AppError::new("manufacturing.two_bills").on_field("bill"));
    }
    Ok(rows.into_iter().next())
}

async fn normal_bill(handle: &Handle, product: &str) -> Result<Option<String>> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM mfg_bill
             WHERE product = type::record('product', $product) AND active = true
               AND (kind = 'normal' OR kind = NONE) {READ_AND}
             ORDER BY id LIMIT 2"
        ))
        .bind(("product", product.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<String> = response.take(0).map_err(AppError::from)?;
    if rows.len() > 1 {
        return Err(AppError::new("manufacturing.two_bills").on_field("bill"));
    }
    Ok(rows.into_iter().next())
}

/// The active phantom bill of a product is what stock reserves and ships.
pub(super) async fn remember_kit(handle: &Handle, product: &str) -> Result<()> {
    let parts = phantom_of(handle, product)
        .await?
        .map(|bill| {
            bill.parts
                .into_iter()
                .filter(|part| !part.product.is_empty())
                .map(|part| xlarge_module_stock::published::KitPart {
                    component: part.product,
                    sku: part.sku,
                    name: part.name,
                    qty: part.qty,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    xlarge_module_stock::published::set_kit(handle, product, &parts).await
}

async fn attach(handle: &Handle, id: &str, parent: &str, version: i64) -> Result<i64> {
    let child = order_row(handle, id).await?;
    let parent_row = order_row(handle, parent).await?;
    company::write_company(handle, Some(&child.company))?;
    if child.company != parent_row.company {
        return Err(AppError::forbidden("manufacturing.company_mismatch").on_field("parent"));
    }
    handle
        .guarded(
            "LET $moved = (UPDATE type::record('mfg_order', $id) SET
                 parent = type::record('mfg_order', $parent), version = version + 1
             WHERE version = $version AND state = 'draft' RETURN VALUE id);
             IF array::len($moved) = 0 { THROW '{\"code\":\"manufacturing.stale\",\"field\":\"version\"}' };",
        )
        .bind("id", id.to_string())
        .bind("parent", parent.to_string())
        .bind("version", version)
        .run()
        .await?;
    Ok(version + 1)
}

/// A child already confirmed when a later one is refused is cancelled, newest
/// first. A child that never left draft stays a draft, so a cycle leaves
/// every order a draft.
async fn cancel_opened(ctx: &Ctx, opened: &[String]) -> Result<()> {
    for id in opened.iter().rev() {
        let row = order_row(ctx.handle(), id).await?;
        if row.state != "confirmed" {
            continue;
        }
        step(
            ctx,
            At {
                id: row.id,
                version: row.version,
            },
            &["confirmed"],
            "cancelled",
        )
        .await?;
    }
    Ok(())
}

/// A manufactured component with a normal bill is made to order: its own
/// order, linked to this one, and confirmed so its own components follow.
/// `opened` collects every order this attempt created, so the caller can
/// cancel them when a later child is refused.
async fn open_children(
    ctx: &Ctx,
    parent_id: &str,
    shelf: &str,
    parts: &[crate::model::Part],
    making: &mut HashSet<String>,
    opened: &mut Vec<String>,
) -> Result<()> {
    let handle = ctx.handle();
    for part in parts {
        if part.product.is_empty() {
            continue;
        }
        if xlarge_module_stock::published::supply_of(handle, &part.product).await? != "manufacture"
        {
            continue;
        }
        if making.contains(&part.product) {
            return Err(AppError::new("manufacturing.bom_cycle").on_field("bill"));
        }
        let Some(bill) = normal_bill(handle, &part.product).await? else {
            continue;
        };
        let draft = make(
            ctx,
            NewOrder {
                bill,
                qty: part.qty,
                planned_on: None,
                shelf: Some(shelf.to_string()),
                note: None,
            },
        )
        .await?;
        opened.push(draft.id.clone());
        let version = attach(handle, &draft.id, parent_id, draft.version).await?;
        confirm_within(
            ctx,
            At {
                id: draft.id,
                version,
            },
            making,
            opened,
        )
        .await?;
    }
    Ok(())
}
