use std::collections::{HashMap, HashSet};

use rust_decimal::Decimal;
use xlarge_module_stock::published::Selling;
use xlarge_platform::books;
use xlarge_platform::company::{self, READ_AND, READ_IN};
use xlarge_platform::context::Ctx;
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};
use xlarge_platform::ids;

use crate::model::{At, OrderRow, Returned, Unbuild};

use super::{order_row, stale, today};

const UNBUILD_FIELDS: &str = "record::id(id) AS id, code, record::id(order) AS order, sku, lot, qty, shelf, \
     array::map(returned, |$p| { sku: $p.sku, name: $p.name, qty: $p.qty, lot: $p.lot ?? NONE }) AS returned";

/// The batches a done order used, one a component. Two batches of one
/// component, or the same component twice, are refused: there is nothing
/// to guess with.
async fn components_back(handle: &Handle, order: &OrderRow) -> Result<Vec<Returned>> {
    // Another company's order may have the same number: its batches are not
    // this one's.
    let own = handle.only_in(&order.company)?;
    let used = xlarge_module_stock::published::used_under(&own, &order.code).await?;
    let mut lots_of: HashMap<String, Vec<String>> = HashMap::new();
    for lot in used {
        lots_of
            .entry(lot.sku.to_uppercase())
            .or_default()
            .push(lot.code);
    }
    let mut seen = HashSet::new();
    let mut returned = Vec::new();
    for part in &order.copied_parts {
        let key = part.sku.to_uppercase();
        if !seen.insert(key.clone()) {
            return Err(AppError::new("manufacturing.unbuild_lots").on_field("order"));
        }
        let mut found = lots_of.remove(&key).unwrap_or_default();
        let lot = match found.len() {
            0 => None,
            1 => found.pop(),
            _ => return Err(AppError::new("manufacturing.unbuild_lots").on_field("order")),
        };
        returned.push(Returned {
            sku: part.sku.clone(),
            name: part.name.clone(),
            qty: part.qty,
            lot,
        });
    }
    Ok(returned)
}

async fn already_unbuilt(handle: &Handle, order: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE record::id(id) FROM mfg_unbuild
             WHERE order = type::record('mfg_order', $id) {READ_AND} LIMIT 1"
        ))
        .bind(("id", order.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let found: Vec<String> = response.take(0).map_err(AppError::from)?;
    Ok(!found.is_empty())
}

async fn across(
    handle: &Handle,
    by: &str,
    selling: Selling,
    day: &str,
    into_production: bool,
    company_id: &str,
) -> Result<()> {
    xlarge_module_stock::published::across_production_in_company(
        handle,
        by,
        selling,
        day,
        into_production,
        company_id,
    )
    .await
}

pub(super) async fn unbuildable(handle: &Handle, order: &OrderRow) -> Result<Decimal> {
    if order.state != "done" {
        return Err(AppError::new("manufacturing.not_done").on_field("state"));
    }
    let produced = order.produced.unwrap_or_default();
    if produced <= Decimal::ZERO {
        return Err(AppError::new("manufacturing.nothing_made").on_field("qty"));
    }
    if already_unbuilt(handle, &order.id).await? {
        return Err(AppError::new("manufacturing.already_unbuilt").on_field("order"));
    }
    Ok(produced)
}

/// A done order taken apart: the goods it made leave the shelf, and each
/// component comes back in the batch the order used. The moves carry no
/// value. Where the build posted an operations' cost, that entry is reversed
/// once, for the same amount (`production.conversion_back`, 373 against 153).
/// The order stays done. By-products stay on the shelf.
pub async fn unbuild(ctx: &Ctx, at: At) -> Result<Unbuild> {
    let handle = ctx.handle();
    let order = order_row(handle, &at.id).await?;
    // The goods move in the order's company, whichever one the person has open.
    let company = company::write_company(handle, Some(&order.company))?;
    let handle = &handle.working_in(&company)?;
    if order.version != at.version {
        return Err(stale(&at.id));
    }
    let produced = unbuildable(handle, &order).await?;
    let returned = components_back(handle, &order).await?;
    let have = xlarge_module_stock::published::qty_of(
        handle,
        &order.sku,
        &order.shelf,
        order.lot.as_deref(),
    )
    .await?;
    if have < produced {
        return Err(AppError::new("manufacturing.unbuild_short").on_field("qty"));
    }
    for line in &returned {
        let held = xlarge_module_stock::published::held_in_production_in_company(
            handle,
            &line.sku,
            line.lot.as_deref(),
            &order.company,
        )
        .await?;
        if held < line.qty {
            return Err(AppError::new("manufacturing.unbuild_lots").on_field("order"));
        }
    }

    let id = ids::new_id();
    let code = format!("SOK-{}", order.code);
    let day = today(ctx);
    let by = ctx.principal().user.clone();
    let shelf = order.shelf.clone();

    across(
        handle,
        &by,
        Selling {
            sku: order.sku.clone(),
            lot: order.lot.clone(),
            shelf: shelf.clone(),
            qty: produced,
            reference: code.clone(),
        },
        &day,
        true,
        &order.company,
    )
    .await?;
    for (back, line) in returned.iter().enumerate() {
        if let Err(err) = across(
            handle,
            &by,
            Selling {
                sku: line.sku.clone(),
                lot: line.lot.clone(),
                shelf: shelf.clone(),
                qty: line.qty,
                reference: code.clone(),
            },
            &day,
            false,
            &order.company,
        )
        .await
        {
            for done in returned.iter().take(back).rev() {
                across(
                    handle,
                    &by,
                    Selling {
                        sku: done.sku.clone(),
                        lot: done.lot.clone(),
                        shelf: shelf.clone(),
                        qty: done.qty,
                        reference: code.clone(),
                    },
                    &day,
                    true,
                    &order.company,
                )
                .await?;
            }
            across(
                handle,
                &by,
                Selling {
                    sku: order.sku.clone(),
                    lot: order.lot.clone(),
                    shelf: shelf.clone(),
                    qty: produced,
                    reference: code.clone(),
                },
                &day,
                false,
                &order.company,
            )
            .await?;
            return Err(err);
        }
    }

    let lines: Vec<serde_json::Value> = returned
        .iter()
        .map(|line| {
            serde_json::json!({
                "sku": line.sku,
                "name": line.name,
                "qty": line.qty.to_string(),
                "lot": line.lot,
            })
        })
        .collect();
    let conversion = order.conversion.unwrap_or(Decimal::ZERO);
    let books = books::statement();
    if let Err(err) = handle
        .guarded(format!(
            "CREATE type::record('mfg_unbuild', $id) SET
                 company = type::record('company', $company),
                 code = $code, order = type::record('mfg_order', $order),
                 sku = $sku, lot = $lot ?? NONE, qty = type::decimal($qty), shelf = $shelf,
                 returned = array::map($returned, |$line| {{
                     sku: $line.sku, name: $line.name,
                     qty: type::decimal($line.qty), lot: $line.lot ?? NONE
                 }}),
                 by = type::record('app_user', $by);
             IF <decimal>$conversion > 0dec {{ {books}; }};"
        ))
        .bind("id", &id)
        .bind("company", &order.company)
        .bind("code", &code)
        .bind("order", &order.id)
        .bind("sku", &order.sku)
        .bind("lot", order.lot.clone())
        .bind("qty", produced.to_string())
        .bind("shelf", &shelf)
        .bind("returned", lines)
        .bind("by", &by)
        .bind("conversion", conversion.to_string())
        .bind("books_document", format!("mfg_unbuild:{id}"))
        .bind("books_kind", books::kind::PRODUCTION_CONVERSION_BACK)
        .bind("books_day", &day)
        .bind("books_reference", &code)
        .bind("books_partner", Option::<String>::None)
        .bind("books_company", &order.company)
        .bind("books_amount", conversion.to_string())
        .run()
        .await
    {
        for done in returned.iter().rev() {
            across(
                handle,
                &by,
                Selling {
                    sku: done.sku.clone(),
                    lot: done.lot.clone(),
                    shelf: shelf.clone(),
                    qty: done.qty,
                    reference: code.clone(),
                },
                &day,
                true,
                &order.company,
            )
            .await?;
        }
        across(
            handle,
            &by,
            Selling {
                sku: order.sku.clone(),
                lot: order.lot.clone(),
                shelf: shelf.clone(),
                qty: produced,
                reference: code.clone(),
            },
            &day,
            false,
            &order.company,
        )
        .await?;
        return Err(err);
    }
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT {UNBUILD_FIELDS} FROM type::record('mfg_unbuild', $id) WHERE {READ_IN}"
        ))
        .bind(("id", id))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let row: Option<Unbuild> = response.take(0).map_err(AppError::from)?;
    row.ok_or_else(|| AppError::internal("manufacturing.unbuild_unreadable"))
}
