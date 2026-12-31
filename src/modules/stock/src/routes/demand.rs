//! What a confirmed sale asks for: its chain of pickings, its requests, and the
//! trace of what the supplier ships straight to the customer.

use rust_decimal::Decimal;
use serde::Deserialize;
use surrealdb::types::SurrealValue;
use xlarge_platform::company::{self, READ_AND};
use xlarge_platform::db::Handle;
use xlarge_platform::error::{AppError, Result};

use super::rules::{route_rules, to_rules};
use super::{Need, Outcome, Supply, plan};
use crate::model::Moving;
use crate::warehouses;

/// How this product is supplied. Absent, and `stock`, are the shelf.
pub async fn set_supply(handle: &Handle, sku: &str, supply: &str) -> Result<()> {
    let supply = supply.trim();
    if !matches!(supply, "stock" | "purchase" | "manufacture") {
        return Err(AppError::new("stock.supply").on_field("supply"));
    }
    let product = crate::actions::product_named(handle, sku).await?;
    handle
        .guarded(
            "UPSERT type::record('stock_item', $product) SET
                 product = type::record('product', $product),
                 supply = $supply,
                 version = (version ?? 0) + 1;",
        )
        .bind("product", product.id)
        .bind("supply", supply.to_string())
        .run()
        .await?;
    Ok(())
}

/// What a confirmed sale asks for. One step from stock adds no picking: the
/// delivery note is that step. Two or three steps open the chain. A
/// make-to-order line stores a request and no picking. Missing stock does
/// not refuse the sale.
///
/// All of it hangs from a warehouse of the order's own company, whichever one
/// the person has open. False where the order asks for goods to be bought,
/// made or shipped by the supplier and that company has no warehouse: nothing
/// was asked for, and the caller says so.
pub async fn after_confirm(handle: &Handle, order_id: &str) -> Result<bool> {
    if order_id.is_empty() {
        return Ok(true);
    }
    let Some(order) = xlarge_module_sales::published::order_to_deliver(handle, order_id).await?
    else {
        return Ok(true);
    };
    let handle = &handle.working_in(&order.company)?;
    let warehouse = warehouses::of_company(handle, &order.company).await?;
    let mut stocked: Vec<(String, Decimal)> = Vec::new();
    let mut requests: Vec<(String, Decimal, Supply)> = Vec::new();
    let mut dropships: Vec<(String, Decimal)> = Vec::new();
    for line in &order.lines {
        let Some(product) = line.product.as_deref() else {
            continue;
        };
        if line.qty <= Decimal::ZERO {
            continue;
        }
        match xlarge_module_products::published::kind_of(handle, product).await? {
            Some(kind) if kind == "service" => continue,
            Some(_) => {}
            None => continue,
        }
        // The supplier ships this one. It is not a shelf move and not a
        // make-to-order request (spec 178, C18).
        if line.dropship {
            dropships.push((product.to_string(), line.qty));
            continue;
        }
        match supply_of(handle, product).await? {
            Supply::Stock => stocked.push((product.to_string(), line.qty)),
            other => requests.push((product.to_string(), line.qty, other)),
        }
    }
    let Some(warehouse) = warehouse else {
        return Ok(requests.is_empty() && dropships.is_empty());
    };
    if warehouse.delivery_steps > 1
        && !stocked.is_empty()
        && count_pickings(handle, order_id).await? == 0
    {
        let stored = route_rules(handle, &warehouse.id, "DELIVERY").await?;
        let rules = to_rules(&stored);
        let shape = plan(
            &rules,
            &Need {
                product: String::new(),
                qty: Decimal::ONE,
                supply: Supply::Stock,
            },
        );
        // Every company counts its orders from one, and a transfer's code is
        // the workspace's: another company's names its warehouse too.
        let code = if order.company == xlarge_platform::identity::DEFAULT_COMPANY {
            order.code.clone()
        } else {
            format!("{}/{}", warehouse.code, order.code)
        };
        write_chain(handle, &warehouse.id, &order.id, &code, &shape, &stocked).await?;
    }
    // One guard for both, so a second confirm does not write the other kind
    // after the first kind is already stored.
    if (!requests.is_empty() || !dropships.is_empty())
        && count_procurements(handle, order_id).await? == 0
    {
        if !requests.is_empty() {
            write_requests(handle, &warehouse.id, order_id, &requests).await?;
        }
        if !dropships.is_empty() {
            write_dropship_requests(handle, &warehouse.id, order_id, &dropships).await?;
        }
    }
    Ok(true)
}

/// The supplier-to-customer trace of a confirmed dropship (spec 178, C18).
///
/// Neither place is a shelf and the move carries no value, so the books are
/// not told and 153 does not move. A move already written for this order's
/// code is left as it is.
pub async fn trace_dropship(handle: &Handle, on_day: &str, order_id: &str) -> Result<()> {
    if order_id.is_empty() {
        return Ok(());
    }
    let Some(order) = xlarge_module_sales::published::order_to_deliver(handle, order_id).await?
    else {
        return Ok(());
    };
    // The order's company, whichever one the person has open.
    let handle = &handle.working_in(&order.company)?;
    // Another company's order may have the same number.
    if dropship_traced(&handle.only_in(&order.company)?, &order.code).await? {
        return Ok(());
    }
    let mut from = None;
    let mut to = None;
    for line in &order.lines {
        if !line.dropship || line.qty <= Decimal::ZERO {
            continue;
        }
        let Some(product) = line.product.as_deref() else {
            continue;
        };
        match xlarge_module_products::published::kind_of(handle, product).await? {
            Some(kind) if kind == "service" => continue,
            Some(_) => {}
            None => continue,
        }
        if from.is_none() {
            from = Some(place_coded(handle, "supplier", "stock.no_supplier_place").await?);
            to = Some(place_coded(handle, "customer", "stock.no_customer_place").await?);
        }
        let (Some(from_code), Some(to_code)) = (from.clone(), to.clone()) else {
            continue;
        };
        let sku = xlarge_module_products::published::by_id(handle, product)
            .await?
            .ok_or_else(|| AppError::not_found("stock.no_such_product").on_field("product"))?
            .sku;
        crate::actions::move_stock(
            handle,
            &order.created_by,
            "dropship",
            Moving {
                sku,
                lot: None,
                from: from_code,
                to: to_code,
                qty: line.qty,
                unit: line.unit.clone(),
                value: None,
                reference: Some(order.code.clone()),
            },
            on_day,
        )
        .await?;
    }
    Ok(())
}

#[derive(Debug, Deserialize, SurrealValue)]
struct SupplyRow {
    supply: Option<String>,
}

async fn supply_of(handle: &Handle, product: &str) -> Result<Supply> {
    let mut response = handle
        .conn()
        .query(
            "SELECT supply FROM stock_item
             WHERE product = type::record('product', $id) ORDER BY id LIMIT 1",
        )
        .bind(("id", product.to_string()))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<SupplyRow> = response.take(0).map_err(AppError::from)?;
    Ok(match rows.into_iter().next().and_then(|row| row.supply) {
        Some(word) if word == "purchase" => Supply::Purchase,
        Some(word) if word == "manufacture" => Supply::Manufacture,
        _ => Supply::Stock,
    })
}

async fn counted(handle: &Handle, which: Counted, origin: &str) -> Result<i64> {
    let (open, companies) = company::bound(handle);
    let reading = handle.company_read();
    let mut response = match which {
        Counted::Picking => reading.conn().query(format!(
            "SELECT VALUE count() FROM stock_picking WHERE origin = $origin{READ_AND} GROUP ALL"
        )),
        Counted::Procurement => handle
            .conn()
            .query("SELECT VALUE count() FROM stock_procurement WHERE origin = $origin GROUP ALL"),
    }
    .bind(("origin", origin.to_string()))
    .bind(("xl_open", open))
    .bind(("xl_companies", companies))
    .await
    .map_err(AppError::from)?;
    let rows: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(rows.first().copied().unwrap_or(0))
}

enum Counted {
    Picking,
    Procurement,
}

async fn count_pickings(handle: &Handle, origin: &str) -> Result<i64> {
    counted(handle, Counted::Picking, origin).await
}

async fn count_procurements(handle: &Handle, origin: &str) -> Result<i64> {
    counted(handle, Counted::Procurement, origin).await
}

fn line_rows(stocked: &[(String, Decimal)]) -> Vec<serde_json::Value> {
    stocked
        .iter()
        .map(|(product, qty)| serde_json::json!({ "product": product, "qty": qty.to_string() }))
        .collect()
}

async fn write_chain(
    handle: &Handle,
    warehouse: &str,
    origin: &str,
    order_code: &str,
    shape: &[Outcome],
    stocked: &[(String, Decimal)],
) -> Result<()> {
    let lines = line_rows(stocked);
    let writer = company::write_company(handle, None)?;
    let restricted = handle.company_scope().restricted;
    let mut step = 0_i64;
    for outcome in shape {
        match outcome {
            Outcome::Move {
                operation,
                source,
                destination,
                ..
            } => {
                step += 1;
                handle
                    .guarded(
                        "LET $company = (SELECT VALUE company
                             FROM type::record('stock_warehouse', $wh))[0]
                             ?? type::record('company', 'the');
                         IF $restricted = true AND record::id($company) != $writer {
                             THROW '{\"code\":\"identity.not_in_company\",\"field\":\"company\"}'
                         };
                         CREATE stock_picking SET
                             code = $code, origin = $origin, sequence = $sequence,
                             operation = $operation, source = $source, destination = $destination,
                             state = 'draft', company = $company,
                             warehouse = type::record('stock_warehouse', $wh);
                         LET $picking = (SELECT VALUE id FROM stock_picking WHERE code = $code LIMIT 1)[0];
                         FOR $line IN $lines {
                             CREATE stock_picking_line SET
                                 picking = $picking,
                                 product = type::record('product', $line.product),
                                 qty = type::decimal($line.qty),
                                 done = 0dec;
                         };",
                    )
                    .bind("code", format!("{order_code}-{step}"))
                    .bind("origin", origin.to_string())
                    .bind("sequence", step)
                    .bind("operation", operation.clone())
                    .bind("source", source.clone())
                    .bind("destination", destination.clone())
                    .bind("wh", warehouse.to_string())
                    .bind("lines", lines.clone())
                    .bind("writer", writer.clone())
                    .bind("restricted", restricted)
                    .run()
                    .await?;
            }
            Outcome::Request { kind, .. } => {
                write_requests(
                    handle,
                    warehouse,
                    origin,
                    &stocked
                        .iter()
                        .map(|(product, qty)| (product.clone(), *qty, *kind))
                        .collect::<Vec<_>>(),
                )
                .await?;
            }
        }
    }
    Ok(())
}

async fn dropship_traced(handle: &Handle, code: &str) -> Result<bool> {
    let (open, companies) = company::bound(handle);
    let mut response = handle
        .company_read()
        .conn()
        .query(format!(
            "SELECT VALUE count() FROM stock_move
             WHERE reason = 'dropship' AND reference = $code{READ_AND} GROUP ALL",
        ))
        .bind(("code", code.to_string()))
        .bind(("xl_open", open))
        .bind(("xl_companies", companies))
        .await
        .map_err(AppError::from)?;
    let rows: Vec<i64> = response.take(0).map_err(AppError::from)?;
    Ok(rows.first().copied().unwrap_or(0) > 0)
}

async fn place_coded(handle: &Handle, kind: &str, missing: &'static str) -> Result<String> {
    crate::actions::first_outside(handle, kind)
        .await?
        .ok_or_else(|| AppError::new(missing))
}

async fn write_dropship_requests(
    handle: &Handle,
    warehouse: &str,
    origin: &str,
    lines: &[(String, Decimal)],
) -> Result<()> {
    let asks: Vec<serde_json::Value> = lines
        .iter()
        .map(|(product, qty)| {
            serde_json::json!({
                "product": product,
                "qty": qty.to_string(),
                "kind": "dropship",
            })
        })
        .collect();
    if asks.is_empty() {
        return Ok(());
    }
    handle
        .guarded(
            "FOR $ask IN $asks {
                 CREATE stock_procurement SET
                     product = type::record('product', $ask.product),
                     qty = type::decimal($ask.qty),
                     kind = $ask.kind,
                     origin = $origin,
                     state = 'open',
                     warehouse = type::record('stock_warehouse', $wh);
             };",
        )
        .bind("asks", asks)
        .bind("origin", origin.to_string())
        .bind("wh", warehouse.to_string())
        .run()
        .await?;
    Ok(())
}

async fn write_requests(
    handle: &Handle,
    warehouse: &str,
    origin: &str,
    requests: &[(String, Decimal, Supply)],
) -> Result<()> {
    let asks: Vec<serde_json::Value> = requests
        .iter()
        .map(|(product, qty, supply)| {
            let kind = match supply {
                Supply::Manufacture => "manufacture",
                Supply::Purchase | Supply::Stock => "purchase",
            };
            serde_json::json!({
                "product": product,
                "qty": qty.to_string(),
                "kind": kind,
            })
        })
        .collect();
    if asks.is_empty() {
        return Ok(());
    }
    handle
        .guarded(
            "FOR $ask IN $asks {
                 CREATE stock_procurement SET
                     product = type::record('product', $ask.product),
                     qty = type::decimal($ask.qty),
                     kind = $ask.kind,
                     origin = $origin,
                     state = 'open',
                     warehouse = type::record('stock_warehouse', $wh);
             };",
        )
        .bind("asks", asks)
        .bind("origin", origin.to_string())
        .bind("wh", warehouse.to_string())
        .run()
        .await?;
    Ok(())
}
